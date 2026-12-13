//! Native tooltips for freshness, update failures and unavailable quota windows.
use std::sync::Mutex;

use windows::core::{w, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Default)]
struct State {
    window: isize,
    owner: isize,
    key: String,
    texts: Vec<Vec<u16>>,
}

static STATE: Mutex<State> = Mutex::new(State {
    window: 0,
    owner: 0,
    key: String::new(),
    texts: Vec::new(),
});

// The app has no comctl32 v6 manifest. Exclude the v6-only reserved field so
// the standard tooltip control accepts these TOOLINFO structures.
const TOOL_INFO_SIZE: u32 = std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32;

fn placement(owner: RECT, left: i32, width: i32, height: i32, work: RECT, gap: i32) -> RECT {
    let x = (owner.left + left).clamp(work.left, (work.right - width).max(work.left));
    let y = (owner.top - height - gap).clamp(work.top, (work.bottom - height).max(work.top));
    RECT { left: x, top: y, right: x + width, bottom: y + height }
}

/// TTN_SHOW arrives after the control has measured its complete text. Override
/// cursor-relative placement so the taskbar cannot cover the final lines.
pub unsafe fn on_notify(owner: HWND, lparam: LPARAM) -> Option<LRESULT> {
    if lparam.0 == 0 { return None; }
    let header = &*(lparam.0 as *const NMHDR);
    if header.code != TTN_SHOW { return None; }
    {
        let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.owner != owner.0 as isize || state.window != header.hwndFrom.0 as isize { return None; }
    }
    let tip = header.hwndFrom;
    let (mut owner_rect, mut tip_rect) = (RECT::default(), RECT::default());
    GetWindowRect(owner, &mut owner_rect).ok()?;
    GetWindowRect(tip, &mut tip_rect).ok()?;
    let (width, height) = (tip_rect.right - tip_rect.left, tip_rect.bottom - tip_rect.top);
    if width <= 0 || height <= 0 { return None; }
    let mut monitor = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !GetMonitorInfoW(MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST), &mut monitor).as_bool() { return None; }
    let mut tool = TTTOOLINFOW { cbSize: TOOL_INFO_SIZE, ..Default::default() };
    SendMessageW(tip, TTM_GETCURRENTTOOLW, WPARAM(0), LPARAM(&mut tool as *mut _ as isize));
    let gap = (GetDpiForWindow(owner).max(96) as i32 * 4 / 96).max(4);
    let rect = placement(owner_rect, tool.rect.left, width, height, monitor.rcWork, gap);
    SetWindowPos(tip, HWND_TOPMOST, rect.left, rect.top, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE).ok()?;
    crate::diagnose::log(format!("tooltip_position rect=[{},{},{},{}] work_bottom={} owner_top={}",
        rect.left, rect.top, rect.right, rect.bottom, monitor.rcWork.bottom, owner_rect.top));
    Some(LRESULT(1)) // Tell the tooltip not to apply default positioning afterward.
}

pub fn message(chinese: bool, weekly: bool) -> &'static str {
    match (chinese, weekly) {
        (true, false) => "账号未提供 5 小时限额；-- 表示无该窗口的数据，并非剩余 100%。",
        (true, true) => "账号未提供每周限额；-- 表示无该窗口的数据，并非剩余 100%。",
        (false, false) => {
            "The account does not report a 5-hour quota. -- means unavailable, not 100% remaining."
        }
        (false, true) => {
            "The account does not report a weekly quota. -- means unavailable, not 100% remaining."
        }
    }
}

