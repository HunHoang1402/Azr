//! Receives notification-area icon messages the way the shell does.
//!
//! `Shell_NotifyIcon` sends `WM_COPYDATA` to the first top-level window of
//! class `Shell_TrayWnd`. This module registers a hidden topmost window of
//! that class, records each icon (owner window, id, callback message, version,
//! tooltip) and forwards every message unchanged to Explorer's real taskbar,
//! so the Windows tray keeps working. The window disappears with the process,
//! after which apps talk to Explorer directly again.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowExW, FindWindowW, GetMessageW,
    GetWindowRect, IsWindow, PostMessageW, RegisterClassW, RegisterWindowMessageW,
    SendMessageTimeoutW, SetTimer, SetWindowPos, TranslateMessage, HWND_BROADCAST, HWND_MESSAGE,
    HWND_NOTOPMOST, HWND_TOPMOST, MSG, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WM_COMMAND,
    WM_COPYDATA, WM_SYSCOMMAND, WM_TIMER, WM_USER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

const SIGNATURE: u32 = 0x3475_3423;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x01;
const T_KEEP_TOP: usize = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrayIcon {
    pub hwnd: isize,
    pub uid: u32,
    pub callback: u32,
    pub version: u32,
    pub hicon: u32,
    pub tip: String,
    pub hidden: bool,
    pub guid: Option<[u8; 16]>,
}

/// One decoded `NOTIFYICONDATA` as Shell_NotifyIcon marshals it: handles are
/// always 32-bit, whatever the sender's bitness.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Nid {
    hwnd: u32,
    uid: u32,
    flags: u32,
    callback: u32,
    hicon: u32,
    tip: String,
    state: u32,
    state_mask: u32,
    version: u32,
    guid: Option<[u8; 16]>,
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn wstr_at(b: &[u8], off: usize, chars: usize) -> String {
    let end = (off + chars * 2).min(b.len());
    let Some(raw) = b.get(off..end) else {
        return String::new();
    };
    let w: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf16_lossy(&w)
}

/// Parses a `SHELLTRAYDATA` payload: signature, message, NOTIFYICONDATA32.
fn parse(data: &[u8]) -> Option<(u32, Nid)> {
    if u32_at(data, 0)? != SIGNATURE {
        return None;
    }
    let msg = u32_at(data, 4)?;
    let n = &data[8..];
    let cb = u32_at(n, 0)? as usize;
    let n = &n[..cb.min(n.len())];
    // NOTIFYICONDATA v1 (88 bytes) has a 64-char tip; later versions 128.
    let tip_chars = if cb >= 280 { 128 } else { 64 };
    let guid = n
        .get(936..952)
        .map(|g| <[u8; 16]>::try_from(g).unwrap())
        .filter(|g| g.iter().any(|&x| x != 0));
    Some((
        msg,
        Nid {
            hwnd: u32_at(n, 4)?,
            uid: u32_at(n, 8)?,
            flags: u32_at(n, 12)?,
            callback: u32_at(n, 16).unwrap_or(0),
            hicon: u32_at(n, 20).unwrap_or(0),
            tip: wstr_at(n, 24, tip_chars),
            state: u32_at(n, 280).unwrap_or(0),
            state_mask: u32_at(n, 284).unwrap_or(0),
            version: u32_at(n, 800).unwrap_or(0),
            guid,
        },
    ))
}

fn same(icon: &TrayIcon, nid: &Nid) -> bool {
    if nid.flags & NIF_GUID != 0 {
        if let Some(g) = nid.guid {
            return icon.guid == Some(g);
        }
    }
    icon.hwnd == nid.hwnd as isize && icon.uid == nid.uid
}

/// Applies one Shell_NotifyIcon message to the icon list. Returns true when
/// the visible list changed.
fn apply(icons: &mut Vec<TrayIcon>, msg: u32, nid: &Nid) -> bool {
    let pos = icons.iter().position(|i| same(i, nid));
    match msg {
        NIM_DELETE => match pos {
            Some(i) => {
                icons.remove(i);
                true
            }
            None => false,
        },
        NIM_SETVERSION => {
            if let Some(i) = pos {
                icons[i].version = nid.version;
            }
            false
        }
        NIM_ADD | NIM_MODIFY => {
            let i = match (pos, msg) {
                (Some(i), _) => i,
                (None, NIM_ADD) => {
                    icons.push(TrayIcon {
                        hwnd: nid.hwnd as isize,
                        uid: nid.uid,
                        guid: if nid.flags & NIF_GUID != 0 {
                            nid.guid
                        } else {
                            None
                        },
                        ..Default::default()
                    });
                    icons.len() - 1
                }
                _ => return false,
            };
            let before = icons[i].clone();
            let ic = &mut icons[i];
            if nid.flags & NIF_MESSAGE != 0 {
                ic.callback = nid.callback;
            }
            if nid.flags & NIF_ICON != 0 {
                ic.hicon = nid.hicon;
            }
            if nid.flags & NIF_TIP != 0 {
                ic.tip = nid.tip.clone();
            }
            if nid.flags & NIF_STATE != 0 && nid.state_mask & NIS_HIDDEN != 0 {
                ic.hidden = nid.state & NIS_HIDDEN != 0;
            }
            // Icon images and tooltips change constantly (CPU meters, unread
            // counts); only presence and click routing affect the menu bar.
            msg == NIM_ADD || ic.hidden != before.hidden || ic.callback != before.callback
        }
        _ => false,
    }
}

