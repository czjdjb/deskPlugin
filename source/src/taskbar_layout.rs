use std::{
    sync::{mpsc, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use windows::core::VARIANT;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ButtonControlTypeId,
    UIA_ControlTypePropertyId,
};

#[derive(Clone, Copy, Debug)]
pub struct Controls {
    pub left: i32,
    pub right: i32,
    pub tray_left: i32,
    pub leading_widgets_right: Option<i32>,
}

/// Pick the closest position whose full width fits in the free space on either
/// side of Windows' Start, Search and pinned-app buttons.
pub fn fit(left: i32, right: i32, controls: Controls, gap: i32, width: i32, desired: i32) -> Option<i32> {
    let left = controls.leading_widgets_right.map_or(left, |edge| left.max(edge + gap));
    let right = right.min(controls.tray_left - gap);
    [
        (left, right.min(controls.left - gap)),
        (left.max(controls.right + gap), right),
    ]
    .into_iter()
    .filter(|(start, end)| end - start >= width)
    .map(|(start, end)| desired.clamp(start, end - width))
    .min_by_key(|x| x.abs_diff(desired))
}

/// Explorer exposes its modern taskbar buttons via accessibility, even when
/// the whole strip is hosted in a single composition HWND.
pub fn read_controls(hwnd: HWND, taskbar: RECT) -> Option<Controls> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let result = (|| {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let root = automation.ElementFromHandle(hwnd).ok()?;
            let condition = automation
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_ButtonControlTypeId.0),
                )
                .ok()?;
            let buttons = root.FindAll(TreeScope_Descendants, &condition).ok()?;
            let mut found_start = false;
            let mut bounds = Controls {
                left: taskbar.right,
                right: taskbar.left,
                tray_left: taskbar.right,
                leading_widgets_right: None,
            };
            let mut widgets = None;
            for index in 0..buttons.Length().ok()? {
                let Ok(button) = buttons.GetElement(index) else { continue };
                if button.CurrentIsOffscreen().map_or(true, |hidden| hidden.as_bool()) {
                    continue;
                }
                let Ok(rect) = button.CurrentBoundingRectangle() else { continue };
                if rect.left < taskbar.left
                    || rect.right > taskbar.right
                    || rect.right <= rect.left
                    || rect.top >= taskbar.bottom
                    || rect.bottom <= taskbar.top
                {
                    continue;
                }
                let id = button.CurrentAutomationId().unwrap_or_default().to_string();
                let class = button.CurrentClassName().unwrap_or_default().to_string();
                if class.starts_with("SystemTray.") {
                    bounds.tray_left = bounds.tray_left.min(rect.left);
                } else if id == "WidgetsButton" {
                    widgets = Some(rect);
                } else if matches!(id.as_str(), "StartButton" | "SearchButton" | "TaskViewButton")
                    || class == "Taskbar.TaskListButtonAutomationPeer"
                {
                    found_start |= id == "StartButton";
                    bounds.left = bounds.left.min(rect.left);
                    bounds.right = bounds.right.max(rect.right);
                }
            }
            if let Some(rect) = widgets {
                if rect.right <= bounds.left {
                    bounds.leading_widgets_right = Some(rect.right);
                } else {
                    bounds.left = bounds.left.min(rect.left);
                    bounds.right = bounds.right.max(rect.right);
                }
            }
            found_start.then_some(bounds)
        })();
        CoUninitialize();
        result
    }
}

type TaskbarKey = (isize, [i32; 4]);

#[derive(Default)]
struct Cache {
    last_request: Option<(TaskbarKey, Instant)>,
    result: Option<(TaskbarKey, Instant, Controls)>,
}

struct Worker {
    requests: mpsc::SyncSender<TaskbarKey>,
    cache: Arc<Mutex<Cache>>,
}

pub fn cached_controls(hwnd: HWND, rect: RECT) -> Option<Controls> {
    static WORKER: OnceLock<Worker> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (requests, receiver) = mpsc::sync_channel::<TaskbarKey>(1);
        let cache = Arc::new(Mutex::new(Cache::default()));
        let results = cache.clone();
        std::thread::spawn(move || {
            while let Ok(key) = receiver.recv() {
                let (handle, [left, top, right, bottom]) = key;
                let rect = RECT { left, top, right, bottom };
                if let Some(bounds) = read_controls(HWND(handle as *mut _), rect) {
                    results.lock().unwrap().result = Some((key, Instant::now(), bounds));
                }
            }
        });
        Worker { requests, cache }
    });
    let key = (hwnd.0 as isize, [rect.left, rect.top, rect.right, rect.bottom]);
    let mut cache = worker.cache.lock().unwrap();
    let now = Instant::now();
    if cache.last_request.map_or(true, |(last_key, at)| {
        last_key != key || now.duration_since(at) >= Duration::from_secs(2)
    }) && worker.requests.try_send(key).is_ok() {
        cache.last_request = Some((key, now));
    }
    cache.result.and_then(|(sample_key, at, bounds)| {
        if sample_key == key && now.duration_since(at) < Duration::from_secs(6) {
            Some(bounds)
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_full_panel_in_the_left_or_right_gap() {
        let controls = Controls {
            left: -1634, right: -925, tray_left: -77, leading_widgets_right: None,
        };
        assert_eq!(fit(-2384, 0, controls, 8, 720, -2384), Some(-2384));
        assert_eq!(fit(-2384, 0, controls, 8, 775, -2384), Some(-917));
        assert_eq!(fit(-2384, 0, controls, 8, 940, -2384), None);
        assert_eq!(fit(-2384, 0, controls, 8, 720, -720), Some(-805));
    }

    #[test]
    fn leaves_room_for_weather_on_the_extended_display() {
        let controls = Controls {
            left: -1656, right: -903, tray_left: -77, leading_widgets_right: Some(-2402),
        };
        assert_eq!(fit(-2560, 0, controls, 8, 695, -2560), Some(-2394));
        assert_eq!(fit(-2384, 0, controls, 8, 695, -2384), Some(-2384));
    }
}
