//! Silent OAuth renewal. Never launch AGY/terminal processes or rewrite its keyring.
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use crate::poller::PollError;

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
#[derive(Deserialize)]
struct Client { client_id: String, client_secret: String }
#[derive(Deserialize)]
struct TokenReply { access_token: String, expires_in: u64 }
struct CachedToken { source: [u8;32], access: String, expires: SystemTime }
static CACHE: OnceLock<Mutex<Option<CachedToken>>> = OnceLock::new();

impl CachedToken {
    fn valid_for(&self, source: &[u8;32], now: SystemTime) -> bool {
        &self.source == source && self.expires.duration_since(now).unwrap_or_default() > Duration::from_secs(60)
    }
}

pub fn resolve(stored_access: &str, refresh: &str, expiring: bool, force: bool) -> Result<String, PollError> {
    if !force && !expiring { return Ok(stored_access.to_owned()); }
    if refresh.is_empty() { return Err(PollError::AuthRequired); }
    let source: [u8;32] = Sha256::digest(refresh.as_bytes()).into();
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().map_err(|_| PollError::RequestFailed)?;
    if !force {
        if let Some(token) = cache.as_ref().filter(|t| t.valid_for(&source, SystemTime::now())) {
            return Ok(token.access.clone());
        }
    }
    let client: Client = serde_json::from_str(include_str!("../agy-oauth-client.json")).map_err(|_| PollError::RequestFailed)?;
    let tls = native_tls::TlsConnector::new().map_err(|_| PollError::RequestFailed)?;
    let agent = crate::network_proxy::agent_builder().map_err(|_| PollError::NetworkUnavailable)?.timeout(Duration::from_secs(20)).redirects(0)
        .tls_connector(std::sync::Arc::new(tls)).build();
    let token = exchange(&agent, TOKEN_URL, &client, refresh)?;
    let access = token.access_token.clone();
    *cache = Some(CachedToken { source, access: token.access_token, expires: SystemTime::now() + Duration::from_secs(token.expires_in) });
    crate::diagnose::log("Antigravity silent OAuth refresh succeeded; token cached only in memory");
    Ok(access)
}

fn exchange(agent: &ureq::Agent, url: &str, client: &Client, refresh: &str) -> Result<TokenReply, PollError> {
    let response = agent.post(url).send_form(&[
        ("grant_type", "refresh_token"), ("client_id", &client.client_id),
        ("client_secret", &client.client_secret), ("refresh_token", refresh),
    ]).map_err(|error| match error {
        ureq::Error::Status(400 | 401 | 403, _) => PollError::AuthRequired,
        ureq::Error::Status(429, _) => PollError::RateLimited(None),
        ureq::Error::Status(500..=599, _) => PollError::ServerError,
        ureq::Error::Status(_, _) => PollError::RequestFailed,
        ureq::Error::Transport(_) => PollError::NetworkUnavailable,
    })?;
    let reply: TokenReply = response.into_json().map_err(|_| PollError::RequestFailed)?;
    if reply.access_token.is_empty() || !(61..=86400).contains(&reply.expires_in) {
        return Err(PollError::RequestFailed);
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    fn mock(status: u16, body: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(6);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                    Err(error) => panic!("mock accept failed: {error}"),
                }
            };
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut request = Vec::new(); let mut buffer = [0;1024];
            loop {
                let n = stream.read(&mut buffer).unwrap(); if n == 0 {break;} request.extend_from_slice(&buffer[..n]);
                if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                    let length = headers.lines().find_map(|line| line.strip_prefix("content-length:")).unwrap_or("0").trim().parse::<usize>().unwrap();
                    if request.len() >= end + 4 + length {break;}
                }
            }
            write!(stream,"HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            String::from_utf8(request).unwrap()
        }); (url, thread)
    }
    fn client() -> Client { Client{client_id:"fixture-client".into(),client_secret:"fixture-secret".into()} }
    #[test]
    fn renewal_posts_encoded_form_and_accepts_valid_lifetime() {
        let (url, server) = mock(200,r#"{"access_token":"fixture-access","expires_in":3600}"#);
        let reply = exchange(&ureq::AgentBuilder::new().try_proxy_from_env(false).timeout(Duration::from_secs(5)).build(),&url,&client(),"fixture +refresh&").unwrap();
        assert_eq!(reply.access_token,"fixture-access");
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /token HTTP/1.1"));
        assert!(request.contains("grant_type=refresh_token"));
        assert!(request.contains("refresh_token=fixture+%2Brefresh%26"));
    }
    #[test]
    fn rejected_and_rate_limited_refreshes_do_not_fall_back_to_cli() {
        for (status, expected) in [(400,PollError::AuthRequired),(429,PollError::RateLimited(None)),(503,PollError::ServerError)] {
            let (url, server) = mock(status,r#"{"error":"fixture_do_not_log_sensitive_text"}"#);
            assert_eq!(exchange(&ureq::AgentBuilder::new().try_proxy_from_env(false).timeout(Duration::from_secs(5)).build(),&url,&client(),"fixture-refresh").err(),Some(expected)); server.join().unwrap();
        }
    }
    #[test]
    fn malformed_empty_and_unusable_tokens_are_rejected() {
        for body in [r#"{"expires_in":3600}"#,r#"{"access_token":"","expires_in":3600}"#,r#"{"access_token":"fixture","expires_in":0}"#] {
            let (url, server)=mock(200,body);assert!(exchange(&ureq::AgentBuilder::new().try_proxy_from_env(false).timeout(Duration::from_secs(5)).build(),&url,&client(),"fixture").is_err());server.join().unwrap();
        }
    }
    #[test]
    fn cache_is_account_bound_and_expires_before_token_deadline() {
        let now=SystemTime::UNIX_EPOCH+Duration::from_secs(1000);
        let cached=CachedToken{source:[1;32],access:"fixture".into(),expires:now+Duration::from_secs(120)};
        assert!(cached.valid_for(&[1;32],now));assert!(!cached.valid_for(&[2;32],now));
        assert!(!cached.valid_for(&[1;32],now+Duration::from_secs(61)));
        assert!(!cached.valid_for(&[1;32],now+Duration::from_secs(121)));
    }
    #[test]
    fn healthy_native_token_needs_no_refresh_or_cache() {
        assert_eq!(resolve("fixture-native","",false,false).unwrap(),"fixture-native");
        assert_eq!(resolve("fixture-expired","",true,false).err(),Some(PollError::AuthRequired));
    }
}
