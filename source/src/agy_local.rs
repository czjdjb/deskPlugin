//! Read AGY's quota RPC with its existing UI session. No debugging port,
//! process launches, profile writes, or changes to the system certificate store.
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const SESSION_KEY: &[u8] = b"\0\x01agy_session_csrf_token";
const MAX_BLOCK: usize = 16 * 1024 * 1024;
const QUOTA_RPC: &str = "/exa.language_server_pb.LanguageServerService/RetrieveUserQuotaSummary";
type Sessions = HashMap<String, (u64, Option<String>)>;

fn varint(data: &[u8], pos: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *data.get(*pos)?;
        *pos += 1;
        if shift == 63 && byte > 1 { return None; }
        value |= ((byte & 127) as u64) << shift;
        if byte < 128 { return Some(value); }
    }
    None
}

fn slice<'a>(data: &'a [u8], pos: &mut usize, length: usize) -> Option<&'a [u8]> {
    let end = pos.checked_add(length)?;
    let value = data.get(*pos..end)?;
    *pos = end;
    Some(value)
}

fn remember(sessions: &mut Sessions, seq: u64, key: &[u8], value: Option<&[u8]>) {
    if !key.starts_with(b"_") || !key.ends_with(SESSION_KEY) { return; }
    let Ok(origin) = std::str::from_utf8(&key[1..key.len() - SESSION_KEY.len()]) else { return; };
    // Never send a locally stored session to any non-loopback or non-TLS URL.
    let Some(port) = origin.strip_prefix("https://127.0.0.1:") else { return; };
    if port.parse::<u16>().ok().filter(|p| *p > 0).is_none() { return; }
    let token = value.and_then(|v| v.strip_prefix(b"\x01"))
        .filter(|v| (8..=4096).contains(&v.len()) && v.iter().all(u8::is_ascii_graphic))
        .and_then(|v| std::str::from_utf8(v).ok()).map(str::to_owned);
    if sessions.get(origin).is_none_or(|(old, _)| seq >= *old) {
        sessions.insert(origin.to_owned(), (seq, token));
    }
}

fn write_batch(data: &[u8], sessions: &mut Sessions) -> Option<()> {
    let seq = u64::from_le_bytes(data.get(..8)?.try_into().ok()?);
    let count = u32::from_le_bytes(data.get(8..12)?.try_into().ok()?);
    if count > 100_000 { return None; }
    let mut pos = 12;
    for index in 0..count {
        let tag = *slice(data, &mut pos, 1)?.first()?;
        let size = usize::try_from(varint(data, &mut pos)?).ok()?;
        let key = slice(data, &mut pos, size)?;
        let value = match tag {
            0 => None,
            1 => {
                let size = usize::try_from(varint(data, &mut pos)?).ok()?;
                Some(slice(data, &mut pos, size)?)
            }
            _ => return None,
        };
        remember(sessions, seq + u64::from(index), key, value);
    }
    Some(())
}

fn read_log(data: &[u8], sessions: &mut Sessions) {
    let mut pos = 0;
    let mut fragments = Vec::new();
    while pos + 7 <= data.len() {
        let remaining = 32768 - pos % 32768;
        if remaining < 7 { pos += remaining; continue; }
        let length = u16::from_le_bytes([data[pos + 4], data[pos + 5]]) as usize;
        let kind = data[pos + 6];
        pos += 7;
        if length + 7 > remaining { fragments.clear(); pos += remaining - 7; continue; }
        let Some(record) = slice(data, &mut pos, length) else { break; };
        match kind {
            1 => { fragments.clear(); let _ = write_batch(record, sessions); }
            2 => { fragments.clear(); fragments.extend_from_slice(record); }
            3 | 4 if !fragments.is_empty() && fragments.len() + record.len() <= MAX_BLOCK => {
                fragments.extend_from_slice(record);
                if kind == 4 { let _ = write_batch(&fragments, sessions); fragments.clear(); }
            }
            _ => fragments.clear(),
        }
    }
}

