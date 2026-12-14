use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, HWND, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, IsProcessCritical, OpenProcess, QueryFullProcessImageNameW,
    TerminateProcess, WaitForSingleObject, INFINITE, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

pub fn pid_of_window(hwnd: isize) -> u32 {
    if hwnd == 0 {
        return 0;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid));
    }
    pid
}

#[derive(Debug, PartialEq, Eq)]
pub enum WaitOutcome {
    Exited,
    Unknown,
}

pub fn wait_for_exit(pid: u32) -> WaitOutcome {
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                let r = WaitForSingleObject(h, INFINITE);
                let _ = CloseHandle(h);
                if r == WAIT_OBJECT_0 {
                    WaitOutcome::Exited
                } else {
                    WaitOutcome::Unknown
                }
            }
            Err(_) if GetLastError() == ERROR_INVALID_PARAMETER => WaitOutcome::Exited,
            Err(_) => WaitOutcome::Unknown,
        }
    }
}

pub fn is_alive(pid: u32) -> bool {
    const STILL_ACTIVE: u32 = 259;
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => {
                let mut code = 0u32;
                let ok = GetExitCodeProcess(h, &mut code).is_ok();
                let _ = CloseHandle(h);
                ok && code == STILL_ACTIVE
            }
            Err(_) => GetLastError() != ERROR_INVALID_PARAMETER,
        }
    }
}

pub fn terminate(pid: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_TERMINATE, false, pid) {
            Ok(h) => {
                let ok = TerminateProcess(h, 1).is_ok();
                let _ = CloseHandle(h);
                ok
            }
            Err(_) => false,
        }
    }
}

pub fn force_quit_supported_image(image: &str) -> bool {
    let path = std::path::Path::new(image);
    if !path.is_absolute()
        || !path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return false;
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    !matches!(
        name.as_str(),
        "azr.exe"
            | "azr-guard.exe"
            | "explorer.exe"
            | "applicationframehost.exe"
            | "runtimebroker.exe"
            | "dwm.exe"
            | "sihost.exe"
            | "taskhostw.exe"
            | "shellhost.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "searchhost.exe"
            | "textinputhost.exe"
            | "systemsettings.exe"
    )
}

/// Terminates only processes that own the selected windows and match the
/// selected Dock app's executable. Validation and termination share a handle.
pub fn force_quit_windows(windows: &[isize], image: &str) -> usize {
    use azr_core::dock::items::key_of;
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    if !force_quit_supported_image(image) {
        return 0;
    }
    let expected = key_of(image);
    let mut seen = std::collections::HashSet::new();
    let mut terminated = 0;
    for &window in windows {
        let hwnd = HWND(window as *mut _);
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == std::process::id() || !seen.insert(pid) {
                continue;
            }
            let Ok(handle) = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                false,
                pid,
            ) else {
                continue;
            };
            let mut critical = BOOL(1);
            let mut path = [0u16; 1024];
            let mut len = path.len() as u32;
            let allowed = IsProcessCritical(handle, &mut critical).is_ok()
                && !critical.as_bool()
                && QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    PWSTR(path.as_mut_ptr()),
                    &mut len,
                )
                .is_ok();
            if allowed {
                let actual = String::from_utf16_lossy(&path[..len as usize]);
                let mut window_pid = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut window_pid));
                if window_pid == pid
                    && force_quit_supported_image(&actual)
                    && key_of(&actual) == expected
                    && TerminateProcess(handle, 1).is_ok()
                {
                    terminated += 1;
                }
            }
            let _ = CloseHandle(handle);
        }
    }
    terminated
}

#[cfg(test)]
mod force_quit_tests {
    use super::*;

    #[test]
    fn requires_an_app_image_and_excludes_shared_shell_processes() {
        assert!(force_quit_supported_image(r"C:\Games\Example.exe"));
        assert!(!force_quit_supported_image(r"C:\Windows\explorer.exe"));
        assert!(!force_quit_supported_image(
            r"C:\Windows\System32\ApplicationFrameHost.EXE"
        ));
        assert!(!force_quit_supported_image("shell:AppsFolder\\App!App"));
        assert!(!force_quit_supported_image("game.exe"));
    }
}
