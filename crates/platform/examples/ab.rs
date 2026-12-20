use azr_platform::shell::appbar;
use windows::core::w;
use windows::Win32::UI::WindowsAndMessaging::*;
fn main() {
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"), w!("ab"), WS_POPUP | WS_VISIBLE,
            0, 0, 1920, 30, None, None, None, None,
        ).unwrap();
        if std::env::args().any(|a| a == "--listen") {
            azr_platform::traylisten::start(0, 0);
            std::thread::sleep(std::time::Duration::from_millis(1500));
            println!("listener active={}", azr_platform::traylisten::active());
        }
        println!("before {:?}", appbar::work_area());
        println!("{:?}", appbar::reserve_top(hwnd, 1920, 30));
        std::thread::sleep(std::time::Duration::from_secs(1));
        println!("after {:?}", appbar::work_area());
        appbar::release_top();
    }
}
