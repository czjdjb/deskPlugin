//! Generates a game-style "STAGE CLEAR" daily victory summary HTML page
//! displayed when the user finishes a work session ("立即下班") or opens the
//! daily recap from the focus panel menu.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use serde::Serialize;
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::focus_dashboard::{days_from_civil, parse_ymd, read_session_jsonl};
use crate::focus_tracker::{self, FocusStore, SessionLogEntry, SessionState};

#[derive(Clone, Debug, Serialize)]
pub struct SummarySession {
    pub index: u32,
    pub started_at: String,
    pub ended_at: String,
    pub start_time: String,
    pub end_time: String,
    pub work_secs: u64,
    pub entertainment_secs: u64,
    pub other_secs: u64,
    pub total_secs: u64,
    pub pause_count: u32,
    pub ongoing: bool,
    pub just_finished: bool,
    pub auto_closed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SummaryApp {
    pub category: String,
    pub category_label: String,
    pub name: String,
    pub secs: u64,
    pub pct: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SummaryBadge {
    pub icon: String,
    pub title: String,
    pub desc: String,
    pub tier: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SummaryPayload {
    pub generated_at: String,
    pub date: String,
    pub weekday: String,
    pub stage_number: u32,
    pub streak_days: u32,
    pub rank: String,
    pub rank_title: String,
    pub rank_quote: String,
    pub accent: String,
    pub score: u32,
    pub xp_gained: u64,
    pub work_secs: u64,
    pub entertainment_secs: u64,
    pub other_secs: u64,
    pub total_secs: u64,
    pub work_pct: u64,
    pub entertainment_pct: u64,
    pub other_pct: u64,
    pub total_pauses: u32,
    pub session_count: u32,
    pub has_just_finished: bool,
    pub just_finished: Option<SummarySession>,
    pub sessions: Vec<SummarySession>,
    pub top_apps: Vec<SummaryApp>,
    pub yesterday_work_secs: Option<u64>,
    pub avg7_work_secs: Option<u64>,
    pub best_recent_work_secs: u64,
    pub is_new_record: bool,
    pub achievements: Vec<SummaryBadge>,
    pub dashboard_href: String,
    pub initial_alpha: u8,
}

pub const DEFAULT_SUMMARY_ALPHA: u8 = 228;

pub fn summary_alpha_path() -> PathBuf {
    focus_tracker::data_dir().join("focus-summary-alpha.txt")
}

pub fn load_summary_alpha() -> u8 {
    std::fs::read_to_string(summary_alpha_path())
        .ok()
        .and_then(|s| s.trim().parse::<u8>().ok())
        .map(|a| a.clamp(140, 255))
        .unwrap_or(DEFAULT_SUMMARY_ALPHA)
}

pub fn save_summary_alpha(alpha: u8) {
    let clamped = alpha.clamp(140, 255);
    let path = summary_alpha_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, clamped.to_string());
}

pub fn summary_html_path() -> PathBuf {
    focus_tracker::data_dir().join("focus-summary.html")
}

fn time_part(ts: &str) -> String {
    ts.split(' ')
        .nth(1)
        .unwrap_or(ts)
        .trim()
        .to_string()
}

fn parse_hm(ts: &str) -> Option<(u32, u32)> {
    let t = time_part(ts);
    let mut parts = t.split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    if h <= 23 && m <= 59 {
        Some((h, m))
    } else {
        None
    }
}

fn weekday_zh_from_z(z: i64) -> &'static str {
    match (z + 3).rem_euclid(7) {
        0 => "周一",
        1 => "周二",
        2 => "周三",
        3 => "周四",
        4 => "周五",
        5 => "周六",
        _ => "周日",
    }
}

fn compute_rank(
    work_secs: u64,
    entertainment_secs: u64,
    total_secs: u64,
    work_pct: u64,
) -> (&'static str, &'static str, &'static str, &'static str, u32) {
    if total_secs == 0 {
        return (
            "REST",
            "休整待命",
            "今日尚未开启专注计时，养精蓄锐，点击「开始上班」随时出战。",
            "slate",
            0,
        );
    }

    // Composite 0..100 score: up to 70 pts from work duration (full at 12h), up to 30 pts from work purity.
    let dur_pts = ((work_secs as f64 / (12.0 * 3600.0)).min(1.0) * 70.0).round() as u32;
    let purity_pts = ((work_pct as f64 / 100.0) * 30.0).round() as u32;
    let score = (dur_pts + purity_pts).clamp(1, 100);

    if (work_secs >= 12 * 3600 + 1800 && work_pct >= 85) || work_secs >= 14 * 3600 {
        (
            "SSS",
            "传说战神",
            "硬核高能拉满！单日突破 12.5 小时超高强度专注，这一战足以载入个人战史，收工好好休息！",
            "gold",
            score.max(96),
        )
    } else if (work_secs >= 10 * 3600 + 1800 && work_pct >= 82) || work_secs >= 11 * 3600 + 1800 {
        (
            "SS",
            "王牌输出",
            "高强度稳态输出，单日突破 10.5 小时专注，节奏与定力双在线，离传说 SSS 只差临门一脚！",
            "gold",
            score.max(90),
        )
    } else if (work_secs >= 8 * 3600 + 1800 && work_pct >= 78) || work_secs >= 9 * 3600 + 1800 {
        (
            "S",
            "高效通关",
            "全天火力稳定在线，主线任务扎实推进，放心合上电脑享受下班时光！",
            "gold",
            score.max(82),
        )
    } else if (work_secs >= 7 * 3600 && work_pct >= 75) || work_secs >= 8 * 3600 {
        (
            "A",
            "稳健推进",
            "稳稳拿下一整天高强度专注基本盘，状态很扎实，继续向 S 级冲刺！",
            "cyan",
            score.max(70),
        )
    } else if (work_secs >= 4 * 3600 + 1800 && work_pct >= 60) || work_secs >= 5 * 3600 + 1800 {
        let quote = if entertainment_secs > work_secs {
            "今日顺利打卡过关，娱乐时间稍微占了点上风，明天把主线火力拉回来！"
        } else {
            "半日以上有效推进，稳稳攒下实打实的进度，明天继续加码！"
        };
        ("B", "小有收获", quote, "emerald", score.max(50))
    } else {
        (
            "C",
            "热身打卡",
            "已成功点亮今日出战记录，离高强度 A 级还有空间，下一回合继续蓄力！",
            "violet",
            score.max(15),
        )
    }
}

fn build_achievements(
    work_secs: u64,
    entertainment_secs: u64,
    total_secs: u64,
    work_pct: u64,
    total_pauses: u32,
    streak_days: u32,
    is_new_record: bool,
    sessions: &[SummarySession],
) -> Vec<SummaryBadge> {
    let mut badges = Vec::new();

    if total_secs == 0 {
        badges.push(SummaryBadge {
            icon: "🛌".into(),
            title: "能量恢复中".into(),
            desc: "今日尚未产生专注记录，休息好了再出发".into(),
            tier: "violet".into(),
        });
        return badges;
    }

    if work_secs >= 12 * 3600 {
        badges.push(SummaryBadge {
            icon: "🏆".into(),
            title: "全勤战士".into(),
            desc: "单日有效工作突破 12 小时大关".into(),
            tier: "gold".into(),
        });
    } else if work_secs >= 7 * 3600 {
        badges.push(SummaryBadge {
            icon: "⚡".into(),
            title: "深度心流".into(),
            desc: "单日有效工作突破 7 小时".into(),
            tier: "gold".into(),
        });
    }

    if is_new_record {
        badges.push(SummaryBadge {
            icon: "🔥".into(),
            title: "刷新纪录".into(),
            desc: "今日工作时长超越近期历史最高值".into(),
            tier: "gold".into(),
        });
    }

    if entertainment_secs == 0 && work_secs >= 1800 {
        badges.push(SummaryBadge {
            icon: "🛡️".into(),
            title: "零摸鱼通关".into(),
            desc: "全程未触发娱乐计时，定力拉满".into(),
            tier: "emerald".into(),
        });
    }

    if work_pct >= 80 && work_secs >= 1800 {
        badges.push(SummaryBadge {
            icon: "🎯".into(),
            title: "极客自律".into(),
            desc: format!("今日工作专注占比高达 {work_pct}%"),
            tier: "cyan".into(),
        });
    }

    if streak_days >= 3 {
        badges.push(SummaryBadge {
            icon: "📅".into(),
            title: format!("连胜 {streak_days} 天"),
            desc: format!("已连续 {streak_days} 天保持有效专注记录"),
            tier: "gold".into(),
        });
    }

    if let Some(first) = sessions.first() {
        if let Some((h, m)) = parse_hm(&first.started_at) {
            if h < 9 || (h == 9 && m <= 30) {
                badges.push(SummaryBadge {
                    icon: "☀️".into(),
                    title: "晨间先锋".into(),
                    desc: format!("{} 准时开工，抢占全天先手", first.start_time),
                    tier: "cyan".into(),
                });
            }
        }
    }

    if let Some(last) = sessions.last() {
        if !last.ongoing {
            if let Some((h, _)) = parse_hm(&last.ended_at) {
                if h >= 22 && work_secs >= 1800 {
                    badges.push(SummaryBadge {
                        icon: "🌙".into(),
                        title: "深夜战神".into(),
                        desc: format!("奋战至 {} 收工，注意早点休息", last.end_time),
                        tier: "violet".into(),
                    });
                }
            }
        }
    }

    if total_pauses >= 1 && work_secs >= 3600 {
        badges.push(SummaryBadge {
            icon: "🍜".into(),
            title: "劳逸结合".into(),
            desc: format!("中途休整 {total_pauses} 次，可持续发展"),
            tier: "emerald".into(),
        });
    }

    if sessions.len() >= 2 {
        badges.push(SummaryBadge {
            icon: "🔁".into(),
            title: "多回合连战".into(),
            desc: format!("今日共完成 {} 轮专注记录", sessions.len()),
            tier: "cyan".into(),
        });
    }

    if badges.is_empty() {
        badges.push(SummaryBadge {
            icon: "✨".into(),
            title: "顺利签到".into(),
            desc: "完成今日专注记录，明天继续升级打怪".into(),
            tier: "emerald".into(),
        });
    }

    badges.truncate(6);
    badges
}

fn parse_app_key(raw: &str) -> (&'static str, &'static str, String) {
    match raw.split_once(':') {
        Some(("work", name)) => ("work", "工作", name.to_string()),
        Some(("entertainment", name)) => ("entertainment", "娱乐", name.to_string()),
        Some((_, name)) => ("other", "其他", name.to_string()),
        None => ("other", "其他", raw.to_string()),
    }
}

pub fn build_summary_payload(
    y: i32,
    m: u32,
    d: u32,
    now_ts: &str,
    store: &FocusStore,
    entries: &[SessionLogEntry],
    just_finished_entry: Option<&SessionLogEntry>,
) -> SummaryPayload {
    let today_z = days_from_civil(y, m, d);
    let today_str = format!("{y:04}-{m:02}-{d:02}");
    let weekday = weekday_zh_from_z(today_z).to_string();

    // Aggregate historical daily totals by civil day index (work, total).
    let mut daily_work_by_z: BTreeMap<i64, u64> = BTreeMap::new();
    let mut daily_total_by_z: BTreeMap<i64, u64> = BTreeMap::new();

    for h in &store.history {
        if let Some((hy, hm, hd)) = parse_ymd(&h.date) {
            let hz = days_from_civil(hy, hm, hd);
            let total = h
                .work_secs
                .saturating_add(h.entertainment_secs)
                .saturating_add(h.other_secs);
            if total > 0 {
                daily_work_by_z.insert(hz, h.work_secs);
                daily_total_by_z.insert(hz, total);
            }
        }
    }

    // Sessions from JSONL are authoritative for days where they exist.
    let mut jsonl_day_work: HashMap<i64, u64> = HashMap::new();
    let mut jsonl_day_total: HashMap<i64, u64> = HashMap::new();
    for e in entries {
        if let Some((ey, em, ed)) = parse_ymd(&e.date) {
            let ez = days_from_civil(ey, em, ed);
            *jsonl_day_work.entry(ez).or_insert(0) += e.work_secs;
            *jsonl_day_total.entry(ez).or_insert(0) += e.total_secs;
        }
    }
    for (ez, w) in jsonl_day_work {
        let t = jsonl_day_total.get(&ez).copied().unwrap_or(w);
        if t > 0 {
            daily_work_by_z.insert(ez, w);
            daily_total_by_z.insert(ez, t);
        }
    }

    // Build today's sessions & totals.
    let mut work_secs = 0u64;
    let mut entertainment_secs = 0u64;
    let mut other_secs = 0u64;
    let mut total_pauses = 0u32;
    let mut app_totals: HashMap<String, u64> = HashMap::new();
    let mut sessions: Vec<SummarySession> = Vec::new();

    let today_entries: Vec<&SessionLogEntry> =
        entries.iter().filter(|e| e.date == today_str).collect();
    let last_entry_idx = today_entries.len().checked_sub(1);

    for (pos, e) in today_entries.iter().enumerate() {
        work_secs = work_secs.saturating_add(e.work_secs);
        entertainment_secs = entertainment_secs.saturating_add(e.entertainment_secs);
        other_secs = other_secs.saturating_add(e.other_secs);
        total_pauses = total_pauses.saturating_add(e.pause_count);
        for (k, v) in &e.top_apps {
            *app_totals.entry(k.clone()).or_insert(0) += *v;
        }
        let is_just_finished = just_finished_entry.map_or(false, |jf| {
            jf.date == e.date
                && jf.session_index == e.session_index
                && jf.ended_at == e.ended_at
        }) || (just_finished_entry.is_some() && last_entry_idx == Some(pos));

        sessions.push(SummarySession {
            index: e.session_index,
            started_at: e.started_at.clone(),
            ended_at: e.ended_at.clone(),
            start_time: time_part(&e.started_at),
            end_time: time_part(&e.ended_at),
            work_secs: e.work_secs,
            entertainment_secs: e.entertainment_secs,
            other_secs: e.other_secs,
            total_secs: e.total_secs,
            pause_count: e.pause_count,
            ongoing: false,
            just_finished: is_just_finished,
            auto_closed: e.auto_closed,
        });
    }

    // Include live ongoing/paused session if summary was opened mid-session from menu.
    if store.date == today_str && store.session_state != SessionState::WaitingToStart {
        let live_total = store
            .work_secs
            .saturating_add(store.entertainment_secs)
            .saturating_add(store.other_secs);
        if live_total > 0 {
            work_secs = work_secs.saturating_add(store.work_secs);
            entertainment_secs = entertainment_secs.saturating_add(store.entertainment_secs);
            other_secs = other_secs.saturating_add(store.other_secs);
            total_pauses = total_pauses.saturating_add(store.pause_count);
            for (k, v) in &store.apps {
                if *v > 0 {
                    *app_totals.entry(k.clone()).or_insert(0) += *v;
                }
            }
            let started = store
                .session_started_at
                .clone()
                .unwrap_or_else(|| now_ts.to_string());
            let end_label = if store.session_state == SessionState::Paused {
                "吃饭暂停中".to_string()
            } else {
                "进行中".to_string()
            };
            sessions.push(SummarySession {
                index: (sessions.len() as u32) + 1,
                start_time: time_part(&started),
                end_time: end_label.clone(),
                started_at: started,
                ended_at: end_label,
                work_secs: store.work_secs,
                entertainment_secs: store.entertainment_secs,
                other_secs: store.other_secs,
                total_secs: live_total,
                pause_count: store.pause_count,
                ongoing: true,
                just_finished: false,
                auto_closed: false,
            });
        }
    }

    let total_secs = work_secs
        .saturating_add(entertainment_secs)
        .saturating_add(other_secs);
    if total_secs > 0 {
        daily_work_by_z.insert(today_z, work_secs);
        daily_total_by_z.insert(today_z, total_secs);
    }

    let pct = |v: u64| -> u64 {
        if total_secs == 0 {
            0
        } else {
            (v.saturating_mul(100) + total_secs / 2) / total_secs
        }
    };
    let work_pct = pct(work_secs);
    let entertainment_pct = pct(entertainment_secs);
    let other_pct = if total_secs == 0 {
        0
    } else {
        100u64.saturating_sub(work_pct.saturating_add(entertainment_pct))
    };

    // Historical comparisons (strictly before today).
    let yesterday_work_secs = daily_work_by_z.get(&(today_z - 1)).copied();
    let prev_7_works: Vec<u64> = daily_work_by_z
        .range((today_z - 7)..today_z)
        .map(|(_, &w)| w)
        .collect();
    let avg7_work_secs = if prev_7_works.is_empty() {
        None
    } else {
        Some(prev_7_works.iter().sum::<u64>() / prev_7_works.len() as u64)
    };
    let best_recent_work_secs = daily_work_by_z
        .range(..today_z)
        .map(|(_, &w)| w)
        .max()
        .unwrap_or(0);
    let is_new_record =
        best_recent_work_secs > 0 && work_secs > best_recent_work_secs && work_secs >= 1800;

    // Stage number = number of distinct active days up to today (minimum 1).
    let stage_number = (daily_total_by_z.range(..=today_z).count() as u32).max(1);

    // Consecutive streak ending today (or yesterday if today hasn't started yet).
    let mut streak_days = 0u32;
    let mut cursor_z = if total_secs > 0 { today_z } else { today_z - 1 };
    while daily_total_by_z.get(&cursor_z).copied().unwrap_or(0) > 0 {
        streak_days = streak_days.saturating_add(1);
        cursor_z -= 1;
    }

    let (rank, rank_title, rank_quote, accent, score) =
        compute_rank(work_secs, entertainment_secs, total_secs, work_pct);
    let xp_gained = work_secs / 6 + other_secs / 30;

    let mut top_apps_raw: Vec<(String, u64)> = app_totals.into_iter().collect();
    top_apps_raw.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let top_apps: Vec<SummaryApp> = top_apps_raw
        .into_iter()
        .take(6)
        .map(|(k, secs)| {
            let (cat, cat_lbl, name) = parse_app_key(&k);
            SummaryApp {
                category: cat.to_string(),
                category_label: cat_lbl.to_string(),
                name,
                secs,
                pct: pct(secs),
            }
        })
        .collect();

    let achievements = build_achievements(
        work_secs,
        entertainment_secs,
        total_secs,
        work_pct,
        total_pauses,
        streak_days,
        is_new_record,
        &sessions,
    );

    let just_finished = sessions.iter().find(|s| s.just_finished).cloned();

    SummaryPayload {
        generated_at: now_ts.to_string(),
        date: today_str,
        weekday,
        stage_number,
        streak_days,
        rank: rank.to_string(),
        rank_title: rank_title.to_string(),
        rank_quote: rank_quote.to_string(),
        accent: accent.to_string(),
        score,
        xp_gained,
        work_secs,
        entertainment_secs,
        other_secs,
        total_secs,
        work_pct,
        entertainment_pct,
        other_pct,
        total_pauses,
        session_count: sessions.len() as u32,
        has_just_finished: just_finished.is_some(),
        just_finished,
        sessions,
        top_apps,
        yesterday_work_secs,
        avg7_work_secs,
        best_recent_work_secs,
        is_new_record,
        achievements,
        dashboard_href: "focus-dashboard.html".to_string(),
        initial_alpha: load_summary_alpha(),
    }
}

pub fn generate_daily_summary_html(
    just_finished_entry: Option<&SessionLogEntry>,
) -> std::io::Result<PathBuf> {
    focus_tracker::flush_now();
    // Refresh weekly dashboard too so clicking "查看按周统计图表" from the victory popup shows latest data.
    let _ = crate::focus_dashboard::generate_weekly_dashboard_html();

    let st = unsafe { GetLocalTime() };
    let now_ts = focus_tracker::local_timestamp_string();
    let store = focus_tracker::current_store_clone();
    let entries = read_session_jsonl(&focus_tracker::session_jsonl_path());
    let payload = build_summary_payload(
        st.wYear as i32,
        st.wMonth as u32,
        st.wDay as u32,
        &now_ts,
        &store,
        &entries,
        just_finished_entry,
    );
    let json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
    let safe_json = json.replace("</", "<\\/");
    let html = SUMMARY_HTML_TEMPLATE.replace("__SUMMARY_PAYLOAD_JSON__", &safe_json);

    let out_path = summary_html_path();
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&out_path, html.as_bytes())?;
    Ok(out_path)
}

