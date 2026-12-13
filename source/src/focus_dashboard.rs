//! Generates a self-contained offline HTML dashboard organized by natural
//! calendar weeks (Monday through Sunday), supporting week-by-week navigation,
//! a multi-week comparison bar chart, and per-day session/app breakdowns.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::focus_tracker::{self, FocusStore, SessionLogEntry, SessionState};

const MAX_WEEKS: usize = 52;

#[derive(Clone, Debug, Serialize)]
struct DashboardSession {
    index: u32,
    started_at: String,
    ended_at: String,
    work_secs: u64,
    entertainment_secs: u64,
    other_secs: u64,
    total_secs: u64,
    pause_count: u32,
    ongoing: bool,
    auto_closed: bool,
    top_apps: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Serialize)]
struct DashboardDay {
    date: String,
    short_label: String,
    weekday: String,
    is_today: bool,
    is_future: bool,
    work_secs: u64,
    entertainment_secs: u64,
    other_secs: u64,
    total_secs: u64,
    sessions: Vec<DashboardSession>,
    top_apps: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Serialize)]
struct DashboardWeek {
    week_id: String,
    label: String,
    short_label: String,
    start_date: String,
    end_date: String,
    is_current: bool,
    total_work_secs: u64,
    total_entertainment_secs: u64,
    total_other_secs: u64,
    total_secs: u64,
    days: Vec<DashboardDay>,
    weekly_top_apps: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Serialize)]
struct DashboardPayload {
    generated_at: String,
    today: String,
    current_week_index: usize,
    weeks: Vec<DashboardWeek>,
}

pub fn dashboard_html_path() -> PathBuf {
    focus_tracker::data_dir().join("focus-dashboard.html")
}

/// Howard Hinnant's civil date algorithms (exact across leap years & month boundaries).
pub(crate) fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m as u32, d as u32)
}

pub(crate) fn parse_ymd(s: &str) -> Option<(i32, u32, u32)> {
    let mut parts = s.trim().split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, d))
}

/// Days elapsed since Monday (0 = Monday, ..., 6 = Sunday).
/// 1970-01-01 (z = 0) was Thursday -> (0 + 3) % 7 = 3.
fn days_since_monday(z: i64) -> i64 {
    (z + 3).rem_euclid(7)
}

/// Civil day index of the Monday starting the calendar week that contains `z`.
fn week_monday_z(z: i64) -> i64 {
    z - days_since_monday(z)
}

/// ISO-8601 week year and week number for a Monday day index `monday_z`.
fn iso_week_from_monday(monday_z: i64) -> (i32, u32) {
    // ISO week belongs to the year containing its Thursday (monday_z + 3).
    let thu_z = monday_z + 3;
    let (iso_year, _, _) = civil_from_days(thu_z);
    let jan4_z = days_from_civil(iso_year, 1, 4);
    let week1_mon_z = week_monday_z(jan4_z);
    let week_no = ((monday_z - week1_mon_z) / 7 + 1) as u32;
    (iso_year, week_no)
}

/// Weekday index where 0 = Monday, ..., 6 = Sunday.
fn weekday_zh_from_offset(offset: usize) -> &'static str {
    match offset {
        0 => "周一",
        1 => "周二",
        2 => "周三",
        3 => "周四",
        4 => "周五",
        5 => "周六",
        _ => "周日",
    }
}

pub fn calendar_week_days(monday_z: i64) -> Vec<(i64, String, String, String)> {
    (0..7)
        .map(|offset| {
            let z = monday_z + offset as i64;
            let (yy, mm, dd) = civil_from_days(z);
            let date = format!("{yy:04}-{mm:02}-{dd:02}");
            let short = format!("{mm:02}/{dd:02}");
            let wd = weekday_zh_from_offset(offset).to_string();
            (z, date, short, wd)
        })
        .collect()
}

pub(crate) fn read_session_jsonl(path: &Path) -> Vec<SessionLogEntry> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<SessionLogEntry>(l).ok())
        .collect()
}

fn build_day(
    z: i64,
    today_z: i64,
    date: String,
    short_label: String,
    weekday: String,
    now_ts: &str,
    store: &FocusStore,
    sessions_by_date: &HashMap<&str, Vec<&SessionLogEntry>>,
    history_by_date: &HashMap<&str, (u64, u64, u64)>,
) -> (DashboardDay, HashMap<String, u64>) {
    let is_today = z == today_z;
    let is_future = z > today_z;
    let mut work = 0u64;
    let mut fun = 0u64;
    let mut other = 0u64;
    let mut day_apps: HashMap<String, u64> = HashMap::new();
    let mut day_sessions: Vec<DashboardSession> = Vec::new();

    if !is_future {
        if let Some(list) = sessions_by_date.get(date.as_str()) {
            for e in list {
                work = work.saturating_add(e.work_secs);
                fun = fun.saturating_add(e.entertainment_secs);
                other = other.saturating_add(e.other_secs);
                for (k, v) in &e.top_apps {
                    *day_apps.entry(k.clone()).or_insert(0) += *v;
                }
                day_sessions.push(DashboardSession {
                    index: e.session_index,
                    started_at: e.started_at.clone(),
                    ended_at: e.ended_at.clone(),
                    work_secs: e.work_secs,
                    entertainment_secs: e.entertainment_secs,
                    other_secs: e.other_secs,
                    total_secs: e.total_secs,
                    pause_count: e.pause_count,
                    ongoing: false,
                    auto_closed: e.auto_closed,
                    top_apps: e.top_apps.clone(),
                });
            }
        } else if !is_today {
            if let Some(&(hw, hf, ho)) = history_by_date.get(date.as_str()) {
                work = hw;
                fun = hf;
                other = ho;
            }
        }

        // Include the live in-progress / paused session for today so the chart is always live.
        if is_today && store.date == date {
            let live_total = store
                .work_secs
                .saturating_add(store.entertainment_secs)
                .saturating_add(store.other_secs);
            if live_total > 0 && store.session_state != SessionState::WaitingToStart {
                work = work.saturating_add(store.work_secs);
                fun = fun.saturating_add(store.entertainment_secs);
                other = other.saturating_add(store.other_secs);
                let mut live_apps: Vec<(String, u64)> = store
                    .apps
                    .iter()
                    .filter(|(_, &v)| v > 0)
                    .map(|(k, &v)| (k.clone(), v))
                    .collect();
                live_apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                for (k, v) in &live_apps {
                    *day_apps.entry(k.clone()).or_insert(0) += *v;
                }
                live_apps.truncate(8);
                day_sessions.push(DashboardSession {
                    index: (day_sessions.len() as u32) + 1,
                    started_at: store
                        .session_started_at
                        .clone()
                        .unwrap_or_else(|| now_ts.to_string()),
                    ended_at: if store.session_state == SessionState::Paused {
                        "已暂停".to_string()
                    } else {
                        "进行中".to_string()
                    },
                    work_secs: store.work_secs,
                    entertainment_secs: store.entertainment_secs,
                    other_secs: store.other_secs,
                    total_secs: live_total,
                    pause_count: store.pause_count,
                    ongoing: true,
                    auto_closed: false,
                    top_apps: live_apps,
                });
            }
        }
    }

    let mut sorted_day_apps: Vec<(String, u64)> =
        day_apps.iter().map(|(k, &v)| (k.clone(), v)).collect();
    sorted_day_apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    sorted_day_apps.truncate(10);

    let total = work.saturating_add(fun).saturating_add(other);
    let day = DashboardDay {
        date,
        short_label,
        weekday: if is_today {
            format!("{weekday} (今天)")
        } else {
            weekday
        },
        is_today,
        is_future,
        work_secs: work,
        entertainment_secs: fun,
        other_secs: other,
        total_secs: total,
        sessions: day_sessions,
        top_apps: sorted_day_apps,
    };
    (day, day_apps)
}