/// Called on the UI thread as displayed data and freshness change. Rects
/// are widget-client coordinates, so the tips also work when it is dragged.
pub fn sync(owner: HWND, regions: Vec<(RECT, String)>) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let key = regions
        .iter()
        .map(|(r, t)| format!("{},{},{},{}:{t}", r.left, r.top, r.right, r.bottom))
        .collect::<Vec<_>>()
        .join("|");
    if state.owner == owner.0 as isize && state.key == key {
        return;
    }
    unsafe {
        let old = HWND(state.window as *mut _);
        if state.window != 0 {
            for index in 0..state.texts.len() {
                let info = TTTOOLINFOW {
                    cbSize: TOOL_INFO_SIZE,
                    hwnd: HWND(state.owner as *mut _),
                    uId: index + 1,
                    ..Default::default()
                };
                SendMessageW(
                    old,
                    TTM_DELTOOLW,
                    WPARAM(0),
                    LPARAM(&info as *const _ as isize),
                );
            }
            if state.owner != owner.0 as isize {
                let _ = DestroyWindow(old);
                state.window = 0;
            }
        }
        state.owner = owner.0 as isize;
        state.key = key;
        state.texts.clear();
        if regions.is_empty() {
            return;
        }
        if state.window == 0 {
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
                state.key.clear();
                return;
            };
            state.window = window.0 as isize;
            SendMessageW(window, TTM_SETMAXTIPWIDTH, WPARAM(0), LPARAM(420));
        }
        for (index, (rect, text)) in regions.into_iter().enumerate() {
            let mut wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
            let info = TTTOOLINFOW {
                cbSize: TOOL_INFO_SIZE,
                uFlags: TTF_SUBCLASS,
                hwnd: owner,
                uId: index + 1,
                rect,
                lpszText: PWSTR(wide.as_mut_ptr()),
                ..Default::default()
            };
            SendMessageW(
                HWND(state.window as *mut _),
                TTM_ADDTOOLW,
                WPARAM(0),
                LPARAM(&info as *const _ as isize),
            );
            state.texts.push(wide);
        }
    }
}

pub fn clear() {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.window != 0 {
        unsafe {
            let _ = DestroyWindow(HWND(state.window as *mut _));
        }
    }
    *state = State::default();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seven_line_tip_stays_above_negative_coordinate_taskbar() {
        let owner = RECT { left:-2384, top:1394, right:-1609, bottom:1440 };
        let work = RECT { left:-2560, top:0, right:0, bottom:1392 };
        let r = placement(owner, 336, 220, 180, work, 4);
        assert_eq!(r.bottom, 1390);
        assert!(r.left >= work.left && r.right <= work.right && r.top >= work.top);
    }

    #[test]
    fn placement_handles_right_edge_and_top_taskbar_at_high_dpi() {
        let work = RECT {left:0, top:72, right:2560, bottom:1600};
        let owner = RECT {left:2400, top:0, right:2560, bottom:72};
        let r = placement(owner, 0, 420, 240, work, 6);
        assert_eq!(r.right, work.right);
        assert_eq!(r.top, work.top);
    }

    #[test]
    fn native_tooltips_follow_available_regions() {
        unsafe {
            let owner = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("quota-tip-test"),
                WS_POPUP,
                0,
                0,
                600,
                60,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let rect = RECT {
                left: 200,
                top: 0,
                right: 400,
                bottom: 20,
            };
            sync(
                owner,
                vec![
                    (rect, message(true, false).into()),
                    (rect, message(true, true).into()),
                ],
            );
            let tooltip = HWND(STATE.lock().unwrap().window as *mut _);
            assert_eq!(
                SendMessageW(tooltip, TTM_GETTOOLCOUNT, WPARAM(0), LPARAM(0)).0,
                2
            );
            sync(owner, vec![(rect, message(false, false).into())]);
            assert_eq!(
                SendMessageW(tooltip, TTM_GETTOOLCOUNT, WPARAM(0), LPARAM(0)).0,
                1
            );
            sync(owner, Vec::new());
            assert_eq!(
                SendMessageW(tooltip, TTM_GETTOOLCOUNT, WPARAM(0), LPARAM(0)).0,
                0
            );
            clear();
            let _ = DestroyWindow(owner);
        }
    }
}
