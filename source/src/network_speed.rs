use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};

type Counters = BTreeMap<u32, (u64, u64)>;
static SAMPLE: Mutex<Option<(Instant, Counters)>> = Mutex::new(None);
static TEXT: Mutex<Option<(String, String)>> = Mutex::new(None);

fn snapshot() -> Option<Counters> {
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table).is_err() || table.is_null() { return None; }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        // Hardware Ethernet/Wi-Fi only: VPN/loopback traffic must not be counted twice.
        let result = rows.iter().filter(|r| r.OperStatus.0 == 1 &&
            matches!(r.Type, 6 | 71) && r.InterfaceAndOperStatusFlags._bitfield & 1 != 0)
            .map(|r| (r.InterfaceIndex, (r.InOctets, r.OutOctets))).collect();
        FreeMibTable(table.cast());
        Some(result)
    }
}

fn rate(previous: &Counters, current: &Counters, seconds: f64) -> (f64, f64) {
    if seconds <= 0.0 { return (0.0, 0.0); }
    let mut total = (0_u64, 0_u64);
    for (id, (down, up)) in current {
        if let Some((old_down, old_up)) = previous.get(id) {
            total.0 += down.saturating_sub(*old_down);
            total.1 += up.saturating_sub(*old_up);
        }
    }
    (total.0 as f64 / seconds, total.1 as f64 / seconds)
}
fn format_speed(value: f64) -> String {
    if value >= 1024.0 * 1024.0 { format!("{:.1} MB/s", value / 1024.0 / 1024.0) }
    else { format!("{:.1} KB/s", value / 1024.0) }
}
pub fn update() {
    let now = Instant::now();
    let Some(current) = snapshot() else {
        *TEXT.lock().unwrap() = None; *SAMPLE.lock().unwrap() = None; return;
    };
    let mut previous = SAMPLE.lock().unwrap();
    let speeds = previous.as_ref().map(|(time, counters)| rate(counters, &current, now.duration_since(*time).as_secs_f64()));
    *TEXT.lock().unwrap() = speeds.map(|(d,u)| (format_speed(d), format_speed(u)));
    *previous = Some((now, current));
}
pub fn text() -> (String, String) {
    TEXT.lock().unwrap().clone().unwrap_or_else(|| ("--".into(), "--".into()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn uses_elapsed_time_and_excludes_new_adapters() {
        let old = BTreeMap::from([(1, (100, 200))]);
        let new = BTreeMap::from([(1, (2148, 1224)), (2, (999999, 999999))]);
        assert_eq!(rate(&old, &new, 2.0), (1024.0, 512.0));
    }
    #[test] fn counter_reset_and_removed_adapter_do_not_spike() {
        assert_eq!(rate(&BTreeMap::from([(1,(900,900)),(2,(100,100))]), &BTreeMap::from([(1,(5,5))]),1.0),(0.0,0.0));
    }
    #[test] fn units_are_bytes_per_second() {
        assert_eq!(format_speed(2048.0), "2.0 KB/s");
        assert_eq!(format_speed(2097152.0), "2.0 MB/s");
    }
    #[test] fn physical_interface_table_is_readable_without_network_request() { assert!(snapshot().is_some()); }
}
