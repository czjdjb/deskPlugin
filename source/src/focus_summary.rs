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

    // Composite 0..100 score: up to 70 pts from work duration (full at 10h), up to 30 pts from work purity.
    let dur_pts = ((work_secs as f64 / (10.0 * 3600.0)).min(1.0) * 70.0).round() as u32;
    let purity_pts = ((work_pct as f64 / 100.0) * 30.0).round() as u32;
    let score = (dur_pts + purity_pts).clamp(1, 100);

    if (work_secs >= 10 * 3600 + 1800 && work_pct >= 85) || work_secs >= 12 * 3600 {
        (
            "SSS",
            "传说战神",
            "硬核高能拉满！单日突破 10.5 小时超高强度专注，这一战足以载入个人战史，收工好好休息！",
            "gold",
            score.max(96),
        )
    } else if (work_secs >= 9 * 3600 + 1800 && work_pct >= 82) || work_secs >= 10 * 3600 + 1800 {
        (
            "SS",
            "王牌输出",
            "高强度稳态输出，节奏与定力双在线，离传说 SSS 只差临门一脚！",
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

    if work_secs >= 10 * 3600 {
        badges.push(SummaryBadge {
            icon: "🏆".into(),
            title: "全勤战士".into(),
            desc: "单日有效工作突破 10 小时大关".into(),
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

const SUMMARY_HTML_TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<meta name="theme-color" content="#070b14" />
<title>STAGE CLEAR - 今日通关结算</title>
<style>
  :root {
    --bg-0: #070b14;
    --bg-1: #0d1424;
    --card: rgba(18, 26, 44, 0.86);
    --card-2: rgba(24, 34, 56, 0.72);
    --border: rgba(148, 163, 184, 0.16);
    --text: #f8fafc;
    --muted: #94a3b8;
    --work: #60a5fa;
    --work-glow: rgba(96, 165, 250, 0.28);
    --fun: #f87171;
    --fun-glow: rgba(248, 113, 113, 0.25);
    --other: #c084fc;
    --other-glow: rgba(192, 132, 252, 0.25);
    --accent: #facc15;
    --accent-2: #f59e0b;
    --accent-glow: rgba(250, 204, 21, 0.32);
  }
  body[data-accent="cyan"] {
    --accent: #38bdf8;
    --accent-2: #0ea5e9;
    --accent-glow: rgba(56, 189, 248, 0.32);
  }
  body[data-accent="emerald"] {
    --accent: #34d399;
    --accent-2: #10b981;
    --accent-glow: rgba(52, 211, 153, 0.30);
  }
  body[data-accent="violet"] {
    --accent: #a78bfa;
    --accent-2: #8b5cf6;
    --accent-glow: rgba(167, 139, 250, 0.30);
  }
  body[data-accent="slate"] {
    --accent: #94a3b8;
    --accent-2: #64748b;
    --accent-glow: rgba(148, 163, 184, 0.22);
  }
  * { box-sizing: border-box; }
  html, body {
    margin: 0;
    padding: 0;
    min-height: 100%;
    background: radial-gradient(circle at 20% 0%, var(--accent-glow), transparent 46%),
                radial-gradient(circle at 85% 15%, rgba(56, 189, 248, 0.14), transparent 40%),
                linear-gradient(160deg, var(--bg-0) 0%, var(--bg-1) 100%);
    color: var(--text);
    font-family: "Microsoft YaHei UI", "Segoe UI", system-ui, -apple-system, sans-serif;
    overflow-x: hidden;
  }
  /* Subtle tactical grid backdrop */
  body::before {
    content: "";
    position: fixed;
    inset: 0;
    background-image:
      linear-gradient(rgba(148, 163, 184, 0.04) 1px, transparent 1px),
      linear-gradient(90deg, rgba(148, 163, 184, 0.04) 1px, transparent 1px);
    background-size: 32px 32px;
    pointer-events: none;
    z-index: 0;
  }
  #fx-canvas {
    position: fixed;
    inset: 0;
    width: 100%;
    height: 100%;
    pointer-events: none;
    z-index: 20;
  }
  .shell {
    position: relative;
    z-index: 2;
    max-width: 900px;
    margin: 0 auto;
    padding: 20px 22px 26px;
  }
  .top-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 14px;
    animation: fadeSlideDown 0.45s cubic-bezier(0.16, 1, 0.3, 1) both;
  }
  .stage-banner {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .stage-pill {
    font-family: "Consolas", monospace;
    font-weight: 800;
    font-size: 13px;
    letter-spacing: 1.5px;
    padding: 5px 11px;
    border-radius: 999px;
    color: #0b1020;
    background: linear-gradient(135deg, var(--accent), var(--accent-2));
    box-shadow: 0 0 18px var(--accent-glow);
  }
  .stage-heading {
    font-size: 18px;
    font-weight: 800;
    letter-spacing: 0.8px;
    color: var(--text);
  }
  .meta-pills {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .meta-pill {
    font-size: 12px;
    font-weight: 600;
    color: var(--muted);
    background: var(--card);
    border: 1px solid var(--border);
    padding: 5px 10px;
    border-radius: 999px;
  }
  .meta-pill.streak {
    color: #fde68a;
    border-color: rgba(250, 204, 21, 0.35);
    background: rgba(250, 204, 21, 0.10);
  }

  /* Hero Victory Card */
  .hero {
    display: grid;
    grid-template-columns: 186px 1fr;
    gap: 20px;
    align-items: center;
    background: var(--card);
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 18px;
    padding: 20px 22px;
    box-shadow: 0 14px 40px rgba(0, 0, 0, 0.42), inset 0 1px 0 rgba(255, 255, 255, 0.06);
    position: relative;
    overflow: hidden;
    margin-bottom: 14px;
    animation: fadeSlideUp 0.5s cubic-bezier(0.16, 1, 0.3, 1) 0.08s both;
  }
  .hero::after {
    content: "";
    position: absolute;
    top: -40%;
    right: -10%;
    width: 300px;
    height: 300px;
    background: radial-gradient(circle, var(--accent-glow), transparent 68%);
    pointer-events: none;
  }
  .rank-stage {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    height: 158px;
    border-radius: 16px;
    background: radial-gradient(circle at 50% 45%, rgba(255, 255, 255, 0.07), rgba(7, 11, 20, 0.65));
    border: 1px solid rgba(255, 255, 255, 0.10);
  }
  .rank-ring {
    position: absolute;
    width: 112px;
    height: 112px;
    border-radius: 50%;
    border: 3px solid var(--accent);
    opacity: 0;
    animation: shockwave 0.75s cubic-bezier(0.16, 1, 0.3, 1) 0.42s forwards;
  }
  .rank-label {
    font-size: 11px;
    letter-spacing: 2.2px;
    text-transform: uppercase;
    color: var(--muted);
    margin-bottom: 4px;
  }
  .rank-letter {
    font-family: "Consolas", "Segoe UI", sans-serif;
    font-size: 68px;
    font-weight: 900;
    line-height: 1;
    letter-spacing: -2px;
    background: linear-gradient(180deg, #ffffff 0%, var(--accent) 55%, var(--accent-2) 100%);
    -webkit-background-clip: text;
    background-clip: text;
    color: transparent;
    filter: drop-shadow(0 6px 18px var(--accent-glow));
    animation: stampSlam 0.55s cubic-bezier(0.22, 1.25, 0.36, 1) 0.25s both;
  }
  .rank-letter.long {
    font-size: 46px;
    letter-spacing: 1px;
  }
  .rank-sub {
    margin-top: 6px;
    font-size: 14px;
    font-weight: 700;
    color: var(--accent);
    letter-spacing: 1px;
  }

  .hero-right {
    position: relative;
    z-index: 2;
  }
  .hero-title-row {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    margin-bottom: 6px;
  }
  .hero-title {
    font-size: 22px;
    font-weight: 800;
    margin: 0;
  }
  .xp-chip {
    font-family: "Consolas", monospace;
    font-size: 14px;
    font-weight: 800;
    color: #fde68a;
    background: rgba(250, 204, 21, 0.14);
    border: 1px solid rgba(250, 204, 21, 0.36);
    padding: 4px 10px;
    border-radius: 10px;
  }
  .hero-quote {
    margin: 0 0 14px;
    font-size: 13.5px;
    color: #cbd5e1;
    line-height: 1.55;
  }
  .exp-wrap {
    margin-bottom: 12px;
  }
  .exp-head {
    display: flex;
    justify-content: space-between;
    font-size: 12px;
    color: var(--muted);
    margin-bottom: 6px;
  }
  .exp-head strong {
    color: var(--text);
    font-family: "Consolas", monospace;
    font-size: 13px;
  }
  .exp-track {
    height: 12px;
    border-radius: 999px;
    background: rgba(15, 23, 42, 0.9);
    border: 1px solid rgba(255, 255, 255, 0.08);
    overflow: hidden;
  }
  .exp-fill {
    height: 100%;
    width: 0%;
    border-radius: 999px;
    background: linear-gradient(90deg, #3b82f6 0%, var(--accent) 100%);
    box-shadow: 0 0 14px var(--accent-glow);
    transition: width 1.05s cubic-bezier(0.22, 1, 0.36, 1);
  }
  .delta-row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .delta-pill {
    font-size: 12px;
    padding: 4px 10px;
    border-radius: 8px;
    background: var(--card-2);
    border: 1px solid var(--border);
    color: #cbd5e1;
  }
  .delta-pill.up { color: #86efac; border-color: rgba(52, 211, 153, 0.32); }
  .delta-pill.down { color: #fca5a5; border-color: rgba(248, 113, 113, 0.30); }
  .delta-pill.record { color: #fde047; border-color: rgba(250, 204, 21, 0.42); background: rgba(250, 204, 21, 0.10); font-weight: 700; }

  /* 3 Stat Cards */
  .stats-grid {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 12px;
    margin-bottom: 12px;
    animation: fadeSlideUp 0.5s cubic-bezier(0.16, 1, 0.3, 1) 0.18s both;
  }
  .stat-card {
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 14px;
    padding: 13px 15px;
    position: relative;
    overflow: hidden;
  }
  .stat-card::before {
    content: "";
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    height: 3px;
  }
  .stat-card.work::before { background: var(--work); box-shadow: 0 0 12px var(--work-glow); }
  .stat-card.fun::before { background: var(--fun); box-shadow: 0 0 12px var(--fun-glow); }
  .stat-card.other::before { background: var(--other); box-shadow: 0 0 12px var(--other-glow); }
  .stat-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    font-size: 12.5px;
    color: var(--muted);
    margin-bottom: 6px;
  }
  .stat-pct {
    font-family: "Consolas", monospace;
    font-weight: 700;
    font-size: 12px;
  }
  .stat-card.work .stat-pct { color: var(--work); }
  .stat-card.fun .stat-pct { color: var(--fun); }
  .stat-card.other .stat-pct { color: var(--other); }
  .stat-val {
    font-family: "Consolas", monospace;
    font-size: 27px;
    font-weight: 800;
    letter-spacing: 0.5px;
  }
  .stat-card.work .stat-val { color: #dbeafe; }
  .stat-card.fun .stat-val { color: #fee2e2; }
  .stat-card.other .stat-val { color: #f3e8ff; }

  /* Stacked ratio bar */
  .ratio-bar {
    height: 10px;
    border-radius: 999px;
    background: rgba(15, 23, 42, 0.85);
    border: 1px solid var(--border);
    display: flex;
    overflow: hidden;
    margin-bottom: 14px;
    animation: fadeSlideUp 0.5s cubic-bezier(0.16, 1, 0.3, 1) 0.24s both;
  }
  .ratio-seg {
    height: 100%;
    transition: width 0.9s cubic-bezier(0.22, 1, 0.36, 1);
  }
  .ratio-seg.work { background: linear-gradient(90deg, #2563eb, #60a5fa); }
  .ratio-seg.fun { background: linear-gradient(90deg, #dc2626, #f87171); }
  .ratio-seg.other { background: linear-gradient(90deg, #7e22ce, #c084fc); }

  /* Two column details */
  .two-col {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
    margin-bottom: 12px;
    animation: fadeSlideUp 0.5s cubic-bezier(0.16, 1, 0.3, 1) 0.30s both;
  }
  .panel {
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 14px;
    padding: 14px 16px;
  }
  .panel-title {
    font-size: 13.5px;
    font-weight: 700;
    color: #e2e8f0;
    margin: 0 0 11px;
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  .panel-title span {
    font-size: 11.5px;
    font-weight: 500;
    color: var(--muted);
  }

  /* Achievements */
  .badge-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }
  .badge {
    display: flex;
    align-items: flex-start;
    gap: 9px;
    padding: 9px 10px;
    border-radius: 11px;
    background: var(--card-2);
    border: 1px solid var(--border);
    animation: popIn 0.4s cubic-bezier(0.16, 1.2, 0.3, 1) both;
  }
  .badge.gold { border-color: rgba(250, 204, 21, 0.36); background: rgba(250, 204, 21, 0.08); }
  .badge.cyan { border-color: rgba(56, 189, 248, 0.34); background: rgba(56, 189, 248, 0.08); }
  .badge.emerald { border-color: rgba(52, 211, 153, 0.34); background: rgba(52, 211, 153, 0.08); }
  .badge.violet { border-color: rgba(167, 139, 250, 0.34); background: rgba(167, 139, 250, 0.08); }
  .badge-icon { font-size: 20px; line-height: 1.1; flex-shrink: 0; }
  .badge-title { font-size: 12.5px; font-weight: 700; color: var(--text); }
  .badge-desc { font-size: 11px; color: var(--muted); margin-top: 2px; line-height: 1.35; }

  /* Top Apps MVP */
  .app-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .app-row {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 4px 10px;
    align-items: center;
  }
  .app-name {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text);
    display: flex;
    align-items: center;
    gap: 6px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mvp-tag {
    font-family: "Consolas", monospace;
    font-size: 10px;
    font-weight: 800;
    padding: 1px 6px;
    border-radius: 5px;
    background: linear-gradient(135deg, #facc15, #f59e0b);
    color: #0b1020;
    flex-shrink: 0;
  }
  .cat-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex-shrink: 0;
  }
  .cat-dot.work { background: var(--work); }
  .cat-dot.entertainment { background: var(--fun); }
  .cat-dot.other { background: var(--other); }
  .app-time {
    font-family: "Consolas", monospace;
    font-size: 12px;
    color: #cbd5e1;
  }
  .app-bar-bg {
    grid-column: 1 / -1;
    height: 5px;
    border-radius: 999px;
    background: rgba(15, 23, 42, 0.9);
    overflow: hidden;
  }
  .app-bar-fg {
    height: 100%;
    border-radius: 999px;
  }
  .app-bar-fg.work { background: var(--work); }
  .app-bar-fg.entertainment { background: var(--fun); }
  .app-bar-fg.other { background: var(--other); }

  /* Session timeline */
  .sessions-panel {
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 14px;
    padding: 13px 16px;
    margin-bottom: 16px;
    animation: fadeSlideUp 0.5s cubic-bezier(0.16, 1, 0.3, 1) 0.36s both;
  }
  .session-list {
    display: flex;
    flex-direction: column;
    gap: 7px;
    max-height: 132px;
    overflow-y: auto;
  }
  .session-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    padding: 7px 11px;
    border-radius: 10px;
    background: var(--card-2);
    border: 1px solid var(--border);
    font-size: 12px;
  }
  .session-item.just {
    border-color: rgba(250, 204, 21, 0.45);
    background: rgba(250, 204, 21, 0.09);
  }
  .session-left {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .round-tag {
    font-weight: 700;
    color: var(--text);
  }
  .just-tag {
    font-size: 10.5px;
    font-weight: 700;
    padding: 1px 7px;
    border-radius: 999px;
    background: rgba(250, 204, 21, 0.22);
    color: #fde047;
  }
  .session-range {
    font-family: "Consolas", monospace;
    color: var(--muted);
  }
  .session-nums {
    font-family: "Consolas", monospace;
    display: flex;
    gap: 12px;
    flex-wrap: wrap;
  }
  .c-work { color: var(--work); }
  .c-fun { color: var(--fun); }
  .c-other { color: var(--other); }

  /* Footer actions */
  .footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    animation: fadeSlideUp 0.5s cubic-bezier(0.16, 1, 0.3, 1) 0.42s both;
  }
  .footer-left {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .btn {
    border: 1px solid var(--border);
    background: var(--card);
    color: var(--text);
    font-family: inherit;
    font-size: 13.5px;
    font-weight: 700;
    padding: 10px 16px;
    border-radius: 11px;
    cursor: pointer;
    text-decoration: none;
    display: inline-flex;
    align-items: center;
    gap: 7px;
    transition: transform 0.12s ease, border-color 0.15s ease, background 0.15s ease;
  }
  .btn:hover {
    transform: translateY(-1px);
    border-color: rgba(255, 255, 255, 0.3);
    background: rgba(30, 41, 66, 0.95);
  }
  .btn-primary {
    background: linear-gradient(135deg, var(--accent), var(--accent-2));
    color: #0b1020;
    border-color: transparent;
    padding: 10px 24px;
    box-shadow: 0 6px 20px var(--accent-glow);
  }
  .btn-primary:hover {
    background: linear-gradient(135deg, #fef08a, var(--accent));
    color: #0b1020;
    border-color: transparent;
  }
  .empty-note {
    font-size: 12.5px;
    color: var(--muted);
    padding: 8px 2px;
  }

  @keyframes fadeSlideDown {
    from { opacity: 0; transform: translateY(-10px); }
    to { opacity: 1; transform: translateY(0); }
  }
  @keyframes fadeSlideUp {
    from { opacity: 0; transform: translateY(14px); }
    to { opacity: 1; transform: translateY(0); }
  }
  @keyframes stampSlam {
    0% { opacity: 0; transform: scale(2.35) rotate(-14deg); }
    65% { opacity: 1; transform: scale(0.92) rotate(2deg); }
    100% { opacity: 1; transform: scale(1) rotate(0deg); }
  }
  @keyframes shockwave {
    0% { opacity: 0.9; transform: scale(0.65); }
    100% { opacity: 0; transform: scale(1.65); }
  }
  @keyframes popIn {
    from { opacity: 0; transform: scale(0.92); }
    to { opacity: 1; transform: scale(1); }
  }
  @media (max-width: 720px) {
    .hero { grid-template-columns: 1fr; }
    .stats-grid { grid-template-columns: 1fr; }
    .two-col { grid-template-columns: 1fr; }
    .badge-grid { grid-template-columns: 1fr; }
  }
</style>
</head>
<body>
<canvas id="fx-canvas"></canvas>
<div class="shell">
  <div class="top-bar">
    <div class="stage-banner">
      <span class="stage-pill" id="stage-pill">STAGE CLEAR</span>
      <span class="stage-heading" id="stage-heading">今日通关结算</span>
    </div>
    <div class="meta-pills">
      <span class="meta-pill" id="date-pill"></span>
      <span class="meta-pill" id="stage-num-pill"></span>
      <span class="meta-pill streak" id="streak-pill"></span>
    </div>
  </div>

  <section class="hero">
    <div class="rank-stage">
      <div class="rank-ring"></div>
      <div class="rank-label">DAILY RANK</div>
      <div class="rank-letter" id="rank-letter">S</div>
      <div class="rank-sub" id="rank-title">高效通关</div>
    </div>
    <div class="hero-right">
      <div class="hero-title-row">
        <h1 class="hero-title" id="hero-title">今日任务圆满收官</h1>
        <span class="xp-chip" id="xp-chip">+0 XP</span>
      </div>
      <p class="hero-quote" id="hero-quote"></p>
      <div class="exp-wrap">
        <div class="exp-head">
          <span>综合通关评分 / 工作专注度</span>
          <strong id="score-text">0 / 100</strong>
        </div>
        <div class="exp-track">
          <div class="exp-fill" id="exp-fill"></div>
        </div>
      </div>
      <div class="delta-row" id="delta-row"></div>
    </div>
  </section>

  <section class="stats-grid">
    <div class="stat-card work">
      <div class="stat-head">
        <span>工作专注</span>
        <span class="stat-pct" id="work-pct">0%</span>
      </div>
      <div class="stat-val" id="work-val">00:00:00</div>
    </div>
    <div class="stat-card fun">
      <div class="stat-head">
        <span>娱乐摸鱼</span>
        <span class="stat-pct" id="fun-pct">0%</span>
      </div>
      <div class="stat-val" id="fun-val">00:00:00</div>
    </div>
    <div class="stat-card other">
      <div class="stat-head">
        <span>其他时间</span>
        <span class="stat-pct" id="other-pct">0%</span>
      </div>
      <div class="stat-val" id="other-val">00:00:00</div>
    </div>
  </section>

  <div class="ratio-bar" title="今日时间构成比例">
    <div class="ratio-seg work" id="seg-work" style="width:0%"></div>
    <div class="ratio-seg fun" id="seg-fun" style="width:0%"></div>
    <div class="ratio-seg other" id="seg-other" style="width:0%"></div>
  </div>

  <section class="two-col">
    <div class="panel">
      <h2 class="panel-title">🏅 本日解锁成就 <span id="badge-count"></span></h2>
      <div class="badge-grid" id="badge-grid"></div>
    </div>
    <div class="panel">
      <h2 class="panel-title">⚔️ 今日主力装备 (Top 应用) <span id="total-time-hint"></span></h2>
      <div class="app-list" id="app-list"></div>
    </div>
  </section>

  <section class="sessions-panel">
    <h2 class="panel-title">📜 今日回合战报 <span id="session-count-hint"></span></h2>
    <div class="session-list" id="session-list"></div>
  </section>

  <footer class="footer">
    <div class="footer-left">
      <button class="btn" id="btn-sound" type="button">🔊 播放过关音效</button>
      <a class="btn" id="btn-dashboard" href="focus-dashboard.html">📊 查看按周统计图表</a>
    </div>
    <button class="btn btn-primary" id="btn-close" type="button">✓ 确认收工 (Esc)</button>
  </footer>
</div>

<script>
const DATA = __SUMMARY_PAYLOAD_JSON__;

function pad2(n) { return String(Math.floor(n)).padStart(2, '0'); }
function fmtHms(secs) {
  const s = Math.max(0, Math.floor(secs || 0));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  return `${pad2(h)}:${pad2(m)}:${pad2(r)}`;
}
function fmtShortDelta(diffSecs) {
  const abs = Math.abs(Math.round(diffSecs));
  const sign = diffSecs >= 0 ? '+' : '-';
  if (abs < 60) return `${sign}${abs}秒`;
  const h = Math.floor(abs / 3600);
  const m = Math.round((abs % 3600) / 60);
  if (h > 0) return `${sign}${h}小时${m}分`;
  return `${sign}${m}分钟`;
}

function animateCounter(el, targetSecs, durationMs) {
  const start = performance.now();
  function step(now) {
    const t = Math.min(1, (now - start) / durationMs);
    const eased = 1 - Math.pow(1 - t, 3);
    el.textContent = fmtHms(Math.round(targetSecs * eased));
    if (t < 1) requestAnimationFrame(step);
    else el.textContent = fmtHms(targetSecs);
  }
  requestAnimationFrame(step);
}

function playVictoryChime() {
  try {
    const AudioCtx = window.AudioContext || window.webkitAudioContext;
    if (!AudioCtx) return;
    const ctx = new AudioCtx();
    const notes = [
      { f: 523.25, t: 0.00, d: 0.12 },
      { f: 659.25, t: 0.11, d: 0.12 },
      { f: 783.99, t: 0.22, d: 0.13 },
      { f: 1046.5, t: 0.34, d: 0.38 },
    ];
    notes.forEach(n => {
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = 'triangle';
      osc.frequency.setValueAtTime(n.f, ctx.currentTime + n.t);
      gain.gain.setValueAtTime(0.001, ctx.currentTime + n.t);
      gain.gain.exponentialRampToValueAtTime(0.14, ctx.currentTime + n.t + 0.02);
      gain.gain.exponentialRampToValueAtTime(0.001, ctx.currentTime + n.t + n.d);
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(ctx.currentTime + n.t);
      osc.stop(ctx.currentTime + n.t + n.d + 0.02);
    });
  } catch (_) {}
}

function launchParticles(accent) {
  const canvas = document.getElementById('fx-canvas');
  const ctx = canvas.getContext('2d');
  if (!ctx) return;
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  let w = canvas.width = window.innerWidth * dpr;
  let h = canvas.height = window.innerHeight * dpr;
  ctx.scale(dpr, dpr);

  const palettes = {
    gold: ['#facc15', '#fde047', '#f59e0b', '#60a5fa', '#ffffff'],
    cyan: ['#38bdf8', '#7dd3fc', '#60a5fa', '#34d399', '#ffffff'],
    emerald: ['#34d399', '#6ee7b7', '#38bdf8', '#fde68a', '#ffffff'],
    violet: ['#a78bfa', '#c4b5fd', '#60a5fa', '#f472b6', '#ffffff'],
    slate: ['#94a3b8', '#cbd5e1', '#60a5fa'],
  };
  const colors = palettes[accent] || palettes.gold;
  const count = accent === 'slate' ? 24 : 76;
  const particles = [];
  const originX = Math.min(window.innerWidth * 0.25, 220);
  const originY = 170;

  for (let i = 0; i < count; i++) {
    const angle = (Math.random() * Math.PI * 2);
    const speed = 2.6 + Math.random() * 7.4;
    particles.push({
      x: originX + (Math.random() - 0.5) * 40,
      y: originY + (Math.random() - 0.5) * 30,
      vx: Math.cos(angle) * speed,
      vy: Math.sin(angle) * speed - 3.2,
      size: 4 + Math.random() * 5,
      color: colors[i % colors.length],
      rot: Math.random() * Math.PI,
      vrot: (Math.random() - 0.5) * 0.24,
      alpha: 1,
      shape: i % 3 === 0 ? 'circle' : 'rect',
    });
  }

  let frame = 0;
  function tick() {
    frame++;
    ctx.clearRect(0, 0, window.innerWidth, window.innerHeight);
    let alive = false;
    for (const p of particles) {
      p.x += p.vx;
      p.y += p.vy;
      p.vy += 0.17;
      p.vx *= 0.985;
      p.rot += p.vrot;
      if (frame > 42) p.alpha = Math.max(0, p.alpha - 0.018);
      if (p.alpha <= 0.01) continue;
      alive = true;
      ctx.save();
      ctx.globalAlpha = p.alpha;
      ctx.translate(p.x, p.y);
      ctx.rotate(p.rot);
      ctx.fillStyle = p.color;
      if (p.shape === 'circle') {
        ctx.beginPath();
        ctx.arc(0, 0, p.size * 0.5, 0, Math.PI * 2);
        ctx.fill();
      } else {
        ctx.fillRect(-p.size * 0.6, -p.size * 0.35, p.size * 1.2, p.size * 0.7);
      }
      ctx.restore();
    }
    if (alive && frame < 180) requestAnimationFrame(tick);
    else ctx.clearRect(0, 0, window.innerWidth, window.innerHeight);
  }
  setTimeout(() => requestAnimationFrame(tick), 320);
}

function render() {
  document.body.dataset.accent = DATA.accent || 'gold';
  document.getElementById('stage-pill').textContent = DATA.total_secs > 0 ? 'STAGE CLEAR' : 'STANDBY';
  document.getElementById('stage-heading').textContent = DATA.has_just_finished
    ? '立即下班 | 今日通关结算'
    : '今日专注战绩结算';
  document.getElementById('date-pill').textContent = `${DATA.date} ${DATA.weekday}`;
  document.getElementById('stage-num-pill').textContent = `STAGE #${String(DATA.stage_number).padStart(2, '0')}`;
  document.getElementById('streak-pill').textContent = `🔥 连续打卡 ${DATA.streak_days} 天`;

  const rankEl = document.getElementById('rank-letter');
  rankEl.textContent = DATA.rank;
  if (DATA.rank.length >= 3) rankEl.classList.add('long');
  document.getElementById('rank-title').textContent = DATA.rank_title;

  document.getElementById('hero-title').textContent = DATA.total_secs > 0
    ? `今日总计活跃 ${fmtHms(DATA.total_secs)}`
    : '今日尚未开始计时';
  document.getElementById('xp-chip').textContent = `+${(DATA.xp_gained || 0).toLocaleString()} XP`;
  document.getElementById('hero-quote').textContent = DATA.rank_quote;
  document.getElementById('score-text').textContent = `${DATA.score} / 100 分  (工作占比 ${DATA.work_pct}%)`;

  setTimeout(() => {
    document.getElementById('exp-fill').style.width = `${Math.min(100, DATA.score)}%`;
    document.getElementById('seg-work').style.width = `${DATA.work_pct}%`;
    document.getElementById('seg-fun').style.width = `${DATA.entertainment_pct}%`;
    document.getElementById('seg-other').style.width = `${DATA.other_pct}%`;
  }, 160);

  const deltaRow = document.getElementById('delta-row');
  deltaRow.innerHTML = '';
  if (DATA.is_new_record) {
    const el = document.createElement('span');
    el.className = 'delta-pill record';
    el.textContent = `🔥 刷新历史最高工作纪录 (原纪录 ${fmtHms(DATA.best_recent_work_secs)})`;
    deltaRow.appendChild(el);
  }
  if (DATA.yesterday_work_secs !== null && DATA.yesterday_work_secs !== undefined) {
    const diff = DATA.work_secs - DATA.yesterday_work_secs;
    const el = document.createElement('span');
    el.className = `delta-pill ${diff >= 0 ? 'up' : 'down'}`;
    el.textContent = `较昨日工作 ${fmtShortDelta(diff)}`;
    deltaRow.appendChild(el);
  }
  if (DATA.avg7_work_secs !== null && DATA.avg7_work_secs !== undefined) {
    const diff = DATA.work_secs - DATA.avg7_work_secs;
    const el = document.createElement('span');
    el.className = `delta-pill ${diff >= 0 ? 'up' : 'down'}`;
    el.textContent = `较近7日均 ${fmtShortDelta(diff)}`;
    deltaRow.appendChild(el);
  }
  if (DATA.just_finished) {
    const el = document.createElement('span');
    el.className = 'delta-pill';
    el.textContent = `刚结束第 ${DATA.just_finished.index} 轮: 工作 ${fmtHms(DATA.just_finished.work_secs)}`;
    deltaRow.appendChild(el);
  }
  if (deltaRow.children.length === 0) {
    const el = document.createElement('span');
    el.className = 'delta-pill';
    el.textContent = `生成于 ${DATA.generated_at}`;
    deltaRow.appendChild(el);
  }

  document.getElementById('work-pct').textContent = `${DATA.work_pct}%`;
  document.getElementById('fun-pct').textContent = `${DATA.entertainment_pct}%`;
  document.getElementById('other-pct').textContent = `${DATA.other_pct}%`;
  animateCounter(document.getElementById('work-val'), DATA.work_secs, 850);
  animateCounter(document.getElementById('fun-val'), DATA.entertainment_secs, 850);
  animateCounter(document.getElementById('other-val'), DATA.other_secs, 850);

  // Badges
  const badgeGrid = document.getElementById('badge-grid');
  document.getElementById('badge-count').textContent = `${DATA.achievements.length} 枚`;
  badgeGrid.innerHTML = '';
  DATA.achievements.forEach((b, idx) => {
    const card = document.createElement('div');
    card.className = `badge ${b.tier}`;
    card.style.animationDelay = `${0.36 + idx * 0.08}s`;
    card.innerHTML = `
      <div class="badge-icon">${b.icon}</div>
      <div>
        <div class="badge-title"></div>
        <div class="badge-desc"></div>
      </div>
    `;
    card.querySelector('.badge-title').textContent = b.title;
    card.querySelector('.badge-desc').textContent = b.desc;
    badgeGrid.appendChild(card);
  });

  // Top Apps
  const appList = document.getElementById('app-list');
  document.getElementById('total-time-hint').textContent = `合计 ${fmtHms(DATA.total_secs)}`;
  appList.innerHTML = '';
  if (!DATA.top_apps || DATA.top_apps.length === 0) {
    const note = document.createElement('div');
    note.className = 'empty-note';
    note.textContent = '暂无应用分布记录';
    appList.appendChild(note);
  } else {
    const maxSecs = Math.max(1, DATA.top_apps[0].secs);
    DATA.top_apps.slice(0, 5).forEach((app, idx) => {
      const row = document.createElement('div');
      row.className = 'app-row';
      const barPct = Math.max(4, Math.round((app.secs / maxSecs) * 100));
      const nameWrap = document.createElement('div');
      nameWrap.className = 'app-name';
      if (idx === 0) {
        const mvp = document.createElement('span');
        mvp.className = 'mvp-tag';
        mvp.textContent = 'MVP';
        nameWrap.appendChild(mvp);
      }
      const dot = document.createElement('span');
      dot.className = `cat-dot ${app.category}`;
      nameWrap.appendChild(dot);
      const txt = document.createElement('span');
      txt.textContent = app.name;
      nameWrap.appendChild(txt);

      const timeEl = document.createElement('div');
      timeEl.className = 'app-time';
      timeEl.textContent = `${fmtHms(app.secs)} (${app.pct}%)`;

      const barBg = document.createElement('div');
      barBg.className = 'app-bar-bg';
      const barFg = document.createElement('div');
      barFg.className = `app-bar-fg ${app.category}`;
      barFg.style.width = `${barPct}%`;
      barBg.appendChild(barFg);

      row.appendChild(nameWrap);
      row.appendChild(timeEl);
      row.appendChild(barBg);
      appList.appendChild(row);
    });
  }

  // Sessions
  const sessionList = document.getElementById('session-list');
  document.getElementById('session-count-hint').textContent =
    `共 ${DATA.session_count} 轮 | 吃饭暂停 ${DATA.total_pauses} 次`;
  sessionList.innerHTML = '';
  if (!DATA.sessions || DATA.sessions.length === 0) {
    const note = document.createElement('div');
    note.className = 'empty-note';
    note.textContent = '今日还没有已记录的回合';
    sessionList.appendChild(note);
  } else {
    DATA.sessions.forEach(s => {
      const item = document.createElement('div');
      item.className = `session-item${s.just_finished ? ' just' : ''}`;
      const left = document.createElement('div');
      left.className = 'session-left';
      const rtag = document.createElement('span');
      rtag.className = 'round-tag';
      rtag.textContent = `第 ${s.index} 轮`;
      left.appendChild(rtag);
      if (s.just_finished) {
        const jt = document.createElement('span');
        jt.className = 'just-tag';
        jt.textContent = '刚通关';
        left.appendChild(jt);
      } else if (s.ongoing) {
        const jt = document.createElement('span');
        jt.className = 'just-tag';
        jt.textContent = s.end_time;
        left.appendChild(jt);
      }
      const range = document.createElement('span');
      range.className = 'session-range';
      range.textContent = `${s.start_time} -> ${s.end_time}`;
      left.appendChild(range);

      const nums = document.createElement('div');
      nums.className = 'session-nums';
      nums.innerHTML = `
        <span class="c-work">工作 ${fmtHms(s.work_secs)}</span>
        <span class="c-fun">娱乐 ${fmtHms(s.entertainment_secs)}</span>
        <span class="c-other">其他 ${fmtHms(s.other_secs)}</span>
      `;
      item.appendChild(left);
      item.appendChild(nums);
      sessionList.appendChild(item);
    });
  }

  document.getElementById('btn-dashboard').href = DATA.dashboard_href || 'focus-dashboard.html';

  document.getElementById('btn-sound').addEventListener('click', playVictoryChime);
  document.getElementById('btn-close').addEventListener('click', () => {
    window.close();
  });
  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') window.close();
  });

  launchParticles(DATA.accent || 'gold');
}

render();
</script>
</body>
</html>
"##;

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

        let entry_sss = SessionLogEntry {
            work_secs: 11 * 3600,
            total_secs: 11 * 3600 + 600,
            ..entry_a
        };
        let payload_sss = build_summary_payload(
            2026,
            12,
            13,
            "2026-12-13 22:30:00",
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
