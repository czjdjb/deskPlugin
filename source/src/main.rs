#![windows_subsystem = "windows"]

mod diagnose;
mod agy_auth;
mod agy_local;
mod localization;
mod models;
mod native_interop;
mod poller;
mod network_proxy;
mod provider_icons;
mod provider_poll;
mod quota_refresh;
mod quota_text;
mod quota_tooltip;
mod recovery_events;
mod retry_after;
mod settings_store;
mod theme;
mod tray_icon;
mod updater;
mod window;
mod network_speed;
mod bluetooth_battery;
mod memory_routes;
mod system_memory;
mod disk_space;
mod taskbar_layout;
mod focus_tracker;
mod focus_panel;
mod focus_dashboard;
mod focus_summary;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--agy-quota-report") {
        if let Some(path) = args.get(i + 1) {
            let _ = std::fs::write(path, serde_json::to_vec_pretty(&poller::antigravity_quota_report()).unwrap());
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--verify-agy-refresh") {
        if let Some(path) = args.get(i + 1) {
            let report = poller::verify_antigravity_silent_refresh();
            let _ = std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap());
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--disk-report") {
        if let Some(path) = args.get(i + 1) {
            let start = std::time::Instant::now();
            let sample = disk_space::snapshot();
            let report = serde_json::json!({"sample":sample,"interval_ms":disk_space::REFRESH_MS,
                "query_us":start.elapsed().as_micros()});
            let _ = std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap());
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--bluetooth-report") {
        if let Some(path) = args.get(i + 1) {
            let report = bluetooth_battery::report();
            let _ = std::fs::write(path, report);
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--focus-report") {
        if let Some(path) = args.get(i + 1) {
            let report = focus_tracker::report_json();
            let _ = std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap());
        }
        return;
    }
    if args.iter().any(|a| a == "--focus-dashboard") {
        let _ = focus_dashboard::generate_weekly_dashboard_html();
        return;
    }
    if args.iter().any(|a| a == "--focus-summary") {
        let _ = focus_summary::generate_daily_summary_html(None);
        return;
    }
    if args.iter().any(|a| a == "--open-focus-summary") {
        unsafe {
            use windows::Win32::UI::HiDpi::*;
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        focus_panel::open_victory_popup_cli();
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--taskbar-report") {
        unsafe {
            use windows::Win32::UI::HiDpi::*;
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        if let Some(path) = args.get(i + 1) {
            let report: Vec<_> = native_interop::find_taskbars().iter().map(|t| {
                let widget_hwnd = native_interop::find_child_window(t.hwnd, "CodexUsage");
                let widget = widget_hwnd.and_then(native_interop::get_window_rect_safe);
                let focus_hwnd = native_interop::find_child_window(t.hwnd, focus_panel::PANEL_CLASS);
                let focus_widget = focus_hwnd.and_then(native_interop::get_window_rect_safe);
                let controls = taskbar_layout::read_controls(t.hwnd, t.rect);
                serde_json::json!({"primary":t.is_primary,"device":native_interop::taskbar_monitor_device(t),
                    "taskbar":[t.rect.left,t.rect.top,t.rect.right,t.rect.bottom],
                    "dpi":unsafe {windows::Win32::UI::HiDpi::GetDpiForWindow(t.hwnd)},
                    "shellControls":controls.map(|c| [c.left,c.right,c.tray_left]),
                    "leadingWidgetsRight":controls.and_then(|c| c.leading_widgets_right),
                    "visibility":widget_hwnd.map(native_interop::window_visibility_report),
                    "widget":widget.map(|r| [r.left,r.top,r.right,r.bottom]),
                    "focusWidget":focus_widget.map(|r| [r.left,r.top,r.right,r.bottom])})
            }).collect();
            let _ = std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap());
        }
        return;
    }
    let diagnose_enabled = args.iter().any(|arg| arg == "--diagnose");
    if diagnose_enabled {
        match diagnose::init() {
            Ok(path) => {
                diagnose::log(format!("startup args={args:?} log_path={}", path.display()));
                diagnose::log(format!(
                    "version={} install_channel={:?} executable={}",
                    env!("CARGO_PKG_VERSION"),
                    updater::current_install_channel(),
                    std::env::current_exe()
                        .map(|value| value.display().to_string())
                        .unwrap_or_else(|error| format!("unavailable:{error}"))
                ));
            }
            Err(error) => {
                // Logging may not be available yet, but keep startup behavior unchanged.
                let _ = error;
            }
        }
    }

    if let Some(exit_code) = updater::handle_cli_mode(&args) {
        if diagnose_enabled {
            diagnose::log(format!("cli mode exited with code {exit_code}"));
        }
        std::process::exit(exit_code);
    }

    if diagnose_enabled {
        diagnose::log("entering window::run");
    }
    window::run();
}
