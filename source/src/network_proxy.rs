//! Read the desktop proxy anew for every request, including OAuth renewal.
//! A launcher's inherited HTTP(S)_PROXY must not pin us to a stopped client.
use windows::core::PCWSTR;
use windows::Win32::System::Registry::*;

const SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

fn system_proxy() -> Result<Option<String>, String> {
    unsafe {
        let path = crate::native_interop::wide_str(SETTINGS);
        let mut key = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), 0, KEY_READ, &mut key).ok()
            .map_err(|_| "Cannot read the Windows proxy settings".to_string())?;
        let result = (|| {
            let name = crate::native_interop::wide_str("ProxyEnable");
            let mut enabled = 0u32;
            let mut size = 4u32;
            let mut kind = REG_VALUE_TYPE::default();
            let status = RegQueryValueExW(key, PCWSTR(name.as_ptr()), None, Some(&mut kind),
                Some((&mut enabled as *mut u32).cast()), Some(&mut size));
            // A new Windows profile may not have this value yet: it is direct.
            if status == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if status.is_err() || kind != REG_DWORD || size != 4 {
                return Err("Cannot read Windows ProxyEnable".into());
            }
            if enabled == 0 { return Ok(None); }
            let name = crate::native_interop::wide_str("ProxyServer");
            let mut data = [0u16; 4096];
            let mut size = (data.len() * 2) as u32;
            let status = RegQueryValueExW(key, PCWSTR(name.as_ptr()), None, Some(&mut kind),
                Some(data.as_mut_ptr().cast()), Some(&mut size));
            if status.is_err() || kind != REG_SZ || size % 2 != 0 {
                return Err("Cannot read Windows ProxyServer".into());
            }
            let value = String::from_utf16_lossy(&data[..size as usize / 2]);
            proxy_address(value.trim_end_matches('\0'))
        })();
        let _ = RegCloseKey(key);
        result
    }
}

fn proxy_address(server: &str) -> Result<Option<String>, String> {
    let server = server.trim();
    let address = if server.contains('=') {
        // HTTPS destinations prefer their own mapping. A SOCKS mapping applies
        // to protocols without an explicit entry; HTTP-only mappings do not.
        let pairs: Vec<_> = server.split(';').filter_map(|s| s.trim().split_once('=')).collect();
        pairs.iter().find(|(scheme, _)| scheme.trim().eq_ignore_ascii_case("https"))
            .map(|(_, address)| (*address, "http"))
            .or_else(|| pairs.iter().find(|(scheme, _)| scheme.trim().eq_ignore_ascii_case("socks"))
                .map(|(_, address)| (*address, "socks5")))
    } else {
        Some((server, "http"))
    };
    let Some((address, scheme)) = address else { return Ok(None); };
    let address = address.trim();
    if address.is_empty() { return Err("Windows proxy address is empty".into()); }
    let address = if address.contains("://") { address.to_string() } else { format!("{scheme}://{address}") };
    ureq::Proxy::new(&address).map_err(|_| "Windows proxy address is invalid".to_string())?;
    Ok(Some(address))
}

fn builder_with_proxy(proxy: Option<&str>) -> Result<ureq::AgentBuilder, String> {
    let builder = ureq::AgentBuilder::new().try_proxy_from_env(false);
    match proxy {
        Some(address) => Ok(builder.proxy(ureq::Proxy::new(address)
            .map_err(|_| "Windows proxy address is invalid".to_string())?)),
        None => Ok(builder),
    }
}

pub fn agent_builder() -> Result<ureq::AgentBuilder, String> {
    builder_with_proxy(system_proxy()?.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    #[test]
    fn parses_windows_shared_and_per_protocol_proxies() {
        assert_eq!(proxy_address("127.0.0.1:7897").unwrap().as_deref(), Some("http://127.0.0.1:7897"));
        assert_eq!(proxy_address("http=old:7890; https=127.0.0.1:7897").unwrap().as_deref(), Some("http://127.0.0.1:7897"));
        assert_eq!(proxy_address("socks=127.0.0.1:1080").unwrap().as_deref(), Some("socks5://127.0.0.1:1080"));
        assert_eq!(proxy_address("http=127.0.0.1:7890").unwrap(), None);
        assert!(proxy_address("").is_err());
    }

    fn serve(listener: TcpListener) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let start = std::time::Instant::now();
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && start.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(10)),
                    Err(e) => panic!("mock proxy did not receive a request: {e}"),
                }
            };
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
                assert!(request.len() < 8192);
            }
            assert!(request.starts_with(b"GET http://quota.invalid/usage HTTP/1.1\r\n"));
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK").unwrap();
        })
    }

    #[test]
    fn requests_recover_after_proxy_stops_and_after_port_changes() {
        // Only local mock sockets. Never disconnect the user's network or proxy.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let old = format!("http://{addr}");
        let request = |proxy: &str| builder_with_proxy(Some(proxy)).unwrap()
            .timeout(Duration::from_secs(2)).build().get("http://quota.invalid/usage").call();
        assert!(request(&old).is_err());
        let server = serve(TcpListener::bind(addr).unwrap());
        assert_eq!(request(&old).unwrap().into_string().unwrap(), "OK");
        server.join().unwrap();
        assert!(request(&old).is_err());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let new = format!("http://{}", listener.local_addr().unwrap());
        let server = serve(listener);
        assert_eq!(request(&new).unwrap().into_string().unwrap(), "OK");
        server.join().unwrap();
    }
}
