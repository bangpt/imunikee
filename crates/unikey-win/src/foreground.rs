//! Who receives the keys: the foreground window's process and whether we are
//! allowed to inject into it.

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, HKL};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

#[derive(Debug, Clone)]
pub struct Target {
    pub hwnd: HWND,
    pub pid: u32,
    /// Lower-case executable file name, e.g. `winword.exe`.
    pub exe: String,
    /// Input to this window would be dropped by UIPI (it runs elevated and
    /// we do not), so we must leave its keys alone.
    pub blocked: bool,
    pub layout: HKL,
}

pub fn current() -> Target {
    let hwnd = unsafe { GetForegroundWindow() };
    let mut pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let layout = unsafe { GetKeyboardLayout(tid) };
    let (exe, blocked) = process_info(pid);
    Target { hwnd, pid, exe, blocked, layout }
}

/// The program a foreground window belongs to, for per-program modes: its
/// lower-case exe name, or `None` for windows that are only a stop on the way
/// (taskbar, tray, Start, search, Alt+Tab) or are our own, so that clicking
/// the tray icon switches the mode of the program the user was in.
pub fn app_of(hwnd: HWND) -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    const SHELL_CLASSES: [&str; 9] = [
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "NotifyIconOverflowWindow",
        "TopLevelWindowForOverflowXamlIsland",
        "XamlExplorerHostIslandWindow",
        "MultitaskingViewFrame",
        "TaskSwitcherWnd",
        "ForegroundStaging",
        "#32768", // a popup menu, e.g. the tray menu
    ];
    const SHELL_EXES: [&str; 6] = [
        "searchhost.exe",
        "searchapp.exe",
        "startmenuexperiencehost.exe",
        "shellexperiencehost.exe",
        "textinputhost.exe",
        "lockapp.exe",
    ];
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GA_ROOT};
    if hwnd.is_null() {
        return None;
    }
    // Focus events can name a child window run by a helper process (a
    // WebView2 renderer in Teams, Outlook or our own settings window): the
    // program is the one that owns the top-level window.
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let hwnd = if root.is_null() { hwnd } else { root };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    if SHELL_CLASSES.contains(&class.as_str()) {
        return None;
    }
    let (exe, _) = process_info(pid);
    (!exe.is_empty() && !SHELL_EXES.contains(&exe.as_str())).then_some(exe)
}

/// Bring `hwnd` to the front with the keyboard focus, and wait (up to half a
/// second) until it is there. Windows refuses a plain `SetForegroundWindow`
/// to a program in the background, so we share the input state of the
/// window in front for the moment of the switch.
pub fn activate(hwnd: HWND) -> bool {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    if hwnd.is_null() {
        return false;
    }
    unsafe {
        let fg = GetForegroundWindow();
        if fg == hwnd {
            return true;
        }
        let me = GetCurrentThreadId();
        let theirs = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        let attached = theirs != 0 && theirs != me && AttachThreadInput(me, theirs, 1) != 0;
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        if attached {
            AttachThreadInput(me, theirs, 0);
        }
    }
    let until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < until {
        if unsafe { GetForegroundWindow() } == hwnd {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// A web browser, by lower-case exe name. Their address bars complete what
/// is typed with a selected suggestion, which edits must allow for (see
/// `input::backspaces`).
pub fn is_browser(exe: &str) -> bool {
    const BROWSERS: [&str; 14] = [
        "chrome.exe",
        "msedge.exe",
        "firefox.exe",
        "browser.exe", // Cốc Cốc, Yandex
        "brave.exe",
        "opera.exe",
        "vivaldi.exe",
        "arc.exe",
        "chromium.exe",
        "thorium.exe",
        "librewolf.exe",
        "waterfox.exe",
        "floorp.exe",
        "zen.exe",
    ];
    BROWSERS.contains(&exe)
}

/// Programs that look up an injected Unicode character only after a later one
/// has replaced it, so two in a row come out as the second one twice ("yy" for
/// "ấy", "ơơ" for "ươ"): Windows 11's Notepad. A pause between them does not
/// reliably help (30 ms still failed often), so such edits are pasted.
pub fn garbles_unicode(exe: &str) -> bool {
    exe == "notepad.exe"
}

/// The layout can change while the window stays the same.
pub fn layout_of(hwnd: HWND) -> HKL {
    unsafe { GetKeyboardLayout(GetWindowThreadProcessId(hwnd, std::ptr::null_mut())) }
}

pub(crate) fn process_info(pid: u32) -> (String, bool) {
    if pid == 0 {
        return (String::new(), false);
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return (String::new(), !self_elevated());
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let exe = if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0 {
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            path.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase()
        } else {
            String::new()
        };
        let blocked = !self_elevated() && elevated(h).unwrap_or(true);
        CloseHandle(h);
        (exe, blocked)
    }
}

unsafe fn elevated(process: HANDLE) -> Option<bool> {
    let mut token: HANDLE = std::ptr::null_mut();
    if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
        return None;
    }
    let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0u32;
    let ok = GetTokenInformation(
        token,
        TokenElevation,
        &mut e as *mut _ as *mut _,
        std::mem::size_of::<TOKEN_ELEVATION>() as u32,
        &mut len,
    );
    CloseHandle(token);
    (ok != 0).then_some(e.TokenIsElevated != 0)
}

pub fn self_elevated() -> bool {
    use std::sync::OnceLock;
    static ME: OnceLock<bool> = OnceLock::new();
    *ME.get_or_init(|| unsafe { elevated(GetCurrentProcess()).unwrap_or(false) })
}

/// Other Vietnamese input methods that are running. Two input methods
/// process every key twice and garble the text, so the user must be told.
pub fn conflicting_input_methods() -> Vec<String> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    const KNOWN: [&str; 13] = [
        "unikeynt.exe", "unikey.exe", "unikey32.exe", "unikey64.exe", "evkey.exe", "evkey32.exe", "evkey64.exe",
        "openkey.exe", "openkey32.exe", "openkey64.exe", "gotiengviet.exe", "labankey.exe", "vietkey2000.exe",
    ];
    let me = std::process::id();
    let mut found = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return found;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            if e.th32ProcessID != me && KNOWN.contains(&name.to_lowercase().as_str()) && !found.contains(&name) {
                found.push(name);
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    found
}
