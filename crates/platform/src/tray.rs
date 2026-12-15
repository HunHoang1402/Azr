use std::collections::HashMap;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    REG_BINARY, REG_DWORD, REG_SZ,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationInvokePattern,
    TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_InvokePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, PostMessageW, SetForegroundWindow, WM_CONTEXTMENU,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

use crate::wins::{enumerate, names};

/// Notification-area owners that belong to Windows itself and should not show
/// up as apps the user can quit.
const SYSTEM_TRAY: &[&str] = &[
    "azr.exe",
    "explorer.exe",
    "monotificationux.exe",
    "securityhealthsystray.exe",
    "textinputhost.exe",
    "applicationframehost.exe",
    "shellexperiencehost.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "conhost.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "wscript.exe",
    "cscript.exe",
    "mshta.exe",
    "windowsterminal.exe",
    "wt.exe",
    // Desktop browsers / system tools that leave stale NotifyIconSettings entries
    // even when running as normal windows without an active tray icon.
    "msedge.exe",
    "msedgewebview2.exe",
    "chrome.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "taskmgr.exe",
    "phoneexperiencehost.exe",
    "widgets.exe",
    "widgetservice.exe",
    "zalocall.exe",
    "mpc-hc64_nvo.exe",
];

fn is_system_tray(exe: &str) -> bool {
    let lower = exe.trim().to_ascii_lowercase();
    SYSTEM_TRAY.contains(&lower.as_str())
}

fn is_generic_host(exe: &str) -> bool {
    matches!(
        exe.to_ascii_lowercase().as_str(),
        "python.exe"
            | "pythonw.exe"
            | "javaw.exe"
            | "java.exe"
            | "node.exe"
            | "electron.exe"
            | "dotnet.exe"
    )
}

fn tray_score(a: &TrayApp) -> u8 {
    let mut s = 0u8;
    if a.hwnd != 0 && a.callback != 0 {
        s += 4;
    }
    if a.hicon != 0 {
        s += 2;
    }
    if !a.uia_id.is_empty() {
        s += 1;
    }
    s
}