static ICONS: Mutex<Vec<TrayIcon>> = Mutex::new(Vec::new());
static STARTED: AtomicBool = AtomicBool::new(false);
static OWN: AtomicIsize = AtomicIsize::new(0);
static NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);
static NOTIFY_MSG: AtomicU32 = AtomicU32::new(0);

fn icons_lock() -> std::sync::MutexGuard<'static, Vec<TrayIcon>> {
    ICONS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Current icons whose owner window is still alive, in the order they were added.
pub fn icons() -> Vec<TrayIcon> {
    let mut list = icons_lock();
    list.retain(|i| unsafe { IsWindow(Some(HWND(i.hwnd as *mut _))).as_bool() });
    list.clone()
}

/// True once the listener window exists and is first in line for tray messages.
pub fn active() -> bool {
    let own = OWN.load(Ordering::Relaxed);
    own != 0 && unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.is_ok_and(|h| h.0 as isize == own)
}

/// Runs `f` with the stand-in dropped out of the topmost band, so the shell's own
/// appbar calls (`SHAppBarMessage` looks `Shell_TrayWnd` up by class) reach Explorer
/// instead of being swallowed by the stand-in. `keep_on_top` restores it within 1 s.
// ponytail: other apps' tray messages in this few-ms window go to Explorer directly.
pub fn with_real_first<R>(f: impl FnOnce() -> R) -> R {
    let mut own = OWN.load(Ordering::Relaxed);
    // Right after `start` the stand-in may already be findable by class before OWN is
    // stored; calling now would hit it. Give the listener thread a moment to publish it.
    for _ in 0..50 {
        if own != 0 || !STARTED.load(Ordering::Acquire) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        own = OWN.load(Ordering::Relaxed);
    }
    if own == 0 {
        return f();
    }
    let h = HWND(own as *mut _);
    let place = |after| unsafe {
        let _ = SetWindowPos(h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    };
    place(HWND_NOTOPMOST);
    let r = f();
    place(HWND_TOPMOST);
    r
}

fn notify() {
    let h = NOTIFY_HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(h as *mut _)),
                NOTIFY_MSG.load(Ordering::Relaxed),
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

fn forward(msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(real) = crate::shell::taskbar::real_tray() else {
        return LRESULT(0);
    };
    let mut result = 0usize;
    unsafe {
        SendMessageTimeoutW(real, msg, wp, lp, SMTO_ABORTIFHUNG, 3000, Some(&mut result));
    }
    LRESULT(result as isize)
}

/// Keeps the stand-in first in line for tray messages and gives it the real
/// taskbar's rectangle, so other apps that look the taskbar up by class name
/// and read its size or position still get Explorer's values.
fn keep_on_top(hwnd: HWND) {
    let mut r = RECT::default();
    let real =
        crate::shell::taskbar::real_tray().filter(|&t| unsafe { GetWindowRect(t, &mut r) }.is_ok());
    let mut own = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut own) };
    let first = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.is_ok_and(|h| h == hwnd);
    let same_rect = real.is_none() || own == r;
    if first && same_rect {
        return;
    }
    let mut flags = SWP_NOACTIVATE;
    if real.is_none() {
        flags |= SWP_NOMOVE | SWP_NOSIZE;
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            flags,
        );
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COPYDATA => {
            if lp.0 == 0 {
                return LRESULT(0);
            }
            let cds = &*(lp.0 as *const COPYDATASTRUCT);
            if cds.dwData == 1 && !cds.lpData.is_null() {
                let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                let res = forward(msg, wp, lp);
                if let Some((mut m, nid)) = parse(data) {
                    let mut list = icons_lock();
                    // An app that registered before Azr started and never
                    // re-adds still updates its icon: once Explorer accepts
                    // the modify, the icon exists, so record it.
                    if m == NIM_MODIFY && res.0 != 0 && !list.iter().any(|i| same(i, &nid)) {
                        m = NIM_ADD;
                    }
                    let changed = apply(&mut list, m, &nid);
                    drop(list);
                    if changed {
                        notify();
                    }
                }
                return res;
            }
            forward(msg, wp, lp)
        }
        WM_TIMER if wp.0 == T_KEEP_TOP => {
            keep_on_top(hwnd);
            LRESULT(0)
        }
        // Anything else apps send to "the taskbar" belongs to Explorer.
        WM_COMMAND | WM_SYSCOMMAND => forward(msg, wp, lp),
        m if (WM_USER..0xC000).contains(&m) => forward(msg, wp, lp),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Starts the listener thread once. `notify_msg` is posted to `notify_hwnd`
