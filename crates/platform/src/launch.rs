use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_ESCAPE,
};
use windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetForegroundWindow, GetWindowThreadProcessId, PostMessageW, SC_TASKLIST,
    SW_SHOWNORMAL, WM_SYSCOMMAND,
};

fn off_thread(job: impl FnOnce() + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("Azr-launch".into())
        .spawn(move || {
            use windows::Win32::System::Com::{
                CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            };
            let com =
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
                    .is_ok();
            job();
            if com {
                unsafe { CoUninitialize() };
            }
        });
    if let Err(e) = spawned {
        crate::log::line("launch", &format!("thread gagal: {e}"));
    }
}

fn shell_options(file: &HSTRING, params: Option<&HSTRING>) -> SHELLEXECUTEINFOW {
    SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: params.map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    }
}

fn dispatch_with_verb(file: String, params: Option<String>, verb: &'static str) {
    off_thread(move || {
        let target = HSTRING::from(file.as_str());
        let parameters = params.map(HSTRING::from);
        let mut exec = shell_options(&target, parameters.as_ref());
        let verb = HSTRING::from(verb);
        exec.lpVerb = PCWSTR(verb.as_ptr());
        match unsafe { ShellExecuteExW(&mut exec) } {
            Ok(()) => crate::log::line("launch", "Windows accepted the launch request"),
            Err(error) => crate::log::line(
                "launch",
                &format!("Windows rejected the launch request: {error}"),
            ),
        }
    });
}

fn dispatch(file: String, params: Option<String>) {
    dispatch_with_verb(file, params, "open");
}

pub fn run_as_administrator(path: &str) {
    dispatch_with_verb(path.to_string(), None, "runas");
}

pub fn file_properties(path: &str) {
    use windows::core::BSTR;
    use windows::Win32::{
        System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
        UI::Shell::{IShellDispatch, Shell},
    };
    let path = std::path::PathBuf::from(path);
    let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    // The shell property sheet can belong to its calling STA. Keep it on
    // Azr's existing UI message loop so the window survives the invocation.
    let show = || unsafe {
        let shell: IShellDispatch = CoCreateInstance(&Shell, None, CLSCTX_INPROC_SERVER)?;
        let directory = BSTR::from(directory.to_string_lossy().as_ref());
        let folder = shell.NameSpace(&directory.into())?;
        let name = BSTR::from(name.to_string_lossy().as_ref());
        let file = folder.ParseName(&name)?;
        file.InvokeVerb(&BSTR::from("properties").into())
    };
    match show() {
        Ok(()) => crate::log::line("launch", "Windows file properties requested"),
        Err(error) => crate::log::line(
            "launch",
            &format!("Windows file properties failed: {error}"),
        ),
    }
}
pub struct AppMenu {
    pub executable: Option<String>,
    pub actions: Vec<(u32, String, String)>,
    pick: std::sync::mpsc::Sender<u32>,
}

impl AppMenu {
    pub fn invoke(self, id: u32) {
        let _ = self.pick.send(id);
    }
}

fn is_launch_verb(verb: &str) -> bool {
    matches!(
        verb,
        "runas"
            | "runasuser"
            | "opennew"
            | "opennewwindow"
            | "opencontaining"
            | "explore"
            | "taskbarpin"
            | "taskbarunpin"
            | "startpin"
            | "startunpin"
    )
}

