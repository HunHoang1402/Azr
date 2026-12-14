use azr_platform::launch;
use azr_platform::tray::TrayApp;
use azr_platform::wins::{enumerate, focus};
use std::collections::HashMap;
use std::sync::Mutex;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindowVisible, IsZoomed, ShowWindow, SW_RESTORE, SW_SHOWMAXIMIZED,
};

static STATES: Mutex<Option<HashMap<isize, bool>>> = Mutex::new(None);

fn states() -> std::sync::MutexGuard<'static, Option<HashMap<isize, bool>>> {
    STATES.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn list() -> Vec<TrayApp> {
    let apps = azr_platform::tray::tray_apps(std::process::id());
    let mut states = states();
    let map = states.get_or_insert_with(HashMap::new);
    for app in &apps {
        for &pid in &app.pids {
            let Some(h) = enumerate::main_window_of(pid) else {
                continue;
            };
            let hwnd = HWND(h as *mut _);
            if unsafe { IsWindowVisible(hwnd).as_bool() } && !focus::is_minimized(h) {
                map.insert(h, unsafe { IsZoomed(hwnd).as_bool() });
            }
        }
    }
    apps
}

/// Clicks the app's tray icon (or invokes it via UI Automation), falling back
/// to restoring its main window or launching its executable.
pub fn open(app: &TrayApp, anchor: (i32, i32)) -> bool {
    if azr_platform::tray::send_click(app, false, anchor) {
        return true;
    }
    if app.hwnd == 0 && azr_platform::tray::invoke_uia(app) {
        return true;
    }
    for &pid in &app.pids {
        if let Some(h) = enumerate::main_window_of(pid) {
            let maximized = states()
                .as_ref()
                .and_then(|m| m.get(&h).copied())
                .unwrap_or(false)
                || unsafe { IsZoomed(HWND(h as *mut _)).as_bool() };
            unsafe {
                let _ = ShowWindow(
                    HWND(h as *mut _),
                    if maximized {
                        SW_SHOWMAXIMIZED
                    } else {
                        SW_RESTORE
                    },
                );
            }
            states()
                .get_or_insert_with(HashMap::new)
                .insert(h, maximized);
            if focus::force_foreground(h) {
                return true;
            }
        }
    }
    if !app.path.is_empty() {
        launch::open(&app.path);
        return true;
    }
    false
}

pub fn close_window(app: &TrayApp) -> Option<isize> {
    app.pids.iter().copied().find_map(|pid| {
        let path = enumerate::exe_path_of_pid(pid)?;
        if path.eq_ignore_ascii_case(&app.path) {
            enumerate::main_window_of(pid)
        } else {
            None
        }
    })
}