/// Removes system/background noise and collapses duplicate tray icons (such as
/// restarted scripts or multi-process apps registering multiple icons) while
/// keeping the most interactive entry and preserving all associated PIDs.
fn dedup_tray_apps(apps: Vec<TrayApp>) -> Vec<TrayApp> {
    let mut out: Vec<TrayApp> = Vec::new();
    for app in apps {
        if !app.exe.is_empty() && is_system_tray(&app.exe) {
            continue;
        }
        let name_key = app.name.trim().to_lowercase();
        let exe_key = app.exe.to_ascii_lowercase();
        let generic = exe_key.is_empty() || is_generic_host(&exe_key);
        let existing_idx = out.iter().position(|o| {
            let same_name = !name_key.is_empty() && o.name.trim().to_lowercase() == name_key;
            let same_exe = !generic && o.exe.eq_ignore_ascii_case(&exe_key);
            same_name || same_exe
        });
        if let Some(idx) = existing_idx {
            let cur = &mut out[idx];
            let incoming_better = tray_score(&app) > tray_score(cur);
            if incoming_better {
                let mut pids = cur.pids.clone();
                pids.extend(&app.pids);
                pids.sort_unstable();
                pids.dedup();
                let promoted = cur.promoted || app.promoted;
                let uia_id = if !app.uia_id.is_empty() {
                    app.uia_id
                } else {
                    cur.uia_id.clone()
                };
                let path = if !app.path.is_empty() {
                    app.path
                } else {
                    cur.path.clone()
                };
                *cur = TrayApp {
                    pids,
                    promoted,
                    uia_id,
                    path,
                    ..app
                };
            } else {
                cur.pids.extend(&app.pids);
                cur.pids.sort_unstable();
                cur.pids.dedup();
                cur.promoted |= app.promoted;
                if cur.uia_id.is_empty() && !app.uia_id.is_empty() {
                    cur.uia_id = app.uia_id;
                }
                if cur.path.is_empty() && !app.path.is_empty() {
                    cur.path = app.path;
                }
            }
        } else {
            out.push(app);
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrayApp {
    pub name: String,
    pub exe: String,
    pub path: String,
    pub pids: Vec<u32>,
    pub promoted: bool,
    pub uia_id: String,
    /// Owner window, icon id, callback message and NOTIFYICON version from
    /// the tray listener; zero when the icon came from UI Automation.
    pub hwnd: isize,
    pub uid: u32,
    pub callback: u32,
    pub version: u32,
    /// The icon the app registered (32-bit handle), 0 if unknown.
    pub hicon: u32,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn file_name(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_lowercase()
}

fn read_value(key: HKEY, name: &str) -> Option<String> {
    let n = wide(name);
    let mut ty = REG_SZ;
    let mut size = 0u32;
    unsafe {
        let r = RegQueryValueExW(
            key,
            PCWSTR(n.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut size),
        );
        if r != ERROR_SUCCESS || ty != REG_SZ || size == 0 {
            return None;
        }
    }
    let mut buf = vec![0u8; size as usize];
    unsafe {
        let r = RegQueryValueExW(
            key,
            PCWSTR(n.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        );
        if r != ERROR_SUCCESS {
            return None;
        }
    }
    let units: Vec<u16> = buf
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    Some(
        String::from_utf16_lossy(&units)
            .trim_end_matches('\0')
            .to_string(),
    )
}

fn read_dword(key: HKEY, name: &str) -> Option<u32> {
    let n = wide(name);
    let mut ty = REG_DWORD;
    let mut val = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    unsafe {
        let r = RegQueryValueExW(
            key,
            PCWSTR(n.as_ptr()),
            None,
            Some(&mut ty),
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut size),
        );
        if r == ERROR_SUCCESS && ty == REG_DWORD && size == 4 {
            Some(val)
        } else {
            None
        }
    }
}

/// Executables known to Windows notification-area settings, paired with
/// tooltip and `IsPromoted` flag (used for resolving exe paths and fallback).
fn registry_names() -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    unsafe {
        let mut root = HKEY(std::ptr::null_mut());
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\NotifyIconSettings"),
            Some(0),
            KEY_READ,
            &mut root,
        ) != ERROR_SUCCESS
        {
            return out;
        }
        let mut index = 0u32;
        loop {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            let r = RegEnumKeyExW(
                root,
                index,
                Some(PWSTR(buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            );
            if r != ERROR_SUCCESS {
                break;
            }
            let sub = wide(&String::from_utf16_lossy(&buf[..len as usize]));
            let mut key = HKEY(std::ptr::null_mut());
            if RegOpenKeyExW(root, PCWSTR(sub.as_ptr()), Some(0), KEY_READ, &mut key)
                == ERROR_SUCCESS
            {
                if read_value(key, "Publisher").as_deref() != Some("Microsoft Windows") {
                    if let Some(path) = read_value(key, "ExecutablePath") {
                        let file = file_name(&path);
                        if !file.is_empty() && !SYSTEM_TRAY.contains(&file.as_str()) {
                            let tip = read_value(key, "InitialTooltip").unwrap_or_default();
                            let promoted = read_dword(key, "IsPromoted").unwrap_or(0) != 0;
                            out.push((file, tip.trim().to_string(), promoted));
                        }
                    }
                }
                let _ = RegCloseKey(key);
            }
            index += 1;
        }
        let _ = RegCloseKey(root);
    }
    out
}

fn read_binary(key: HKEY, name: &str) -> Option<Vec<u8>> {
    let n = wide(name);
    let mut ty = REG_BINARY;
    let mut size = 0u32;
    unsafe {
        let r = RegQueryValueExW(
            key,
            PCWSTR(n.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut size),
        );
        if r != ERROR_SUCCESS || ty != REG_BINARY || size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let r = RegQueryValueExW(
            key,
            PCWSTR(n.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        );
        if r != ERROR_SUCCESS {
            return None;
        }
        buf.truncate(size as usize);
        Some(buf)
    }
}

fn rot13(c: char) -> char {
    match c {
        'a'..='m' => char::from(c as u8 + 13),
        'n'..='z' => char::from(c as u8 - 13),
        'A'..='M' => char::from(c as u8 + 13),
        'N'..='Z' => char::from(c as u8 - 13),
        _ => c,
    }
}

/// Drive-letter paths ending in `.exe` inside a decoded blob.
fn exe_paths(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 3 < chars.len() {
        if chars[i].is_ascii_alphabetic() && chars[i + 1] == ':' && chars[i + 2] == '\\' {
            let mut j = i + 3;
            while j < chars.len() {
                let c = chars[j];
                if c.is_control() || matches!(c, '"' | '<' | '>' | '|' | '?' | '*') {
                    break;
                }
                j += 1;
            }
            let candidate: String = chars[i..j].iter().collect();
            if let Some(pos) = candidate
                .as_bytes()
                .windows(4)
                .rposition(|w| w.eq_ignore_ascii_case(b".exe"))
            {
                out.push(candidate[..pos + 4].to_string());
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

/// Executables from the shell's tray history. The blob is UTF-16 text with
/// letters rotated by 13; it exists on Windows versions that lack
/// `NotifyIconSettings`, and it also keeps icons the newer key forgets.
fn stream_names() -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let mut key = HKEY(std::ptr::null_mut());
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\TrayNotify"),
            Some(0),
            KEY_READ,
            &mut key,
        ) != ERROR_SUCCESS
        {
            return out;
        }
        if let Some(buf) = read_binary(key, "IconStreams") {
            let units: Vec<u16> = buf
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_le_bytes(c))
                .collect();
            let decoded: String = String::from_utf16_lossy(&units)
                .chars()
                .map(rot13)
                .collect();
            for path in exe_paths(&decoded) {
                let file = file_name(&path);
                if !file.is_empty() && !SYSTEM_TRAY.contains(&file.as_str()) {
                    out.push(file);
                }
            }
        }
        let _ = RegCloseKey(key);
    }
    out
}

fn processes() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let n = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let file = String::from_utf16_lossy(&entry.szExeFile[..n]).to_lowercase();
                if !file.is_empty() {
                    out.push((entry.th32ProcessID, file));
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn pretty(stem: &str) -> String {
    let mut out = String::with_capacity(stem.len());
    let mut upper = true;
    for c in stem.chars() {
        if c == '.' || c == '_' || c == '-' {
            out.push(' ');
            upper = true;
        } else {
            if upper {
                out.extend(c.to_uppercase());
                upper = false;
            } else {
                out.push(c);
            }
        }
    }
    out
}

fn display_name(exe: &str, tooltip: &str, path: Option<&str>) -> String {
    if !tooltip.is_empty() {
        return tooltip.to_string();
    }
    let mut base = path
        .map(names::friendly)
        .unwrap_or_default()
        .trim()
        .to_string();
    if base.is_empty() {
        let mut stem = exe.trim_end_matches(".exe");
        if stem.to_lowercase().ends_with(".root") {
            stem = &stem[..stem.len() - 5];
        }
        base = pretty(stem);
    } else if base.to_lowercase().ends_with(".root") {
        base.truncate(base.len() - 5);
    }
    let base = base.trim();
    if base.is_empty() {
        pretty(exe.trim_end_matches(".exe"))
    } else {
        base.to_string()
    }
}

struct LiveUiaIcon {
    name: String,
    uia_id: String,
    promoted: bool,
}

fn is_live_notify_icon(name: &str, aid: &str, from_overflow: bool) -> bool {
    let n = name.trim();
    if n.is_empty() {
        return false;
    }
    let a = aid.to_lowercase();
    if a == "systemtrayicon" || n.eq_ignore_ascii_case("show hidden icons") {
        return false;
    }
    if from_overflow {
        return true;
    }
    a.starts_with("notifyicon")
}

fn read_uia_window(uia: &IUIAutomation, hwnd: HWND, from_overflow: bool) -> Vec<LiveUiaIcon> {
    let mut out = Vec::new();
    unsafe {
        let Ok(root) = uia.ElementFromHandle(hwnd) else {
            return out;
        };
        let Ok(cond) = uia.CreateTrueCondition() else {
            return out;
        };
        let Ok(all) = root.FindAll(TreeScope_Descendants, &cond) else {
            return out;
        };
        let count = all.Length().unwrap_or(0);
        for i in 0..count {
            let Ok(el) = all.GetElement(i) else { continue };
            let Ok(ctrl) = el.CurrentControlType() else {
                continue;
            };
            if ctrl != UIA_ButtonControlTypeId {
                continue;
            }
            let name = el.CurrentName().map(|b| b.to_string()).unwrap_or_default();
            let aid = el
                .CurrentAutomationId()
                .map(|b| b.to_string())
                .unwrap_or_default();
            if !is_live_notify_icon(&name, &aid, from_overflow) {
                continue;
            }
            out.push(LiveUiaIcon {
                name: name.trim().to_string(),
                uia_id: aid,
                promoted: !from_overflow,
            });
        }
    }
    out
}

fn overflow_window() -> Option<HWND> {
    unsafe {
        FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None)
            .ok()
            .filter(|h| !h.0.is_null())
            .or_else(|| {
                FindWindowW(w!("NotifyIconOverflowWindow"), None)
                    .ok()
                    .filter(|h| !h.0.is_null())
            })
    }
}

struct ComGuard(bool);

impl ComGuard {
    fn init_sta() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn create_uia() -> Option<IUIAutomation2> {
    unsafe {
        let uia: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = uia.SetConnectionTimeout(200);
        let _ = uia.SetTransactionTimeout(250);
        Some(uia)
    }
}

/// Reads live notification-area icons directly from Windows UI Automation
/// (`Shell_TrayWnd` for pinned icons, `TopLevelWindowForOverflowXamlIsland` /
/// `NotifyIconOverflowWindow` for overflow icons).
fn read_live_uia_icons() -> Vec<LiveUiaIcon> {
    let _com = ComGuard::init_sta();
    let Some(uia) = create_uia() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(tb) = crate::shell::taskbar::real_tray() {
        out.extend(read_uia_window(&uia, tb, false));
    }
    if let Some(ov) = overflow_window() {
        out.extend(read_uia_window(&uia, ov, true));
    }
    out
}

fn match_process_for_uia(
    live: &LiveUiaIcon,
    reg: &[(String, String, bool)],
    running: &HashMap<String, (String, Vec<u32>)>,
) -> Option<(String, String, Vec<u32>)> {
    let lower_name = live.name.to_lowercase();
    let lower_id = live.uia_id.to_lowercase();
    for (file, tip, _) in reg {
        let Some((path, pids)) = running.get(file) else {
            continue;
        };
        let tip_l = tip.to_lowercase();
        let stem = file.trim_end_matches(".exe");
        if (!tip_l.is_empty()
            && (lower_name == tip_l || lower_name.contains(&tip_l) || tip_l.contains(&lower_name)))
            || (stem.len() >= 3 && (lower_name.contains(stem) || lower_id.contains(stem)))
        {
            return Some((file.clone(), path.clone(), pids.clone()));
        }
    }
    for (file, (path, pids)) in running {
        let stem = file.trim_end_matches(".exe");
        if stem.len() >= 3 && (lower_name.contains(stem) || lower_id.contains(stem)) {
            return Some((file.clone(), path.clone(), pids.clone()));
        }
    }
    None
}

/// Live notification-area icons read directly from Windows UI Automation when
/// available, with deduplicated fallback to `NotifyIconSettings` + running
/// processes if the shell's UIA tree is unavailable.
pub fn tray_apps(own_pid: u32) -> Vec<TrayApp> {
    let reg = registry_names();
    let mut running: HashMap<String, (String, Vec<u32>)> = HashMap::new();
    for (pid, file) in processes() {
        if pid == 0 || pid == own_pid || SYSTEM_TRAY.contains(&file.as_str()) {
            continue;
        }
        let Some(path) = enumerate::exe_path_of_pid(pid) else {
            continue;
        };
        let entry = running.entry(file).or_insert_with(|| (path, Vec::new()));
        entry.1.push(pid);
    }
    for (_, pids) in running.values_mut() {
        pids.sort_unstable();
        pids.dedup();
    }

    let live = uia_apps(&reg, &running);
    if crate::traylisten::active() {
        // Apps that ignore TaskbarCreated (or are elevated) never re-add their
        // icon to the listener; keep the ones Explorer still shows, if their
        // process is known.
        let mut out = from_listener(own_pid, &reg);
        for a in live {
            if !a.path.is_empty() && !is_system_tray(&a.exe) {
                out.push(a);
            }
        }
        return dedup_tray_apps(out);
    }
    if !live.is_empty() {
        return dedup_tray_apps(live);
    }
    let mut tips: HashMap<String, (String, bool)> = HashMap::new();
    if !reg.is_empty() {
        for (file, tip, promoted) in reg {
            let slot = tips.entry(file).or_insert_with(|| (String::new(), false));
            if slot.0.is_empty() && !tip.is_empty() {
                slot.0 = tip;
            }
            slot.1 |= promoted;
        }
    } else {
        for file in stream_names() {
            tips.entry(file).or_insert_with(|| (String::new(), false));
        }
    }
    if tips.is_empty() {
        return Vec::new();
    }
    let mut by_name: HashMap<String, TrayApp> = HashMap::new();
    for (exe, (path, pids)) in running {
        let Some((tip, promoted)) = tips.get(&exe) else {
            continue;
        };
        let name = display_name(&exe, tip, Some(&path));
        let name_key = name.trim().to_lowercase();
        if let Some(existing) = by_name.get_mut(&name_key) {
            existing.pids.extend(pids);
            existing.pids.sort_unstable();
            existing.pids.dedup();
            existing.promoted |= *promoted;
        } else {
            by_name.insert(
                name_key,
                TrayApp {
                    name,
                    exe,
                    path,
                    pids,
                    promoted: *promoted,
                    ..Default::default()
                },
            );
        }
    }
    let mut out: Vec<TrayApp> = by_name.into_values().collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn uia_apps(
    reg: &[(String, String, bool)],
    running: &HashMap<String, (String, Vec<u32>)>,
) -> Vec<TrayApp> {
    let live = read_live_uia_icons();
    let mut by_key: HashMap<String, TrayApp> = HashMap::new();
    for item in live {
        if item.name.to_lowercase().contains("azr") {
            continue;
        }
        let (exe, path, pids) = match_process_for_uia(&item, reg, running)
            .unwrap_or_else(|| (item.name.to_lowercase(), String::new(), Vec::new()));
        if is_system_tray(&exe) {
            continue;
        }
        let key = if !item.uia_id.is_empty() {
            item.uia_id.to_lowercase()
        } else {
            item.name.to_lowercase()
        };
        by_key.entry(key).or_insert(TrayApp {
            name: item.name,
            exe,
            path,
            pids,
            promoted: item.promoted,
            uia_id: item.uia_id,
            ..Default::default()
        });
    }
    let mut out: Vec<TrayApp> = by_key.into_values().collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Icons exactly as apps registered them with Shell_NotifyIcon, in the order
/// they were added. Hidden icons and Azr's own icon are left out.
fn from_listener(own_pid: u32, reg: &[(String, String, bool)]) -> Vec<TrayApp> {
    let mut out = Vec::new();
    for icon in crate::traylisten::icons() {
        if icon.hidden {
            continue;
        }
        let pid = crate::process::pid_of_window(icon.hwnd);
        if pid == 0 || pid == own_pid {
            continue;
        }
        let path = enumerate::exe_path_of_pid(pid).unwrap_or_default();
        let exe = file_name(&path);
        // Volume, network, Bluetooth, and built-in Windows/browser noise are
        // excluded so only real user tray apps appear.
        if is_system_tray(&exe) {
            continue;
        }
        let tip = icon.tip.lines().next().unwrap_or("").trim().to_string();
        let name = if tip.is_empty() {
            display_name(&exe, "", (!path.is_empty()).then_some(path.as_str()))
        } else {
            tip
        };
        let promoted = reg.iter().any(|(f, _, p)| *p && *f == exe);
        out.push(TrayApp {
            name,
            exe,
            path,
            pids: vec![pid],
            promoted,
            hwnd: icon.hwnd,
            uid: icon.uid,
            callback: icon.callback,
            version: icon.version,
            hicon: icon.hicon,
            ..Default::default()
        });
    }
    out
}

fn uia_invoke_in_window(hwnd: HWND, match_fn: &dyn Fn(&str, &str) -> bool) -> bool {
    let _com = ComGuard::init_sta();
    let Some(uia) = create_uia() else {
        return false;
    };
    unsafe {
        let Ok(root) = uia.ElementFromHandle(hwnd) else {
            return false;
        };
        let Ok(cond) = uia.CreateTrueCondition() else {
            return false;
        };
        let Ok(all) = root.FindAll(TreeScope_Descendants, &cond) else {
            return false;
        };
        let count = all.Length().unwrap_or(0);
        for i in 0..count {
            let Ok(el) = all.GetElement(i) else { continue };
            let name = el.CurrentName().map(|b| b.to_string()).unwrap_or_default();
            let aid = el
                .CurrentAutomationId()
                .map(|b| b.to_string())
                .unwrap_or_default();
            if !match_fn(&name, &aid) {
                continue;
            }
            if let Ok(pat) =
                el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            {
                if pat.Invoke().is_ok() {
                    return true;
                }
            }
        }
        false
    }
}

/// Attempts to invoke the real Windows notification-area icon for `app` via UI Automation.
pub fn invoke_uia(app: &TrayApp) -> bool {
    let want_id = app.uia_id.trim().to_lowercase();
    let want_name = app.name.trim().to_lowercase();
    let want_stem = app.exe.trim_end_matches(".exe").to_lowercase();
    let matcher = |name: &str, aid: &str| {
        if !want_id.is_empty() && aid.trim().to_lowercase() == want_id {
            return true;
        }
        let n = name.trim().to_lowercase();
        if n.is_empty() {
            return false;
        }
        let a = aid.to_lowercase();
        let is_tray_item = a.contains("notifyicon") || a.contains("systemtray") || a.is_empty();
        if !is_tray_item {
            return false;
        }
        (!want_name.is_empty()
            && (n == want_name || n.contains(&want_name) || want_name.contains(&n)))
            || (want_stem.len() >= 3 && n.contains(&want_stem))
    };
    let mut windows = Vec::new();
    if let Some(ov) = overflow_window() {
        windows.push(ov);
    }
    if let Some(tb) = crate::shell::taskbar::real_tray() {
        windows.push(tb);
    }
    for hwnd in windows {
        if uia_invoke_in_window(hwnd, &matcher) {
            return true;
        }
    }
    false
}

/// `(wParam, lParam)` of one tray callback message. NOTIFYICON_VERSION_4 packs
/// the screen anchor into wParam and the event plus icon id into lParam.
fn click_params(version: u32, uid: u32, anchor: (i32, i32), event: u32) -> (usize, isize) {
    if version >= 4 {
        let wp = (anchor.0 as u16 as usize) | ((anchor.1 as u16 as usize) << 16);
        let lp = (event & 0xFFFF) | ((uid & 0xFFFF) << 16);
        (wp, lp as isize)
    } else {
        (uid as usize, event as isize)
    }
}

/// Sends the mouse events of a click to the app that owns the icon, exactly
/// as Explorer would, so the app shows its own window or menu. Returns false
/// when the icon has no known owner window (it came from UI Automation).
pub fn send_click(app: &TrayApp, right: bool, anchor: (i32, i32)) -> bool {
    if app.hwnd == 0 || app.callback == 0 {
        return false;
    }
    let hwnd = HWND(app.hwnd as *mut _);
    unsafe {
        let pid = crate::process::pid_of_window(app.hwnd);
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        let _ = SetForegroundWindow(hwnd);
    }
    let v4 = app.version >= 4;
    let events: &[u32] = match (right, v4) {
        (false, false) => &[WM_LBUTTONDOWN, WM_LBUTTONUP],
        (false, true) => &[WM_LBUTTONDOWN, WM_LBUTTONUP, 0x400],
        (true, false) => &[WM_RBUTTONDOWN, WM_RBUTTONUP],
        (true, true) => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
    };
    let mut sent = true;
    for (i, &event) in events.iter().enumerate() {
        let (wp, lp) = click_params(app.version, app.uid, anchor, event);
        // Fails across UIPI (elevated owner); the caller then falls back.
        let ok = unsafe { PostMessageW(Some(hwnd), app.callback, WPARAM(wp), LPARAM(lp)) }.is_ok();
        if i == 0 {
            sent = ok;
        }
    }
    sent
}

pub fn running_input_app() -> Option<TrayApp> {
    let (pid, exe) = processes().into_iter().find(|(_, exe)| {
        matches!(
            exe.as_str(),
            "evkey.exe"
                | "evkey32.exe"
                | "evkey64.exe"
                | "evkeyarm64.exe"
                | "unikey.exe"
                | "unikeynt.exe"
                | "unikey64.exe"
                | "openkey.exe"
                | "gotiengviet.exe"
        )
    })?;
    let path = enumerate::exe_path_of_pid(pid)?;
    let name = if exe.starts_with("evkey") {
        "EVKey".to_string()
    } else if exe.starts_with("unikey") {
        "UniKey".to_string()
    } else {
        display_name(&exe, "", Some(&path))
    };
    Some(TrayApp {
        name,
        exe,
        path,
        pids: vec![pid],
        ..Default::default()
    })
}

fn icon_matches(app: &TrayApp, tooltip: &str) -> bool {
    let tooltip = tooltip.lines().next().unwrap_or("").trim();
    let app_name = app.name.lines().next().unwrap_or("").trim();
    let exe_name = app.exe.trim_end_matches(".exe");
    if tooltip.is_empty() {
        return false;
    }
    if tooltip.eq_ignore_ascii_case(app_name) || tooltip.eq_ignore_ascii_case(exe_name) {
        return true;
    }
    let tooltip = tooltip.to_lowercase();
    let base = app_name.split(" - ").next().unwrap_or("").to_lowercase();
    !base.is_empty()
        && tooltip.strip_prefix(&base).is_some_and(|tail| {
            tail.starts_with(" - ") || tail.starts_with(" — ") || tail.starts_with(": ")
        })
}

pub fn accessible_input_mode(app: &TrayApp, parse: impl Fn(&str) -> Option<char>) -> Option<char> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::*;
    use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, FindWindowW, GetClassNameW};

    unsafe extern "system" fn collect_automation_children(
        window: HWND,
        context: LPARAM,
    ) -> windows::core::BOOL {
        let mut class = [0u16; 72];
        let length = GetClassNameW(window, &mut class).max(0) as usize;
        let name = String::from_utf16_lossy(&class[..length]);
        if matches!(
            name.as_str(),
            "Windows.UI.Input.InputSite.WindowClass"
                | "Windows.UI.Composition.DesktopWindowContentBridge"
                | "TrayNotifyWnd"
        ) {
            let roots = &mut *(context.0 as *mut Vec<HWND>);
            roots.push(window);
        }
        true.into()
    }

    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return None;
    }
    let result = (|| unsafe {
        let client: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = client.SetConnectionTimeout(200);
        let _ = client.SetTransactionTimeout(250);
        let condition = client
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &UIA_ButtonControlTypeId.0.into())
            .ok()?;
        let mut windows = Vec::new();
        if let Some(tb) = crate::shell::taskbar::real_tray() {
            windows.push(tb);
        }
        for class in [
            w!("NotifyIconOverflowWindow"),
            w!("TopLevelWindowForOverflowXamlIsland"),
        ] {
            if let Ok(window) = FindWindowW(class, PCWSTR::null()) {
                windows.push(window);
            }
        }
        for window in windows {
            let mut roots = Vec::new();
            // When Explorer's taskbar is parked, its top-level automation
            // node is empty. The XAML input site's tree remains callable.
            let _ = EnumChildWindows(
                Some(window),
                Some(collect_automation_children),
                LPARAM((&mut roots as *mut Vec<HWND>) as isize),
            );
            roots.reverse();
            roots.push(window);
            for window in roots {
                let Ok(root) = client.ElementFromHandle(window) else {
                    continue;
                };
                let Ok(buttons) = root.FindAll(TreeScope_Descendants, &condition) else {
                    continue;
                };
                for button in (0..buttons.Length().unwrap_or(0).min(128))
                    .filter_map(|i| buttons.GetElement(i).ok())
                {
                    let Ok(name) = button.CurrentName() else {
                        continue;
                    };
                    let name = name.to_string();
                    if icon_matches(app, &name) {
                        let mode = parse(&name).or_else(|| {
                            button
                                .CurrentHelpText()
                                .ok()
                                .and_then(|tip| parse(&tip.to_string()))
                        });
                        if mode.is_some() {
                            return mode;
                        }
                    }
                }
            }
        }
        None
    })();
    unsafe { CoUninitialize() };
    result
}

/// Deliver EVKey's own tray click without revealing Explorer's taskbar.
pub fn switch_evkey_mode(app: &TrayApp) -> bool {
    evkey_tray_click(app, windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN)
}

fn evkey_tray_click(app: &TrayApp, event: u32) -> bool {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_USER,
    };

    // The tray callback is a private app message. Only use it with the
    // verified EVKey x64 build and the window owned by that running process.
    if app.exe != "evkey64.exe" || crate::wins::names::file_version(&app.path) != Some((6, 0, 5, 0))
    {
        return false;
    }
    let Ok(window) = (unsafe { FindWindowW(w!("EVKey_MainWnd"), PCWSTR::null()) }) else {
        return false;
    };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    app.pids.contains(&pid)
        && unsafe {
            PostMessageW(
                Some(window),
                WM_USER + 1,
                WPARAM(1000),
                LPARAM(event as isize),
            )
        }
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_params_encode_v4_and_legacy() {
        assert_eq!(
            click_params(4, 7, (100, 30), 0x0202),
            (100 | (30 << 16), 0x0202 | (7 << 16))
        );
        // Negative screen coordinates (monitor left of primary) keep 16 bits.
        assert_eq!(click_params(4, 1, (-1, 0), 0x7B).0, 0xFFFF);
        assert_eq!(click_params(0, 7, (100, 30), 0x0202), (7, 0x0202));
    }

    #[test]
    fn rot13_round_trips_paths() {
        let plain = "C:\\Users\\Caya\\AppData\\Local\\Discord\\Discord.exe";
        let coded: String = plain.chars().map(rot13).collect();
        assert_eq!(
            coded,
            "P:\\Hfref\\Pnln\\NccQngn\\Ybpny\\Qvfpbeq\\Qvfpbeq.rkr"
        );
        let back: String = coded.chars().map(rot13).collect();
        assert_eq!(back, plain);
    }

    #[test]
    fn finds_exe_paths_inside_blob() {
        let blob = "\u{14}\0P:\\Hfref\\Pnln\\NccQngn\\Ybpny\\Qvfpbeq\\Qvfpbeq.rkr\0\u{14}";
        let decoded: String = blob.chars().map(rot13).collect();
        assert_eq!(
            exe_paths(&decoded),
            vec!["C:\\Users\\Caya\\AppData\\Local\\Discord\\Discord.exe"]
        );
    }

    #[test]
    fn ignores_paths_without_exe() {
        assert!(exe_paths("C:\\Windows\\notepad.txt").is_empty());
    }

    #[test]
    fn exe_paths_handles_unicode_case_expansion() {
        // Turkish dotted capital I ('\u{0130}', 2 UTF-8 bytes) lowercases to
        // "i\u{0307}" (3 UTF-8 bytes), which must not cause a byte-index panic.
        let path = "C:\\Users\\\u{0130}stanbul\\App\\Tool.EXE trailing";
        assert_eq!(
            exe_paths(path),
            vec!["C:\\Users\\\u{0130}stanbul\\App\\Tool.EXE"]
        );
    }

    #[test]
    fn display_name_falls_back_through_sources() {
        assert_eq!(display_name("x.exe", "Nice Name", None), "Nice Name");
        assert_eq!(display_name("whatsapp.root.exe", "", None), "Whatsapp");
    }

    #[test]
    fn dedup_filters_system_tray_and_merges_duplicates() {
        let apps = vec![
            TrayApp {
                name: "Microsoft Edge".into(),
                exe: "msedge.exe".into(),
                pids: vec![10],
                ..Default::default()
            },
            TrayApp {
                name: "Phoneexperiencehost".into(),
                exe: "PhoneExperienceHost.exe".into(),
                pids: vec![11],
                ..Default::default()
            },
            TrayApp {
                name: "AWING Auto-Connect".into(),
                exe: "pythonw.exe".into(),
                pids: vec![20],
                ..Default::default()
            },
            TrayApp {
                name: "AWING Auto-Connect".into(),
                exe: "pythonw.exe".into(),
                pids: vec![21],
                hwnd: 1234,
                callback: 0x8001,
                hicon: 99,
                ..Default::default()
            },
            TrayApp {
                name: "Other Python Tool".into(),
                exe: "pythonw.exe".into(),
                pids: vec![22],
                ..Default::default()
            },
            TrayApp {
                name: "NVIDIA Settings".into(),
                exe: "nvcontainer.exe".into(),
                pids: vec![30],
                uia_id: "id1".into(),
                ..Default::default()
            },
            TrayApp {
                name: "NVIDIA Settings".into(),
                exe: "nvcontainer.exe".into(),
                pids: vec![31],
                uia_id: "id2".into(),
                ..Default::default()
            },
        ];
        let out = dedup_tray_apps(apps);
        let names: Vec<&str> = out.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["AWING Auto-Connect", "NVIDIA Settings", "Other Python Tool"]
        );
        assert_eq!(out[0].pids, vec![20, 21]);
        assert_eq!(out[0].hicon, 99);
        assert_eq!(out[1].pids, vec![30, 31]);
    }
}