fn build_week(
    monday_z: i64,
    current_monday_z: i64,
    today_z: i64,
    now_ts: &str,
    store: &FocusStore,
    sessions_by_date: &HashMap<&str, Vec<&SessionLogEntry>>,
    history_by_date: &HashMap<&str, (u64, u64, u64)>,
) -> DashboardWeek {
    let week_days = calendar_week_days(monday_z);
    let start_date = week_days[0].1.clone();
    let end_date = week_days[6].1.clone();
    let start_short = week_days[0].2.clone();
    let end_short = week_days[6].2.clone();
    let (iso_year, iso_week) = iso_week_from_monday(monday_z);
    let week_id = format!("{iso_year:04}-W{iso_week:02}");
    let weeks_ago = (current_monday_z - monday_z) / 7;
    let is_current = weeks_ago == 0;
    let label = match weeks_ago {
        0 => format!("本周 ({start_date} 至 {end_date})"),
        1 => format!("上周 ({start_date} 至 {end_date})"),
        _ => format!("{iso_year} 第{iso_week}周 ({start_date} 至 {end_date})"),
    };
    let short_label = match weeks_ago {
        0 => format!("本周\n{start_short}-{end_short}"),
        1 => format!("上周\n{start_short}-{end_short}"),
        _ => format!("W{iso_week:02}\n{start_short}-{end_short}"),
    };

    let mut weekly_apps: HashMap<String, u64> = HashMap::new();
    let mut days = Vec::with_capacity(7);
    let mut total_work = 0u64;
    let mut total_fun = 0u64;
    let mut total_other = 0u64;

    for (z, date, short, wd) in week_days {
        let (day, day_apps) = build_day(
            z,
            today_z,
            date,
            short,
            wd,
            now_ts,
            store,
            sessions_by_date,
            history_by_date,
        );
        for (k, v) in day_apps {
            *weekly_apps.entry(k).or_insert(0) += v;
        }
        total_work = total_work.saturating_add(day.work_secs);
        total_fun = total_fun.saturating_add(day.entertainment_secs);
        total_other = total_other.saturating_add(day.other_secs);
        days.push(day);
    }

    let mut weekly_top_apps: Vec<(String, u64)> = weekly_apps.into_iter().collect();
    weekly_top_apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    weekly_top_apps.truncate(12);

    DashboardWeek {
        week_id,
        label,
        short_label,
        start_date,
        end_date,
        is_current,
        total_work_secs: total_work,
        total_entertainment_secs: total_fun,
        total_other_secs: total_other,
        total_secs: total_work.saturating_add(total_fun).saturating_add(total_other),
        days,
        weekly_top_apps,
    }
}

fn build_payload(
    y: i32,
    m: u32,
    d: u32,
    now_ts: &str,
    store: &FocusStore,
    entries: &[SessionLogEntry],
) -> DashboardPayload {
    let today_z = days_from_civil(y, m, d);
    let today_str = format!("{y:04}-{m:02}-{d:02}");
    let current_monday_z = week_monday_z(today_z);

    let mut sessions_by_date: HashMap<&str, Vec<&SessionLogEntry>> = HashMap::new();
    let mut earliest_monday_z = current_monday_z;

    for entry in entries {
        sessions_by_date
            .entry(entry.date.as_str())
            .or_default()
            .push(entry);
        if let Some((ey, em, ed)) = parse_ymd(&entry.date) {
            let ez = days_from_civil(ey, em, ed);
            if ez <= today_z {
                earliest_monday_z = earliest_monday_z.min(week_monday_z(ez));
            }
        }
    }

    let mut history_by_date: HashMap<&str, (u64, u64, u64)> = HashMap::new();
    for h in &store.history {
        let total = h
            .work_secs
            .saturating_add(h.entertainment_secs)
            .saturating_add(h.other_secs);
        history_by_date.insert(
            h.date.as_str(),
            (h.work_secs, h.entertainment_secs, h.other_secs),
        );
        if total > 0 {
            if let Some((hy, hm, hd)) = parse_ymd(&h.date) {
                let hz = days_from_civil(hy, hm, hd);
                if hz <= today_z {
                    earliest_monday_z = earliest_monday_z.min(week_monday_z(hz));
                }
            }
        }
    }

    // Clamp to at most MAX_WEEKS calendar weeks up to current week.
    let min_allowed_monday = current_monday_z - ((MAX_WEEKS as i64 - 1) * 7);
    let start_monday_z = earliest_monday_z.max(min_allowed_monday);

    let mut weeks = Vec::new();
    let mut mon = start_monday_z;
    while mon <= current_monday_z {
        weeks.push(build_week(
            mon,
            current_monday_z,
            today_z,
            now_ts,
            store,
            &sessions_by_date,
            &history_by_date,
        ));
        mon += 7;
    }

    let current_week_index = weeks.len().saturating_sub(1);

    DashboardPayload {
        generated_at: now_ts.to_string(),
        today: today_str,
        current_week_index,
        weeks,
    }
}