/// whenever the icon list changes.
pub fn start(notify_hwnd: isize, notify_msg: u32) {
    NOTIFY_HWND.store(notify_hwnd, Ordering::Relaxed);
    NOTIFY_MSG.store(notify_msg, Ordering::Relaxed);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| unsafe {
        let Ok(hi) = GetModuleHandleW(None) else {
            return;
        };
        let class = w!("Shell_TrayWnd");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: hi.into(),
            lpszClassName: class,
            ..Default::default()
        });
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            w!("Azr tray listener"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hi.into()),
            None,
        ) else {
            crate::log::line("traylisten", "window creation failed");
            return;
        };
        OWN.store(hwnd.0 as isize, Ordering::Relaxed);
        keep_on_top(hwnd);
        SetTimer(Some(hwnd), T_KEEP_TOP, 1000, None);
        // Ask running apps to re-add their icons so they reach this window.
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let _ = PostMessageW(Some(HWND_BROADCAST), created, WPARAM(0), LPARAM(0));
        // HWND_BROADCAST skips message-only windows, which many apps use for
        // their tray icon; post to those directly.
        let mut child = None;
        while let Ok(w) = FindWindowExW(Some(HWND_MESSAGE), child, None, None) {
            let _ = PostMessageW(Some(w), created, WPARAM(0), LPARAM(0));
            child = Some(w);
        }
        crate::log::line("traylisten", &format!("started active={}", active()));
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(
        msg: u32,
        hwnd: u32,
        uid: u32,
        flags: u32,
        cb: u32,
        tip: &str,
        state: u32,
    ) -> Vec<u8> {
        let mut n = vec![0u8; 956];
        n[0..4].copy_from_slice(&956u32.to_le_bytes());
        n[4..8].copy_from_slice(&hwnd.to_le_bytes());
        n[8..12].copy_from_slice(&uid.to_le_bytes());
        n[12..16].copy_from_slice(&flags.to_le_bytes());
        n[16..20].copy_from_slice(&cb.to_le_bytes());
        n[20..24].copy_from_slice(&0x1234u32.to_le_bytes());
        for (i, c) in tip.encode_utf16().enumerate() {
            n[24 + i * 2..26 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        n[280..284].copy_from_slice(&state.to_le_bytes());
        n[284..288].copy_from_slice(&NIS_HIDDEN.to_le_bytes());
        let mut d = Vec::new();
        d.extend_from_slice(&SIGNATURE.to_le_bytes());
        d.extend_from_slice(&msg.to_le_bytes());
        d.extend(n);
        d
    }

    #[test]
    fn add_modify_hide_and_delete_track_the_icon() {
        let all = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_STATE;
        let mut icons = Vec::new();

        let (m, nid) = parse(&payload(NIM_ADD, 0x500, 7, all, 0x8001, "Discord", 0)).unwrap();
        assert!(apply(&mut icons, m, &nid));
        assert_eq!(icons.len(), 1);
        assert_eq!(
            (
                icons[0].hwnd,
                icons[0].uid,
                icons[0].callback,
                icons[0].hicon
            ),
            (0x500, 7, 0x8001, 0x1234)
        );
        assert_eq!(icons[0].tip, "Discord");
        assert!(!icons[0].hidden);

        let (m, nid) = parse(&payload(
            NIM_MODIFY,
            0x500,
            7,
            NIF_TIP,
            0,
            "Discord - 2 new",
            0,
        ))
        .unwrap();
        assert!(
            !apply(&mut icons, m, &nid),
            "tooltip change alone does not notify"
        );
        assert_eq!(icons[0].tip, "Discord - 2 new");
        assert_eq!(icons[0].callback, 0x8001, "fields without a flag are kept");

        let (m, nid) = parse(&payload(NIM_MODIFY, 0x500, 7, NIF_STATE, 0, "", NIS_HIDDEN)).unwrap();
        assert!(apply(&mut icons, m, &nid));
        assert!(icons[0].hidden);

        let (m, nid) = parse(&payload(NIM_MODIFY, 0x999, 1, NIF_TIP, 0, "x", 0)).unwrap();
        assert!(
            !apply(&mut icons, m, &nid),
            "modify of unknown icon is ignored"
        );

        let (m, nid) = parse(&payload(NIM_DELETE, 0x500, 7, 0, 0, "", 0)).unwrap();
        assert!(apply(&mut icons, m, &nid));
        assert!(icons.is_empty());
    }

    #[test]
    fn rejects_foreign_copydata() {
        let mut d = payload(NIM_ADD, 1, 1, 0, 0, "", 0);
        d[0] = 0;
        assert!(parse(&d).is_none());
        assert!(parse(&[1, 2, 3]).is_none());
    }

    #[test]
    fn copydata_null_lparam_returns_zero() {
        let res = unsafe { proc(HWND::default(), WM_COPYDATA, WPARAM(0), LPARAM(0)) };
        assert_eq!(res.0, 0);
    }
}