// LevelDB uses raw Snappy blocks, not the Snappy framed-stream format.
fn unsnappy(data: &[u8]) -> Option<Vec<u8>> {
    let mut pos = 0;
    let length = usize::try_from(varint(data, &mut pos)?).ok()?;
    if length > MAX_BLOCK { return None; }
    let mut out = Vec::with_capacity(length);
    while pos < data.len() && out.len() < length {
        let tag = *slice(data, &mut pos, 1)?.first()?;
        if tag & 3 == 0 {
            let n = (tag >> 2) as usize;
            let size = if n < 60 { n + 1 } else {
                let bytes = slice(data, &mut pos, n - 59)?;
                let mut value = 0u32;
                for (i, byte) in bytes.iter().enumerate() { value |= (*byte as u32) << (8 * i); }
                usize::try_from(value).ok()?.checked_add(1)?
            };
            if out.len().checked_add(size)? > length { return None; }
            out.extend_from_slice(slice(data, &mut pos, size)?);
        } else {
            let (size, offset) = match tag & 3 {
                1 => (4 + ((tag >> 2) & 7) as usize,
                      (((tag & 224) as usize) << 3) | *slice(data, &mut pos, 1)?.first()? as usize),
                2 => (1 + (tag >> 2) as usize,
                      u16::from_le_bytes(slice(data, &mut pos, 2)?.try_into().ok()?) as usize),
                _ => (1 + (tag >> 2) as usize,
                      u32::from_le_bytes(slice(data, &mut pos, 4)?.try_into().ok()?) as usize),
            };
            if offset == 0 || offset > out.len() || out.len().checked_add(size)? > length { return None; }
            for _ in 0..size { let byte = out[out.len() - offset]; out.push(byte); }
        }
    }
    (out.len() == length && pos == data.len()).then_some(out)
}

fn table_block(data: &[u8], handle: &[u8]) -> Option<Vec<u8>> {
    let mut pos = 0;
    let offset = usize::try_from(varint(handle, &mut pos)?).ok()?;
    let size = usize::try_from(varint(handle, &mut pos)?).ok()?;
    if size > MAX_BLOCK { return None; }
    let end = offset.checked_add(size)?;
    let body = data.get(offset..end)?;
    match *data.get(end)? {
        0 => Some(body.to_vec()),
        1 => unsnappy(body),
        _ => None,
    }
}

fn entries(data: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    let count = u32::from_le_bytes(data.get(data.len().checked_sub(4)?..)?.try_into().ok()?) as usize;
    let end = data.len().checked_sub(count.checked_mul(4)?.checked_add(4)?)?;
    let mut pos = 0;
    let mut key = Vec::new();
    let mut result = Vec::new();
    while pos < end {
        let shared = usize::try_from(varint(data, &mut pos)?).ok()?;
        let suffix = usize::try_from(varint(data, &mut pos)?).ok()?;
        let size = usize::try_from(varint(data, &mut pos)?).ok()?;
        if shared > key.len() { return None; }
        key.truncate(shared);
        key.extend_from_slice(slice(data.get(..end)?, &mut pos, suffix)?);
        let value = slice(data.get(..end)?, &mut pos, size)?.to_vec();
        result.push((key.clone(), value));
        if result.len() > 100_000 { return None; }
    }
    Some(result)
}

fn read_table(data: &[u8], sessions: &mut Sessions) -> Option<()> {
    let footer = data.get(data.len().checked_sub(48)?..)?;
    if footer.get(40..)? != 0xdb4775248b80fb57u64.to_le_bytes() { return None; }
    let mut pos = 0;
    varint(footer, &mut pos)?; varint(footer, &mut pos)?; // metaindex handle
    let index = table_block(data, footer.get(pos..)?)?;
    for (_, handle) in entries(&index)? {
        let block = table_block(data, &handle)?;
        for (key, value) in entries(&block)? {
            let end = key.len().checked_sub(8)?;
            let tag = u64::from_le_bytes(key.get(end..)?.try_into().ok()?);
            if tag & 255 <= 1 { remember(sessions, tag >> 8, &key[..end], (tag & 255 == 1).then_some(value.as_slice())); }
        }
    }
    Some(())
}

