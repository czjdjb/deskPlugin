//! Background foreground-window focus tracker with Chrome/Edge domain detection.
//! Classifies active screen time into Work, Entertainment, and Other, persists
//! daily totals to JSON, and supports hot-reloading user rules.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use windows::core::{PWSTR, VARIANT};
use windows::Win32::Foundation::{CloseHandle, BOOL, COLORREF, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationValuePattern,
    TreeScope_Descendants, UIA_ClassNamePropertyId, UIA_DocumentControlTypeId,
    UIA_EditControlTypeId, UIA_MenuBarControlTypeId, UIA_TabItemControlTypeId, UIA_ValuePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetLayeredWindowAttributes, GetSystemMetrics,
    GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, GWL_EXSTYLE, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

const MAX_TICK_SECS: u64 = 3;
const SAVE_INTERVAL_SECS: u64 = 15;
const RULES_RELOAD_INTERVAL_SECS: u64 = 5;
const HISTORY_KEEP_DAYS: usize = 30;
const UIA_MAX_NODES: usize = 600;
const UIA_MAX_DEPTH: u8 = 12;
const UIA_REQUERY_SAME_TITLE_SECS: u64 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FocusCategory {
    Work,
    Entertainment,
    Other,
}

impl FocusCategory {
    pub fn zh_label(self) -> &'static str {
        match self {
            FocusCategory::Work => "工作",
            FocusCategory::Entertainment => "娱乐",
            FocusCategory::Other => "其他",
        }
    }

    pub fn en_label(self) -> &'static str {
        match self {
            FocusCategory::Work => "Work",
            FocusCategory::Entertainment => "Fun",
            FocusCategory::Other => "Other",
        }
    }

    pub fn key_prefix(self) -> &'static str {
        match self {
            FocusCategory::Work => "work",
            FocusCategory::Entertainment => "entertainment",
            FocusCategory::Other => "other",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct FocusRules {
    pub entertainment_domains: Vec<String>,
    pub entertainment_title_keywords: Vec<String>,
    pub entertainment_processes: Vec<String>,
    pub browser_processes: Vec<String>,
    pub work_processes: Vec<String>,
    pub work_path_keywords: Vec<String>,
    pub work_idle_pause_secs: u64,
    pub entertainment_idle_pause_secs: u64,
    pub other_idle_pause_secs: u64,
}

impl Default for FocusRules {
    fn default() -> Self {
        Self {
            entertainment_domains: vec![
                "bilibili.com".into(),
                "b23.tv".into(),
                "bilivideo.com".into(),
                "acg.tv".into(),
                "douyin.com".into(),
                "iesdouyin.com".into(),
                "douyinvod.com".into(),
            ],
            entertainment_title_keywords: vec![
                "bilibili".into(),
                "哔哩哔哩".into(),
                "抖音".into(),
                "douyin".into(),
            ],
            entertainment_processes: vec![
                "cloudmusic.exe".into(),
            ],
            browser_processes: vec![
                "chrome.exe".into(),
                "msedge.exe".into(),
            ],
            work_processes: vec![
                // AI / Agent clients
                "antigravity.exe".into(),
                "codex.exe".into(),
                "chatgpt.exe".into(),
                "claude.exe".into(),
                // Editors, IDEs, terminals & dev tools
                "code.exe".into(),
                "code - insiders.exe".into(),
                "cursor.exe".into(),
                "windsurf.exe".into(),
                "zed.exe".into(),
                "windowsterminal.exe".into(),
                "wt.exe".into(),
                "powershell.exe".into(),
                "pwsh.exe".into(),
                "cmd.exe".into(),
                "conhost.exe".into(),
                "mintty.exe".into(),
                "wsl.exe".into(),
                "ubuntu.exe".into(),
                "pycharm64.exe".into(),
                "pycharm.exe".into(),
                "idea64.exe".into(),
                "clion64.exe".into(),
                "goland64.exe".into(),
                "webstorm64.exe".into(),
                "rider64.exe".into(),
                "datagrip64.exe".into(),
                "devenv.exe".into(),
                "sublime_text.exe".into(),
                "notepad++.exe".into(),
                "nvim-qt.exe".into(),
                "gvim.exe".into(),
                "nsys-ui.exe".into(),
                "ncu-ui.exe".into(),
                "nsight-sys.exe".into(),
                "matlab.exe".into(),
                "git-bash.exe".into(),
                "githubdesktop.exe".into(),
                "fork.exe".into(),
                "sourcetree.exe".into(),
                "postman.exe".into(),
                "apifox.exe".into(),
                "docker desktop.exe".into(),
                "mobaxterm.exe".into(),
                "xshell.exe".into(),
                "finalshell.exe".into(),
                "putty.exe".into(),
                // Documents, notes, academic & PDF tools
                "winword.exe".into(),
                "excel.exe".into(),
                "powerpnt.exe".into(),
                "onenote.exe".into(),
                "wps.exe".into(),
                "et.exe".into(),
                "wpp.exe".into(),
                "wpspdf.exe".into(),
                "obsidian.exe".into(),
                "typora.exe".into(),
                "notion.exe".into(),
                "logseq.exe".into(),
                "zotero.exe".into(),
                "cajviewer.exe".into(),
                "sumatrapdf.exe".into(),
                "acrobat.exe".into(),
                "acrord32.exe".into(),
                "foxitpdfreader.exe".into(),
                "foxitreader.exe".into(),
                "pdfxcview.exe".into(),
                "pdfxedit.exe".into(),
                "texstudio.exe".into(),
                "texworks.exe".into(),
                "lyx.exe".into(),
                "notepad.exe".into(),
                "xmind.exe".into(),
                "visio.exe".into(),
                "draw.io.exe".into(),
                "figma.exe".into(),
                "explorer.exe".into(),
                "桌面".into(),
                // Screenshot & screen clipping tools
                "snippingtool.exe".into(),
                "screenclippinghost.exe".into(),
                "screensketch.exe".into(),
                "snipaste.exe".into(),
                "pixpin.exe".into(),
                "sharex.exe".into(),
                // Work communication
                "weixin.exe".into(),
                "wechat.exe".into(),
                "wechatappex.exe".into(),
            ],
            work_path_keywords: vec![
                "openai.codex".into(),
                "antigravity".into(),
                "jetbrains".into(),
                "microsoft vs code".into(),
                "pycharm".into(),
            ],
            work_idle_pause_secs: 300,
            entertainment_idle_pause_secs: 900,
            other_idle_pause_secs: 180,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DailyArchive {
    pub date: String,
    pub work_secs: u64,
    pub entertainment_secs: u64,
    pub other_secs: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    WaitingToStart,
    Running,
    Paused,
}

impl Default for SessionState {
    fn default() -> Self {
        SessionState::Running
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionLogEntry {
    pub date: String,
    pub session_index: u32,
    pub started_at: String,
    pub ended_at: String,
    pub work_secs: u64,
    pub entertainment_secs: u64,
    pub other_secs: u64,
    pub total_secs: u64,
    pub pause_count: u32,
    pub auto_closed: bool,
    pub top_apps: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FocusStore {
    pub date: String,
    pub session_state: SessionState,
    pub session_started_at: Option<String>,
    pub last_active_at: Option<String>,
    pub pause_count: u32,
    pub sessions_logged_today: u32,
    pub today_logged_work_secs: u64,
    pub today_logged_entertainment_secs: u64,
    pub today_logged_other_secs: u64,
    pub work_secs: u64,
    pub entertainment_secs: u64,
    pub other_secs: u64,
    #[allow(dead_code)]
    pub manual_paused: bool,
    pub last_category: Option<FocusCategory>,
    pub last_source: String,
    pub last_url_domain: Option<String>,
    pub idle: bool,
    pub apps: HashMap<String, u64>,
    pub history: Vec<DailyArchive>,
    pub last_reset_backup: Option<DailyArchive>,
}

#[derive(Clone, Debug, Default)]
pub struct FocusSnapshot {
    pub date: String,
    pub session_state: SessionState,
    pub session_started_at: Option<String>,
    pub sessions_logged_today: u32,
    pub today_logged_work_secs: u64,
    pub today_logged_entertainment_secs: u64,
    pub today_logged_other_secs: u64,
    pub work_secs: u64,
    pub entertainment_secs: u64,
    pub other_secs: u64,
    #[allow(dead_code)]
    pub manual_paused: bool,
    pub current_category: Option<FocusCategory>,
    pub paused_reason: Option<&'static str>,
    pub current_source: String,
    pub top_items: Vec<(FocusCategory, String, u64)>,
}

impl FocusSnapshot {
    pub fn total_secs(&self) -> u64 {
        self.work_secs
            .saturating_add(self.entertainment_secs)
            .saturating_add(self.other_secs)
    }

    pub fn tooltip(&self, chinese: bool) -> String {
        let total = self.total_secs();
        let pct = |v: u64| -> u64 {
            if total == 0 {
                0
            } else {
                (v.saturating_mul(100) + total / 2) / total
            }
        };
        let mut lines = Vec::new();
        if chinese {
            let start_tag = self
                .session_started_at
                .as_deref()
                .and_then(|s| s.split(' ').nth(1))
                .unwrap_or("--:--:--");
            match self.session_state {
                SessionState::WaitingToStart => {
                    lines.push(format!("聚焦计时 ({}) - 待开始", self.date));
                    lines.push("状态: 未开始 (点击 ▶ 开启新一轮记录)".to_string());
                }
                SessionState::Paused => {
                    lines.push(format!("本轮聚焦 ({}) - 起始 {start_tag}", self.date));
                    lines.push("状态: 已暂停 (点 ▶ 继续本轮，点 ↺ 结束并写入日志)".to_string());
                }
                SessionState::Running => {
                    lines.push(format!("本轮聚焦 ({}) - 起始 {start_tag}", self.date));
                    match (self.current_category, self.paused_reason) {
                        (Some(cat), None) => {
                            lines.push(format!(
                                "当前: {} [{}] (计时中)",
                                cat.zh_label(),
                                if self.current_source.is_empty() {
                                    "未知"
                                } else {
                                    self.current_source.as_str()
                                }
                            ));
                        }
                        (_, Some(reason)) => {
                            lines.push(format!("当前: 自动暂停 ({reason})"));
                        }
                        (None, None) => {
                            lines.push("当前: 等待采样".to_string());
                        }
                    }
                }
            }
            lines.push(format!(
                "工作: {} ({}%)",
                format_hms(self.work_secs),
                pct(self.work_secs)
            ));
            lines.push(format!(
                "娱乐: {} ({}%)",
                format_hms(self.entertainment_secs),
                pct(self.entertainment_secs)
            ));
            lines.push(format!(
                "其他: {} ({}%)",
                format_hms(self.other_secs),
                pct(self.other_secs)
            ));
            if self.sessions_logged_today > 0 {
                lines.push(format!(
                    "今日已归档 {} 轮: 工作 {}  娱乐 {}  其他 {}",
                    self.sessions_logged_today,
                    format_hms(self.today_logged_work_secs),
                    format_hms(self.today_logged_entertainment_secs),
                    format_hms(self.today_logged_other_secs),
                ));
            }
            if !self.top_items.is_empty() {
                lines.push("本轮主要分布:".to_string());
                for (cat, name, secs) in self.top_items.iter().take(6) {
                    lines.push(format!(
                        "- [{}] {} {}",
                        cat.zh_label(),
                        name,
                        format_hms(*secs)
                    ));
                }
            }
            lines.push("右键可查看轮次日志 (focus-log.txt) 或编辑规则".to_string());
        } else {
            lines.push(format!("Focus Session ({})", self.date));
            match self.session_state {
                SessionState::WaitingToStart => {
                    lines.push("Idle: Click Start to begin a new session".to_string());
                }
                SessionState::Paused => {
                    lines.push("Paused (click Resume to continue, Reset to finish & log)".to_string());
                }
                SessionState::Running => match (self.current_category, self.paused_reason) {
                    (Some(cat), None) => {
                        lines.push(format!("Active: {} [{}]", cat.en_label(), self.current_source));
                    }
                    (_, Some(reason)) => {
                        lines.push(format!("Paused ({reason})"));
                    }
                    (None, None) => {
                        lines.push("Waiting for foreground window".to_string());
                    }
                },
            }
            lines.push(format!(
                "Work: {} ({}%)",
                format_hms(self.work_secs),
                pct(self.work_secs)
            ));
            lines.push(format!(
                "Fun: {} ({}%)",
                format_hms(self.entertainment_secs),
                pct(self.entertainment_secs)
            ));
            lines.push(format!(
                "Other: {} ({}%)",
                format_hms(self.other_secs),
                pct(self.other_secs)
            ));
            if !self.top_items.is_empty() {
                lines.push("Top breakdown:".to_string());
                for (cat, name, secs) in self.top_items.iter().take(6) {
                    lines.push(format!(
                        "- [{}] {} {}",
                        cat.en_label(),
                        name,
                        format_hms(*secs)
                    ));
                }
            }
        }
        lines.join("\n")
    }
}

#[allow(dead_code)]
pub fn format_compact_duration(secs: u64) -> String {
    if secs == 0 {
        return "0m".to_string();
    }
    if secs < 60 {
        return format!("{secs}s");
    }
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else {
        format!("{mins}m")
    }
}

pub fn format_hms(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// Resolve persistent data directory next to `CODEX_USAGE_SETTINGS_PATH` when set.
pub fn data_dir() -> PathBuf {
    if let Ok(settings_path) = std::env::var("CODEX_USAGE_SETTINGS_PATH") {
        let path = PathBuf::from(settings_path);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                return parent.to_path_buf();
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let sibling_data = parent.parent().map(|p| p.join("data"));
            if let Some(dir) = sibling_data {
                if dir.exists() {
                    return dir;
                }
            }
        }
    }
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("codex-usage")
}

pub fn store_path() -> PathBuf {
    data_dir().join("focus-time.json")
}

pub fn rules_path() -> PathBuf {
    data_dir().join("focus-rules.json")
}

pub fn session_jsonl_path() -> PathBuf {
    data_dir().join("focus-sessions.jsonl")
}

pub fn session_text_log_path() -> PathBuf {
    data_dir().join("focus-log.txt")
}

pub fn local_date_string() -> String {
    unsafe {
        let st = GetLocalTime();
        format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
    }
}

pub fn local_timestamp_string() -> String {
    unsafe {
        let st = GetLocalTime();
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
}

/// Extract a lowercase host/domain from a URL or Chrome/Edge omnibox text.
/// Handles full URLs (`https://www.bilibili.com/video/BV1...`), scheme-less
/// omnibox strings (`www.bilibili.com/video/BV1...`, `douyin.com`), and ports.
pub fn extract_domain(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let without_scheme = if let Some(idx) = trimmed.find("://") {
        let scheme = &trimmed[..idx];
        if !scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
            return None;
        }
        let lower_scheme = scheme.to_ascii_lowercase();
        if matches!(
            lower_scheme.as_str(),
            "chrome" | "edge" | "about" | "file" | "view-source" | "devtools" | "chrome-extension"
        ) {
            return Some(format!("{lower_scheme}:"));
        }
        &trimmed[idx + 3..]
    } else {
        // Omnibox often omits https:// for normal sites.
        // Reject search queries containing whitespace before the first slash.
        let first_seg = trimmed.split(['/', '?', '#']).next().unwrap_or("");
        if first_seg.contains(char::is_whitespace) || !first_seg.contains('.') {
            return None;
        }
        trimmed
    };

    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    if authority.is_empty() || authority.contains(char::is_whitespace) {
        return None;
    }
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port
            .strip_prefix('[')
            .and_then(|s| s.split(']').next())
            .unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    let host = host.trim_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    Some(host)
}

pub fn domain_matches(host: &str, rule_domain: &str) -> bool {
    let host = host.trim().trim_matches('.').to_ascii_lowercase();
    let rule = rule_domain.trim().trim_matches('.').to_ascii_lowercase();
    if host.is_empty() || rule.is_empty() {
        return false;
    }
    host == rule || host.ends_with(&format!(".{rule}"))
}

pub fn normalize_display_domain(host: &str) -> String {
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

pub fn classify_window(
    exe_name: &str,
    exe_path: &str,
    window_title: &str,
    browser_domain: Option<&str>,
    rules: &FocusRules,
) -> (FocusCategory, String) {
    let exe_lower = exe_name.trim().to_ascii_lowercase();
    let path_lower = exe_path.trim().to_ascii_lowercase();
    let title_lower = window_title.to_ascii_lowercase();

    // 1. Browser rules (Chrome / Edge): entertainment domains -> Entertainment, everything else -> Work.
    if rules
        .browser_processes
        .iter()
        .any(|p| p.eq_ignore_ascii_case(&exe_lower))
    {
        if let Some(domain) = browser_domain {
            if rules
                .entertainment_domains
                .iter()
                .any(|d| domain_matches(domain, d))
            {
                return (
                    FocusCategory::Entertainment,
                    normalize_display_domain(domain),
                );
            }
            let display = normalize_display_domain(domain);
            return (FocusCategory::Work, display);
        }

        // Fallback when address bar is hidden (e.g., fullscreen video playback): check title.
        if let Some(matched) = rules
            .entertainment_title_keywords
            .iter()
            .find(|kw| !kw.is_empty() && title_lower.contains(&kw.to_ascii_lowercase()))
        {
            let tag = if matched.eq_ignore_ascii_case("bilibili") || matched.contains("哔哩") {
                "bilibili.com"
            } else if matched.eq_ignore_ascii_case("douyin") || matched.contains("抖音") {
                "douyin.com"
            } else {
                matched.as_str()
            };
            return (FocusCategory::Entertainment, tag.to_string());
        }

        return (FocusCategory::Work, exe_name.to_string());
    }

    // 2. Desktop entertainment applications (e.g. NetEase Cloud Music).
    if rules
        .entertainment_processes
        .iter()
        .any(|p| p.eq_ignore_ascii_case(&exe_lower))
    {
        let label = friendly_app_label(&exe_lower, &path_lower, exe_name);
        return (FocusCategory::Entertainment, label);
    }

    // 3. Work applications by process name or executable path keyword.
    if rules
        .work_processes
        .iter()
        .any(|p| p.eq_ignore_ascii_case(&exe_lower))
        || rules
            .work_path_keywords
            .iter()
            .any(|kw| !kw.is_empty() && path_lower.contains(&kw.to_ascii_lowercase()))
    {
        let label = friendly_app_label(&exe_lower, &path_lower, exe_name);
        return (FocusCategory::Work, label);
    }

    // 3. Everything else -> Other.
    let label = if exe_name.is_empty() {
        "未知窗口".to_string()
    } else {
        exe_name.to_string()
    };
    (FocusCategory::Other, label)
}

fn friendly_app_label(exe_lower: &str, path_lower: &str, original: &str) -> String {
    if exe_lower == "chatgpt.exe" && path_lower.contains("openai.codex") {
        return "Codex".to_string();
    }
    if exe_lower == "antigravity.exe" {
        return "Antigravity".to_string();
    }
    original.to_string()
}

fn is_lock_or_system_idle_process(exe_lower: &str) -> bool {
    matches!(
        exe_lower,
        "lockapp.exe" | "logonui.exe" | "screensaver.scr" | "credentialuibroker.exe"
    ) || exe_lower.ends_with(".scr")
}

fn get_idle_secs() -> u64 {
    unsafe {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut lii).as_bool() {
            let now_tick = GetTickCount();
            let elapsed_ms = now_tick.wrapping_sub(lii.dwTime);
            (elapsed_ms / 1000) as u64
        } else {
            0
        }
    }
}

struct ForegroundInfo {
    hwnd: HWND,
    pid: u32,
    exe_name: String,
    exe_path: String,
    class_name: String,
    title: String,
}

#[derive(Clone, Copy, Debug)]
struct WindowVisibilityProps {
    visible: bool,
    minimized: bool,
    cloaked: bool,
    fully_transparent: bool,
    ex_style: u32,
    rect: [i32; 4],
    virtual_screen: [i32; 4],
}

/// Returns true for desktop/taskbar/tray/shell chrome and our own overlay windows
/// that do not represent a real user content window (while keeping real File
/// Explorer folder windows `CabinetWClass`).
fn is_shell_or_non_content_window(exe_lower: &str, class_name: &str) -> bool {
    if matches!(
        class_name,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Progman"
            | "WorkerW"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "TrayNotifyWnd"
            | "ReBarWindow32"
            | "MSTaskSwWClass"
            | "MultitaskingViewFrame"
            | "ForegroundStaging"
            | "ApplicationManager_DesktopShellWindow"
            | "CodexUsage"
            | "CodexFocusTime"
            | "tooltips_class32"
            | "#32768"
    ) {
        return true;
    }

    if matches!(
        exe_lower,
        "shellhost.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "searchhost.exe"
            | "searchapp.exe"
            | "textinputhost.exe"
            | "widgets.exe"
    ) {
        return true;
    }

    // Explorer windows other than real folder windows (CabinetWClass) / dialog boxes (#32770)
    // are desktop/taskbar chrome.
    if exe_lower == "explorer.exe"
        && !class_name.eq_ignore_ascii_case("CabinetWClass")
        && class_name != "#32770"
    {
        return true;
    }

    false
}

fn rect_intersection_size(a: [i32; 4], b: [i32; 4]) -> (i32, i32) {
    let left = a[0].max(b[0]);
    let top = a[1].max(b[1]);
    let right = a[2].min(b[2]);
    let bottom = a[3].min(b[3]);
    ((right - left).max(0), (bottom - top).max(0))
}

/// Pure eligibility check used both for foreground validation and Z-order fallback.
fn is_attention_window_eligible(
    exe_lower: &str,
    class_name: &str,
    title: &str,
    props: WindowVisibilityProps,
    strict_fallback: bool,
) -> bool {
    if !props.visible || props.minimized || props.cloaked || props.fully_transparent {
        return false;
    }
    if is_lock_or_system_idle_process(exe_lower)
        || is_shell_or_non_content_window(exe_lower, class_name)
    {
        return false;
    }

    let is_tool = (props.ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_transparent = (props.ex_style & WS_EX_TRANSPARENT.0) != 0;
    let is_noactivate = (props.ex_style & WS_EX_NOACTIVATE.0) != 0;
    if is_transparent && is_noactivate {
        return false;
    }

    let (vis_w, vis_h) = rect_intersection_size(props.rect, props.virtual_screen);
    if strict_fallback {
        if is_tool || is_transparent || is_noactivate {
            return false;
        }
        // Require a substantial on-screen window when falling back by Z-order so
        // tiny floating bars or hidden tray hosts (e.g. closed Weixin window) are skipped.
        if vis_w < 200 || vis_h < 120 {
            return false;
        }
        if title.trim().is_empty() && (vis_w < 360 || vis_h < 240) {
            return false;
        }
    } else if vis_w < 80 || vis_h < 60 {
        return false;
    }

    true
}

unsafe fn virtual_screen_rect() -> [i32; 4] {
    let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
    let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
    if vw > 0 && vh > 0 {
        [vx, vy, vx + vw, vy + vh]
    } else {
        [-16384, -16384, 16384, 16384]
    }
}

unsafe fn read_window_visibility(hwnd: HWND, vscreen: [i32; 4]) -> WindowVisibilityProps {
    let visible = IsWindowVisible(hwnd).as_bool();
    let minimized = IsIconic(hwnd).as_bool();
    let mut cloaked_val: u32 = 0;
    let cloaked = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        (&mut cloaked_val as *mut u32).cast(),
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked_val != 0;

    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    let mut fully_transparent = false;
    if (ex_style & WS_EX_LAYERED.0) != 0 {
        let mut cr = COLORREF(0);
        let mut alpha: u8 = 255;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        if GetLayeredWindowAttributes(hwnd, Some(&mut cr), Some(&mut alpha), Some(&mut flags))
            .is_ok()
            && (flags.0 & LWA_ALPHA.0) != 0
            && alpha == 0
        {
            fully_transparent = true;
        }
    }

    let mut rc = RECT::default();
    let rect = if GetWindowRect(hwnd, &mut rc).is_ok() {
        [rc.left, rc.top, rc.right, rc.bottom]
    } else {
        [0, 0, 0, 0]
    };

    WindowVisibilityProps {
        visible,
        minimized,
        cloaked,
        fully_transparent,
        ex_style,
        rect,
        virtual_screen: vscreen,
    }
}

unsafe fn read_window_info(hwnd: HWND) -> Option<ForegroundInfo> {
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid: u32 = 0;
    let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return None;
    }
    let mut title_buf = [0u16; 512];
    let title_len = GetWindowTextW(hwnd, &mut title_buf);
    let title = if title_len > 0 {
        String::from_utf16_lossy(&title_buf[..title_len as usize])
    } else {
        String::new()
    };

    let mut class_buf = [0u16; 256];
    let class_len = GetClassNameW(hwnd, &mut class_buf);
    let class_name = if class_len > 0 {
        String::from_utf16_lossy(&class_buf[..class_len as usize])
    } else {
        String::new()
    };

    let mut exe_path = String::new();
    if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
        let mut path_buf = [0u16; 1024];
        let mut size = path_buf.len() as u32;
        if QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path_buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok()
            && size > 0
        {
            exe_path = String::from_utf16_lossy(&path_buf[..size as usize]);
        }
        let _ = CloseHandle(handle);
    }

    let exe_name = Path::new(&exe_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    Some(ForegroundInfo {
        hwnd,
        pid,
        exe_name,
        exe_path,
        class_name,
        title,
    })
}

struct EnumVisibleCtx {
    self_pid: u32,
    vscreen: [i32; 4],
    found: Option<ForegroundInfo>,
}

unsafe extern "system" fn enum_top_visible_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumVisibleCtx);
    let props = read_window_visibility(hwnd, ctx.vscreen);
    if !props.visible || props.minimized || props.cloaked || props.fully_transparent {
        return BOOL(1);
    }
    let Some(info) = read_window_info(hwnd) else {
        return BOOL(1);
    };
    if info.pid == ctx.self_pid {
        return BOOL(1);
    }
    let exe_lower = info.exe_name.to_ascii_lowercase();
    if is_attention_window_eligible(&exe_lower, &info.class_name, &info.title, props, true) {
        ctx.found = Some(info);
        return BOOL(0); // Stop at the topmost visible app window in Z-order.
    }
    BOOL(1)
}

unsafe fn find_topmost_visible_app_window(vscreen: [i32; 4]) -> Option<ForegroundInfo> {
    let mut ctx = EnumVisibleCtx {
        self_pid: GetCurrentProcessId(),
        vscreen,
        found: None,
    };
    let _ = EnumWindows(
        Some(enum_top_visible_proc),
        LPARAM((&mut ctx as *mut EnumVisibleCtx) as isize),
    );
    ctx.found
}

/// Resolve the window the user is actually looking at:
/// 1. Lock screen foreground window is preserved immediately (no fallthrough).
/// 2. If the foreground window is a real visible on-screen app window, use it.
/// 3. If the foreground window was hidden/minimized (e.g. closing WeChat/Weixin UI
///    to system tray without clicking another window) or focus fell onto the
///    taskbar/desktop/shell chrome, fall through along screen Z-order to the
///    topmost visible user application window.
/// 4. Only if no user app window is visible on screen, report the desktop/shell
///    foreground window (or None if foreground itself was null).
fn query_foreground_window() -> Option<ForegroundInfo> {
    unsafe {
        let vscreen = virtual_screen_rect();
        let self_pid = GetCurrentProcessId();
        let fg_hwnd = GetForegroundWindow();
        let fg_info = read_window_info(fg_hwnd);

        if let Some(ref info) = fg_info {
            let exe_lower = info.exe_name.to_ascii_lowercase();
            if is_lock_or_system_idle_process(&exe_lower) {
                return fg_info;
            }
            if info.pid != self_pid {
                let props = read_window_visibility(info.hwnd, vscreen);
                if is_attention_window_eligible(
                    &exe_lower,
                    &info.class_name,
                    &info.title,
                    props,
                    false,
                ) {
                    return fg_info;
                }
            }
        }

        // Foreground is null, hidden/minimized/cloaked (e.g. tray-closed app),
        // our own taskbar panel, or taskbar/desktop chrome -> pick topmost visible app.
        if let Some(top_visible) = find_topmost_visible_app_window(vscreen) {
            return Some(top_visible);
        }

        // All user windows are minimized/closed; only keep desktop/shell info when
        // there actually was a non-lock foreground shell window (so pure desktop counts as Other).
        fg_info.and_then(|mut info| {
            let exe_lower = info.exe_name.to_ascii_lowercase();
            if is_shell_or_non_content_window(&exe_lower, &info.class_name) {
                info.exe_name = "桌面".to_string();
                Some(info)
            } else {
                None
            }
        })
    }
}

/// Read the active URL from a Chromium browser (Chrome / Edge) via UI Automation
/// using a bounded BFS that skips `Document`/`TabItem`/`MenuBar` subtrees, with a
/// targeted `OmniboxViewViews` property fallback when needed.
fn read_chromium_omnibox_url(automation: &IUIAutomation, hwnd: HWND) -> Option<String> {
    unsafe {
        let root = automation.ElementFromHandle(hwnd).ok()?;
        let walker = automation.ControlViewWalker().ok()?;
        let mut queue: VecDeque<(IUIAutomationElement, u8)> = VecDeque::new();
        queue.push_back((root.clone(), 0));
        let mut visited = 0usize;

        while let Some((el, depth)) = queue.pop_front() {
            visited += 1;
            if visited > UIA_MAX_NODES {
                break;
            }

            let control_type = el.CurrentControlType().ok();
            // Prune web document DOM, individual tabs, and menus immediately.
            #[allow(non_upper_case_globals)]
            let is_pruned = matches!(
                control_type,
                Some(UIA_DocumentControlTypeId)
                    | Some(UIA_TabItemControlTypeId)
                    | Some(UIA_MenuBarControlTypeId)
            );
            if is_pruned {
                continue;
            }

            let class_name = el
                .CurrentClassName()
                .map(|s| s.to_string())
                .unwrap_or_default();

            let is_omnibox = if class_name == "OmniboxViewViews" {
                true
            } else if control_type == Some(UIA_EditControlTypeId) {
                let name = el.CurrentName().map(|s| s.to_string()).unwrap_or_default();
                let name_lower = name.to_ascii_lowercase();
                name.contains("地址")
                    || name_lower.contains("address")
                    || name_lower.contains("search or enter web address")
            } else {
                false
            };

            if is_omnibox {
                if let Some(url) = read_value_pattern(&el) {
                    return Some(url);
                }
            }

            if depth >= UIA_MAX_DEPTH {
                continue;
            }

            let mut child_opt = walker.GetFirstChildElement(&el).ok();
            while let Some(child) = child_opt {
                let next = walker.GetNextSiblingElement(&child).ok();
                queue.push_back((child, depth + 1));
                child_opt = next;
            }
        }

        // Targeted fallback: query directly for Chromium's OmniboxViewViews class.
        if let Ok(cond) = automation.CreatePropertyCondition(
            UIA_ClassNamePropertyId,
            &VARIANT::from("OmniboxViewViews"),
        ) {
            if let Ok(omnibox) = root.FindFirst(TreeScope_Descendants, &cond) {
                if let Some(url) = read_value_pattern(&omnibox) {
                    return Some(url);
                }
            }
        }
        None
    }
}

unsafe fn read_value_pattern(el: &IUIAutomationElement) -> Option<String> {
    let vp = el
        .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
        .ok()?;
    let val = vp.CurrentValue().ok()?;
    let text = val.to_string();
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn load_or_create_rules(path: &Path) -> FocusRules {
    if let Ok(raw) = std::fs::read_to_string(path) {
        if let Ok(parsed) = serde_json::from_str::<FocusRules>(&raw) {
            return parsed;
        }
    }
    let default_rules = FocusRules::default();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&default_rules) {
        let _ = atomic_write(path, json.as_bytes());
    }
    default_rules
}

fn load_store(path: &Path, today: &str) -> FocusStore {
    let mut store = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<FocusStore>(&raw).ok())
        .unwrap_or_else(|| FocusStore {
            date: today.to_string(),
            session_state: SessionState::WaitingToStart,
            manual_paused: true,
            ..Default::default()
        });
    // Smooth migration from pre-session stores that only had `manual_paused`.
    if store.session_started_at.is_none()
        && store.session_state == SessionState::Running
        && (store.work_secs > 0 || store.entertainment_secs > 0 || store.other_secs > 0)
    {
        store.session_started_at = Some(local_timestamp_string());
    }
    if store.manual_paused && store.session_state == SessionState::Running {
        store.session_state = SessionState::Paused;
    }
    if let Some(entry) = rollover_if_needed(&mut store, today, &local_timestamp_string()) {
        append_session_log(&session_jsonl_path(), &session_text_log_path(), &entry);
    }
    store
}

pub fn rollover_if_needed(
    store: &mut FocusStore,
    today: &str,
    now_ts: &str,
) -> Option<SessionLogEntry> {
    if store.date.is_empty() {
        store.date = today.to_string();
        return None;
    }
    if store.date != today {
        let ended_at = store
            .last_active_at
            .clone()
            .unwrap_or_else(|| format!("{} 23:59:59", store.date));
        let auto_entry = close_active_session(store, &ended_at, true);

        let day_work = store.today_logged_work_secs;
        let day_fun = store.today_logged_entertainment_secs;
        let day_other = store.today_logged_other_secs;
        if day_work.saturating_add(day_fun).saturating_add(day_other) > 0 {
            let old_date = store.date.clone();
            store.history.retain(|h| h.date != old_date);
            store.history.push(DailyArchive {
                date: old_date,
                work_secs: day_work,
                entertainment_secs: day_fun,
                other_secs: day_other,
            });
            if store.history.len() > HISTORY_KEEP_DAYS {
                let drop_count = store.history.len() - HISTORY_KEEP_DAYS;
                store.history.drain(0..drop_count);
            }
        }
        store.date = today.to_string();
        store.sessions_logged_today = 0;
        store.today_logged_work_secs = 0;
        store.today_logged_entertainment_secs = 0;
        store.today_logged_other_secs = 0;
        store.work_secs = 0;
        store.entertainment_secs = 0;
        store.other_secs = 0;
        store.pause_count = 0;
        store.apps.clear();
        store.last_category = None;
        store.last_source.clear();
        store.last_url_domain = None;
        store.session_started_at = None;
        store.last_active_at = Some(now_ts.to_string());
        store.session_state = SessionState::WaitingToStart;
        store.manual_paused = true;
        return auto_entry;
    }
    None
}

/// Close the current active/paused session into a `SessionLogEntry` (if any time was
/// recorded or a session was started with >0s), update today's logged totals, and reset
/// the live clocks back to `00:00:00` in `WaitingToStart` state.
pub fn close_active_session(
    store: &mut FocusStore,
    ended_at: &str,
    auto_closed: bool,
) -> Option<SessionLogEntry> {
    let total = store
        .work_secs
        .saturating_add(store.entertainment_secs)
        .saturating_add(store.other_secs);

    let entry = if store.session_state != SessionState::WaitingToStart && total > 0 {
        store.sessions_logged_today = store.sessions_logged_today.saturating_add(1);
        store.today_logged_work_secs = store.today_logged_work_secs.saturating_add(store.work_secs);
        store.today_logged_entertainment_secs = store
            .today_logged_entertainment_secs
            .saturating_add(store.entertainment_secs);
        store.today_logged_other_secs =
            store.today_logged_other_secs.saturating_add(store.other_secs);

        let mut top_apps: Vec<(String, u64)> = store
            .apps
            .iter()
            .filter(|(_, &s)| s > 0)
            .map(|(k, &s)| (k.clone(), s))
            .collect();
        top_apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top_apps.truncate(8);

        store.last_reset_backup = Some(DailyArchive {
            date: store.date.clone(),
            work_secs: store.work_secs,
            entertainment_secs: store.entertainment_secs,
            other_secs: store.other_secs,
        });

        Some(SessionLogEntry {
            date: store.date.clone(),
            session_index: store.sessions_logged_today,
            started_at: store
                .session_started_at
                .clone()
                .unwrap_or_else(|| ended_at.to_string()),
            ended_at: ended_at.to_string(),
            work_secs: store.work_secs,
            entertainment_secs: store.entertainment_secs,
            other_secs: store.other_secs,
            total_secs: total,
            pause_count: store.pause_count,
            auto_closed,
            top_apps,
        })
    } else {
        None
    };

    store.work_secs = 0;
    store.entertainment_secs = 0;
    store.other_secs = 0;
    store.pause_count = 0;
    store.apps.clear();
    store.last_category = None;
    store.last_source.clear();
    store.last_url_domain = None;
    store.session_started_at = None;
    store.session_state = SessionState::WaitingToStart;
    store.manual_paused = true;
    store.idle = true;

    entry
}

/// Apply a click on the Start / Pause toggle button:
/// - `WaitingToStart` -> starts a brand-new session (`started_at = now_ts`, `Running`)
/// - `Running` -> pauses the current session without ending it (`Paused`, `pause_count += 1`)
/// - `Paused` -> resumes the same session without starting a new log entry (`Running`)
pub fn apply_start_or_pause(store: &mut FocusStore, now_ts: &str) -> SessionState {
    match store.session_state {
        SessionState::WaitingToStart => {
            store.session_state = SessionState::Running;
            store.session_started_at = Some(now_ts.to_string());
            store.last_active_at = Some(now_ts.to_string());
            store.pause_count = 0;
            store.manual_paused = false;
            store.idle = false;
        }
        SessionState::Running => {
            store.session_state = SessionState::Paused;
            store.pause_count = store.pause_count.saturating_add(1);
            store.manual_paused = true;
            store.idle = true;
        }
        SessionState::Paused => {
            store.session_state = SessionState::Running;
            if store.session_started_at.is_none() {
                store.session_started_at = Some(now_ts.to_string());
            }
            store.last_active_at = Some(now_ts.to_string());
            store.manual_paused = false;
            store.idle = false;
        }
    }
    store.session_state
}

pub fn format_session_text_entry(entry: &SessionLogEntry) -> String {
    let total = entry.total_secs.max(1);
    let pct = |v: u64| (v.saturating_mul(100) + total / 2) / total;
    let start_t = entry
        .started_at
        .split(' ')
        .nth(1)
        .unwrap_or(&entry.started_at);
    let end_t = entry.ended_at.split(' ').nth(1).unwrap_or(&entry.ended_at);
    let suffix = if entry.auto_closed { " (跨天自动归档)" } else { "" };

    let mut out = format!(
        "[{}] 第 {} 轮  {} -> {}{}\r\n工作 {} ({}%)  娱乐 {} ({}%)  其他 {} ({}%)  合计 {}  暂停 {} 次\r\n",
        entry.date,
        entry.session_index,
        start_t,
        end_t,
        suffix,
        format_hms(entry.work_secs),
        pct(entry.work_secs),
        format_hms(entry.entertainment_secs),
        pct(entry.entertainment_secs),
        format_hms(entry.other_secs),
        pct(entry.other_secs),
        format_hms(entry.total_secs),
        entry.pause_count,
    );

    if !entry.top_apps.is_empty() {
        let parts: Vec<String> = entry
            .top_apps
            .iter()
            .take(6)
            .map(|(k, secs)| {
                let (tag, name) = match k.split_once(':') {
                    Some(("work", n)) => ("工作", n),
                    Some(("entertainment", n)) => ("娱乐", n),
                    Some((_, n)) => ("其他", n),
                    None => ("其他", k.as_str()),
                };
                format!("[{tag}] {name} {}", format_hms(*secs))
            })
            .collect();
        out.push_str("主要分布: ");
        out.push_str(&parts.join(", "));
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out
}

fn append_session_log(jsonl_path: &Path, text_path: &Path, entry: &SessionLogEntry) {
    use std::io::Write;
    if let Some(parent) = jsonl_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(line) = serde_json::to_string(entry) {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(jsonl_path)
        {
            let _ = writeln!(f, "{line}");
        }
    }
    let formatted = format_session_text_entry(entry);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(text_path)
    {
        let _ = f.write_all(formatted.as_bytes());
    }
}

fn save_store(path: &Path, store: &FocusStore) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(store) {
        let _ = atomic_write(path, &bytes);
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    let _ = std::fs::remove_file(path);
    std::fs::rename(&tmp, path)
}

fn build_snapshot(
    store: &FocusStore,
    current_category: Option<FocusCategory>,
    paused_reason: Option<&'static str>,
    current_source: &str,
) -> FocusSnapshot {
    let mut top_items: Vec<(FocusCategory, String, u64)> = store
        .apps
        .iter()
        .filter_map(|(key, &secs)| {
            if secs == 0 {
                return None;
            }
            let (prefix, name) = key.split_once(':')?;
            let cat = match prefix {
                "work" => FocusCategory::Work,
                "entertainment" => FocusCategory::Entertainment,
                _ => FocusCategory::Other,
            };
            Some((cat, name.to_string(), secs))
        })
        .collect();
    top_items.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    top_items.truncate(8);

    FocusSnapshot {
        date: store.date.clone(),
        session_state: store.session_state,
        session_started_at: store.session_started_at.clone(),
        sessions_logged_today: store.sessions_logged_today,
        today_logged_work_secs: store.today_logged_work_secs,
        today_logged_entertainment_secs: store.today_logged_entertainment_secs,
        today_logged_other_secs: store.today_logged_other_secs,
        work_secs: store.work_secs,
        entertainment_secs: store.entertainment_secs,
        other_secs: store.other_secs,
        manual_paused: store.session_state != SessionState::Running,
        current_category,
        paused_reason,
        current_source: current_source.to_string(),
        top_items,
    }
}

struct SharedState {
    store: FocusStore,
    snapshot: FocusSnapshot,
    dirty: bool,
}

struct TrackerRuntime {
    shared: Arc<Mutex<SharedState>>,
    stop: Arc<AtomicBool>,
}

static RUNTIME: OnceLock<TrackerRuntime> = OnceLock::new();

struct BrowserUrlCache {
    hwnd: isize,
    title: String,
    domain: Option<String>,
    queried_at: Instant,
}

pub fn start() {
    let _ = RUNTIME.get_or_init(|| {
        let today = local_date_string();
        let data_file = store_path();
        let rules_file = rules_path();
        let initial_rules = load_or_create_rules(&rules_file);
        let initial_store = load_store(&data_file, &today);
        if !data_file.exists() {
            save_store(&data_file, &initial_store);
        }
        let init_pause_reason = match initial_store.session_state {
            SessionState::WaitingToStart => Some("待开始"),
            SessionState::Paused => Some("手动暂停"),
            SessionState::Running => None,
        };
        if !session_text_log_path().exists() {
            let _ = std::fs::write(session_text_log_path(), "");
        }
        let initial_snapshot = build_snapshot(&initial_store, None, init_pause_reason, "");

        let shared = Arc::new(Mutex::new(SharedState {
            store: initial_store,
            snapshot: initial_snapshot,
            dirty: false,
        }));
        let stop = Arc::new(AtomicBool::new(false));

        let thread_shared = Arc::clone(&shared);
        let thread_stop = Arc::clone(&stop);

        std::thread::spawn(move || {
            worker_loop(thread_shared, thread_stop, initial_rules, data_file, rules_file);
        });

        TrackerRuntime { shared, stop }
    });
}

pub fn snapshot() -> FocusSnapshot {
    start();
    let Some(rt) = RUNTIME.get() else {
        return FocusSnapshot::default();
    };
    let guard = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
    guard.snapshot.clone()
}

pub fn current_store_clone() -> FocusStore {
    start();
    let Some(rt) = RUNTIME.get() else {
        return FocusStore::default();
    };
    let guard = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
    guard.store.clone()
}

pub fn toggle_manual_pause() -> SessionState {
    start();
    let Some(rt) = RUNTIME.get() else {
        return SessionState::WaitingToStart;
    };
    let now_ts = local_timestamp_string();
    let mut guard = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
    let new_state = apply_start_or_pause(&mut guard.store, &now_ts);
    let (cat, reason) = match new_state {
        SessionState::WaitingToStart => (None, Some("待开始")),
        SessionState::Paused => (None, Some("手动暂停")),
        SessionState::Running => (guard.store.last_category, None),
    };
    let src = guard.store.last_source.clone();
    guard.snapshot = build_snapshot(&guard.store, cat, reason, &src);
    guard.dirty = false;
    save_store(&store_path(), &guard.store);
    new_state
}

pub fn reset_today() -> Option<SessionLogEntry> {
    start();
    let Some(rt) = RUNTIME.get() else { return None };
    let today = local_date_string();
    let now_ts = local_timestamp_string();
    let (entry, store_copy) = {
        let mut guard = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
        if guard.store.date.is_empty() {
            guard.store.date = today;
        }
        let entry = close_active_session(&mut guard.store, &now_ts, false);
        guard.snapshot = build_snapshot(&guard.store, None, Some("待开始"), "");
        guard.dirty = false;
        (entry, guard.store.clone())
    };
    if let Some(ref e) = entry {
        append_session_log(&session_jsonl_path(), &session_text_log_path(), e);
    }
    save_store(&store_path(), &store_copy);
    entry
}

pub fn flush_now() {
    let Some(rt) = RUNTIME.get() else { return };
    let mut guard = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
    save_store(&store_path(), &guard.store);
    guard.dirty = false;
}

pub fn shutdown() {
    if let Some(rt) = RUNTIME.get() {
        rt.stop.store(true, Ordering::Relaxed);
        flush_now();
    }
}

pub fn report_json() -> serde_json::Value {
    let snap = snapshot();
    let fg = query_foreground_window();
    let rules = load_or_create_rules(&rules_path());
    let idle_secs = get_idle_secs();
    let mut browser_domain = None;
    let mut classified = None;

    if let Some(ref info) = fg {
        let is_browser = rules
            .browser_processes
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&info.exe_name));
        if is_browser {
            unsafe {
                let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
                if let Ok(auto) =
                    CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                {
                    if let Some(raw_url) = read_chromium_omnibox_url(&auto, info.hwnd) {
                        browser_domain = extract_domain(&raw_url);
                    }
                }
                if com_ok {
                    CoUninitialize();
                }
            }
        }
        let (cat, label) = classify_window(
            &info.exe_name,
            &info.exe_path,
            &info.title,
            browser_domain.as_deref(),
            &rules,
        );
        classified = Some((cat, label));
    }

    serde_json::json!({
        "date": snap.date,
        "work_secs": snap.work_secs,
        "entertainment_secs": snap.entertainment_secs,
        "other_secs": snap.other_secs,
        "idle_secs": idle_secs,
        "foreground": fg.map(|f| serde_json::json!({
            "exe_name": f.exe_name,
            "exe_path": f.exe_path,
            "class_name": f.class_name,
            "title": f.title,
            "browser_domain": browser_domain,
        })),
        "classified": classified.map(|(c, l)| serde_json::json!({
            "category": c,
            "label": l,
        })),
        "store_path": store_path().display().to_string(),
        "rules_path": rules_path().display().to_string(),
    })
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

fn worker_loop(
    shared: Arc<Mutex<SharedState>>,
    stop: Arc<AtomicBool>,
    mut rules: FocusRules,
    data_file: PathBuf,
    rules_file: PathBuf,
) {
    let com_inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    let automation: Option<IUIAutomation> = unsafe {
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()
    };

    let mut last_tick = Instant::now();
    let mut last_save = Instant::now() - Duration::from_secs(SAVE_INTERVAL_SECS - 3);
    let mut last_rules_check = Instant::now();
    let mut last_rules_mtime = file_mtime(&rules_file);
    let mut url_cache: Option<BrowserUrlCache> = None;
    let mut pending_ms: u64 = 0;

    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_secs(1));
        if stop.load(Ordering::Relaxed) {
            break;
        }

        let now = Instant::now();
        let raw_ms = now.duration_since(last_tick).as_millis() as u64;
        last_tick = now;
        // Guard against sleep/hibernate jumps.
        let clamped_ms = raw_ms.min(MAX_TICK_SECS * 1000);
        pending_ms += clamped_ms;
        let delta_secs = pending_ms / 1000;
        pending_ms %= 1000;

        // Hot-reload rules file if edited.
        if now.duration_since(last_rules_check) >= Duration::from_secs(RULES_RELOAD_INTERVAL_SECS) {
            last_rules_check = now;
            let current_mtime = file_mtime(&rules_file);
            if current_mtime != last_rules_mtime {
                last_rules_mtime = current_mtime;
                if let Ok(raw) = std::fs::read_to_string(&rules_file) {
                    if let Ok(parsed) = serde_json::from_str::<FocusRules>(&raw) {
                        rules = parsed;
                    }
                }
            }
        }

        let today = local_date_string();
        let now_ts = local_timestamp_string();
        let session_state = {
            let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            guard.store.session_state
        };

        let (active_cat, paused_reason, source_label, resolved_domain) = match session_state {
            SessionState::WaitingToStart => (None, Some("待开始"), String::new(), None),
            SessionState::Paused => (None, Some("手动暂停"), String::new(), None),
            SessionState::Running => {
                let fg = query_foreground_window();
                let idle_secs = get_idle_secs();
                match fg {
                    None => (None, Some("锁屏"), String::new(), None),
                    Some(info) => {
                        let exe_lower = info.exe_name.to_ascii_lowercase();
                        if is_lock_or_system_idle_process(&exe_lower) {
                            (None, Some("锁屏"), info.exe_name, None)
                        } else {
                            let is_browser = rules
                                .browser_processes
                                .iter()
                                .any(|p| p.eq_ignore_ascii_case(&exe_lower));
                            let domain = if is_browser {
                                resolve_browser_domain(
                                    automation.as_ref(),
                                    info.hwnd,
                                    &info.title,
                                    &mut url_cache,
                                    now,
                                )
                            } else {
                                None
                            };
                            let (cat, label) = classify_window(
                                &info.exe_name,
                                &info.exe_path,
                                &info.title,
                                domain.as_deref(),
                                &rules,
                            );
                            let pause_threshold = match cat {
                                FocusCategory::Work => rules.work_idle_pause_secs,
                                FocusCategory::Entertainment => rules.entertainment_idle_pause_secs,
                                FocusCategory::Other => rules.other_idle_pause_secs,
                            };
                            if pause_threshold > 0 && idle_secs >= pause_threshold {
                                (None, Some("空闲"), label, domain)
                            } else {
                                (Some(cat), None, label, domain)
                            }
                        }
                    }
                }
            }
        };

        let (auto_closed_entry, should_save) = {
            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            let auto_entry = rollover_if_needed(&mut guard.store, &today, &now_ts);
            if guard.store.session_state == SessionState::Running {
                if let Some(cat) = active_cat {
                    if delta_secs > 0 {
                        match cat {
                            FocusCategory::Work => {
                                guard.store.work_secs =
                                    guard.store.work_secs.saturating_add(delta_secs);
                            }
                            FocusCategory::Entertainment => {
                                guard.store.entertainment_secs =
                                    guard.store.entertainment_secs.saturating_add(delta_secs);
                            }
                            FocusCategory::Other => {
                                guard.store.other_secs =
                                    guard.store.other_secs.saturating_add(delta_secs);
                            }
                        }
                        let app_key = format!("{}:{source_label}", cat.key_prefix());
                        *guard.store.apps.entry(app_key).or_insert(0) += delta_secs;
                        guard.store.last_active_at = Some(now_ts.clone());
                        guard.dirty = true;
                    }
                }
            }
            if guard.store.last_category != active_cat
                || guard.store.last_source != source_label
                || guard.store.last_url_domain != resolved_domain
                || guard.store.idle != paused_reason.is_some()
                || auto_entry.is_some()
            {
                guard.dirty = true;
            }
            guard.store.last_category = active_cat;
            guard.store.last_source = source_label.clone();
            guard.store.last_url_domain = resolved_domain;
            guard.store.idle = paused_reason.is_some();
            guard.snapshot = build_snapshot(
                &guard.store,
                active_cat,
                paused_reason,
                &source_label,
            );
            let do_save = auto_entry.is_some()
                || (guard.dirty
                    && now.duration_since(last_save) >= Duration::from_secs(SAVE_INTERVAL_SECS));
            (auto_entry, do_save)
        };

        if let Some(entry) = auto_closed_entry {
            append_session_log(&session_jsonl_path(), &session_text_log_path(), &entry);
        }

        if should_save {
            let clone_to_save = {
                let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                guard.dirty = false;
                guard.store.clone()
            };
            save_store(&data_file, &clone_to_save);
            last_save = now;
        }
    }

    if com_inited {
        unsafe {
            CoUninitialize();
        }
    }
}

fn resolve_browser_domain(
    automation: Option<&IUIAutomation>,
    hwnd: HWND,
    title: &str,
    cache: &mut Option<BrowserUrlCache>,
    now: Instant,
) -> Option<String> {
    let hwnd_key = hwnd.0 as isize;
    if let Some(ref entry) = cache {
        if entry.hwnd == hwnd_key
            && entry.title == title
            && now.duration_since(entry.queried_at) < Duration::from_secs(UIA_REQUERY_SAME_TITLE_SECS)
        {
            return entry.domain.clone();
        }
    }

    let queried = automation
        .and_then(|auto| read_chromium_omnibox_url(auto, hwnd))
        .and_then(|raw| extract_domain(&raw));

    // When a video goes fullscreen, Chrome hides the omnibox. Keep the previous
    // domain if the same window & title previously resolved cleanly.
    let effective = match queried {
        Some(dom) => Some(dom),
        None => cache.as_ref().and_then(|entry| {
            if entry.hwnd == hwnd_key && entry.title == title {
                entry.domain.clone()
            } else {
                None
            }
        }),
    };

    *cache = Some(BrowserUrlCache {
        hwnd: hwnd_key,
        title: title.to_string(),
        domain: effective.clone(),
        queried_at: now,
    });
    effective
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_domains_from_full_and_schemeless_omnibox_urls() {
        assert_eq!(
            extract_domain("https://www.bilibili.com/video/BV1xx411c7mD/?spm=1"),
            Some("www.bilibili.com".to_string())
        );
        assert_eq!(
            extract_domain("live.bilibili.com/12345"),
            Some("live.bilibili.com".to_string())
        );
        assert_eq!(
            extract_domain("https://www.douyin.com/discover"),
            Some("www.douyin.com".to_string())
        );
        assert_eq!(
            extract_domain("douyin.com/video/123"),
            Some("douyin.com".to_string())
        );
        assert_eq!(
            extract_domain("http://localhost:8080/dashboard"),
            Some("localhost".to_string())
        );
        assert_eq!(
            extract_domain("chrome://settings/"),
            Some("chrome:".to_string())
        );
        assert_eq!(extract_domain("rust ui automation tutorial"), None);
    }

    #[test]
    fn classifies_bilibili_and_douyin_as_entertainment_and_other_chrome_as_work() {
        let rules = FocusRules::default();

        let (c1, l1) = classify_window(
            "chrome.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "某视频 - 哔哩哔哩_bilibili - Google Chrome",
            Some("www.bilibili.com"),
            &rules,
        );
        assert_eq!(c1, FocusCategory::Entertainment);
        assert_eq!(l1, "bilibili.com");

        let (c2, l2) = classify_window(
            "chrome.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "直播 - Google Chrome",
            Some("live.bilibili.com"),
            &rules,
        );
        assert_eq!(c2, FocusCategory::Entertainment);
        assert_eq!(l2, "live.bilibili.com");

        let (c3, l3) = classify_window(
            "chrome.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "抖音-记录美好生活 - Google Chrome",
            Some("www.douyin.com"),
            &rules,
        );
        assert_eq!(c3, FocusCategory::Entertainment);
        assert_eq!(l3, "douyin.com");

        // Fullscreen fallback when omnibox is hidden
        let (c4, l4) = classify_window(
            "chrome.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "高数强化课_哔哩哔哩_bilibili - Google Chrome",
            None,
            &rules,
        );
        assert_eq!(c4, FocusCategory::Entertainment);
        assert_eq!(l4, "bilibili.com");

        // Other Chrome sites -> Work
        let (c5, l5) = classify_window(
            "chrome.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "nano-vllm - GitHub - Google Chrome",
            Some("github.com"),
            &rules,
        );
        assert_eq!(c5, FocusCategory::Work);
        assert_eq!(l5, "github.com");
    }

    #[test]
    fn classifies_agy_codex_docs_coding_as_work_and_misc_as_other() {
        let rules = FocusRules::default();

        let (c1, l1) = classify_window(
            "Antigravity.exe",
            r"C:\Users\chn\AppData\Local\Programs\antigravity\Antigravity.exe",
            "Antigravity",
            None,
            &rules,
        );
        assert_eq!(c1, FocusCategory::Work);
        assert_eq!(l1, "Antigravity");

        let (c2, l2) = classify_window(
            "ChatGPT.exe",
            r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1209.4107.0_x64__2p2nqsd0c76g0\app\ChatGPT.exe",
            "Codex",
            None,
            &rules,
        );
        assert_eq!(c2, FocusCategory::Work);
        assert_eq!(l2, "Codex");

        let (c3, _) = classify_window("WINWORD.EXE", r"C:\Office\WINWORD.EXE", "论文.docx", None, &rules);
        assert_eq!(c3, FocusCategory::Work);

        let (c4, _) = classify_window("Code.exe", r"C:\VSCode\Code.exe", "main.rs", None, &rules);
        assert_eq!(c4, FocusCategory::Work);

        let (c5, _) = classify_window("WeChat.exe", r"C:\WeChat\WeChat.exe", "微信", None, &rules);
        assert_eq!(c5, FocusCategory::Work);

        let (c5b, _) = classify_window("Weixin.exe", r"C:\Weixin\Weixin.exe", "微信", None, &rules);
        assert_eq!(c5b, FocusCategory::Work);

        let (c5c, _) = classify_window("cloudmusic.exe", r"C:\Netease\cloudmusic.exe", "网易云音乐", None, &rules);
        assert_eq!(c5c, FocusCategory::Entertainment);

        let (c5d, _) = classify_window("foobar_random.exe", r"C:\Misc\foobar_random.exe", "Misc", None, &rules);
        assert_eq!(c5d, FocusCategory::Other);

        let (c6, _) = classify_window("explorer.exe", r"C:\Windows\explorer.exe", "下载", None, &rules);
        assert_eq!(c6, FocusCategory::Work);

        let (c7, _) = classify_window("桌面", r"C:\Windows\explorer.exe", "", None, &rules);
        assert_eq!(c7, FocusCategory::Work);

        let (c8, _) = classify_window(
            "SnippingTool.exe",
            r"C:\Program Files\WindowsApps\Microsoft.ScreenSketch\SnippingTool\SnippingTool.exe",
            "截图工具",
            None,
            &rules,
        );
        assert_eq!(c8, FocusCategory::Work);
    }

    #[test]
    fn formats_compact_durations_and_rolls_over_daily_history() {
        assert_eq!(format_compact_duration(0), "0m");
        assert_eq!(format_compact_duration(42), "42s");
        assert_eq!(format_compact_duration(60), "1m");
        assert_eq!(format_compact_duration(3665), "1h 01m");

        let mut store = FocusStore {
            date: "2026-12-12".to_string(),
            session_state: SessionState::Running,
            session_started_at: Some("2026-12-12 09:00:00".to_string()),
            last_active_at: Some("2026-12-12 12:30:00".to_string()),
            work_secs: 7200,
            entertainment_secs: 1800,
            other_secs: 600,
            ..Default::default()
        };
        let auto_entry = rollover_if_needed(&mut store, "2026-12-13", "2026-12-13 08:00:00");
        assert!(auto_entry.is_some());
        assert_eq!(auto_entry.unwrap().ended_at, "2026-12-12 12:30:00");
        assert_eq!(store.date, "2026-12-13");
        assert_eq!(store.session_state, SessionState::WaitingToStart);
        assert_eq!(store.work_secs, 0);
        assert_eq!(store.history.len(), 1);
        assert_eq!(store.history[0].date, "2026-12-12");
        assert_eq!(store.history[0].work_secs, 7200);
    }

    #[test]
    fn session_lifecycle_only_starts_after_reset_and_ignores_mid_session_pauses() {
        let mut store = FocusStore {
            date: "2026-12-13".to_string(),
            session_state: SessionState::WaitingToStart,
            manual_paused: true,
            ..Default::default()
        };

        // Reset while already WaitingToStart emits no empty log entry.
        assert!(close_active_session(&mut store, "2026-12-13 09:00:00", false).is_none());

        // Start button after reset begins session #1.
        assert_eq!(
            apply_start_or_pause(&mut store, "2026-12-13 09:10:00"),
            SessionState::Running
        );
        assert_eq!(store.session_started_at.as_deref(), Some("2026-12-13 09:10:00"));
        store.work_secs = 1800;

        // Pause and resume mid-session keep the exact same session_started_at and do not log.
        assert_eq!(
            apply_start_or_pause(&mut store, "2026-12-13 09:40:00"),
            SessionState::Paused
        );
        assert_eq!(store.pause_count, 1);
        assert_eq!(
            apply_start_or_pause(&mut store, "2026-12-13 09:50:00"),
            SessionState::Running
        );
        assert_eq!(store.session_started_at.as_deref(), Some("2026-12-13 09:10:00"));
        store.entertainment_secs = 300;

        // Clicking Reset closes session #1, logs it, resets clocks, and enters WaitingToStart.
        let logged = close_active_session(&mut store, "2026-12-13 10:30:00", false).unwrap();
        assert_eq!(logged.session_index, 1);
        assert_eq!(logged.started_at, "2026-12-13 09:10:00");
        assert_eq!(logged.ended_at, "2026-12-13 10:30:00");
        assert_eq!(logged.work_secs, 1800);
        assert_eq!(logged.entertainment_secs, 300);
        assert_eq!(logged.pause_count, 1);
        assert_eq!(store.session_state, SessionState::WaitingToStart);
        assert_eq!(store.work_secs, 0);
        assert_eq!(store.sessions_logged_today, 1);
        assert_eq!(store.today_logged_work_secs, 1800);

        // Clicking Start again opens session #2 with a fresh timestamp.
        assert_eq!(
            apply_start_or_pause(&mut store, "2026-12-13 14:00:00"),
            SessionState::Running
        );
        assert_eq!(store.session_started_at.as_deref(), Some("2026-12-13 14:00:00"));
        assert_eq!(store.pause_count, 0);
    }

    #[test]
    fn rejects_hidden_tray_windows_and_taskbar_chrome_while_keeping_real_apps_and_folders() {
        let vscreen = [0, 0, 2560, 1440];
        let normal_props = WindowVisibilityProps {
            visible: true,
            minimized: false,
            cloaked: false,
            fully_transparent: false,
            ex_style: 0,
            rect: [200, 120, 1400, 960],
            virtual_screen: vscreen,
        };

        // Visible Weixin chat window counts as active when actually on screen.
        assert!(is_attention_window_eligible(
            "weixin.exe",
            "Qt51514QWindowIcon",
            "微信",
            normal_props,
            false
        ));

        // Closing Weixin UI hides or minimizes or moves it off-screen -> must fall through.
        let hidden_props = WindowVisibilityProps {
            visible: false,
            ..normal_props
        };
        assert!(!is_attention_window_eligible(
            "weixin.exe",
            "Qt51514QWindowIcon",
            "微信",
            hidden_props,
            false
        ));
        let offscreen_props = WindowVisibilityProps {
            rect: [-32000, -32000, -31000, -31200],
            ..normal_props
        };
        assert!(!is_attention_window_eligible(
            "weixin.exe",
            "Qt51514QWindowIcon",
            "微信",
            offscreen_props,
            false
        ));
        let cloaked_props = WindowVisibilityProps {
            cloaked: true,
            ..normal_props
        };
        assert!(!is_attention_window_eligible(
            "applicationframehost.exe",
            "ApplicationFrameWindow",
            "设置",
            cloaked_props,
            true
        ));

        // Taskbar / Desktop / ShellHost must fall through to the visible app underneath.
        assert!(!is_attention_window_eligible(
            "explorer.exe",
            "Shell_TrayWnd",
            "",
            normal_props,
            false
        ));
        assert!(!is_attention_window_eligible(
            "explorer.exe",
            "WorkerW",
            "",
            normal_props,
            false
        ));
        assert!(!is_attention_window_eligible(
            "shellhost.exe",
            "Windows.UI.Core.CoreWindow",
            "",
            normal_props,
            false
        ));

        // Real File Explorer folder window (CabinetWClass) must still count as active!
        assert!(is_attention_window_eligible(
            "explorer.exe",
            "CabinetWClass",
            "下载",
            normal_props,
            false
        ));

        // Tool overlays (e.g. floating ball / widget) are skipped on Z-order fallback.
        let tool_props = WindowVisibilityProps {
            ex_style: WS_EX_TOOLWINDOW.0,
            ..normal_props
        };
        assert!(!is_attention_window_eligible(
            "cloudmusic.exe",
            "DesktopLyrics",
            "桌面歌词",
            tool_props,
            true
        ));
    }
}