fn registered_executable(path: &str) -> Option<String> {
    use std::path::Path;
    use windows::{
        core::{Interface, BSTR, GUID},
        Win32::{
            System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
            UI::Shell::{
                FolderItem2, IShellDispatch, SHGetKnownFolderPath, Shell, KF_FLAG_DEFAULT,
            },
        },
    };
    let id = path.strip_prefix(r"shell:AppsFolder\")?;
    if let Some((folder, relative)) = id.strip_prefix('{').and_then(|id| id.split_once(r"}\")) {
        if let Ok(folder) = GUID::try_from(folder) {
            let ptr = unsafe { SHGetKnownFolderPath(&folder, KF_FLAG_DEFAULT, None).ok()? };
            let root = unsafe { ptr.to_string().ok() };
            unsafe { CoTaskMemFree(Some(ptr.0.cast())) };
            let full = Path::new(&root?).join(relative);
            return Some(full.to_string_lossy().into_owned());
        }
    }
    unsafe {
        let shell: IShellDispatch = CoCreateInstance(&Shell, None, CLSCTX_INPROC_SERVER).ok()?;
        let folder = shell
            .NameSpace(&BSTR::from("shell:AppsFolder").into())
            .ok()?;
        let item: FolderItem2 = folder.ParseName(&BSTR::from(id)).ok()?.cast().ok()?;
        let value = item
            .ExtendedProperty(&BSTR::from("System.Link.TargetParsingPath"))
            .ok()?;
        Some(BSTR::try_from(&value).ok()?.to_string())
    }
}

pub fn app_menu(path: String, owner: isize, notify: impl FnOnce(AppMenu) + Send + 'static) {
    use std::{path::Path, sync::mpsc};
    use windows::{
        core::{Interface, PCSTR, PSTR},
        Win32::{
            Foundation::HWND,
            Storage::EnhancedStorage::PKEY_Link_TargetParsingPath,
            UI::{
                Shell::{
                    BHID_LinkTargetItem, BHID_SFUIObject, IContextMenu, IShellItem, IShellItem2,
                    SHCreateItemFromParsingName, CMINVOKECOMMANDINFO, GCS_VERBW, SIGDN_FILESYSPATH,
                },
                WindowsAndMessaging::{CreatePopupMenu, DestroyMenu},
            },
        },
    };
    off_thread(move || {
        let parsing_name = path.strip_prefix(r"shell:AppsFolder\").map_or_else(
            || path.clone(),
            |id| format!(r"::{{4234D49B-0245-4DF3-B780-3893943456E1}}\{id}"),
        );
        let item: Option<IShellItem> =
            unsafe { SHCreateItemFromParsingName(&HSTRING::from(parsing_name), None).ok() };
        let target = item.as_ref().and_then(|item| unsafe {
            item.BindToHandler::<_, IShellItem>(None, &BHID_LinkTargetItem)
                .ok()
        });
        let resolve = |item: &IShellItem| unsafe {
            use windows::Win32::System::Com::CoTaskMemFree;
            let ptr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let value = ptr.to_string().ok();
            CoTaskMemFree(Some(ptr.0.cast()));
            value
        };
        let valid_executable = |name: String| {
            let path = Path::new(&name);
            (crate::apps::executable(path) && path.is_file()).then_some(name)
        };
        let executable = target
            .as_ref()
            .and_then(resolve)
            .and_then(valid_executable)
            .or_else(|| item.as_ref().and_then(resolve).and_then(valid_executable))
            .or_else(|| {
                let item = item.as_ref()?.cast::<IShellItem2>().ok()?;
                let ptr = unsafe { item.GetString(&PKEY_Link_TargetParsingPath).ok()? };
                let text = unsafe { ptr.to_string().ok() };
                unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(ptr.0.cast())) };
                text.and_then(valid_executable)
            })
            .or_else(|| registered_executable(&path).and_then(valid_executable))
            .or_else(|| {
                Path::new(&path)
                    .is_absolute()
                    .then(|| path.clone())
                    .and_then(valid_executable)
            });
        let binding = |item: &IShellItem| unsafe {
            item.BindToHandler::<_, IContextMenu>(None, &BHID_SFUIObject)
                .ok()
        };
        let context = item.as_ref().and_then(binding).or_else(|| {
            let exe = executable.as_deref()?;
            let file: IShellItem =
                unsafe { SHCreateItemFromParsingName(&HSTRING::from(exe), None).ok()? };
            binding(&file)
        });
        const FIRST: u32 = 1;
        const LAST: u32 = 0x7FFF;
        let mut actions = Vec::new();
        let native_menu = context
            .as_ref()
            .and_then(|_| unsafe { CreatePopupMenu().ok() });
        if let (Some(context), Some(menu)) = (&context, native_menu) {
            unsafe {
                let mut entries = Vec::new();
                if context.QueryContextMenu(menu, 0, FIRST, LAST, 0).is_ok() {
                    crate::menus::collect(menu, 0, &mut entries);
                }
                for entry in entries
                    .into_iter()
                    .filter(|entry| entry.enabled && (FIRST..=LAST).contains(&entry.id))
                {
                    let mut buffer = [0u16; 128];
                    let id = entry.id - FIRST;
                    if context
                        .GetCommandString(
                            id as usize,
                            GCS_VERBW,
                            None,
                            PSTR(buffer.as_mut_ptr().cast()),
                            buffer.len() as u32,
                        )
                        .is_ok()
                    {
                        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
                        let verb = String::from_utf16_lossy(&buffer[..end]).to_ascii_lowercase();
                        if is_launch_verb(&verb)
                            && !actions.iter().any(|(_, label, _)| label == &entry.label)
                        {
                            actions.push((id, entry.label, verb));
                        }
                    }
                }
            }
        }
        let (pick, selected) = mpsc::channel();
        let has_actions = !actions.is_empty();
        notify(AppMenu {
            executable,
            actions,
            pick,
        });
        if let (Some(context), Some(id)) =
            (context, has_actions.then(|| selected.recv().ok()).flatten())
        {
            let command = CMINVOKECOMMANDINFO {
                cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                hwnd: HWND(owner as *mut _),
                lpVerb: PCSTR(id as usize as *const u8),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            if let Err(error) = unsafe { context.InvokeCommand(&command) } {
                crate::log::line("launch", &format!("Windows action failed: {error}"));
            }
        }
        if let Some(menu) = native_menu {
            unsafe {
                let _ = DestroyMenu(menu);
            }
        }
    });
}

/// PowerShell 5.1 installs ISE beside the console executable when available.
pub fn powershell_ise_for(path: &str) -> Option<String> {
    let path = std::path::Path::new(path);
    let root = std::env::var_os("SystemRoot")?;
    let console =
        std::path::Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if !path.to_str()?.eq_ignore_ascii_case(console.to_str()?) {
        return None;
    }
    let ise = path.with_file_name("powershell_ise.exe");
    ise.is_file().then(|| ise.to_string_lossy().into_owned())
}
pub fn open(path: &str) {
    dispatch(path.to_owned(), None);
}

pub fn is_start_open() -> bool {
    let mut pid = 0u32;
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        GetWindowThreadProcessId(fg, Some(&mut pid));
    }
    let Some(path) = crate::wins::enumerate::exe_path_of_pid(pid) else {
        return false;
    };
    let file = path.rsplit('\\').next().unwrap_or("").to_lowercase();
    file == "startmenuexperiencehost.exe" || file == "searchhost.exe"
}