fn session_candidates(path: &Path) -> Vec<(u64, String, String)> {
    let Ok(files) = std::fs::read_dir(path) else { return Vec::new(); };
    let mut sessions = Sessions::new();
    let mut paths: Vec<_> = files.flatten().map(|f| f.path()).filter(|p| {
        matches!(p.extension().and_then(|e| e.to_str()), Some("log" | "ldb" | "sst"))
    }).collect();
    paths.sort();
    for path in paths.iter().rev().take(32) {
        let Ok(meta) = path.metadata() else { continue; };
        if meta.len() > MAX_BLOCK as u64 { continue; }
        // read() opens an ordinary shared read handle; it never opens LevelDB,
        // takes its writer lock, or repairs/compacts the user's database.
        let Ok(data) = std::fs::read(path) else { continue; };
        if path.extension().is_some_and(|e| e == "log") { read_log(&data, &mut sessions); }
        else { let _ = read_table(&data, &mut sessions); }
    }
    let mut result: Vec<_> = sessions.into_iter().filter_map(|(origin, (seq, token))| {
        token.map(|token| (seq, origin, token))
    }).collect();
    result.sort_by(|a, b| b.0.cmp(&a.0));
    result.truncate(4);
    result
}

fn installed_cert() -> Option<native_tls::Certificate> {
    let path = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
        .join("Programs/antigravity/resources/app.asar");
    let mut file = File::open(path).ok()?;
    let mut prefix = [0u8; 16];
    file.read_exact(&mut prefix).ok()?;
    let header_size = u32::from_le_bytes(prefix[4..8].try_into().ok()?);
    let json_size = u32::from_le_bytes(prefix[12..16].try_into().ok()?) as usize;
    if json_size > 4 * 1024 * 1024 { return None; }
    let mut header = vec![0; json_size];
    file.read_exact(&mut header).ok()?;
    let header: serde_json::Value = serde_json::from_slice(&header).ok()?;
    let entry = &header["files"]["dist"]["files"]["actuator"]["files"]["pinnedLsCert.js"];
    let offset = entry["offset"].as_str()?.parse::<u64>().ok()?;
    let size = entry["size"].as_u64()?;
    if size > 64 * 1024 { return None; }
    file.seek(SeekFrom::Start(8 + u64::from(header_size) + offset)).ok()?;
    let mut source = vec![0; size as usize];
    file.read_exact(&mut source).ok()?;
    let source = std::str::from_utf8(&source).ok()?;
    let start = source.find("-----BEGIN CERTIFICATE-----")?;
    let end = source[start..].find("-----END CERTIFICATE-----")? + start + "-----END CERTIFICATE-----".len();
    native_tls::Certificate::from_pem(source[start..end].as_bytes()).ok()
}

fn storage_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Antigravity/Local Storage/leveldb"))
}

pub fn watch_signature() -> String {
    let mut hash = DefaultHasher::new();
    if let Some(path) = storage_path() {
        for (_, origin, token) in session_candidates(&path) {
            origin.hash(&mut hash); token.hash(&mut hash);
        }
    }
    format!("agy-local-session|{}", hash.finish())
}

