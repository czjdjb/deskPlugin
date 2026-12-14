//! Right-side taskbar companion window displaying daily Work / Entertainment /
//! Other focus clocks (`00:00:00`), interactive Start/Pause and Reset buttons,
//! ClearType rendering, hover breakdown tooltip, and a right-click menu.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWCP_DONOTROUND, DWMWA_EXTENDED_FRAME_BOUNDS,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateRectRgn,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, EnumDisplayMonitors, FillRect,
    GetDC, GetMonitorInfoW, GetTextExtentPoint32W, MonitorFromWindow, ReleaseDC, RoundRect,
    SelectObject, SetBkMode, SetTextColor, SetWindowRgn, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE,
    FIXED_PITCH, FW_BOLD, HBRUSH, HDC, HFONT, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    OUT_TT_PRECIS, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, NMHDR, TTF_SUBCLASS,
    TTM_ADDTOOLW, TTM_DELTOOLW, TTM_GETCURRENTTOOLW, TTM_SETMAXTIPWIDTH, TTM_UPDATETIPTEXTW,
    TTN_SHOW, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallNextHookEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, EnumWindows, FindWindowExW, GetClientRect, GetCursorPos, GetParent,
    GetWindowLongW, GetWindowRect, GetWindowTextW, IsWindow, IsWindowVisible, LoadCursorW,
    MessageBoxW, PostMessageW, RegisterClassExW, SendMessageW, SetCursor, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowLongW, SetWindowPos, SetWindowsHookExW, ShowWindow,
    TrackPopupMenu, UnhookWindowsHookEx, UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW,
    CW_USEDEFAULT, GWL_EXSTYLE, HCBT_ACTIVATE, HHOOK, HMENU, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    IDYES, LWA_ALPHA, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
    MF_SEPARATOR, MF_STRING, MONITORINFOF_PRIMARY, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_HIDE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, ULW_ALPHA, WH_CBT, WINDOW_STYLE, WM_CLOSE, WM_CONTEXTMENU, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_NOTIFY, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;

const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

use crate::focus_dashboard;
use crate::focus_summary;
use crate::focus_tracker::{self, FocusCategory, FocusSnapshot, SessionState};
use crate::native_interop;
use crate::taskbar_layout::{self, Controls};

pub const PANEL_CLASS: &str = "CodexFocusTime";
const PANEL_WIDTH_DIP: i32 = 950;
const PANEL_HEIGHT_DIP: i32 = 48;
const LEFT_PAD_DIP: i32 = 10;
const ITEM_GAP_DIP: i32 = 12;
const TEXT_BUTTON_W_DIP: i32 = 100;
const ICON_BUTTON_W_DIP: i32 = 46;
const BUTTON_H_DIP: i32 = 44;
const BUTTON_GAP_DIP: i32 = 6;
const SYS_CLOCK_GAP_DIP: i32 = 10;
const SYS_CLOCK_W_DIP: i32 = 124;
const RIGHT_PAD_DIP: i32 = 6;
const GAP_DIP: i32 = 10;
const LABEL_FONT_DIP: i32 = 19;
const CLOCK_FONT_DIP: i32 = 22;
const BUTTON_FONT_DIP: i32 = 19;
const SYS_TIME_FONT_DIP: i32 = 25;
const SYS_DATE_FONT_DIP: i32 = 13;

const CMD_TOGGLE_PAUSE: usize = 4100;
const CMD_OPEN_RULES: usize = 4101;
const CMD_OPEN_DATA: usize = 4102;
const CMD_RESET_TODAY: usize = 4103;
const CMD_OPEN_LOG: usize = 4104;
const CMD_OPEN_DASHBOARD: usize = 4105;
const CMD_OPEN_SUMMARY: usize = 4106;

const TOOL_INFO_SIZE: u32 = std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoverTarget {
    None,
    TogglePause,
    Reset,
    Dashboard,
}

#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub struct PanelStyle {
    pub is_dark: bool,
    pub high_contrast: bool,
    pub bg_colorref: u32,
    pub text_colorref: u32,
    pub muted_colorref: u32,
    pub font_px: i32,
    pub row_height_px: i32,
    pub chinese: bool,
    pub dpi: u32,
}

struct PanelState {
    hwnd: isize,
    taskbar_hwnd: isize,
    embedded: bool,
    visible: bool,
    tooltip_hwnd: isize,
    tooltip_geom_key: String,
    tooltip_raw_texts: Vec<String>,
    tooltip_texts: Vec<Vec<u16>>,
    tooltip_count: usize,
    last_render_key: String,
    last_style: Option<PanelStyle>,
    last_rect: Option<[i32; 4]>,
    hover: HoverTarget,
    tracking_leave: bool,
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            hwnd: 0,
            taskbar_hwnd: 0,
            embedded: false,
            visible: false,
            tooltip_hwnd: 0,
            tooltip_geom_key: String::new(),
            tooltip_raw_texts: Vec::new(),
            tooltip_texts: Vec::new(),
            tooltip_count: 0,
            last_render_key: String::new(),
            last_style: None,
            last_rect: None,
            hover: HoverTarget::None,
            tracking_leave: false,
        }
    }
}

static STATE: Mutex<PanelState> = Mutex::new(PanelState {
    hwnd: 0,
    taskbar_hwnd: 0,
    embedded: false,
    visible: false,
    tooltip_hwnd: 0,
    tooltip_geom_key: String::new(),
    tooltip_raw_texts: Vec::new(),
    tooltip_texts: Vec::new(),
    tooltip_count: 0,
    last_render_key: String::new(),
    last_style: None,
    last_rect: None,
    hover: HoverTarget::None,
    tracking_leave: false,
});

fn sc_dpi(px: i32, dpi: u32) -> i32 {
    let scale = (dpi.max(96) as f64) / 96.0;
    ((px as f64) * scale).round() as i32
}

fn sys_clock_rect(width: i32, height: i32, dpi: u32) -> RECT {
    let clk_w = sc_dpi(SYS_CLOCK_W_DIP, dpi);
    let right_pad = sc_dpi(RIGHT_PAD_DIP, dpi);
    let right = (width - right_pad).max(0);
    let left = (right - clk_w).max(0);
    RECT {
        left,
        top: 0,
        right,
        bottom: height,
    }
}

fn button_rects(width: i32, height: i32, dpi: u32) -> (RECT, RECT, RECT) {
    let text_w = sc_dpi(TEXT_BUTTON_W_DIP, dpi);
    let icon_w = sc_dpi(ICON_BUTTON_W_DIP, dpi);
    let btn_h = sc_dpi(BUTTON_H_DIP, dpi).min((height - sc_dpi(2, dpi)).max(24));
    let top = (height - btn_h) / 2;
    let gap = sc_dpi(BUTTON_GAP_DIP, dpi);
    let clk_rc = sys_clock_rect(width, height, dpi);
    let clk_gap = sc_dpi(SYS_CLOCK_GAP_DIP, dpi);
    let x3 = (clk_rc.left - clk_gap - icon_w).max(0);
    let x2 = (x3 - gap - text_w).max(0);
    let x1 = (x2 - gap - text_w).max(0);
    (
        RECT {
            left: x1,
            top,
            right: x1 + text_w,
            bottom: top + btn_h,
        },
        RECT {
            left: x2,
            top,
            right: x2 + text_w,
            bottom: top + btn_h,
        },
        RECT {
            left: x3,
            top,
            right: x3 + icon_w,
            bottom: top + btn_h,
        },
    )
}

fn local_clock_strings(chinese: bool) -> (String, String, String) {
    let st = unsafe { GetLocalTime() };
    let time_str = format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond);
    let wd_zh = match st.wDayOfWeek {
        0 => "周日",
        1 => "周一",
        2 => "周二",
        3 => "周三",
        4 => "周四",
        5 => "周五",
        _ => "周六",
    };
    let wd_en = match st.wDayOfWeek {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        _ => "Sat",
    };
    let date_short = if chinese {
        format!("{:02}/{:02} {wd_zh}", st.wMonth, st.wDay)
    } else {
        format!("{:02}/{:02} {wd_en}", st.wMonth, st.wDay)
    };
    let full_date_tip = if chinese {
        format!(
            "大号实时系统时钟 ({:04}年{:02}月{:02}日 {wd_zh})",
            st.wYear, st.wMonth, st.wDay
        )
    } else {
        format!(
            "System Clock ({:04}-{:02}-{:02} {wd_en})",
            st.wYear, st.wMonth, st.wDay
        )
    };
    (time_str, date_short, full_date_tip)
}

fn rect_contains(rc: RECT, x: i32, y: i32) -> bool {
    x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
}

fn hit_test_button(x: i32, y: i32, width: i32, height: i32, dpi: u32) -> HoverTarget {
    let (toggle_rc, reset_rc, dash_rc) = button_rects(width, height, dpi);
    if rect_contains(toggle_rc, x, y) {
        HoverTarget::TogglePause
    } else if rect_contains(reset_rc, x, y) {
        HoverTarget::Reset
    } else if rect_contains(dash_rc, x, y) {
        HoverTarget::Dashboard
    } else {
        HoverTarget::None
    }
}

