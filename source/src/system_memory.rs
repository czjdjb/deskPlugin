use std::sync::Mutex;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

#[derive(Clone, Copy)]
pub struct Sample {
    pub total: u64,
    pub available: u64,
    pub percent: u32,
}

static SAMPLE: Mutex<Option<Sample>> = Mutex::new(None);

pub fn snapshot() -> Option<Sample> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut status).ok()?; }
    if status.ullTotalPhys == 0 { return None; }
    Some(Sample { total: status.ullTotalPhys, available: status.ullAvailPhys,
        percent: status.dwMemoryLoad.min(100) })
}

pub fn update() {
    let sample = snapshot();
    if let Some(s) = sample {
        crate::diagnose::log(format!("memory_sample percent={} used_bytes={} total_bytes={} interval_ms=30000",
            s.percent, s.total.saturating_sub(s.available), s.total));
    }
    *SAMPLE.lock().unwrap() = sample;
}

pub fn display(chinese: bool) -> (String, String, String) {
    let label = if chinese { "内存" } else { "RAM" };
    let Some(s) = *SAMPLE.lock().unwrap() else {
        return (format!("{label} --"), "--/--G".into(),
            if chinese { "物理内存暂不可用" } else { "Physical memory unavailable" }.into());
    };
    let gib = 1024.0_f64.powi(3);
    let used = s.total.saturating_sub(s.available) as f64 / gib;
    let total = s.total as f64 / gib;
    let tooltip = if chinese {
        format!("本机物理内存：{}%\n已用 {used:.1} GiB / 总计 {total:.1} GiB\n每 30 秒采样；G 按 1024³ 字节计算。", s.percent)
    } else {
        format!("Local physical RAM: {}%\nUsed {used:.1} GiB / total {total:.1} GiB\nSampled every 30 seconds; G means GiB.", s.percent)
    };
    (format!("{label} {}%", s.percent), format!("{used:.1}/{total:.1}G"), tooltip)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_memory_is_available_and_consistent() {
        let s = snapshot().expect("Windows physical memory API");
        assert!(s.total > 0 && s.available <= s.total && s.percent <= 100);
        let calculated = 100.0 * (s.total - s.available) as f64 / s.total as f64;
        assert!((calculated - s.percent as f64).abs() < 2.0);
    }
}
