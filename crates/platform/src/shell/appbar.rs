use std::sync::atomic::{AtomicIsize, Ordering};
use windows::core::w;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW;

static BOTTOM: AtomicIsize = AtomicIsize::new(0);
static TOP: AtomicIsize = AtomicIsize::new(0);

fn data(h: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: h,
        ..Default::default()
    }
}

fn reserve(
    slot: &AtomicIsize,
    hwnd: HWND,
    top_edge: bool,
    screen_w: i32,
    screen_h: i32,
    strip_h: i32,
) -> Option<i32> {
    crate::traylisten::with_real_first(|| reserve_inner(slot, hwnd, top_edge, screen_w, screen_h, strip_h))
}

fn reserve_inner(
    slot: &AtomicIsize,
    hwnd: HWND,
    top_edge: bool,
    screen_w: i32,
    screen_h: i32,
    strip_h: i32,
) -> Option<i32> {
    unsafe {
        let mut abd = data(hwnd);
        abd.uCallbackMessage = RegisterWindowMessageW(w!("AzrAppBar"));
        if slot.load(Ordering::Relaxed) != hwnd.0 as isize {
            let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
            let n = SHAppBarMessage(ABM_NEW, &mut abd);
            crate::log::line("appbar", &format!("NEW={n} size={} vis={}", abd.cbSize, windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd).as_bool()));
            if n == 0 {
                return None;
            }
            slot.store(hwnd.0 as isize, Ordering::Relaxed);
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let bounds = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcMonitor
        } else {
            RECT {
                left: 0,
                top: 0,
                right: screen_w,
                bottom: screen_h,
            }
        };
        if top_edge {
            abd.uEdge = ABE_TOP;
            abd.rc = RECT {
                bottom: bounds.top + strip_h,
                ..bounds
            };
            SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            let q = abd.rc;
            abd.rc.bottom = abd.rc.top + strip_h;
            SHAppBarMessage(ABM_SETPOS, &mut abd);
            crate::log::line("appbar", &format!("top mon=({},{},{},{}) query=({},{},{},{}) set=({},{},{},{}) hwnd={:?}", bounds.left,bounds.top,bounds.right,bounds.bottom,q.left,q.top,q.right,q.bottom,abd.rc.left,abd.rc.top,abd.rc.right,abd.rc.bottom,hwnd.0));
            Some(abd.rc.bottom)
        } else {
            abd.uEdge = ABE_BOTTOM;
            abd.rc = RECT {
                top: bounds.bottom - strip_h,
                ..bounds
            };
            SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            abd.rc.top = abd.rc.bottom - strip_h;
            SHAppBarMessage(ABM_SETPOS, &mut abd);
            Some(abd.rc.top)
        }
    }
}

pub fn reserve_bottom(hwnd: HWND, screen_w: i32, screen_h: i32, strip_h: i32) -> Option<i32> {
    reserve(&BOTTOM, hwnd, false, screen_w, screen_h, strip_h)
}

pub fn reserve_top(hwnd: HWND, screen_w: i32, strip_h: i32) -> Option<i32> {
    reserve(&TOP, hwnd, true, screen_w, 0, strip_h)
}

fn remove(slot: &AtomicIsize) {
    let h = slot.swap(0, Ordering::Relaxed);
    if h != 0 {
        crate::traylisten::with_real_first(|| unsafe {
            let mut abd = data(HWND(h as *mut _));
            SHAppBarMessage(ABM_REMOVE, &mut abd);
        });
    }
}

pub fn release_top() {
    remove(&TOP);
}

pub fn release_bottom() {
    remove(&BOTTOM);
}

pub fn release() {
    remove(&BOTTOM);
    remove(&TOP);
}

/// Maximized windows that were already open do not always shrink when the top strip is
/// reserved (Electron apps, etc.) and stay under the bar. Re-fit them to the monitor work area.
/// Fullscreen (no caption/thick frame) windows are left alone.
pub fn refit_maximized() {
    use windows::core::BOOL;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn each(w: HWND, _: LPARAM) -> BOOL {
        if !IsWindowVisible(w).as_bool() || !IsZoomed(w).as_bool() {
            return BOOL(1);
        }
        let style = GetWindowLongW(w, GWL_STYLE) as u32;
        if style & (WS_THICKFRAME.0 | WS_CAPTION.0) == 0 {
            return BOOL(1);
        }
        let mut r = RECT::default();
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetWindowRect(w, &mut r).is_err()
            || !GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), &mut info).as_bool()
        {
            return BOOL(1);
        }
        let work = info.rcWork;
        // Invisible resize border of a maximized window sticks out past the work area.
        let b = (work.left - r.left).max(0);
        if r.top < work.top - b {
            let _ = SetWindowPos(
                w,
                None,
                work.left - b,
                work.top - b,
                work.right - work.left + 2 * b,
                work.bottom - work.top + 2 * b,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        BOOL(1)
    }
    let _ = unsafe { EnumWindows(Some(each), LPARAM(0)) };
}

pub fn work_area() -> (i32, i32, i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    let mut r = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    (r.left, r.top, r.right, r.bottom)
}