pub fn generate_weekly_dashboard_html() -> std::io::Result<PathBuf> {
    focus_tracker::flush_now();
    let st = unsafe { GetLocalTime() };
    let now_ts = focus_tracker::local_timestamp_string();
    let store = focus_tracker::current_store_clone();
    let entries = read_session_jsonl(&focus_tracker::session_jsonl_path());
    let payload = build_payload(
        st.wYear as i32,
        st.wMonth as u32,
        st.wDay as u32,
        &now_ts,
        &store,
        &entries,
    );
    let json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
    let safe_json = json.replace("</", "<\\/");
    let html = render_html(&safe_json);

    let out_path = dashboard_html_path();
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&out_path, html.as_bytes())?;
    Ok(out_path)
}

fn render_html(payload_json: &str) -> String {
    HTML_TEMPLATE.replace("__FOCUS_PAYLOAD_JSON__", payload_json)
}

const HTML_TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>按周聚焦时间统计</title>
<style>
  :root {
    --bg: #f5f7fb;
    --card: #ffffff;
    --border: #e2e8f0;
    --text: #0f172a;
    --muted: #64748b;
    --grid: #e8edf5;
    --work: #1967d2;
    --fun: #d93025;
    --other: #7b1fa2;
    --hover: #f1f5f9;
    --active-bg: #e8f0fe;
    --shadow: 0 4px 20px rgba(15, 23, 42, 0.06);
  }
  [data-theme="dark"] {
    --bg: #0f1218;
    --card: #171c25;
    --border: #262e3d;
    --text: #f1f5f9;
    --muted: #94a3b8;
    --grid: #232b39;
    --work: #8ab4f8;
    --fun: #f28b82;
    --other: #c58af9;
    --hover: #1e2533;
    --active-bg: #1e2c44;
    --shadow: 0 6px 24px rgba(0, 0, 0, 0.35);
  }
  * { box-sizing: border-box; }
  body {
    margin: 0;
    padding: 26px 20px 44px;
    background: var(--bg);
    color: var(--text);
    font-family: "Microsoft YaHei UI", "Segoe UI", system-ui, -apple-system, sans-serif;
    line-height: 1.5;
  }
  .wrap { max-width: 1080px; margin: 0 auto; }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 12px;
    margin-bottom: 16px;
  }
  h1 { margin: 0; font-size: 22px; font-weight: 700; letter-spacing: 0.2px; }
  .sub { color: var(--muted); font-size: 13px; margin-top: 2px; }
  .header-actions { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .btn, .select-box {
    border: 1px solid var(--border);
    background: var(--card);
    color: var(--text);
    border-radius: 9px;
    padding: 7px 13px;
    font-size: 13px;
    font-family: inherit;
    cursor: pointer;
    transition: background .15s, border-color .15s;
  }
  .btn:hover:not(:disabled) { background: var(--hover); border-color: var(--work); }
  .btn:disabled { opacity: 0.42; cursor: not-allowed; }
  .btn.active {
    background: var(--active-bg);
    border-color: var(--work);
    color: var(--work);
    font-weight: 600;
  }
  .toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 12px;
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 14px;
    padding: 12px 16px;
    margin-bottom: 16px;
    box-shadow: var(--shadow);
  }
  .week-nav {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .view-tabs {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .kpi-grid {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 14px;
    margin-bottom: 18px;
  }
  @media (max-width: 780px) { .kpi-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); } }
  .card {
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 14px;
    padding: 18px 20px;
    box-shadow: var(--shadow);
  }
  .kpi-label {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 13px;
    color: var(--muted);
    margin-bottom: 8px;
  }
  .dot { width: 9px; height: 9px; border-radius: 50%; display: inline-block; }
  .kpi-val {
    font-family: "Consolas", "Cascadia Mono", monospace;
    font-size: 24px;
    font-weight: 700;
    letter-spacing: 0.3px;
  }
  .kpi-sub { font-size: 12px; color: var(--muted); margin-top: 4px; }
  .chart-card { margin-bottom: 18px; position: relative; }
  .chart-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 10px;
    margin-bottom: 12px;
  }
  .chart-title { font-size: 16px; font-weight: 700; }
  .legend { display: flex; gap: 16px; font-size: 13px; color: var(--muted); }
  .legend span { display: inline-flex; align-items: center; gap: 6px; }
  #chart-wrap { width: 100%; overflow-x: auto; }
  svg.bar-svg { width: 100%; min-width: 560px; height: 326px; display: block; }
  .bar-group { cursor: pointer; }
  .bar-bg { fill: transparent; transition: fill .15s; }
  .bar-group:hover .bar-bg { fill: var(--hover); }
  .bar-group.selected .bar-bg { fill: var(--hover); stroke: var(--work); stroke-width: 1.5; }
  .tooltip {
    position: fixed;
    pointer-events: none;
    z-index: 99;
    background: var(--card);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 10px 14px;
    font-size: 12.5px;
    box-shadow: 0 10px 28px rgba(0,0,0,0.18);
    display: none;
    min-width: 220px;
  }
  .tt-row { display: flex; justify-content: space-between; gap: 16px; margin-top: 4px; }
  .tt-mono { font-family: "Consolas", monospace; font-weight: 600; }
  .bottom-grid {
    display: grid;
    grid-template-columns: 1.35fr 1fr;
    gap: 16px;
  }
  @media (max-width: 820px) { .bottom-grid { grid-template-columns: 1fr; } }
  .section-title {
    font-size: 15px;
    font-weight: 700;
    margin: 0 0 12px;
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }
  .badge {
    font-size: 12px;
    font-weight: 500;
    padding: 2px 9px;
    border-radius: 999px;
    background: var(--hover);
    color: var(--muted);
    white-space: nowrap;
  }
  .session-item {
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 11px 13px;
    margin-bottom: 10px;
  }
  .session-top {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    font-weight: 600;
    margin-bottom: 6px;
  }
  .session-nums {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    font-size: 12.5px;
    color: var(--muted);
    margin-bottom: 7px;
    font-family: "Consolas", "Microsoft YaHei UI", monospace;
  }
  .mini-stack {
    height: 7px;
    border-radius: 4px;
    overflow: hidden;
    display: flex;
    background: var(--grid);
  }
  .session-apps { font-size: 12px; color: var(--muted); margin-top: 6px; }
  .app-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 7px 0;
    border-bottom: 1px dashed var(--border);
    font-size: 13px;
  }
  .app-row:last-child { border-bottom: none; }
  .app-left { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .app-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .app-time { font-family: "Consolas", monospace; font-weight: 600; flex-shrink: 0; }
  .empty { color: var(--muted); font-size: 13px; padding: 18px 0; text-align: center; }
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div>
      <h1>按周聚焦时间统计</h1>
      <div class="sub" id="gen-sub"></div>
    </div>
    <div class="header-actions">
      <button class="btn" id="theme-toggle">切换深色 / 浅色</button>
    </div>
  </header>

  <section class="toolbar">
    <div class="week-nav">
      <button class="btn" id="btn-prev-week">◀ 上一周</button>
      <select class="select-box" id="week-select"></select>
      <button class="btn" id="btn-next-week">下一周 ▶</button>
      <button class="btn" id="btn-this-week">回到本周</button>
    </div>
    <div class="view-tabs">
      <button class="btn active" id="tab-week-daily">单周每日 (周一至周日)</button>
      <button class="btn" id="tab-all-weeks">各周对比 (每周一柱)</button>
    </div>
  </section>

  <section class="kpi-grid" id="kpi-grid"></section>

  <section class="card chart-card">
    <div class="chart-head">
      <div class="chart-title" id="chart-title"></div>
      <div class="legend">
        <span><i class="dot" style="background:var(--work)"></i>工作</span>
        <span><i class="dot" style="background:var(--fun)"></i>娱乐</span>
        <span><i class="dot" style="background:var(--other)"></i>其他</span>
      </div>
    </div>
    <div id="chart-wrap"></div>
  </section>

  <section class="bottom-grid">
    <div class="card">
      <div class="section-title">
        <span id="day-detail-title">当日轮次明细</span>
        <span class="badge" id="day-detail-badge"></span>
      </div>
      <div id="day-sessions"></div>
    </div>
    <div class="card">
      <div class="section-title">
        <span id="apps-title">所选日期 Top 应用与网站</span>
        <span class="badge" id="apps-mode-btn" style="cursor:pointer">切换本周总榜</span>
      </div>
      <div id="apps-list"></div>
    </div>
  </section>
</div>
<div class="tooltip" id="tooltip"></div>

<script>
const DATA = __FOCUS_PAYLOAD_JSON__;

const prefersDark = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
document.documentElement.setAttribute('data-theme', prefersDark ? 'dark' : 'light');
document.getElementById('theme-toggle').onclick = () => {
  const cur = document.documentElement.getAttribute('data-theme');
  document.documentElement.setAttribute('data-theme', cur === 'dark' ? 'light' : 'dark');
};

function fmtHms(s) {
  s = Math.max(0, Math.floor(s || 0));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return `${String(h).padStart(2,'0')}:${String(m).padStart(2,'0')}:${String(sec).padStart(2,'0')}`;
}
function fmtShort(s) {
  s = Math.max(0, Math.floor(s || 0));
  if (s === 0) return '0m';
  if (s < 60) return `${s}s`;
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return h > 0 ? `${h}h ${String(m).padStart(2,'0')}m` : `${m}m`;
}
function pct(v, total) { return total > 0 ? Math.round((v * 100) / total) : 0; }
function esc(str) {
  return String(str).replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
}
function parseAppKey(k) {
  const i = k.indexOf(':');
  if (i < 0) return { cat: 'other', name: k };
  return { cat: k.slice(0, i), name: k.slice(i + 1) };
}
function catColorVar(cat) {
  if (cat === 'work') return 'var(--work)';
  if (cat === 'entertainment') return 'var(--fun)';
  return 'var(--other)';
}
function catLabel(cat) {
  if (cat === 'work') return '工作';
  if (cat === 'entertainment') return '娱乐';
  return '其他';
}

function defaultDayIndexForWeek(week) {
  const todayIdx = week.days.findIndex(d => d.is_today);
  if (todayIdx >= 0) return todayIdx;
  for (let i = week.days.length - 1; i >= 0; i--) {
    if (week.days[i].total_secs > 0) return i;
  }
  return 0;
}

let selectedWeekIdx = DATA.current_week_index;
let selectedDayIdx = defaultDayIndexForWeek(DATA.weeks[selectedWeekIdx]);
let viewMode = 'week_daily'; // 'week_daily' | 'all_weeks'
let showWeeklyApps = false;

function curWeek() { return DATA.weeks[selectedWeekIdx]; }

function populateWeekSelect() {
  const sel = document.getElementById('week-select');
  sel.innerHTML = DATA.weeks.map((w, i) =>
    `<option value="${i}">${esc(w.label)}  [${fmtShort(w.total_secs)}]</option>`
  ).join('');
  sel.value = String(selectedWeekIdx);
}

function computeNiceMaxSecs(maxSecs) {
  if (maxSecs <= 600) return 600;       // 10 min
  if (maxSecs <= 1800) return 1800;     // 30 min
  if (maxSecs <= 3600) return 3600;     // 1 h
  const hours = Math.ceil(maxSecs / 3600);
  if (hours <= 4) return hours * 3600;
  if (hours <= 24) return Math.ceil(hours / 2) * 2 * 3600;
  return Math.ceil(hours / 5) * 5 * 3600;
}

function renderHeaderAndControls() {
  const w = curWeek();
  document.getElementById('gen-sub').textContent =
    `自然周统计 (周一至周日)  |  当前显示：${w.label}  |  已收录 ${DATA.weeks.length} 周  |  数据更新于 ${DATA.generated_at}`;

  document.getElementById('week-select').value = String(selectedWeekIdx);
  document.getElementById('btn-prev-week').disabled = selectedWeekIdx <= 0;
  document.getElementById('btn-next-week').disabled = selectedWeekIdx >= DATA.weeks.length - 1;
  document.getElementById('btn-this-week').disabled = selectedWeekIdx === DATA.current_week_index;

  document.getElementById('tab-week-daily').classList.toggle('active', viewMode === 'week_daily');
  document.getElementById('tab-all-weeks').classList.toggle('active', viewMode === 'all_weeks');
}

function renderKpis() {
  const w = curWeek();
  const activeDays = w.days.filter(d => !d.is_future && d.total_secs > 0).length;
  const avgDenom = activeDays || 1;
  const prefix = w.is_current ? '本周' : '该周';
  const kpis = [
    { label: `${prefix}总聚焦`, color: 'var(--text)', val: fmtHms(w.total_secs), sub: `活跃 ${activeDays} 天，活跃日均 ${fmtShort(w.total_secs / avgDenom)}` },
    { label: '工作时间', color: 'var(--work)', val: fmtHms(w.total_work_secs), sub: `占比 ${pct(w.total_work_secs, w.total_secs)}%` },
    { label: '娱乐时间', color: 'var(--fun)', val: fmtHms(w.total_entertainment_secs), sub: `占比 ${pct(w.total_entertainment_secs, w.total_secs)}%` },
    { label: '其他时间', color: 'var(--other)', val: fmtHms(w.total_other_secs), sub: `占比 ${pct(w.total_other_secs, w.total_secs)}%` },
  ];
  document.getElementById('kpi-grid').innerHTML = kpis.map(k => `
    <div class="card">
      <div class="kpi-label"><i class="dot" style="background:${k.color}"></i>${k.label}</div>
      <div class="kpi-val" style="color:${k.color}">${k.val}</div>
      <div class="kpi-sub">${k.sub}</div>
    </div>
  `).join('');
}

function renderWeekDailyChart() {
  const w = curWeek();
  document.getElementById('chart-title').textContent =
    `${w.label} 每日堆叠时长（周一至周日，点击柱子切换下方单日明细）`;

  const W = 980, H = 316;
  const padL = 56, padR = 20, padT = 28, padB = 50;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const maxRaw = Math.max(...w.days.map(d => d.total_secs), 0);
  const maxY = computeNiceMaxSecs(maxRaw);
  const ticks = 4;
  let gridSvg = '';
  for (let i = 0; i <= ticks; i++) {
    const frac = i / ticks;
    const y = padT + plotH * (1 - frac);
    const valSecs = Math.round(maxY * frac);
    const lbl = valSecs === 0 ? '0' : (maxY >= 3600 ? `${(valSecs / 3600).toFixed(maxY % 3600 === 0 && (valSecs % 3600 === 0) ? 0 : 1)}h` : `${Math.round(valSecs / 60)}m`);
    gridSvg += `<line x1="${padL}" y1="${y}" x2="${W - padR}" y2="${y}" stroke="var(--grid)" stroke-width="1" />`;
    gridSvg += `<text x="${padL - 10}" y="${y + 4}" text-anchor="end" fill="var(--muted)" font-size="11.5" font-family="Consolas,sans-serif">${lbl}</text>`;
  }

  const slotW = plotW / w.days.length;
  const barW = Math.min(62, slotW * 0.48);
  let barsSvg = '';

  w.days.forEach((d, idx) => {
    const cx = padL + slotW * idx + slotW / 2;
    const x = cx - barW / 2;
    const slotX = padL + slotW * idx + 6;
    const slotRectW = slotW - 12;

    const hTotal = d.total_secs > 0 ? Math.max(4, (d.total_secs / maxY) * plotH) : 0;
    const hWork = d.total_secs > 0 ? (d.work_secs / d.total_secs) * hTotal : 0;
    const hFun = d.total_secs > 0 ? (d.entertainment_secs / d.total_secs) * hTotal : 0;
    const hOther = d.total_secs > 0 ? Math.max(0, hTotal - hWork - hFun) : 0;

    const baseY = padT + plotH;
    const yWork = baseY - hWork;
    const yFun = yWork - hFun;
    const yOther = yFun - hOther;
    const clipId = `bar-clip-d-${idx}`;

    barsSvg += `<g class="bar-group ${idx === selectedDayIdx ? 'selected' : ''}" data-idx="${idx}">`;
    barsSvg += `<rect class="bar-bg" x="${slotX}" y="${padT - 8}" width="${slotRectW}" height="${plotH + 50}" rx="10" />`;
    if (hTotal > 0) {
      barsSvg += `<defs><clipPath id="${clipId}"><rect x="${x}" y="${baseY - hTotal}" width="${barW}" height="${hTotal}" rx="6" /></clipPath></defs>`;
      barsSvg += `<g clip-path="url(#${clipId})">`;
      if (hWork > 0) barsSvg += `<rect x="${x}" y="${yWork}" width="${barW}" height="${hWork + 0.5}" fill="var(--work)" />`;
      if (hFun > 0) barsSvg += `<rect x="${x}" y="${yFun}" width="${barW}" height="${hFun + 0.5}" fill="var(--fun)" />`;
      if (hOther > 0) barsSvg += `<rect x="${x}" y="${yOther}" width="${barW}" height="${hOther + 0.5}" fill="var(--other)" />`;
      barsSvg += `</g>`;
      barsSvg += `<text x="${cx}" y="${baseY - hTotal - 7}" text-anchor="middle" fill="var(--text)" font-size="11.5" font-weight="600" font-family="Consolas,sans-serif">${fmtShort(d.total_secs)}</text>`;
    } else {
      const dash = d.is_future ? 'stroke-dasharray="4 4"' : '';
      barsSvg += `<line x1="${x}" y1="${baseY - 1}" x2="${x + barW}" y2="${baseY - 1}" stroke="var(--border)" stroke-width="2" ${dash} />`;
      barsSvg += `<text x="${cx}" y="${baseY - 8}" text-anchor="middle" fill="var(--muted)" font-size="11">${d.is_future ? '未到' : '0m'}</text>`;
    }
    barsSvg += `<text x="${cx}" y="${baseY + 19}" text-anchor="middle" fill="${d.is_today ? 'var(--work)' : (d.is_future ? 'var(--muted)' : 'var(--text)')}" font-size="12.5" font-weight="${d.is_today ? '700' : '600'}">${esc(d.weekday)}</text>`;
    barsSvg += `<text x="${cx}" y="${baseY + 35}" text-anchor="middle" fill="${d.is_today ? 'var(--work)' : 'var(--muted)'}" font-size="11.5">${d.short_label}</text>`;
    barsSvg += `</g>`;
  });

  document.getElementById('chart-wrap').innerHTML = `<svg class="bar-svg" viewBox="0 0 ${W} ${H}">${gridSvg}${barsSvg}</svg>`;

  const tt = document.getElementById('tooltip');
  document.querySelectorAll('.bar-group').forEach(g => {
    const idx = Number(g.dataset.idx);
    const d = w.days[idx];
    g.addEventListener('mouseenter', () => {
      tt.innerHTML = `
        <div style="font-weight:700;margin-bottom:4px">${d.date} ${esc(d.weekday)}</div>
        <div class="tt-row"><span>总计</span><span class="tt-mono">${fmtHms(d.total_secs)}</span></div>
        <div class="tt-row"><span style="color:var(--work)">工作</span><span class="tt-mono">${fmtHms(d.work_secs)} (${pct(d.work_secs, d.total_secs)}%)</span></div>
        <div class="tt-row"><span style="color:var(--fun)">娱乐</span><span class="tt-mono">${fmtHms(d.entertainment_secs)} (${pct(d.entertainment_secs, d.total_secs)}%)</span></div>
        <div class="tt-row"><span style="color:var(--other)">其他</span><span class="tt-mono">${fmtHms(d.other_secs)} (${pct(d.other_secs, d.total_secs)}%)</span></div>
        <div style="color:var(--muted);font-size:11.5px;margin-top:6px">${d.is_future ? '未来日期' : `共 ${d.sessions.length} 轮记录`}</div>
      `;
      tt.style.display = 'block';
    });
    g.addEventListener('mousemove', e => {
      tt.style.left = Math.min(window.innerWidth - 250, e.clientX + 14) + 'px';
      tt.style.top = Math.max(12, e.clientY - 120) + 'px';
    });
    g.addEventListener('mouseleave', () => { tt.style.display = 'none'; });
    g.addEventListener('click', () => {
      selectedDayIdx = idx;
      renderChart();
      renderDetails();
    });
  });
}

function renderAllWeeksChart() {
  document.getElementById('chart-title').textContent =
    `各自然周总时长对比（每根柱子代表一整周，点击柱子切换对应周明细，双击进入该周每日视图）`;

  const weeks = DATA.weeks;
  const W = Math.max(980, weeks.length * 108 + 80), H = 316;
  const padL = 56, padR = 20, padT = 28, padB = 50;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const maxRaw = Math.max(...weeks.map(w => w.total_secs), 0);
  const maxY = computeNiceMaxSecs(maxRaw);
  const ticks = 4;
  let gridSvg = '';
  for (let i = 0; i <= ticks; i++) {
    const frac = i / ticks;
    const y = padT + plotH * (1 - frac);
    const valSecs = Math.round(maxY * frac);
    const lbl = valSecs === 0 ? '0' : (maxY >= 3600 ? `${(valSecs / 3600).toFixed(maxY % 3600 === 0 && (valSecs % 3600 === 0) ? 0 : 1)}h` : `${Math.round(valSecs / 60)}m`);
    gridSvg += `<line x1="${padL}" y1="${y}" x2="${W - padR}" y2="${y}" stroke="var(--grid)" stroke-width="1" />`;
    gridSvg += `<text x="${padL - 10}" y="${y + 4}" text-anchor="end" fill="var(--muted)" font-size="11.5" font-family="Consolas,sans-serif">${lbl}</text>`;
  }

  const slotW = plotW / Math.max(weeks.length, 1);
  const barW = Math.min(72, slotW * 0.45);
  let barsSvg = '';

  weeks.forEach((w, idx) => {
    const cx = padL + slotW * idx + slotW / 2;
    const x = cx - barW / 2;
    const slotX = padL + slotW * idx + 6;
    const slotRectW = Math.max(24, slotW - 12);

    const hTotal = w.total_secs > 0 ? Math.max(4, (w.total_secs / maxY) * plotH) : 0;
    const hWork = w.total_secs > 0 ? (w.total_work_secs / w.total_secs) * hTotal : 0;
    const hFun = w.total_secs > 0 ? (w.total_entertainment_secs / w.total_secs) * hTotal : 0;
    const hOther = w.total_secs > 0 ? Math.max(0, hTotal - hWork - hFun) : 0;

    const baseY = padT + plotH;
    const yWork = baseY - hWork;
    const yFun = yWork - hFun;
    const yOther = yFun - hOther;
    const clipId = `bar-clip-w-${idx}`;
    const [line1, line2] = w.short_label.split('\n');

    barsSvg += `<g class="bar-group ${idx === selectedWeekIdx ? 'selected' : ''}" data-idx="${idx}">`;
    barsSvg += `<rect class="bar-bg" x="${slotX}" y="${padT - 8}" width="${slotRectW}" height="${plotH + 50}" rx="10" />`;
    if (hTotal > 0) {
      barsSvg += `<defs><clipPath id="${clipId}"><rect x="${x}" y="${baseY - hTotal}" width="${barW}" height="${hTotal}" rx="6" /></clipPath></defs>`;
      barsSvg += `<g clip-path="url(#${clipId})">`;
      if (hWork > 0) barsSvg += `<rect x="${x}" y="${yWork}" width="${barW}" height="${hWork + 0.5}" fill="var(--work)" />`;
      if (hFun > 0) barsSvg += `<rect x="${x}" y="${yFun}" width="${barW}" height="${hFun + 0.5}" fill="var(--fun)" />`;
      if (hOther > 0) barsSvg += `<rect x="${x}" y="${yOther}" width="${barW}" height="${hOther + 0.5}" fill="var(--other)" />`;
      barsSvg += `</g>`;
      barsSvg += `<text x="${cx}" y="${baseY - hTotal - 7}" text-anchor="middle" fill="var(--text)" font-size="11.5" font-weight="600" font-family="Consolas,sans-serif">${fmtShort(w.total_secs)}</text>`;
    } else {
      barsSvg += `<line x1="${x}" y1="${baseY - 1}" x2="${x + barW}" y2="${baseY - 1}" stroke="var(--border)" stroke-width="2" />`;
      barsSvg += `<text x="${cx}" y="${baseY - 8}" text-anchor="middle" fill="var(--muted)" font-size="11">0m</text>`;
    }
    barsSvg += `<text x="${cx}" y="${baseY + 19}" text-anchor="middle" fill="${w.is_current ? 'var(--work)' : 'var(--text)'}" font-size="12.5" font-weight="${w.is_current ? '700' : '600'}">${esc(line1 || '')}</text>`;
    barsSvg += `<text x="${cx}" y="${baseY + 35}" text-anchor="middle" fill="${w.is_current ? 'var(--work)' : 'var(--muted)'}" font-size="11">${esc(line2 || '')}</text>`;
    barsSvg += `</g>`;
  });

  document.getElementById('chart-wrap').innerHTML = `<svg class="bar-svg" viewBox="0 0 ${W} ${H}">${gridSvg}${barsSvg}</svg>`;

  const tt = document.getElementById('tooltip');
  document.querySelectorAll('.bar-group').forEach(g => {
    const idx = Number(g.dataset.idx);
    const w = weeks[idx];
    const activeDays = w.days.filter(d => !d.is_future && d.total_secs > 0).length;
    g.addEventListener('mouseenter', () => {
      tt.innerHTML = `
        <div style="font-weight:700;margin-bottom:4px">${esc(w.label)}</div>
        <div class="tt-row"><span>周总计</span><span class="tt-mono">${fmtHms(w.total_secs)}</span></div>
        <div class="tt-row"><span style="color:var(--work)">工作</span><span class="tt-mono">${fmtHms(w.total_work_secs)} (${pct(w.total_work_secs, w.total_secs)}%)</span></div>
        <div class="tt-row"><span style="color:var(--fun)">娱乐</span><span class="tt-mono">${fmtHms(w.total_entertainment_secs)} (${pct(w.total_entertainment_secs, w.total_secs)}%)</span></div>
        <div class="tt-row"><span style="color:var(--other)">其他</span><span class="tt-mono">${fmtHms(w.total_other_secs)} (${pct(w.total_other_secs, w.total_secs)}%)</span></div>
        <div style="color:var(--muted);font-size:11.5px;margin-top:6px">活跃 ${activeDays} 天 | 双击查看该周每日</div>
      `;
      tt.style.display = 'block';
    });
    g.addEventListener('mousemove', e => {
      tt.style.left = Math.min(window.innerWidth - 250, e.clientX + 14) + 'px';
      tt.style.top = Math.max(12, e.clientY - 120) + 'px';
    });
    g.addEventListener('mouseleave', () => { tt.style.display = 'none'; });
    g.addEventListener('click', () => {
      selectedWeekIdx = idx;
      selectedDayIdx = defaultDayIndexForWeek(DATA.weeks[selectedWeekIdx]);
      renderAll();
    });
    g.addEventListener('dblclick', () => {
      selectedWeekIdx = idx;
      selectedDayIdx = defaultDayIndexForWeek(DATA.weeks[selectedWeekIdx]);
      viewMode = 'week_daily';
      renderAll();
    });
  });
}

function renderChart() {
  if (viewMode === 'week_daily') {
    renderWeekDailyChart();
  } else {
    renderAllWeeksChart();
  }
}

function renderDetails() {
  const w = curWeek();
  const d = w.days[selectedDayIdx];
  document.getElementById('day-detail-title').textContent = `${d.date} ${d.weekday} 轮次明细`;
  document.getElementById('day-detail-badge').textContent = `总计 ${fmtHms(d.total_secs)} / ${d.sessions.length} 轮`;

  const sessEl = document.getElementById('day-sessions');
  if (d.is_future) {
    sessEl.innerHTML = `<div class="empty">该日期尚未到来</div>`;
  } else if (!d.sessions.length) {
    sessEl.innerHTML = d.total_secs > 0
      ? `<div class="empty">该日仅保留历史总计（工作 ${fmtHms(d.work_secs)} / 娱乐 ${fmtHms(d.entertainment_secs)} / 其他 ${fmtHms(d.other_secs)}）</div>`
      : `<div class="empty">该日暂无聚焦记录</div>`;
  } else {
    sessEl.innerHTML = d.sessions.map(s => {
      const st = (s.started_at.split(' ')[1] || s.started_at);
      const et = (s.ended_at.split(' ')[1] || s.ended_at);
      const wP = pct(s.work_secs, s.total_secs);
      const fP = pct(s.entertainment_secs, s.total_secs);
      const oP = Math.max(0, 100 - wP - fP);
      const tag = s.ongoing ? `<span class="badge" style="color:var(--work)">当前轮次</span>` : (s.auto_closed ? `<span class="badge">跨天归档</span>` : `<span class="badge">暂停 ${s.pause_count} 次</span>`);
      const appText = (s.top_apps || []).slice(0, 4).map(([k, v]) => {
        const p = parseAppKey(k);
        return `[${catLabel(p.cat)}] ${esc(p.name)} ${fmtShort(v)}`;
      }).join('  |  ');
      return `
        <div class="session-item">
          <div class="session-top">
            <span>第 ${s.index} 轮  ${esc(st)} -> ${esc(et)}</span>
            ${tag}
          </div>
          <div class="session-nums">
            <span style="color:var(--work)">工作 ${fmtHms(s.work_secs)}</span>
            <span style="color:var(--fun)">娱乐 ${fmtHms(s.entertainment_secs)}</span>
            <span style="color:var(--other)">其他 ${fmtHms(s.other_secs)}</span>
            <span>合计 ${fmtHms(s.total_secs)}</span>
          </div>
          <div class="mini-stack">
            <div style="width:${wP}%;background:var(--work)"></div>
            <div style="width:${fP}%;background:var(--fun)"></div>
            <div style="width:${oP}%;background:var(--other)"></div>
          </div>
          ${appText ? `<div class="session-apps">${appText}</div>` : ''}
        </div>
      `;
    }).join('');
  }

  const weekWord = w.is_current ? '本周' : '该周';
  document.getElementById('apps-title').textContent = showWeeklyApps
    ? `${weekWord} Top 应用与网站`
    : `${d.short_label} (${d.weekday}) Top 应用与网站`;
  document.getElementById('apps-mode-btn').textContent = showWeeklyApps
    ? '切回单日排行'
    : `切换${weekWord}总榜`;
  const list = showWeeklyApps ? w.weekly_top_apps : d.top_apps;
  const appsEl = document.getElementById('apps-list');
  if (!list || !list.length) {
    appsEl.innerHTML = `<div class="empty">暂无应用与域名明细</div>`;
  } else {
    appsEl.innerHTML = list.map(([k, v]) => {
      const p = parseAppKey(k);
      return `
        <div class="app-row">
          <div class="app-left">
            <i class="dot" style="background:${catColorVar(p.cat)}"></i>
            <span class="app-name" title="${esc(p.name)}">${esc(p.name)}</span>
          </div>
          <span class="app-time">${fmtHms(v)}</span>
        </div>
      `;
    }).join('');
  }
}

function renderAll() {
  renderHeaderAndControls();
  renderKpis();
  renderChart();
  renderDetails();
}

document.getElementById('btn-prev-week').onclick = () => {
  if (selectedWeekIdx > 0) {
    selectedWeekIdx -= 1;
    selectedDayIdx = defaultDayIndexForWeek(curWeek());
    renderAll();
  }
};
document.getElementById('btn-next-week').onclick = () => {
  if (selectedWeekIdx < DATA.weeks.length - 1) {
    selectedWeekIdx += 1;
    selectedDayIdx = defaultDayIndexForWeek(curWeek());
    renderAll();
  }
};
document.getElementById('btn-this-week').onclick = () => {
  selectedWeekIdx = DATA.current_week_index;
  selectedDayIdx = defaultDayIndexForWeek(curWeek());
  renderAll();
};
document.getElementById('week-select').onchange = e => {
  selectedWeekIdx = Number(e.target.value);
  selectedDayIdx = defaultDayIndexForWeek(curWeek());
  renderAll();
};
document.getElementById('tab-week-daily').onclick = () => {
  viewMode = 'week_daily';
  renderAll();
};
document.getElementById('tab-all-weeks').onclick = () => {
  viewMode = 'all_weeks';
  renderAll();
};
document.getElementById('apps-mode-btn').onclick = () => {
  showWeeklyApps = !showWeeklyApps;
  renderDetails();
};

populateWeekSelect();
renderAll();
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_calendar_week_monday_to_sunday_across_month_leap_and_year_boundaries() {
        // 2026-12-13 is Sunday -> Monday is 2026-12-07
        let sun = days_from_civil(2026, 12, 13);
        let mon = week_monday_z(sun);
        let week = calendar_week_days(mon);
        assert_eq!(week.len(), 7);
        assert_eq!(week[0].1, "2026-12-07");
        assert_eq!(week[0].3, "周一");
        assert_eq!(week[6].1, "2026-12-13");
        assert_eq!(week[6].3, "周日");

        // 2024-03-02 is Saturday in leap year -> Monday is 2024-02-26, crosses Feb 29
        let leap_mon = week_monday_z(days_from_civil(2024, 3, 2));
        let leap_week = calendar_week_days(leap_mon);
        assert_eq!(leap_week[0].1, "2024-02-26");
        assert_eq!(leap_week[3].1, "2024-02-29");
        assert_eq!(leap_week[4].1, "2024-03-01");
        assert_eq!(leap_week[6].1, "2024-03-03");

        // 2026-01-01 is Thursday -> Monday is 2025-12-29
        let ny_mon = week_monday_z(days_from_civil(2026, 1, 1));
        let ny_week = calendar_week_days(ny_mon);
        assert_eq!(ny_week[0].1, "2025-12-29");
        assert_eq!(ny_week[3].1, "2026-01-01");
        assert_eq!(ny_week[6].1, "2026-01-04");
    }

    #[test]
    fn groups_sessions_into_separate_calendar_weeks_and_marks_future_days() {
        // Today is Wednesday 2026-12-16 -> Current week is 12-14 (Mon) .. 12-20 (Sun)
        let store = FocusStore {
            date: "2026-12-16".to_string(),
            session_state: SessionState::Running,
            session_started_at: Some("2026-12-16 14:00:00".to_string()),
            work_secs: 600,
            entertainment_secs: 120,
            other_secs: 60,
            ..Default::default()
        };
        let entries = vec![
            // Prior week: Friday 2026-12-11
            SessionLogEntry {
                date: "2026-12-11".to_string(),
                session_index: 1,
                started_at: "2026-12-11 09:00:00".to_string(),
                ended_at: "2026-12-11 12:00:00".to_string(),
                work_secs: 3600,
                entertainment_secs: 600,
                other_secs: 300,
                total_secs: 4500,
                pause_count: 1,
                auto_closed: false,
                top_apps: vec![("work:Antigravity".to_string(), 3600)],
            },
            // Current week: Wednesday 2026-12-16 (earlier completed session)
            SessionLogEntry {
                date: "2026-12-16".to_string(),
                session_index: 1,
                started_at: "2026-12-16 10:00:00".to_string(),
                ended_at: "2026-12-16 11:00:00".to_string(),
                work_secs: 1800,
                entertainment_secs: 0,
                other_secs: 0,
                total_secs: 1800,
                pause_count: 0,
                auto_closed: false,
                top_apps: vec![("work:Codex".to_string(), 1800)],
            },
        ];

        let payload = build_payload(2026, 12, 16, "2026-12-16 15:00:00", &store, &entries);
        assert_eq!(payload.weeks.len(), 2);
        assert_eq!(payload.current_week_index, 1);

        let prev_week = &payload.weeks[0];
        assert_eq!(prev_week.start_date, "2026-12-07");
        assert_eq!(prev_week.end_date, "2026-12-13");
        assert!(!prev_week.is_current);
        assert_eq!(prev_week.total_secs, 4500);
        assert_eq!(prev_week.days[4].date, "2026-12-11");
        assert_eq!(prev_week.days[4].total_secs, 4500);

        let cur_week = &payload.weeks[1];
        assert_eq!(cur_week.start_date, "2026-12-14");
        assert_eq!(cur_week.end_date, "2026-12-20");
        assert!(cur_week.is_current);
        assert_eq!(cur_week.days[2].date, "2026-12-16");
        assert!(cur_week.days[2].is_today);
        assert!(!cur_week.days[2].is_future);
        assert_eq!(cur_week.days[2].work_secs, 2400); // 1800 logged + 600 live
        assert_eq!(cur_week.days[2].sessions.len(), 2);
        assert!(cur_week.days[2].sessions[1].ongoing);
        assert!(cur_week.days[3].is_future); // 2026-12-17 Thu is future
        assert_eq!(cur_week.total_secs, 1800 + 780);
    }
}