/// Compute screen X for the right-side focus panel inside the free space between
/// centered taskbar icons (`controls.right`) and the system tray/clock (`tray_left`).
pub fn compute_right_slot_x(
    controls: Controls,
    tray_left: i32,
    left_panel_rect: Option<RECT>,
    panel_width: i32,
    gap: i32,
) -> Option<i32> {
    let mut slot_left = controls.right + gap;
    if let Some(lp) = left_panel_rect {
        if lp.right > controls.right {
            slot_left = slot_left.max(lp.right + gap);
        }
    }
    let slot_right = tray_left.min(controls.tray_left) - gap;
    if slot_right - slot_left < panel_width {
        return None;
    }
    Some(slot_right - panel_width)
}

pub fn init_and_attach(taskbar_hwnd: Option<HWND>, dpi: u32) {
    focus_tracker::start();
    unsafe {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.hwnd == 0 || !IsWindow(HWND(state.hwnd as *mut _)).as_bool() {
            if let Some(hwnd) = create_panel_window(dpi) {
                state.hwnd = hwnd.0 as isize;
                state.taskbar_hwnd = 0;
                state.embedded = false;
                state.last_render_key.clear();
            } else {
                return;
            }
        }
        let hwnd = HWND(state.hwnd as *mut _);
        drop(state);

        if let Some(tb) = taskbar_hwnd {
            ensure_attached(hwnd, tb);
        }
    }
}

fn ensure_attached(hwnd: HWND, taskbar_hwnd: HWND) {
    let needs_attach = {
        let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let parent_mismatch = unsafe {
            GetParent(hwnd).ok() != Some(taskbar_hwnd)
                || GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_LAYERED.0 as i32 == 0
        };
        !state.embedded || state.taskbar_hwnd != taskbar_hwnd.0 as isize || parent_mismatch
    };

    if needs_attach {
        native_interop::embed_in_taskbar(hwnd, taskbar_hwnd);
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        state.taskbar_hwnd = taskbar_hwnd.0 as isize;
        state.embedded = true;
        state.last_render_key.clear();
    }
}

/// Reposition the right-side focus panel on the same taskbar as the main panel
/// and redraw if data, style, hover, or geometry changed.
pub fn sync_and_render(
    taskbar_hwnd: Option<HWND>,
    taskbar_rect: Option<RECT>,
    tray_left: i32,
    left_panel_rect: Option<RECT>,
    widget_visible: bool,
    style: PanelStyle,
) {
    focus_tracker::start();
    init_and_attach(taskbar_hwnd, style.dpi);

    let hwnd = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        state.last_style = Some(style);
        if state.hwnd == 0 {
            return;
        }
        HWND(state.hwnd as *mut _)
    };

    let (Some(tb_hwnd), Some(tb_rect)) = (taskbar_hwnd, taskbar_rect) else {
        hide_panel(hwnd);
        return;
    };

    if !widget_visible {
        hide_panel(hwnd);
        return;
    }

    ensure_attached(hwnd, tb_hwnd);

    let Some(controls) = taskbar_layout::cached_controls(tb_hwnd, tb_rect) else {
        hide_panel(hwnd);
        return;
    };

    let dpi = style.dpi.max(96);
    let panel_width = sc_dpi(PANEL_WIDTH_DIP, dpi);
    let tb_height = (tb_rect.bottom - tb_rect.top).max(1);
    let panel_height = sc_dpi(PANEL_HEIGHT_DIP, dpi).min(tb_height);
    let gap = sc_dpi(GAP_DIP, dpi);

    let Some(screen_x) = compute_right_slot_x(controls, tray_left, left_panel_rect, panel_width, gap)
    else {
        let was_visible = STATE.lock().unwrap_or_else(|e| e.into_inner()).visible;
        if was_visible {
            crate::diagnose::log(format!(
                "focus_panel hidden: right slot too narrow controls_right={} tray_left={} need_w={panel_width}",
                controls.right,
                tray_left.min(controls.tray_left)
            ));
        }
        hide_panel(hwnd);
        return;
    };

    let rel_x = screen_x - tb_rect.left;
    let rel_y = (tb_height - panel_height).max(0);
    let target_rect = [rel_x, rel_y, panel_width, panel_height];

    let rect_changed = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let changed = state.last_rect != Some(target_rect);
        state.last_rect = Some(target_rect);
        state.visible = true;
        changed
    };

    if rect_changed {
        native_interop::move_window(hwnd, rel_x, rel_y, panel_width, panel_height);
        crate::diagnose::log(format!(
            "focus_panel positioned rel_x={rel_x} rel_y={rel_y} w={panel_width} h={panel_height} controls_right={} tray_left={}",
            controls.right,
            tray_left.min(controls.tray_left)
        ));
    }

    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }

    let snap = focus_tracker::snapshot();
    sync_tooltips(hwnd, panel_width, panel_height, &snap, style);
    render_panel(hwnd, panel_width, panel_height, &snap, style, rect_changed);
}

fn hide_panel(hwnd: HWND) {
    unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.visible = false;
    state.last_rect = None;
    state.hover = HoverTarget::None;
}

pub fn destroy() {
    focus_tracker::shutdown();
    let (hwnd, tip) = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let h = state.hwnd;
        let t = state.tooltip_hwnd;
        *state = PanelState::default();
        (h, t)
    };
    unsafe {
        if tip != 0 {
            let _ = DestroyWindow(HWND(tip as *mut _));
        }
        if hwnd != 0 && IsWindow(HWND(hwnd as *mut _)).as_bool() {
            let _ = DestroyWindow(HWND(hwnd as *mut _));
        }
    }
}

unsafe fn create_panel_window(dpi: u32) -> Option<HWND> {
    let class_name = native_interop::wide_str(PANEL_CLASS);
    let hinstance = GetModuleHandleW(PCWSTR::null()).ok()?;

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(focus_wnd_proc),
        hInstance: HINSTANCE(hinstance.0),
        hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
        hbrBackground: HBRUSH(std::ptr::null_mut()),
        lpszClassName: PCWSTR::from_raw(class_name.as_ptr()),
        ..Default::default()
    };
    let _ = RegisterClassExW(&wc);

    let title = native_interop::wide_str("Focus Time");
    CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
        PCWSTR::from_raw(class_name.as_ptr()),
        PCWSTR::from_raw(title.as_ptr()),
        WS_POPUP,
        0,
        0,
        sc_dpi(PANEL_WIDTH_DIP, dpi),
        sc_dpi(PANEL_HEIGHT_DIP, dpi),
        HWND::default(),
        HMENU::default(),
        hinstance,
        None,
    )
    .ok()
}

fn repaint_now(hwnd: HWND, force: bool) {
    let style = STATE.lock().unwrap_or_else(|e| e.into_inner()).last_style;
    let Some(style) = style else { return };
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w <= 0 || h <= 0 {
        return;
    }
    let snap = focus_tracker::snapshot();
    sync_tooltips(hwnd, w, h, &snap, style);
    render_panel(hwnd, w, h, &snap, style, force);
}