pub fn fetch_quota_summary() -> Result<Option<serde_json::Value>, crate::poller::PollError> {
    use crate::poller::PollError;
    let Some(storage) = storage_path() else { return Ok(None); };
    let sessions = session_candidates(&storage);
    if sessions.is_empty() { return Ok(None); }
    let mut tls = native_tls::TlsConnector::builder();
    tls.disable_built_in_roots(true).add_root_certificate(installed_cert().ok_or(PollError::RequestFailed)?);
    let agent = ureq::AgentBuilder::new().try_proxy_from_env(false).redirects(0)
        .timeout_connect(Duration::from_millis(500)).timeout_read(Duration::from_secs(12))
        .timeout_write(Duration::from_secs(2)).tls_connector(Arc::new(tls.build().map_err(|_| PollError::RequestFailed)?)).build();
    for (_, origin, token) in sessions {
        let result = agent.post(&format!("{origin}{QUOTA_RPC}"))
            .set("Content-Type", "application/json").set("Connect-Protocol-Version", "1")
            .set("x-codeium-csrf-token", &token)
            .send_json(serde_json::json!({"forceRefresh": true}));
        if let Ok(response) = result {
            if let Ok(value) = response.into_json::<serde_json::Value>() {
                if let Some(summary) = value.get("response").filter(|v| v.get("groups").is_some()) {
                    return Ok(Some(summary.clone()));
                }
            }
        }
    }
    // Closing/restarting AGY is a transient local-service outage. Do not
    // replace it with an OAuth auth failure that would stop automatic retries.
    Err(PollError::NetworkUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn vi(mut n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        while n >= 128 { out.push((n as u8 & 127) | 128); n >>= 7; }
        out.push(n as u8); out
    }
    fn key(origin: &str) -> Vec<u8> { [b"_".as_slice(), origin.as_bytes(), SESSION_KEY].concat() }
    fn batch(seq: u64, origin: &str, token: Option<&str>) -> Vec<u8> {
        let key = key(origin);
        let mut data = [seq.to_le_bytes().as_slice(), &1u32.to_le_bytes(), &[u8::from(token.is_some())], &vi(key.len() as u64), &key].concat();
        if let Some(token) = token {
            let value = [b"\x01", token.as_bytes()].concat();
            data.extend(vi(value.len() as u64)); data.extend(value);
        }
        data
    }
    fn record(kind: u8, body: &[u8]) -> Vec<u8> { [&[0;4], (body.len() as u16).to_le_bytes().as_slice(), &[kind], body].concat() }
    #[test]
    fn sessions_follow_sequence_deletions_and_loopback_scope() {
        let mut s = Sessions::new();
        write_batch(&batch(10,"https://127.0.0.1:1234",Some("fixture-session")),&mut s).unwrap();
        write_batch(&batch(9,"https://127.0.0.1:1234",Some("older-session")),&mut s).unwrap();
        assert_eq!(s["https://127.0.0.1:1234"].1.as_deref(),Some("fixture-session"));
        write_batch(&batch(99,"https://example.com:443",Some("external-session")),&mut s).unwrap();
        assert_eq!(s.len(),1);
        write_batch(&batch(11,"https://127.0.0.1:1234",None),&mut s).unwrap();
        assert!(s["https://127.0.0.1:1234"].1.is_none());
    }
    #[test]
    fn reads_fragmented_write_batch_and_ignores_partial_tail() {
        let data = batch(12,"https://127.0.0.1:9876",Some("fragmented-session"));
        let mut log = record(1,&vec![0;32734]);
        log.extend(record(2,&data[..20]));
        assert_eq!(log.len(),32768);
        log.extend(record(4,&data[20..]));
        log.extend([0,0,0,0,99,0,1]); // concurrent incomplete write
        let mut s = Sessions::new(); read_log(&log,&mut s);
        assert_eq!(s["https://127.0.0.1:9876"].1.as_deref(),Some("fragmented-session"));
    }
    #[test]
    fn snappy_handles_overlapping_copies_and_rejects_invalid_offsets() {
        assert_eq!(unsnappy(&[6,4,b'a',b'b',1,2]).unwrap(), b"ababab");
        assert!(unsnappy(&[6,4,b'a',b'b',1,3]).is_none());
        assert!(unsnappy(&[255,255,255,255,15]).is_none());
    }
    fn block(key: &[u8], value: &[u8]) -> Vec<u8> {
        [vi(0),vi(key.len() as u64),vi(value.len() as u64),key.to_vec(),value.to_vec(),0u32.to_le_bytes().to_vec(),1u32.to_le_bytes().to_vec()].concat()
    }
    #[test]
    fn reads_compacted_sstable_session() {
        let mut k = key("https://127.0.0.1:5678");
        k.extend(((42u64 << 8) | 1).to_le_bytes());
        let body = block(&k,b"\x01compacted-session");
        let handle = [vi(0),vi(body.len() as u64)].concat();
        let mut table = [body,vec![0;5]].concat();
        let index_offset = table.len();
        let index = block(&k,&handle);
        let index_size = index.len();
        table.extend(index); table.extend([0;5]);
        let mut footer = [vi(0),vi(0),vi(index_offset as u64),vi(index_size as u64)].concat();
        footer.resize(40,0);footer.extend(0xdb4775248b80fb57u64.to_le_bytes());table.extend(footer);
        let mut s = Sessions::new(); read_table(&table,&mut s).unwrap();
        assert_eq!(s["https://127.0.0.1:5678"].1.as_deref(),Some("compacted-session"));
    }
    #[test]
    fn malformed_storage_is_ignored_without_panicking() {
        for n in 0..96 {
            let mut s=Sessions::new();let bytes=vec![255;n];
            read_log(&bytes,&mut s);let _=read_table(&bytes,&mut s);
            assert!(s.is_empty());
        }
    }
}