fn tap(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let seq = [key(Default::default()), key(KEYEVENTF_KEYUP)];
    unsafe {
        SendInput(&seq, std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn toggle_start(was_open_at_press: bool) {
    if is_start_open() {
        tap(VK_ESCAPE);
    } else if !was_open_at_press {
        if let Some(tray) = crate::shell::taskbar::real_tray() {
            unsafe {
                let _ = PostMessageW(
                    Some(tray),
                    WM_SYSCOMMAND,
                    WPARAM(SC_TASKLIST as usize),
                    LPARAM(0),
                );
            }
        }
    }
}

pub fn reveal_task_manager() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindowAsync, SW_RESTORE, SW_SHOW,
    };
    unsafe {
        let Ok(window) = FindWindowW(w!("TaskManagerWindow"), None) else {
            return false;
        };
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        } else if !IsWindowVisible(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_SHOW);
        }
        SetForegroundWindow(window).as_bool()
    }
}

pub fn is_task_manager_path(path: &str) -> bool {
    path.rsplit(['\\', '/'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("taskmgr.exe"))
}

pub fn task_manager() {
    if reveal_task_manager() {
        crate::log::line("launch", "Task Manager window activated");
    } else {
        crate::log::line("launch", "Task Manager requested from Windows");
        run("taskmgr.exe", "");
    }
}

pub fn run(file: &str, params: &str) {
    dispatch(
        system_tool(file),
        (!params.is_empty()).then(|| params.to_owned()),
    );
}

fn system_tool(file: &str) -> String {
    if file.contains(['\\', '/', ':']) {
        return file.to_string();
    }
    if let Some(root) = std::env::var_os("SystemRoot") {
        let p = std::path::Path::new(&root).join("System32").join(file);
        if p.is_file() {
            return p.to_string_lossy().to_string();
        }
    }
    file.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_dispatch_keeps_query_strings_and_requests_a_visible_window() {
        let url = HSTRING::from("https://example.com/?from=azr");
        let command = shell_options(&url, None);
        assert_eq!(command.nShow, SW_SHOWNORMAL.0);
        assert_eq!(
            unsafe { command.lpFile.to_string() }.unwrap(),
            "https://example.com/?from=azr"
        );
        let parameters = HSTRING::from(r#"/select,"C:\Example.txt""#);
        let command = shell_options(&url, Some(&parameters));
        assert_eq!(
            unsafe { command.lpParameters.to_string() }.unwrap(),
            parameters.to_string_lossy()
        );
    }

    #[test]
    fn registered_system_shortcut_resolves_its_actual_executable() {
        let path = registered_executable(
            r"shell:AppsFolder\{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe",
        ).expect("PowerShell executable");
        assert!(std::path::Path::new(&path).is_file(), "{path}");
        if let Some(ise) = powershell_ise_for(&path) {
            assert!(ise.ends_with("powershell_ise.exe"));
        }
    }

    #[test]
    fn exposes_windows_launch_verbs_without_file_edit_commands() {
        for verb in ["runas", "runasuser", "opennewwindow"] {
            assert!(is_launch_verb(verb));
        }
        for verb in ["delete", "rename", "format", "open", "properties", ""] {
            assert!(!is_launch_verb(verb));
        }
    }

    #[test]
    fn bare_tools_resolve_to_system32() {
        let p = system_tool("rundll32.exe");
        assert!(p.to_lowercase().ends_with("system32\\rundll32.exe"), "{p}");
        assert_eq!(system_tool("C:\\x\\y.exe"), "C:\\x\\y.exe");
        assert_eq!(system_tool("tidak-ada-xyz.exe"), "tidak-ada-xyz.exe");
    }
}