unsafe extern "system" fn focus_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NOTIFY => {
            if let Some(res) = on_tooltip_notify(hwnd, lparam) {
                return res;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            let (dpi, need_track, changed) = {
                let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
                let dpi = state.last_style.map(|s| s.dpi).unwrap_or(96);
                let new_hover = hit_test_button(x, y, w, h, dpi);
                let changed = state.hover != new_hover;
                state.hover = new_hover;
                let need_track = !state.tracking_leave;
                state.tracking_leave = true;
                (dpi, need_track, changed)
            };
            let _ = dpi;
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            if changed {
                repaint_now(hwnd, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            let changed = {
                let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
                state.tracking_leave = false;
                let changed = state.hover != HoverTarget::None;
                state.hover = HoverTarget::None;
                changed
            };
            if changed {
                repaint_now(hwnd, false);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(hwnd, &mut pt);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let dpi = STATE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .last_style
                .map(|s| s.dpi)
                .unwrap_or(96);
            if hit_test_button(pt.x, pt.y, rc.right - rc.left, rc.bottom - rc.top, dpi)
                != HoverTarget::None
            {
                let hand = LoadCursorW(HINSTANCE::default(), IDC_HAND).unwrap_or_default();
                SetCursor(hand);
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let dpi = STATE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .last_style
                .map(|s| s.dpi)
                .unwrap_or(96);
            match hit_test_button(x, y, rc.right - rc.left, rc.bottom - rc.top, dpi) {
                HoverTarget::TogglePause => {
                    let new_state = focus_tracker::toggle_manual_pause();
                    crate::diagnose::log(format!("focus_panel toggle_pause state={new_state:?}"));
                    repaint_now(hwnd, true);
                }
                HoverTarget::Reset => {
                    confirm_and_finish_session(hwnd);
                }
                HoverTarget::Dashboard => {
                    open_weekly_dashboard();
                }
                HoverTarget::None => {}
            }
            LRESULT(0)
        }
        WM_RBUTTONUP | WM_CONTEXTMENU => {
            show_context_menu(hwnd);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let chinese = STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .last_style
        .map(|s| s.chinese)
        .unwrap_or(true);
    let session_state = focus_tracker::snapshot().session_state;

    let (lbl_toggle, lbl_summary, lbl_dash, lbl_log, lbl_rules, lbl_data, lbl_reset) = if chinese {
        (
            match session_state {
                SessionState::WaitingToStart => "开始上班 (开启新一轮计时)",
                SessionState::Paused => "开始上班 (恢复当前轮次)",
                SessionState::Running => "开始吃饭 (暂停当前轮次)",
            },
            "查看今日通关结算 (弹窗)",
            "打开按周聚焦统计图表 (网页)",
            "查看轮次日志 (focus-log.txt)",
            "编辑聚焦规则 (focus-rules.json)",
            "查看状态快照 (focus-time.json)",
            "立即下班 (结束本轮并弹出今日总结)",
        )
    } else {
        (
            match session_state {
                SessionState::WaitingToStart => "Start New Session",
                SessionState::Paused => "Resume Session",
                SessionState::Running => "Pause Session",
            },
            "Open Today's Stage Clear Summary",
            "Open Weekly Focus Chart (Web)",
            "Open Session Log (focus-log.txt)",
            "Edit Focus Rules (focus-rules.json)",
            "Open Focus State (focus-time.json)",
            "Finish Session & Show Summary",
        )
    };

    let w_toggle = native_interop::wide_str(lbl_toggle);
    let w_summary = native_interop::wide_str(lbl_summary);
    let w_dash = native_interop::wide_str(lbl_dash);
    let w_log = native_interop::wide_str(lbl_log);
    let w_rules = native_interop::wide_str(lbl_rules);
    let w_data = native_interop::wide_str(lbl_data);
    let w_reset = native_interop::wide_str(lbl_reset);
    let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_PAUSE, PCWSTR::from_raw(w_toggle.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_RESET_TODAY, PCWSTR::from_raw(w_reset.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_SUMMARY, PCWSTR::from_raw(w_summary.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_DASHBOARD, PCWSTR::from_raw(w_dash.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_LOG, PCWSTR::from_raw(w_log.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_RULES, PCWSTR::from_raw(w_rules.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_DATA, PCWSTR::from_raw(w_data.as_ptr()));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let cmd = {
        let _modal = crate::window::enter_modal_ui_guard();
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        )
        .0 as usize
    };
    let _ = DestroyMenu(menu);

    match cmd {
        CMD_TOGGLE_PAUSE => {
            focus_tracker::toggle_manual_pause();
            repaint_now(hwnd, true);
        }
        CMD_OPEN_SUMMARY => {
            open_victory_popup(None);
        }
        CMD_OPEN_DASHBOARD => {
            open_weekly_dashboard();
        }
        CMD_OPEN_LOG => {
            let path = focus_tracker::session_text_log_path();
            if !path.exists() {
                let _ = std::fs::write(&path, "");
            }
            open_file_in_shell(&path);
        }
        CMD_OPEN_RULES => {
            let path = focus_tracker::rules_path();
            open_file_in_shell(&path);
        }
        CMD_OPEN_DATA => {
            focus_tracker::flush_now();
            let path = focus_tracker::store_path();
            open_file_in_shell(&path);
        }
        CMD_RESET_TODAY => {
            confirm_and_finish_session(hwnd);
        }
        _ => {}
    }
}

static CONFIRMING_RESET: AtomicBool = AtomicBool::new(false);

thread_local! {
    static CBT_MSG_HOOK: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    static CBT_TARGET_WORK: std::cell::Cell<Option<RECT>> = const { std::cell::Cell::new(None) };
}

unsafe extern "system" fn center_msgbox_cbt_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw_hook = CBT_MSG_HOOK.with(|c| c.get());
    let hook = HHOOK(raw_hook as *mut _);
    if code == HCBT_ACTIVATE as i32 {
        let dlg = HWND(wparam.0 as *mut _);
        if let Some(work) = CBT_TARGET_WORK.with(|c| c.get()) {
            let mut rc = RECT::default();
            if GetWindowRect(dlg, &mut rc).is_ok() {
                let w = rc.right - rc.left;
                let h = rc.bottom - rc.top;
                let x = work.left + ((work.right - work.left) - w) / 2;
                let y = work.top + ((work.bottom - work.top) - h) / 2;
                let _ = SetWindowPos(dlg, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        if raw_hook != 0 {
            let _ = UnhookWindowsHookEx(hook);
            CBT_MSG_HOOK.with(|c| c.set(0));
        }
        return LRESULT(0);
    }
    CallNextHookEx(hook, code, wparam, lparam)
}

unsafe fn show_confirm_box_on_extended_monitor(title: &str, body: &str) -> bool {
    let work = select_extended_monitor_work_area();
    CBT_TARGET_WORK.with(|c| c.set(work));
    if work.is_some() {
        if let Ok(hook) = SetWindowsHookExW(
            WH_CBT,
            Some(center_msgbox_cbt_proc),
            HINSTANCE::default(),
            GetCurrentThreadId(),
        ) {
            CBT_MSG_HOOK.with(|c| c.set(hook.0 as isize));
        }
    }

    let w_title = native_interop::wide_str(title);
    let w_body = native_interop::wide_str(body);
    let res = {
        let _modal = crate::window::enter_modal_ui_guard();
        MessageBoxW(
            HWND::default(),
            PCWSTR::from_raw(w_body.as_ptr()),
            PCWSTR::from_raw(w_title.as_ptr()),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };

    let leftover = CBT_MSG_HOOK.with(|c| c.replace(0));
    if leftover != 0 {
        let _ = UnhookWindowsHookEx(HHOOK(leftover as *mut _));
    }
    CBT_TARGET_WORK.with(|c| c.set(None));

    res == IDYES
}

unsafe fn confirm_and_finish_session(hwnd: HWND) {
    if CONFIRMING_RESET.swap(true, Ordering::AcqRel) {
        return;
    }

    let chinese = STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .last_style
        .map(|s| s.chinese)
        .unwrap_or(true);
    let snap = focus_tracker::snapshot();
    let total = snap.total_secs();

    let (title, body) = if chinese {
        if snap.session_state != SessionState::WaitingToStart && total > 0 {
            (
                "确认下班".to_string(),
                format!(
                    "确定要立即下班并结束本轮计时吗？\n\n当前本轮累计：\n工作 {}  |  娱乐 {}  |  其他 {}\n\n确认后将写入日志、时钟归零，并弹出今日通关结算。",
                    focus_tracker::format_hms(snap.work_secs),
                    focus_tracker::format_hms(snap.entertainment_secs),
                    focus_tracker::format_hms(snap.other_secs),
                ),
            )
        } else {
            (
                "确认下班".to_string(),
                "当前尚未开始新一轮计时。\n确定要直接打开今日通关结算吗？".to_string(),
            )
        }
    } else if snap.session_state != SessionState::WaitingToStart && total > 0 {
        (
            "Confirm Finish".to_string(),
            format!(
                "Finish the current session and clock out now?\n\nWork {} | Fun {} | Other {}\n\nThis will save the session log, reset clocks to 00:00:00, and open today's summary.",
                focus_tracker::format_hms(snap.work_secs),
                focus_tracker::format_hms(snap.entertainment_secs),
                focus_tracker::format_hms(snap.other_secs),
            ),
        )
    } else {
        (
            "Confirm Finish".to_string(),
            "No active session is running.\nOpen today's Stage Clear summary anyway?".to_string(),
        )
    };

    let confirmed = show_confirm_box_on_extended_monitor(&title, &body);

    CONFIRMING_RESET.store(false, Ordering::Release);

    if !confirmed {
        crate::diagnose::log("focus_panel reset_today cancelled by user");
        return;
    }

    let logged = focus_tracker::reset_today();
    crate::diagnose::log(format!(
        "focus_panel reset_today confirmed logged={}",
        logged.is_some()
    ));
    repaint_now(hwnd, true);
    open_victory_popup(logged.as_ref());
}

const SUMMARY_TITLE_MARKER: &str = "STAGE CLEAR - 今日通关结算";
const SUMMARY_POPUP_W: i32 = 960;
const SUMMARY_POPUP_H: i32 = 760;
// Fallback Chrome --app top titlebar height at 96 DPI when child viewport HWND isn't queried yet.
const CHROME_APP_TITLEBAR_DIP: i32 = 31;

pub fn open_victory_popup_cli() {
    unsafe {
        open_victory_popup(None);
    }
    // Give the background styling thread enough time to locate, position, and apply translucency
    // when invoked as a one-shot CLI process.
    std::thread::sleep(std::time::Duration::from_millis(2600));
}

unsafe fn open_victory_popup(just_finished: Option<&focus_tracker::SessionLogEntry>) {
    match focus_summary::generate_daily_summary_html(just_finished) {
        Ok(path) => {
            crate::diagnose::log(format!("focus_panel opened daily summary: {}", path.display()));
            if !launch_browser_app_popup(&path, SUMMARY_POPUP_W, SUMMARY_POPUP_H) {
                open_file_in_shell(&path);
            }
        }
        Err(err) => {
            crate::diagnose::log_error("focus_panel failed to build daily summary", err);
        }
    }
}

fn path_to_file_url(path: &std::path::Path) -> String {
    let raw = path.display().to_string().replace('\\', "/");
    let encoded = raw.replace('%', "%25").replace(' ', "%20").replace('#', "%23");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    if encoded.starts_with('/') {
        format!("file://{encoded}?t={stamp}")
    } else {
        format!("file:///{encoded}?t={stamp}")
    }
}

fn find_chromium_app_browser() -> Option<std::path::PathBuf> {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
        if let Ok(base) = std::env::var(env_key) {
            let root = std::path::PathBuf::from(base);
            candidates.push(root.join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(root.join(r"Microsoft\Edge\Application\msedge.exe"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Prefer the extended (non-primary) monitor work area; fall back to primary when single-display.
fn select_extended_monitor_work_area() -> Option<RECT> {
    struct MonCollector {
        extended: Option<RECT>,
        primary: Option<RECT>,
    }

    unsafe extern "system" fn mon_cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let col = &mut *(lparam.0 as *mut MonCollector);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            if (info.dwFlags & MONITORINFOF_PRIMARY) == 0 {
                if col.extended.is_none() {
                    col.extended = Some(info.rcWork);
                }
            } else if col.primary.is_none() {
                col.primary = Some(info.rcWork);
            }
        }
        BOOL(1)
    }

    let mut col = MonCollector {
        extended: None,
        primary: None,
    };
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(mon_cb),
            LPARAM(&mut col as *mut MonCollector as isize),
        );
    }
    col.extended.or(col.primary)
}

fn compute_popup_bounds_in_work_area(work: RECT, pref_w: i32, pref_h: i32) -> (i32, i32, i32, i32) {
    let work_w = (work.right - work.left).max(400);
    let work_h = (work.bottom - work.top).max(400);
    let w = pref_w.min((work_w - 40).max(400));
    let h = pref_h.min((work_h - 40).max(400));
    let x = work.left + (work_w - w) / 2;
    let y = work.top + (work_h - h) / 2;
    (x, y, w, h)
}

fn find_summary_popup_windows() -> Vec<isize> {
    struct Finder {
        matches: Vec<isize>,
    }

    unsafe extern "system" fn win_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(hwnd, &mut buf);
        if len > 0 {
            let title = String::from_utf16_lossy(&buf[..len as usize]);
            if title.contains(SUMMARY_TITLE_MARKER) {
                let finder = &mut *(lparam.0 as *mut Finder);
                finder.matches.push(hwnd.0 as isize);
            }
        }
        BOOL(1)
    }

    let mut finder = Finder {
        matches: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(win_cb),
            LPARAM(&mut finder as *mut Finder as isize),
        );
    }
    finder.matches
}

fn parse_alpha_from_title(title: &str) -> Option<u8> {
    let start = title.find("[alpha=")?;
    let rest = &title[start + 7..];
    let end = rest.find(']')?;
    rest[..end].trim().parse::<u8>().ok().map(|a| a.clamp(140, 255))
}

unsafe fn apply_window_opacity(hwnd: HWND, alpha: u8) {
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
    if alpha >= 255 {
        if (ex & WS_EX_LAYERED.0 as i32) != 0 {
            let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, ex & !(WS_EX_LAYERED.0 as i32));
        }
    } else {
        if (ex & WS_EX_LAYERED.0 as i32) == 0 {
            let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as i32);
        }
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
    }
}

unsafe fn apply_translucent_hud_style(
    hwnd: HWND,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    alpha: u8,
    reposition: bool,
) -> Option<[i32; 4]> {
    if !IsWindow(hwnd).as_bool() {
        return None;
    }
    let dark_mode: u32 = 1;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        (&dark_mode as *const u32).cast(),
        std::mem::size_of::<u32>() as u32,
    );
    let corner_pref = DWMWCP_DONOTROUND.0 as u32;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        (&corner_pref as *const u32).cast(),
        std::mem::size_of::<u32>() as u32,
    );
    if reposition {
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
    }

    // Clip cleanly to the exact Chromium web viewport (`Chrome_RenderWidgetHostHWND`) so
    // Chrome's top gray titlebar and left/right/bottom 1px light borders vanish uniformly
    // on all 4 sides without jagged round-rect clipping artifacts.
    let mut applied_clip = None;
    let mut win_rc = RECT::default();
    if GetWindowRect(hwnd, &mut win_rc).is_ok() {
        let win_w = win_rc.right - win_rc.left;
        let win_h = win_rc.bottom - win_rc.top;
        let mut frame_rc = win_rc;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut frame_rc as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        );
        let frame_h = frame_rc.bottom - frame_rc.top;

        let mut clip_rect: Option<[i32; 4]> = None;
        if let Ok(web_hwnd) = FindWindowExW(
            hwnd,
            HWND::default(),
            w!("Chrome_RenderWidgetHostHWND"),
            PCWSTR::null(),
        ) {
            let mut web_rc = RECT::default();
            if GetWindowRect(web_hwnd, &mut web_rc).is_ok() {
                let web_w = web_rc.right - web_rc.left;
                let web_h = web_rc.bottom - web_rc.top;
                if web_w > 200 && web_h > 200 && web_h <= frame_h {
                    clip_rect = Some([
                        (web_rc.left - win_rc.left).max(0),
                        (web_rc.top - win_rc.top).max(0),
                        (web_rc.right - win_rc.left).min(win_w),
                        (web_rc.bottom - win_rc.top).min(win_h),
                    ]);
                }
            }
        }

        let [r_left, r_top, r_right, r_bottom] = clip_rect.unwrap_or_else(|| {
            let dpi = GetDpiForWindow(hwnd).max(96);
            let title_crop = sc_dpi(CHROME_APP_TITLEBAR_DIP, dpi);
            let side_trim = sc_dpi(1, dpi).max(1);
            [
                (frame_rc.left - win_rc.left).max(0) + side_trim,
                (frame_rc.top - win_rc.top).max(0) + title_crop,
                ((frame_rc.right - win_rc.left).min(win_w) - side_trim).max(0),
                ((frame_rc.bottom - win_rc.top).min(win_h) - side_trim).max(0),
            ]
        });

        if r_right - r_left > 200 && r_bottom - r_top > 200 {
            let rgn = CreateRectRgn(r_left, r_top, r_right, r_bottom);
            if !rgn.is_invalid() {
                if SetWindowRgn(hwnd, rgn, BOOL(1)) == 0 {
                    let _ = DeleteObject(rgn);
                } else {
                    applied_clip = Some([r_left, r_top, r_right, r_bottom]);
                }
            }
        }
    }

    apply_window_opacity(hwnd, alpha);
    applied_clip
}

fn launch_browser_app_popup(path: &std::path::Path, width: i32, height: i32) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let Some(browser) = find_chromium_app_browser() else {
        return false;
    };

    // Close any previous Stage Clear popup so repeated clicks never stack duplicate windows.
    let old_hwnds = find_summary_popup_windows();
    for &raw in &old_hwnds {
        unsafe {
            let _ = PostMessageW(HWND(raw as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    let bounds = select_extended_monitor_work_area()
        .map(|work| compute_popup_bounds_in_work_area(work, width, height));
    let url = path_to_file_url(path);

    let mut cmd = std::process::Command::new(browser);
    cmd.arg(format!("--app={url}"))
        .arg("--no-first-run")
        .arg("--no-default-browser-check");
    if let Some((x, y, w, h)) = bounds {
        cmd.arg(format!("--window-position={x},{y}"))
            .arg(format!("--window-size={w},{h}"));
    } else {
        cmd.arg(format!("--window-size={width},{height}"));
    }
    if cmd.creation_flags(CREATE_NO_WINDOW).spawn().is_err() {
        return false;
    }

    let initial_alpha = focus_summary::load_summary_alpha();

    // Background watcher: locate the newly opened Stage Clear popup, pin it onto the extended
    // display, strip browser borders cleanly, apply saved translucency, and respond live to
    // in-window opacity adjustments (`[alpha=NNN]` in title) until the popup closes.
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut target: Option<isize> = None;
        let started = std::time::Instant::now();
        while std::time::Instant::now() < deadline {
            let found = find_summary_popup_windows();
            if let Some(&h) = found.iter().find(|h| !old_hwnds.contains(h)) {
                target = Some(h);
                break;
            }
            if started.elapsed() > std::time::Duration::from_millis(600) {
                if let Some(&h) = found.first() {
                    target = Some(h);
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        if let Some(raw_hwnd) = target {
            let hwnd = HWND(raw_hwnd as *mut _);
            let (x, y, w, h) = bounds.unwrap_or((120, 80, width, height));
            let mut active_alpha = initial_alpha;
            for delay_ms in [0u64, 220, 650] {
                if delay_ms > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
                unsafe {
                    if !IsWindow(hwnd).as_bool() {
                        return;
                    }
                    let _ = apply_translucent_hud_style(hwnd, x, y, w, h, active_alpha, true);
                }
            }

            // Lightweight live watcher for in-HUD opacity controls while the popup stays open.
            let mut title_buf = [0u16; 256];
            let watch_deadline = std::time::Instant::now() + std::time::Duration::from_secs(60 * 60);
            while std::time::Instant::now() < watch_deadline {
                std::thread::sleep(std::time::Duration::from_millis(120));
                unsafe {
                    if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                        break;
                    }
                    let len = GetWindowTextW(hwnd, &mut title_buf);
                    if len > 0 {
                        let title = String::from_utf16_lossy(&title_buf[..len as usize]);
                        if let Some(next_alpha) = parse_alpha_from_title(&title) {
                            if next_alpha != active_alpha {
                                active_alpha = next_alpha;
                                focus_summary::save_summary_alpha(active_alpha);
                                apply_window_opacity(hwnd, active_alpha);
                            }
                        }
                    }
                }
            }
        }
    });

    true
}

unsafe fn open_weekly_dashboard() {
    match focus_dashboard::generate_weekly_dashboard_html() {
        Ok(path) => {
            crate::diagnose::log(format!("focus_panel opened weekly dashboard: {}", path.display()));
            open_file_in_shell(&path);
        }
        Err(err) => {
            crate::diagnose::log_error("focus_panel failed to build weekly dashboard", err);
        }
    }
}

unsafe fn open_file_in_shell(path: &std::path::Path) {
    let op = native_interop::wide_str("open");
    let file = native_interop::wide_str(&path.display().to_string());
    let _ = ShellExecuteW(
        HWND::default(),
        PCWSTR::from_raw(op.as_ptr()),
        PCWSTR::from_raw(file.as_ptr()),
        PCWSTR::null(),
        PCWSTR::null(),
        SW_SHOWNORMAL,
    );
}

fn category_colors(cat: FocusCategory, is_dark: bool) -> u32 {
    match (cat, is_dark) {
        (FocusCategory::Work, true) => native_interop::colorref(0x8A, 0xB4, 0xF8),
        (FocusCategory::Work, false) => native_interop::colorref(0x19, 0x67, 0xD2),
        (FocusCategory::Entertainment, true) => native_interop::colorref(0xF2, 0x8B, 0x82),
        (FocusCategory::Entertainment, false) => native_interop::colorref(0xD9, 0x30, 0x25),
        (FocusCategory::Other, true) => native_interop::colorref(0xC5, 0x8A, 0xF9),
        (FocusCategory::Other, false) => native_interop::colorref(0x7B, 0x1F, 0xA2),
    }
}

fn render_panel(
    hwnd: HWND,
    width: i32,
    height: i32,
    snap: &FocusSnapshot,
    style: PanelStyle,
    force: bool,
) {
    if width <= 0 || height <= 0 {
        return;
    }

    let work_str = focus_tracker::format_hms(snap.work_secs);
    let fun_str = focus_tracker::format_hms(snap.entertainment_secs);
    let other_str = focus_tracker::format_hms(snap.other_secs);
    let (sys_time_str, sys_date_str, _) = local_clock_strings(style.chinese);
    let hover = STATE.lock().unwrap_or_else(|e| e.into_inner()).hover;

    let render_key = format!(
        "{width}x{height}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{:?}:{:?}:{:?}:{:?}",
        style.dpi,
        style.is_dark,
        style.high_contrast,
        style.chinese,
        work_str,
        fun_str,
        other_str,
        sys_time_str,
        sys_date_str,
        snap.session_state,
        snap.current_category,
        snap.paused_reason,
        hover
    );

    {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if !force && state.last_render_key == render_key {
            return;
        }
        state.last_render_key = render_key;
    }

    unsafe {
        let screen_dc = GetDC(hwnd);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let mem_dc = CreateCompatibleDC(screen_dc);
        let dib =
            CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap_or_default();

        if dib.is_invalid() || bits.is_null() {
            let _ = DeleteDC(mem_dc);
            ReleaseDC(hwnd, screen_dc);
            return;
        }

        let old_bmp = SelectObject(mem_dc, dib);

        paint_focus_content(
            mem_dc,
            width,
            height,
            &work_str,
            &fun_str,
            &other_str,
            &sys_time_str,
            &sys_date_str,
            snap.current_category,
            snap.session_state,
            hover,
            style,
        );

        let bg_bgr = style.bg_colorref;
        let bg_alpha = if style.high_contrast { 255u32 } else { 1u32 };
        let pixel_count = (width * height) as usize;
        let pixel_data = std::slice::from_raw_parts_mut(bits as *mut u32, pixel_count);
        for px in pixel_data.iter_mut() {
            let rgb = *px & 0x00FFFFFF;
            if rgb == bg_bgr {
                *px = (bg_alpha << 24) | if bg_alpha == 1 { 0 } else { rgb };
            } else {
                *px = rgb | 0xFF000000;
            }
        }

        let pt_src = POINT { x: 0, y: 0 };
        let sz = SIZE {
            cx: width,
            cy: height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1,
        };

        let rendered = UpdateLayeredWindow(
            hwnd,
            screen_dc,
            None,
            Some(&sz),
            mem_dc,
            Some(&pt_src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        if let Err(err) = rendered {
            crate::diagnose::log_error("focus_panel UpdateLayeredWindow failed", err);
        } else if force {
            crate::diagnose::log(format!(
                "focus_panel rendered w={width} h={height} work={work_str} fun={fun_str} other={other_str} state={:?} active={:?}",
                snap.session_state, snap.current_category
            ));
        }

        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(dib);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(hwnd, screen_dc);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn paint_focus_content(
    hdc: HDC,
    width: i32,
    height: i32,
    work_str: &str,
    fun_str: &str,
    other_str: &str,
    sys_time_str: &str,
    sys_date_str: &str,
    active_cat: Option<FocusCategory>,
    session_state: SessionState,
    hover: HoverTarget,
    style: PanelStyle,
) {
    let manual_paused = session_state != SessionState::Running;
    let dpi = style.dpi.max(96);
    let client_rect = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    let bg_brush = CreateSolidBrush(COLORREF(style.bg_colorref));
    FillRect(hdc, &client_rect, bg_brush);
    let _ = DeleteObject(bg_brush);

    // Subtle left divider matching the main taskbar panel.
    let divider_h = sc_dpi(28, dpi);
    let divider_top = (height - divider_h) / 2;
    let divider_bottom = divider_top + divider_h;
    let div_color = if style.is_dark {
        native_interop::colorref(72, 72, 72)
    } else {
        native_interop::colorref(185, 185, 185)
    };
    let div_brush = CreateSolidBrush(COLORREF(div_color));
    let div_rect = RECT {
        left: sc_dpi(2, dpi),
        top: divider_top,
        right: sc_dpi(3, dpi),
        bottom: divider_bottom,
    };
    FillRect(hdc, &div_rect, div_brush);
    let _ = DeleteObject(div_brush);

    // Single-row large horizontal layout:
    //   |  ● 工作：00:01:51   ● 娱乐：00:02:14   ● 其他：00:01:45   [||] [↺] [📊]
    let (toggle_rc, reset_rc, dash_rc) = button_rects(width, height, dpi);
    let label_font = create_label_font(dpi);
    let clock_font = create_clock_font(dpi);
    let old_font = SelectObject(hdc, label_font);
    let _ = SetBkMode(hdc, TRANSPARENT);

    let inactive_dot = if style.is_dark {
        native_interop::colorref(95, 95, 95)
    } else {
        native_interop::colorref(170, 170, 170)
    };

    let cols = [
        (FocusCategory::Work, work_str),
        (FocusCategory::Entertainment, fun_str),
        (FocusCategory::Other, other_str),
    ];

    let dot_d = sc_dpi(9, dpi).max(8);
    let dot_gap = sc_dpi(5, dpi);
    let item_gap = sc_dpi(ITEM_GAP_DIP, dpi);
    let max_text_right = (toggle_rc.left - sc_dpi(8, dpi)).max(0);
    let mut cursor_x = sc_dpi(LEFT_PAD_DIP, dpi);

    for (cat, value) in cols.iter() {
        let is_active = !manual_paused && active_cat == Some(*cat);
        let accent = category_colors(*cat, style.is_dark);

        // Status indicator dot centered vertically.
        let dot_color = if is_active { accent } else { inactive_dot };
        let dot_top = (height - dot_d) / 2;
        let dot_brush = CreateSolidBrush(COLORREF(dot_color));
        let dot_pen = CreatePen(PS_SOLID, 1, COLORREF(dot_color));
        let old_brush = SelectObject(hdc, dot_brush);
        let old_pen = SelectObject(hdc, dot_pen);
        let _ = Ellipse(hdc, cursor_x, dot_top, cursor_x + dot_d, dot_top + dot_d);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        let _ = DeleteObject(dot_brush);
        let _ = DeleteObject(dot_pen);
        cursor_x += dot_d + dot_gap;

        // Category label ("工作：" / "Work: ")
        SelectObject(hdc, label_font);
        let label_text = if style.chinese {
            format!("{}：", cat.zh_label())
        } else {
            format!("{}: ", cat.en_label())
        };
        let mut label_w: Vec<u16> = label_text.encode_utf16().collect();
        let mut label_sz = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &label_w, &mut label_sz);
        let label_color = if is_active { accent } else { style.muted_colorref };
        let _ = SetTextColor(hdc, COLORREF(label_color));
        let mut label_rect = RECT {
            left: cursor_x,
            top: 0,
            right: (cursor_x + label_sz.cx + sc_dpi(2, dpi)).min(max_text_right),
            bottom: height,
        };
        DrawTextW(
            hdc,
            &mut label_w,
            &mut label_rect,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        cursor_x += label_sz.cx;

        // Large crisp monospace digital clock ("00:00:00")
        SelectObject(hdc, clock_font);
        let mut val_w: Vec<u16> = value.encode_utf16().collect();
        let mut val_sz = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &val_w, &mut val_sz);
        let val_color = if is_active {
            accent
        } else if manual_paused {
            style.muted_colorref
        } else {
            style.text_colorref
        };
        let _ = SetTextColor(hdc, COLORREF(val_color));
        let mut val_rect = RECT {
            left: cursor_x,
            top: sc_dpi(1, dpi),
            right: (cursor_x + val_sz.cx + sc_dpi(2, dpi)).min(max_text_right),
            bottom: height,
        };
        DrawTextW(
            hdc,
            &mut val_w,
            &mut val_rect,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        cursor_x += val_sz.cx + item_gap;
    }

    SelectObject(hdc, old_font);
    let _ = DeleteObject(label_font);
    let _ = DeleteObject(clock_font);

    // Draw interactive Start/Pause, Reset, and Weekly Chart buttons.
    draw_toggle_button(
        hdc,
        toggle_rc,
        session_state,
        hover == HoverTarget::TogglePause,
        style,
        dpi,
    );
    draw_reset_button(hdc, reset_rc, hover == HoverTarget::Reset, style, dpi);
    draw_dashboard_button(hdc, dash_rc, hover == HoverTarget::Dashboard, style, dpi);

    // Draw right-edge large system clock (HH:MM:SS + MM/DD weekday) next to system tray.
    let clk_rc = sys_clock_rect(width, height, dpi);
    let clk_div_x = dash_rc.right + (clk_rc.left - dash_rc.right) / 2;
    let clk_div_brush = CreateSolidBrush(COLORREF(div_color));
    let clk_div_rect = RECT {
        left: clk_div_x,
        top: divider_top,
        right: clk_div_x + sc_dpi(1, dpi).max(1),
        bottom: divider_bottom,
    };
    FillRect(hdc, &clk_div_rect, clk_div_brush);
    let _ = DeleteObject(clk_div_brush);

    draw_system_clock(hdc, clk_rc, sys_time_str, sys_date_str, style, dpi);
}

unsafe fn draw_system_clock(
    hdc: HDC,
    rc: RECT,
    time_str: &str,
    date_str: &str,
    style: PanelStyle,
    dpi: u32,
) {
    let time_font = create_sys_time_font(dpi);
    let date_font = create_sys_date_font(dpi);
    let _ = SetBkMode(hdc, TRANSPARENT);

    let total_h = (rc.bottom - rc.top).max(1);
    let time_h = (total_h * 58) / 100;
    let mut time_rc = RECT {
        left: rc.left,
        top: rc.top + sc_dpi(1, dpi),
        right: rc.right,
        bottom: rc.top + time_h + sc_dpi(2, dpi),
    };
    let mut date_rc = RECT {
        left: rc.left,
        top: rc.top + time_h - sc_dpi(1, dpi),
        right: rc.right,
        bottom: rc.bottom - sc_dpi(1, dpi),
    };

    let old_font = SelectObject(hdc, time_font);
    let _ = SetTextColor(hdc, COLORREF(style.text_colorref));
    let mut time_w: Vec<u16> = time_str.encode_utf16().collect();
    DrawTextW(
        hdc,
        &mut time_w,
        &mut time_rc,
        DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
    );

    SelectObject(hdc, date_font);
    let _ = SetTextColor(hdc, COLORREF(style.muted_colorref));
    let mut date_w: Vec<u16> = date_str.encode_utf16().collect();
    DrawTextW(
        hdc,
        &mut date_w,
        &mut date_rc,
        DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
    );

    SelectObject(hdc, old_font);
    let _ = DeleteObject(time_font);
    let _ = DeleteObject(date_font);
}

unsafe fn draw_button_box(
    hdc: HDC,
    rc: RECT,
    fill: u32,
    border: u32,
    dpi: u32,
) {
    let radius = sc_dpi(9, dpi);
    let border_w = sc_dpi(2, dpi).max(1);
    let brush = CreateSolidBrush(COLORREF(fill));
    let pen = CreatePen(PS_SOLID, border_w, COLORREF(border));
    let old_b = SelectObject(hdc, brush);
    let old_p = SelectObject(hdc, pen);
    let _ = RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
    SelectObject(hdc, old_b);
    SelectObject(hdc, old_p);
    let _ = DeleteObject(brush);
    let _ = DeleteObject(pen);
}

unsafe fn draw_button_text(hdc: HDC, rc: RECT, text: &str, fg: u32, dpi: u32) {
    let font = create_button_font(dpi);
    let old_font = SelectObject(hdc, font);
    let _ = SetBkMode(hdc, TRANSPARENT);
    let _ = SetTextColor(hdc, COLORREF(fg));
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut text_rc = rc;
    DrawTextW(
        hdc,
        &mut wide,
        &mut text_rc,
        DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
    );
    SelectObject(hdc, old_font);
    let _ = DeleteObject(font);
}

unsafe fn draw_toggle_button(
    hdc: HDC,
    rc: RECT,
    session_state: SessionState,
    hovered: bool,
    style: PanelStyle,
    dpi: u32,
) {
    let (fill, border, fg) = match (style.is_dark, session_state, hovered) {
        // WaitingToStart (fresh after 下班): crisp green "上班" accent
        (true, SessionState::WaitingToStart, true) => (
            native_interop::colorref(0x1E, 0x4D, 0x35),
            native_interop::colorref(0x81, 0xC9, 0x95),
            native_interop::colorref(0xCE, 0xEA, 0xD6),
        ),
        (true, SessionState::WaitingToStart, false) => (
            native_interop::colorref(0x17, 0x3A, 0x28),
            native_interop::colorref(0x52, 0xA8, 0x72),
            native_interop::colorref(0x81, 0xC9, 0x95),
        ),
        (false, SessionState::WaitingToStart, true) => (
            native_interop::colorref(0xBD, 0xE6, 0xCA),
            native_interop::colorref(0x18, 0x80, 0x38),
            native_interop::colorref(0x13, 0x73, 0x33),
        ),
        (false, SessionState::WaitingToStart, false) => (
            native_interop::colorref(0xD4, 0xEF, 0xDC),
            native_interop::colorref(0x6D, 0xC0, 0x87),
            native_interop::colorref(0x18, 0x80, 0x38),
        ),
        // Paused mid-session (吃饭暂停中): calm blue "上班" accent to resume
        (true, SessionState::Paused, true) => (
            native_interop::colorref(0x23, 0x45, 0x6F),
            native_interop::colorref(0x8A, 0xB4, 0xF8),
            native_interop::colorref(0xD2, 0xE3, 0xFC),
        ),
        (true, SessionState::Paused, false) => (
            native_interop::colorref(0x1D, 0x35, 0x57),
            native_interop::colorref(0x5F, 0x8F, 0xD6),
            native_interop::colorref(0x8A, 0xB4, 0xF8),
        ),
        (false, SessionState::Paused, true) => (
            native_interop::colorref(0xC2, 0xD9, 0xFA),
            native_interop::colorref(0x19, 0x67, 0xD2),
            native_interop::colorref(0x17, 0x4E, 0xA6),
        ),
        (false, SessionState::Paused, false) => (
            native_interop::colorref(0xD8, 0xE7, 0xFC),
            native_interop::colorref(0x7B, 0xAA, 0xF7),
            native_interop::colorref(0x19, 0x67, 0xD2),
        ),
        // Running (上班中): warm amber "吃饭" button to pause
        (true, SessionState::Running, true) => (
            native_interop::colorref(0x4F, 0x3A, 0x1A),
            native_interop::colorref(0xFD, 0xD6, 0x63),
            native_interop::colorref(0xFE, 0xEF, 0xC3),
        ),
        (true, SessionState::Running, false) => (
            native_interop::colorref(0x36, 0x2C, 0x1B),
            native_interop::colorref(0x8C, 0x6D, 0x32),
            native_interop::colorref(0xFD, 0xD6, 0x63),
        ),
        (false, SessionState::Running, true) => (
            native_interop::colorref(0xFD, 0xE2, 0x93),
            native_interop::colorref(0xD9, 0x77, 0x06),
            native_interop::colorref(0x92, 0x40, 0x0E),
        ),
        (false, SessionState::Running, false) => (
            native_interop::colorref(0xFE, 0xF3, 0xC7),
            native_interop::colorref(0xE0, 0xA8, 0x4C),
            native_interop::colorref(0xB4, 0x53, 0x09),
        ),
    };

    draw_button_box(hdc, rc, fill, border, dpi);

    let label = if style.chinese {
        match session_state {
            SessionState::Running => "开始吃饭",
            SessionState::WaitingToStart | SessionState::Paused => "开始上班",
        }
    } else {
        match session_state {
            SessionState::Running => "Break",
            SessionState::WaitingToStart | SessionState::Paused => "Start",
        }
    };
    draw_button_text(hdc, rc, label, fg, dpi);
}

unsafe fn draw_reset_button(
    hdc: HDC,
    rc: RECT,
    hovered: bool,
    style: PanelStyle,
    dpi: u32,
) {
    let (fill, border, fg) = match (style.is_dark, hovered) {
        (true, true) => (
            native_interop::colorref(0x55, 0x2A, 0x2A),
            native_interop::colorref(0xF2, 0x8B, 0x82),
            native_interop::colorref(0xFD, 0xCF, 0xCA),
        ),
        (true, false) => (
            native_interop::colorref(0x36, 0x25, 0x27),
            native_interop::colorref(0x7A, 0x4A, 0x4A),
            native_interop::colorref(0xF2, 0x8B, 0x82),
        ),
        (false, true) => (
            native_interop::colorref(0xFA, 0xCE, 0xCA),
            native_interop::colorref(0xD9, 0x30, 0x25),
            native_interop::colorref(0xA5, 0x0E, 0x0E),
        ),
        (false, false) => (
            native_interop::colorref(0xFC, 0xE8, 0xE6),
            native_interop::colorref(0xE6, 0x9C, 0x97),
            native_interop::colorref(0xC5, 0x22, 0x1F),
        ),
    };

    draw_button_box(hdc, rc, fill, border, dpi);
    let label = if style.chinese { "立即下班" } else { "End" };
    draw_button_text(hdc, rc, label, fg, dpi);
}

unsafe fn draw_dashboard_button(
    hdc: HDC,
    rc: RECT,
    hovered: bool,
    style: PanelStyle,
    dpi: u32,
) {
    let (fill, border) = match (style.is_dark, hovered) {
        (true, true) => (
            native_interop::colorref(0x3B, 0x3E, 0x45),
            native_interop::colorref(0x8A, 0xB4, 0xF8),
        ),
        (true, false) => (
            native_interop::colorref(0x2B, 0x2D, 0x32),
            native_interop::colorref(0x4A, 0x4D, 0x55),
        ),
        (false, true) => (
            native_interop::colorref(0xD8, 0xE7, 0xFC),
            native_interop::colorref(0x19, 0x67, 0xD2),
        ),
        (false, false) => (
            native_interop::colorref(0xE4, 0xE7, 0xEC),
            native_interop::colorref(0xC4, 0xC9, 0xD0),
        ),
    };

    draw_button_box(hdc, rc, fill, border, dpi);

    // Draw 3 crisp vertical bars tinted in Work (blue), Entertainment (red), Other (purple).
    let cx = (rc.left + rc.right) / 2;
    let bottom = (rc.top + rc.bottom) / 2 + sc_dpi(13, dpi).max(11);
    let bar_w = sc_dpi(8, dpi).max(7);
    let gap = sc_dpi(4, dpi).max(3);
    let total_w = 3 * bar_w + 2 * gap;
    let start_x = cx - total_w / 2;

    let bars = [
        (sc_dpi(17, dpi).max(14), category_colors(FocusCategory::Work, style.is_dark)),
        (sc_dpi(26, dpi).max(22), category_colors(FocusCategory::Entertainment, style.is_dark)),
        (sc_dpi(12, dpi).max(10), category_colors(FocusCategory::Other, style.is_dark)),
    ];

    for (idx, (h, color)) in bars.iter().enumerate() {
        let bx = start_x + (idx as i32) * (bar_w + gap);
        let br = RECT {
            left: bx,
            top: bottom - *h,
            right: bx + bar_w,
            bottom,
        };
        let brush = CreateSolidBrush(COLORREF(*color));
        FillRect(hdc, &br, brush);
        let _ = DeleteObject(brush);
    }
}

unsafe fn create_label_font(dpi: u32) -> HFONT {
    let font_name = native_interop::wide_str("Microsoft YaHei UI");
    CreateFontW(
        -sc_dpi(LABEL_FONT_DIP, dpi),
        0,
        0,
        0,
        FW_BOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_TT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        PCWSTR::from_raw(font_name.as_ptr()),
    )
}

unsafe fn create_button_font(dpi: u32) -> HFONT {
    let font_name = native_interop::wide_str("Microsoft YaHei UI");
    CreateFontW(
        -sc_dpi(BUTTON_FONT_DIP, dpi),
        0,
        0,
        0,
        FW_BOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_TT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        PCWSTR::from_raw(font_name.as_ptr()),
    )
}

unsafe fn create_sys_time_font(dpi: u32) -> HFONT {
    let font_name = native_interop::wide_str("Consolas");
    CreateFontW(
        -sc_dpi(SYS_TIME_FONT_DIP, dpi),
        0,
        0,
        0,
        FW_BOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_TT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (FIXED_PITCH.0 | FF_DONTCARE.0) as u32,
        PCWSTR::from_raw(font_name.as_ptr()),
    )
}

unsafe fn create_sys_date_font(dpi: u32) -> HFONT {
    let font_name = native_interop::wide_str("Microsoft YaHei UI");
    CreateFontW(
        -sc_dpi(SYS_DATE_FONT_DIP, dpi),
        0,
        0,
        0,
        FW_BOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_TT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        PCWSTR::from_raw(font_name.as_ptr()),
    )
}

unsafe fn create_clock_font(dpi: u32) -> HFONT {
    let font_name = native_interop::wide_str("Consolas");
    CreateFontW(
        -sc_dpi(CLOCK_FONT_DIP, dpi),
        0,
        0,
        0,
        FW_BOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_TT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (FIXED_PITCH.0 | FF_DONTCARE.0) as u32,
        PCWSTR::from_raw(font_name.as_ptr()),
    )
}

fn sync_tooltips(
    owner: HWND,
    width: i32,
    height: i32,
    snap: &FocusSnapshot,
    style: PanelStyle,
) {
    let dpi = style.dpi.max(96);
    let (toggle_rc, reset_rc, dash_rc) = button_rects(width, height, dpi);
    let clock_rc = RECT {
        left: 0,
        top: 0,
        right: (toggle_rc.left - sc_dpi(2, dpi)).max(0),
        bottom: height,
    };

    let toggle_tip = if style.chinese {
        match snap.session_state {
            SessionState::WaitingToStart => "开始上班：开启新一轮聚焦计时".to_string(),
            SessionState::Paused => "当前吃饭暂停中，点击开始上班恢复本轮 (不开启新日志)".to_string(),
            SessionState::Running => "开始吃饭：暂停当前轮次 (不结束日志)".to_string(),
        }
    } else {
        match snap.session_state {
            SessionState::WaitingToStart => "Start a new focus session".to_string(),
            SessionState::Paused => "Resume current session".to_string(),
            SessionState::Running => "Pause current session".to_string(),
        }
    };

    let reset_tip = if style.chinese {
        "立即下班：结束当前轮次、写入日志并弹出今日通关总结".to_string()
    } else {
        "Finish current session, log, and show daily Stage Clear summary".to_string()
    };

    let dash_tip = if style.chinese {
        "打开按周堆叠柱状统计网页 (周一至周日)".to_string()
    } else {
        "Open weekly stacked bar chart in browser".to_string()
    };

    let clk_rc = sys_clock_rect(width, height, dpi);
    let (_, _, sys_clock_tip) = local_clock_strings(style.chinese);

    let regions = vec![
        (clock_rc, snap.tooltip(style.chinese)),
        (toggle_rc, toggle_tip),
        (reset_rc, reset_tip),
        (dash_rc, dash_tip),
        (clk_rc, sys_clock_tip),
    ];

    let geom_key = format!(
        "{width}x{height}|{}",
        regions
            .iter()
            .map(|(r, _)| format!("{},{},{},{}", r.left, r.top, r.right, r.bottom))
            .collect::<Vec<_>>()
            .join("|")
    );

    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let need_rebuild = state.tooltip_hwnd == 0
        || state.tooltip_geom_key != geom_key
        || state.tooltip_count != regions.len();

    unsafe {
        if need_rebuild {
            if state.tooltip_hwnd == 0 {
                let controls = INITCOMMONCONTROLSEX {
                    dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                    dwICC: ICC_WIN95_CLASSES,
                };
                let _ = InitCommonControlsEx(&controls);
                let Ok(window) = CreateWindowExW(
                    WS_EX_TOPMOST,
                    w!("tooltips_class32"),
                    w!(""),
                    WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    owner,
                    None,
                    None,
                    None,
                ) else {
                    return;
                };
                state.tooltip_hwnd = window.0 as isize;
                SendMessageW(window, TTM_SETMAXTIPWIDTH, WPARAM(0), LPARAM(420));
            } else {
                for idx in 0..state.tooltip_count {
                    let del = TTTOOLINFOW {
                        cbSize: TOOL_INFO_SIZE,
                        hwnd: owner,
                        uId: idx + 1,
                        ..Default::default()
                    };
                    SendMessageW(
                        HWND(state.tooltip_hwnd as *mut _),
                        TTM_DELTOOLW,
                        WPARAM(0),
                        LPARAM(&del as *const _ as isize),
                    );
                }
            }

            state.tooltip_raw_texts.clear();
            state.tooltip_texts.clear();
            state.tooltip_count = regions.len();
            let tip_hwnd = HWND(state.tooltip_hwnd as *mut _);
            for (idx, (rect, text)) in regions.into_iter().enumerate() {
                let mut wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
                let add = TTTOOLINFOW {
                    cbSize: TOOL_INFO_SIZE,
                    uFlags: TTF_SUBCLASS,
                    hwnd: owner,
                    uId: idx + 1,
                    rect,
                    lpszText: PWSTR(wide.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(
                    tip_hwnd,
                    TTM_ADDTOOLW,
                    WPARAM(0),
                    LPARAM(&add as *const _ as isize),
                );
                state.tooltip_raw_texts.push(text);
                state.tooltip_texts.push(wide);
            }
            state.tooltip_geom_key = geom_key;
            return;
        }

        // Geometry is unchanged: update changed texts in-place via TTM_UPDATETIPTEXTW
        // without tearing down tools. Skip updating while the tooltip popup is actively
        // visible so hovering never flickers or jumps while reading.
        let tip_hwnd = HWND(state.tooltip_hwnd as *mut _);
        let tip_visible = IsWindowVisible(tip_hwnd).as_bool();
        if tip_visible {
            return;
        }

        for (idx, (_rect, text)) in regions.into_iter().enumerate() {
            if state.tooltip_raw_texts.get(idx).map(String::as_str) == Some(text.as_str()) {
                continue;
            }
            let mut wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
            let upd = TTTOOLINFOW {
                cbSize: TOOL_INFO_SIZE,
                hwnd: owner,
                uId: idx + 1,
                lpszText: PWSTR(wide.as_mut_ptr()),
                ..Default::default()
            };
            SendMessageW(
                tip_hwnd,
                TTM_UPDATETIPTEXTW,
                WPARAM(0),
                LPARAM(&upd as *const _ as isize),
            );
            if let Some(slot) = state.tooltip_raw_texts.get_mut(idx) {
                *slot = text;
            }
            if let Some(slot) = state.tooltip_texts.get_mut(idx) {
                *slot = wide;
            }
        }
    }
}

unsafe fn on_tooltip_notify(owner: HWND, lparam: LPARAM) -> Option<LRESULT> {
    if lparam.0 == 0 {
        return None;
    }
    let header = &*(lparam.0 as *const NMHDR);
    if header.code != TTN_SHOW {
        return None;
    }
    {
        let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.tooltip_hwnd != header.hwndFrom.0 as isize {
            return None;
        }
    }
    let tip = header.hwndFrom;
    let (mut owner_rect, mut tip_rect) = (RECT::default(), RECT::default());
    GetWindowRect(owner, &mut owner_rect).ok()?;
    GetWindowRect(tip, &mut tip_rect).ok()?;
    let (width, height) = (tip_rect.right - tip_rect.left, tip_rect.bottom - tip_rect.top);
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut monitor = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST), &mut monitor).as_bool() {
        return None;
    }
    let mut tool = TTTOOLINFOW {
        cbSize: TOOL_INFO_SIZE,
        ..Default::default()
    };
    SendMessageW(
        tip,
        TTM_GETCURRENTTOOLW,
        WPARAM(0),
        LPARAM(&mut tool as *mut _ as isize),
    );
    let gap = (GetDpiForWindow(owner).max(96) as i32 * 4 / 96).max(4);
    let work = monitor.rcWork;
    let anchor_left = owner_rect.left + tool.rect.left;
    let x = anchor_left.clamp(work.left, (work.right - width).max(work.left));
    let y = (owner_rect.top - height - gap).clamp(work.top, (work.bottom - height).max(work.top));
    SetWindowPos(tip, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE).ok()?;
    Some(LRESULT(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_focus_panel_in_right_taskbar_gap_without_overlapping_icons_or_tray() {
        let controls = Controls {
            left: -1850,
            right: -1150,
            tray_left: -110,
            leading_widgets_right: None,
        };
        let x = compute_right_slot_x(controls, -110, None, PANEL_WIDTH_DIP, 10);
        assert_eq!(x, Some(-110 - 10 - PANEL_WIDTH_DIP));

        let tight = Controls {
            left: -1850,
            right: -550,
            tray_left: -110,
            leading_widgets_right: None,
        };
        assert_eq!(
            compute_right_slot_x(tight, -110, None, PANEL_WIDTH_DIP, 10),
            None
        );
    }

    #[test]
    fn hit_tests_toggle_reset_and_dashboard_buttons_accurately() {
        let (toggle_rc, reset_rc, dash_rc) = button_rects(PANEL_WIDTH_DIP, 46, 96);
        assert_eq!(
            hit_test_button(
                (toggle_rc.left + toggle_rc.right) / 2,
                (toggle_rc.top + toggle_rc.bottom) / 2,
                PANEL_WIDTH_DIP,
                46,
                96
            ),
            HoverTarget::TogglePause
        );
        assert_eq!(
            hit_test_button(
                (reset_rc.left + reset_rc.right) / 2,
                (reset_rc.top + reset_rc.bottom) / 2,
                PANEL_WIDTH_DIP,
                46,
                96
            ),
            HoverTarget::Reset
        );
        assert_eq!(
            hit_test_button(
                (dash_rc.left + dash_rc.right) / 2,
                (dash_rc.top + dash_rc.bottom) / 2,
                PANEL_WIDTH_DIP,
                46,
                96
            ),
            HoverTarget::Dashboard
        );
        assert_eq!(hit_test_button(40, 20, PANEL_WIDTH_DIP, 46, 96), HoverTarget::None);
    }

    #[test]
    fn parses_and_clamps_live_alpha_tag_from_window_title() {
        assert_eq!(parse_alpha_from_title("STAGE CLEAR - 今日通关结算 [alpha=228]"), Some(228));
        assert_eq!(parse_alpha_from_title("STAGE CLEAR - 今日通关结算 [alpha=10]"), Some(140));
        assert_eq!(parse_alpha_from_title("STAGE CLEAR - 今日通关结算"), None);
    }

    #[test]
    fn centers_popup_inside_negative_coordinate_extended_monitor() {
        let ext = RECT {
            left: -2560,
            top: 0,
            right: 0,
            bottom: 1392,
        };
        let (x, y, w, h) = compute_popup_bounds_in_work_area(ext, 960, 860);
        assert_eq!((w, h), (960, 860));
        assert_eq!(x, -2560 + (2560 - 960) / 2);
        assert_eq!(y, (1392 - 860) / 2);
        assert!(x >= ext.left && x + w <= ext.right);
    }

    #[test]
    fn avoids_left_panel_if_main_panel_moved_onto_right_side() {
        let controls = Controls {
            left: 600,
            right: 1200,
            tray_left: 2760,
            leading_widgets_right: None,
        };
        let left_panel_on_right = RECT {
            left: 1210,
            top: 1528,
            right: 1750,
            bottom: 1600,
        };
        assert_eq!(
            compute_right_slot_x(controls, 2760, Some(left_panel_on_right), PANEL_WIDTH_DIP, 10),
            Some(2760 - 10 - PANEL_WIDTH_DIP)
        );
        let wider = RECT {
            left: 1210,
            top: 1528,
            right: 1850,
            bottom: 1600,
        };
        assert_eq!(
            compute_right_slot_x(controls, 2760, Some(wider), PANEL_WIDTH_DIP, 10),
            None
        );
    }
}