const SUMMARY_HTML_TEMPLATE: &str = include_str!("focus_summary_template.html");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::focus_tracker::DailyArchive;

    #[test]
    fn ranks_seven_and_half_hours_as_a_and_eleven_hours_as_sss() {
        let mut store = FocusStore {
            date: "2026-12-13".into(),
            session_state: SessionState::WaitingToStart,
            history: vec![
                DailyArchive {
                    date: "2026-12-11".into(),
                    work_secs: 4 * 3600,
                    entertainment_secs: 600,
                    other_secs: 300,
                },
                DailyArchive {
                    date: "2026-12-12".into(),
                    work_secs: 5 * 3600,
                    entertainment_secs: 900,
                    other_secs: 300,
                },
            ],
            ..Default::default()
        };
        store.sessions_logged_today = 1;

        let entry_a = SessionLogEntry {
            date: "2026-12-13".into(),
            session_index: 1,
            started_at: "2026-12-13 09:00:00".into(),
            ended_at: "2026-12-13 18:30:00".into(),
            work_secs: 7 * 3600 + 1800,
            entertainment_secs: 0,
            other_secs: 600,
            total_secs: 7 * 3600 + 2400,
            pause_count: 1,
            auto_closed: false,
            top_apps: vec![
                ("work:Antigravity".into(), 5 * 3600),
                ("work:code.exe".into(), 2 * 3600 + 1800),
                ("other:unknown.exe".into(), 600),
            ],
        };

        let payload_a = build_summary_payload(
            2026,
            12,
            13,
            "2026-12-13 18:30:00",
            &store,
            &[entry_a.clone()],
            Some(&entry_a),
        );

        assert_eq!(payload_a.rank, "A");
        assert_eq!(payload_a.stage_number, 3);
        assert_eq!(payload_a.streak_days, 3);
        assert!(payload_a.is_new_record);
        assert!(payload_a.has_just_finished);
        assert_eq!(payload_a.yesterday_work_secs, Some(5 * 3600));
        assert!(payload_a.achievements.iter().any(|b| b.title == "深度心流"));
        assert!(payload_a.achievements.iter().any(|b| b.title == "刷新纪录"));
        assert!(payload_a.achievements.iter().any(|b| b.title == "零摸鱼通关"));
        assert_eq!(payload_a.top_apps[0].name, "Antigravity");

        let entry_ss = SessionLogEntry {
            work_secs: 11 * 3600,
            total_secs: 11 * 3600 + 600,
            ..entry_a.clone()
        };
        let payload_ss = build_summary_payload(
            2026,
            12,
            13,
            "2026-12-13 22:30:00",
            &store,
            &[entry_ss.clone()],
            Some(&entry_ss),
        );
        assert_eq!(payload_ss.rank, "SS");

        let entry_sss = SessionLogEntry {
            work_secs: 13 * 3600,
            total_secs: 13 * 3600 + 600,
            ..entry_a
        };
        let payload_sss = build_summary_payload(
            2026,
            12,
            13,
            "2026-12-13 23:30:00",
            &store,
            &[entry_sss.clone()],
            Some(&entry_sss),
        );
        assert_eq!(payload_sss.rank, "SSS");
        assert!(payload_sss.achievements.iter().any(|b| b.title == "全勤战士"));
    }

    #[test]
    fn handles_zero_time_standby_gracefully() {
        let store = FocusStore {
            date: "2026-12-13".into(),
            session_state: SessionState::WaitingToStart,
            ..Default::default()
        };
        let payload = build_summary_payload(
            2026,
            12,
            13,
            "2026-12-13 20:00:00",
            &store,
            &[],
            None,
        );
        assert_eq!(payload.rank, "REST");
        assert_eq!(payload.score, 0);
        assert_eq!(payload.total_secs, 0);
        assert!(!payload.achievements.is_empty());
    }
}
