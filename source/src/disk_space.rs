use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use windows::core::w;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

pub const REFRESH_MS: u32 = 60 * 60 * 1000;

#[derive(Clone, Copy, serde::Serialize)]
pub struct Sample {
    pub total: u64,
    pub free: u64,
    pub used: u64,
    pub sampled_unix: u64,
}

static SAMPLE: Mutex<Option<Sample>> = Mutex::new(None);

pub fn snapshot() -> Option<Sample> {
    let (mut total, mut free) = (0, 0);
    // Read volume accounting once; never enumerate directories or files.
    unsafe { GetDiskFreeSpaceExW(w!("C:\\"), None, Some(&mut total), Some(&mut free)).ok()?; }
    if total == 0 || free > total { return None; }
    Some(Sample { total, free, used: total - free,
        sampled_unix: SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() })
}

pub fn update() {
    let start = Instant::now();
    let sample = snapshot();
    match sample {
        Some(s) => crate::diagnose::log(format!(
            "disk_sample drive=C used_bytes={} free_bytes={} total_bytes={} interval_ms={} query_us={}",
            s.used, s.free, s.total, REFRESH_MS, start.elapsed().as_micros())),
        None => crate::diagnose::log("disk_sample drive=C unavailable interval_ms=3600000"),
    }
    *SAMPLE.lock().unwrap() = sample;
}

fn format_sample(sample: Option<Sample>, chinese: bool) -> (String, String, String) {
    let Some(s) = sample else {
        return (if chinese { "C盘 暂不可用" } else { "C: unavailable" }.into(), String::new(),
            if chinese { "无法读取 C 盘容量；下次每小时采样时重试。" } else { "C: capacity unavailable; retry at the next hourly sample." }.into());
    };
    let gib = 1024.0_f64.powi(3);
    let (used, free, total) = (s.used as f64 / gib, s.free as f64 / gib, s.total as f64 / gib);
    let percent = s.used as f64 * 100.0 / s.total as f64;
    if chinese {
        (format!("C盘 已用{used:.0}G"), format!("余{free:.0}G/总{total:.0}G"),
         format!("C盘：已用 {used:.1} GiB（{percent:.1}%）\n剩余 {free:.1} GiB / 总计 {total:.1} GiB\n启动时读取，此后每 1 小时更新。\nG 按 1024³ 字节计算；两行数值分别取整。"))
    } else {
        (format!("C: used {used:.0}G"), format!("Free {free:.0}/{total:.0}G"),
         format!("C: used {used:.1} GiB ({percent:.1}%)\nFree {free:.1} / total {total:.1} GiB\nSampled at startup and every hour; G means GiB. Values rounded independently."))
    }
}

pub fn display(chinese: bool) -> (String, String, String) {
    // All render/tooltip refreshes use the cached sample, with no disk calls.
    format_sample(*SAMPLE.lock().unwrap(), chinese)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_volume_query_is_consistent() {
        let s = snapshot().expect("C drive volume accounting");
        assert!(s.total > 0 && s.free <= s.total);
        assert_eq!(s.used + s.free, s.total);
    }
    #[test]
    fn labels_include_used_free_and_total_and_failure_is_clear() {
        let g = 1024_u64.pow(3);
        let (a,b,tip) = format_sample(Some(Sample {total:238*g, free:58*g, used:180*g, sampled_unix:0}), true);
        assert_eq!(a, "C盘 已用180G");
        assert_eq!(b, "余58G/总238G");
        assert!(tip.contains("每 1 小时") && tip.contains("GiB"));
        assert!(format_sample(None, true).0.contains("暂不可用"));
    }
}
