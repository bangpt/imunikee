//! The mode indicator: a V/E badge that flashes when the mode switches, a
//! coloured edge along the window being typed in, and a short sound.
//!
//! Everything runs on its own thread ("unikey-indicator") with its own
//! message loop, so drawing never delays the keyboard hook. Other threads
//! talk to it through `notify` and `configure`, which post thread messages.

use crate::{foreground, EdgeMode, EdgeSide, FlashPosition, HookConfig, IndicatorConfig};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Red for Vietnamese, blue for English (the same as the settings window).
const VI: (u8, u8, u8) = (0xC8, 0x20, 0x2F);
const EN: (u8, u8, u8) = (0x1E, 0x5A, 0xBE);

const WM_SHOW: u32 = WM_APP + 1;
const WM_CONFIG: u32 = WM_APP + 2;

const FADE_MS: u32 = 160;
const FRAME_MS: u32 = 16;
/// How often the edge checks that its window is still where it was (the
/// WinEvent hooks do the real work; this catches what they miss).
const WATCH_MS: u32 = 400;

/// Why the indicator is told about the mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The user switched (switch key, tray, settings window).
    Switch = 1,
    /// A program's remembered mode came back as it came to the front.
    Auto = 2,
    /// The "Try it" button in the settings window.
    Preview = 3,
}

static TID: AtomicU32 = AtomicU32::new(0);
static MODE: AtomicBool = AtomicBool::new(false);
/// The colour the edge window paints (COLORREF).
static EDGE_COLOR: AtomicU32 = AtomicU32::new(0);
struct Shared {
    cfg: IndicatorConfig,
    /// Programs Imunikee is switched off in (no edge there).
    off: Vec<String>,
}
static SHARED: Mutex<Option<Shared>> = Mutex::new(None);

fn shared_of(cfg: &HookConfig) -> Shared {
    Shared {
        cfg: cfg.indicator.clone(),
        off: cfg
            .app_rules
            .iter()
            .filter(|r| r.mode == crate::AppMode::Off)
            .map(|r| r.exe.to_lowercase())
            .collect(),
    }
}

fn post(msg: u32, wp: usize, lp: isize) {
    let tid = TID.load(Ordering::Acquire);
    if tid != 0 {
        unsafe { PostThreadMessageW(tid, msg, wp, lp) };
    }
}

/// Start the indicator thread (once).
pub(crate) fn start(cfg: &HookConfig, vietnamese: bool) {
    *SHARED.lock().unwrap() = Some(shared_of(cfg));
    MODE.store(vietnamese, Ordering::Release);
    if TID.load(Ordering::Acquire) != 0 {
        post(WM_CONFIG, 0, 0);
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("unikey-indicator".into()).spawn(move || run(tx));
    if spawned.is_ok() {
        if let Ok(tid) = rx.recv() {
            TID.store(tid, Ordering::Release);
        }
    }
}

pub(crate) fn stop() {
    let tid = TID.swap(0, Ordering::AcqRel);
    if tid != 0 {
        unsafe { PostThreadMessageW(tid, WM_QUIT, 0, 0) };
    }
}

pub(crate) fn configure(cfg: &HookConfig) {
    *SHARED.lock().unwrap() = Some(shared_of(cfg));
    post(WM_CONFIG, 0, 0);
}

/// The mode is now `on` (Vietnamese).
pub(crate) fn notify(on: bool, kind: Kind) {
    MODE.store(on, Ordering::Release);
    post(WM_SHOW, kind as usize, on as isize);
}

fn config() -> (IndicatorConfig, Vec<String>) {
    match SHARED.lock().unwrap().as_ref() {
        Some(s) => (s.cfg.clone(), s.off.clone()),
        None => (IndicatorConfig::default(), Vec::new()),
    }
}

fn colorref((r, g, b): (u8, u8, u8)) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

// ---------------------------------------------------------------------------
// Thread and windows

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    size: i32,
    pos: POINT,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

struct State {
    owner: HWND,
    flash: HWND,
    edge: HWND,
    /// The top-level window the edge follows, and whether it gets one.
    fg: HWND,
    fg_ok: bool,
    loc_hook: HWINEVENTHOOK,
    edge_rect: Option<RECT>,
    surface: Option<Surface>,
    alpha: u32,
    hold_timer: usize,
    fade_timer: usize,
    watch_timer: usize,
    /// Generated sounds for (volume): rising (Vietnamese), falling (English).
    sounds: Option<(u32, Vec<u8>, Vec<u8>)>,
}

unsafe extern "system" fn flash_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST {
        return HTTRANSPARENT as LRESULT;
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn edge_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let brush = CreateSolidBrush(EDGE_COLOR.load(Ordering::Relaxed));
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            FillRect(dc, &rc, brush);
            DeleteObject(brush);
            EndPaint(hwnd, &ps);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `owner`: a hidden window that owns the visible ones, so that tools
/// looking for Imunikee's main window (an unowned visible window) find the
/// settings window, not the edge.
unsafe fn make_window(class: &str, proc_: WNDPROC, layered_alpha: Option<u8>, owner: HWND) -> HWND {
    let hinst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
    let name = wide(class);
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: proc_,
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: name.as_ptr(),
    };
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        name.as_ptr(),
        name.as_ptr(),
        WS_POPUP,
        0,
        0,
        1,
        1,
        owner,
        std::ptr::null_mut(),
        hinst,
        std::ptr::null(),
    );
    if let Some(a) = layered_alpha {
        SetLayeredWindowAttributes(hwnd, 0, a, LWA_ALPHA);
    }
    hwnd
}

unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    STATE.with(|s| {
        if let Ok(mut g) = s.try_borrow_mut() {
            if let Some(s) = g.as_mut() {
                if event == EVENT_OBJECT_LOCATIONCHANGE {
                    // Only the window itself moving, not its caret or children.
                    if object != OBJID_WINDOW || child != 0 || hwnd != s.fg {
                        return;
                    }
                }
                s.update_edge();
            }
        }
    });
}

fn run(ready: std::sync::mpsc::Sender<u32>) {
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
        let owner = make_window("ImunikeeIndicator", Some(flash_proc), None, std::ptr::null_mut());
        let state = State {
            owner,
            flash: make_window("ImunikeeFlash", Some(flash_proc), None, owner),
            edge: make_window("ImunikeeEdge", Some(edge_proc), Some(235), owner),
            fg: std::ptr::null_mut(),
            fg_ok: false,
            loc_hook: std::ptr::null_mut(),
            edge_rect: None,
            surface: None,
            alpha: 0,
            hold_timer: 0,
            fade_timer: 0,
            watch_timer: 0,
            sounds: None,
        };
        STATE.with(|s| *s.borrow_mut() = Some(state));
        let flags = WINEVENT_OUTOFCONTEXT;
        let fg_hook =
            SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, std::ptr::null_mut(), Some(win_event), 0, 0, flags);
        let min_hook = SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
            std::ptr::null_mut(),
            Some(win_event),
            0,
            0,
            flags,
        );
        let _ = ready.send(windows_sys::Win32::System::Threading::GetCurrentThreadId());
        with_state(|s| s.configure());
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.hwnd.is_null() {
                match msg.message {
                    WM_SHOW => {
                        let kind = match msg.wParam {
                            2 => Kind::Auto,
                            3 => Kind::Preview,
                            _ => Kind::Switch,
                        };
                        with_state(|s| s.show(msg.lParam != 0, kind));
                        continue;
                    }
                    WM_CONFIG => {
                        with_state(|s| s.configure());
                        continue;
                    }
                    WM_TIMER => {
                        let id = msg.wParam;
                        with_state(|s| s.on_timer(id));
                        continue;
                    }
                    _ => {}
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for h in [fg_hook, min_hook] {
            if !h.is_null() {
                UnhookWinEvent(h);
            }
        }
        STATE.with(|s| {
            if let Some(mut st) = s.borrow_mut().take() {
                st.set_loc_hook(0);
                st.surface = None;
                PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0);
                DestroyWindow(st.flash);
                DestroyWindow(st.edge);
                DestroyWindow(st.owner);
            }
        });
    }
}

fn with_state(f: impl FnOnce(&mut State)) {
    STATE.with(|s| {
        if let Ok(mut g) = s.try_borrow_mut() {
            if let Some(s) = g.as_mut() {
                f(s);
            }
        }
    });
}

fn root_of(hwnd: HWND) -> HWND {
    if hwnd.is_null() {
        return hwnd;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if root.is_null() {
        hwnd
    } else {
        root
    }
}

/// The window's visible bounds (without the invisible resize border).
fn frame_of(hwnd: HWND) -> Option<RECT> {
    let mut r: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as _,
            &mut r as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
    } == 0;
    if !ok && unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
        return None;
    }
    (r.right > r.left && r.bottom > r.top).then_some(r)
}

fn monitor_of(hwnd: HWND) -> MONITORINFO {
    unsafe {
        let mon = if hwnd.is_null() {
            let mut p: POINT = std::mem::zeroed();
            GetCursorPos(&mut p);
            MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY)
        } else {
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
        };
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        mi
    }
}

fn dpi_of(hwnd: HWND) -> u32 {
    let d = if hwnd.is_null() { 0 } else { unsafe { GetDpiForWindow(hwnd) } };
    if d == 0 {
        unsafe { GetDpiForSystem() }.max(96)
    } else {
        d
    }
}

fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

impl State {
    fn configure(&mut self) {
        let (cfg, _) = config();
        // Re-check the window in front against the (possibly new) rules.
        // Start over: hide the edge, then draw it again if it is still wanted.
        self.fg = std::ptr::null_mut();
        if self.edge_rect.take().is_some() {
            unsafe { ShowWindow(self.edge, SW_HIDE) };
        }
        if cfg.edge == EdgeMode::Off {
            self.set_loc_hook(0);
            self.kill_timer_watch();
        } else if self.watch_timer == 0 {
            self.watch_timer = unsafe { SetTimer(std::ptr::null_mut(), 0, WATCH_MS, None) };
        }
        if !cfg.sound {
            self.stop_sound();
        }
        self.update_edge();
    }

    fn kill_timer_watch(&mut self) {
        if self.watch_timer != 0 {
            unsafe { KillTimer(std::ptr::null_mut(), self.watch_timer) };
            self.watch_timer = 0;
        }
    }

    fn on_timer(&mut self, id: usize) {
        if id == self.watch_timer {
            self.update_edge();
        } else if id == self.hold_timer {
            unsafe { KillTimer(std::ptr::null_mut(), id) };
            self.hold_timer = 0;
            self.fade_timer = unsafe { SetTimer(std::ptr::null_mut(), 0, FRAME_MS, None) };
        } else if id == self.fade_timer {
            let step = 255 * FRAME_MS / FADE_MS;
            self.alpha = self.alpha.saturating_sub(step);
            if self.alpha == 0 {
                self.hide_flash();
            } else {
                self.present(self.alpha as u8);
            }
        } else {
            unsafe { KillTimer(std::ptr::null_mut(), id) };
        }
    }

    // ---- edge ---------------------------------------------------------------

    /// Follow location changes of `pid`'s windows only (0: none).
    fn set_loc_hook(&mut self, pid: u32) {
        unsafe {
            if !self.loc_hook.is_null() {
                UnhookWinEvent(self.loc_hook);
                self.loc_hook = std::ptr::null_mut();
            }
            if pid != 0 {
                self.loc_hook = SetWinEventHook(
                    EVENT_OBJECT_LOCATIONCHANGE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    std::ptr::null_mut(),
                    Some(win_event),
                    pid,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
            }
        }
    }

    /// Does this window get an edge at all? Not the desktop, the taskbar and
    /// its popups, programs Imunikee does not type in, or elevated programs
    /// it cannot type in.
    fn eligible(hwnd: HWND, off: &[String]) -> bool {
        if hwnd.is_null() {
            return false;
        }
        if matches!(class_of(hwnd).as_str(), "Progman" | "WorkerW") {
            return false;
        }
        // Helper windows that programs leave in front while starting (often
        // at sign-in) are not where anyone types.
        let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        if ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 {
            return false;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == std::process::id() {
            // Our own settings window types Vietnamese itself.
            return true;
        }
        let Some(exe) = foreground::app_of(hwnd) else { return false };
        let (_, blocked) = foreground::process_info(pid);
        !blocked && !off.contains(&exe)
    }

    fn update_edge(&mut self) {
        let (cfg, off) = config();
        let on = MODE.load(Ordering::Acquire);
        let wanted = match cfg.edge {
            EdgeMode::Off => false,
            EdgeMode::Vietnamese => on,
            EdgeMode::Both => true,
        };
        let fg = root_of(unsafe { GetForegroundWindow() });
        if cfg.edge != EdgeMode::Off && fg != self.fg {
            // Ignore our own indicator windows (they never take the focus,
            // but be safe) and keep following the previous window.
            if fg == self.flash || fg == self.edge {
                return;
            }
            self.fg = fg;
            self.fg_ok = Self::eligible(fg, &off);
            let mut pid = 0u32;
            if self.fg_ok {
                unsafe { GetWindowThreadProcessId(fg, &mut pid) };
            }
            self.set_loc_hook(pid);
        }
        let rect = (wanted && self.fg_ok)
            .then(|| self.edge_rect_for(&cfg))
            .flatten();
        let Some(rect) = rect else {
            if self.edge_rect.take().is_some() {
                unsafe { ShowWindow(self.edge, SW_HIDE) };
            }
            return;
        };
        let color = colorref(if on { VI } else { EN });
        let recolor = EDGE_COLOR.swap(color, Ordering::Relaxed) != color;
        let same = self.edge_rect.is_some_and(|r| {
            r.left == rect.left && r.top == rect.top && r.right == rect.right && r.bottom == rect.bottom
        });
        if !same {
            unsafe {
                SetWindowPos(
                    self.edge,
                    HWND_TOPMOST,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            self.edge_rect = Some(rect);
        }
        if recolor || !same {
            unsafe { InvalidateRect(self.edge, std::ptr::null(), 0) };
        }
    }

    fn edge_rect_for(&self, cfg: &IndicatorConfig) -> Option<RECT> {
        let hwnd = self.fg;
        unsafe {
            if IsWindow(hwnd) == 0 || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                return None;
            }
        }
        // Cloaked: on another virtual desktop, or not shown yet.
        let mut cloaked = 0u32;
        let got = unsafe {
            DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as _, &mut cloaked as *mut u32 as *mut _, 4)
        } == 0;
        if got && cloaked != 0 {
            return None;
        }
        let r = frame_of(hwnd)?;
        let dpi = dpi_of(hwnd) as i32;
        // Too small to be a window anyone types in: a splash, a strip, or a
        // helper window that was left in front.
        if (r.right - r.left) < 160 * dpi / 96 || (r.bottom - r.top) < 80 * dpi / 96 {
            return None;
        }
        // Full-screen programs (games, video, slides) get no edge, and
        // neither do windows parked off screen.
        let mon = monitor_of(hwnd).rcMonitor;
        if r.left <= mon.left && r.top <= mon.top && r.right >= mon.right && r.bottom >= mon.bottom {
            return None;
        }
        if r.right <= mon.left || r.left >= mon.right || r.bottom <= mon.top || r.top >= mon.bottom {
            return None;
        }
        let px = (cfg.edge_px.clamp(1, 12) * dpi as u32).div_ceil(96) as i32;
        Some(match cfg.edge_side {
            EdgeSide::Bottom => RECT { left: r.left, top: r.bottom - px, right: r.right, bottom: r.bottom },
            EdgeSide::Top => RECT { left: r.left, top: r.top, right: r.right, bottom: r.top + px },
        })
    }

    // ---- flash and sound ----------------------------------------------------

    fn show(&mut self, on: bool, kind: Kind) {
        let (cfg, _) = config();
        self.update_edge();
        let wanted = kind != Kind::Auto || cfg.on_auto_switch;
        if wanted && cfg.flash {
            self.flash(on, &cfg);
        }
        if wanted && cfg.sound {
            self.play(on, cfg.sound_volume.min(100));
        }
    }

    fn hide_flash(&mut self) {
        unsafe {
            for t in [self.hold_timer, self.fade_timer] {
                if t != 0 {
                    KillTimer(std::ptr::null_mut(), t);
                }
            }
            ShowWindow(self.flash, SW_HIDE);
        }
        self.hold_timer = 0;
        self.fade_timer = 0;
        self.alpha = 0;
        self.surface = None;
    }

    fn flash(&mut self, on: bool, cfg: &IndicatorConfig) {
        self.hide_flash();
        let fg = unsafe { GetForegroundWindow() };
        let root = root_of(fg);
        let dpi = dpi_of(root);
        let size = (cfg.flash_size.clamp(24, 160) * dpi / 96) as i32;
        let Some(mut surface) = render_badge(size, on) else { return };
        let pad = (surface.size - size) / 2;
        let work = monitor_of(root).rcWork;
        let gap = (8 * dpi / 96) as i32;
        let center = |r: &RECT| POINT { x: (r.left + r.right) / 2 - size / 2, y: (r.top + r.bottom) / 2 - size / 2 };
        let window = || frame_of(root).filter(|_| !root.is_null()).map(|r| center(&r));
        let mut at = match cfg.flash_position {
            FlashPosition::Caret => caret_of(fg).map(|c| {
                // Just below the caret; above it near the bottom of the screen.
                let y = if c.bottom + gap + size > work.bottom { c.top - gap - size } else { c.bottom + gap };
                POINT { x: c.left, y }
            }),
            FlashPosition::Window => None,
            FlashPosition::Screen => Some(center(&work)),
        }
        .or_else(window)
        .unwrap_or_else(|| center(&work));
        at.x = at.x.clamp(work.left, (work.right - size).max(work.left));
        at.y = at.y.clamp(work.top, (work.bottom - size).max(work.top));
        surface.pos = POINT { x: at.x - pad, y: at.y - pad };
        self.surface = Some(surface);
        self.alpha = 255;
        self.present(255);
        unsafe {
            SetWindowPos(self.flash, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            ShowWindow(self.flash, SW_SHOWNOACTIVATE);
            self.hold_timer = SetTimer(std::ptr::null_mut(), 0, cfg.flash_ms.clamp(100, 5000), None);
        }
    }

    fn present(&self, alpha: u8) {
        let Some(s) = &self.surface else { return };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let size = SIZE { cx: s.size, cy: s.size };
        let src = POINT { x: 0, y: 0 };
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            UpdateLayeredWindow(self.flash, screen, &s.pos, &size, s.dc, &src, 0, &blend, ULW_ALPHA);
            ReleaseDC(std::ptr::null_mut(), screen);
        }
    }

    fn stop_sound(&mut self) {
        unsafe { PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0) };
    }

    fn play(&mut self, on: bool, volume: u32) {
        if volume == 0 {
            return;
        }
        if self.sounds.as_ref().is_none_or(|s| s.0 != volume) {
            // The buffer may still be playing: stop before replacing it.
            self.stop_sound();
            let v = volume as f32 / 100.0;
            self.sounds = Some((volume, chime(&[(784.0, 60), (1046.5, 110)], v), chime(&[(1046.5, 60), (784.0, 110)], v)));
        }
        let Some((_, vi, en)) = &self.sounds else { return };
        let wav = if on { vi } else { en };
        unsafe { PlaySoundW(wav.as_ptr() as *const u16, std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
    }
}

/// The caret of the window in front, in screen coordinates, if the program
/// uses the system caret (many do; browsers and some editors do not).
fn caret_of(fg: HWND) -> Option<RECT> {
    if fg.is_null() {
        return None;
    }
    unsafe {
        let tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        let mut gi: GUITHREADINFO = std::mem::zeroed();
        gi.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(tid, &mut gi) == 0 || gi.hwndCaret.is_null() {
            return None;
        }
        let r = gi.rcCaret;
        if r.bottom <= r.top {
            return None;
        }
        let mut a = POINT { x: r.left, y: r.top };
        let mut b = POINT { x: r.right, y: r.bottom };
        ClientToScreen(gi.hwndCaret, &mut a);
        ClientToScreen(gi.hwndCaret, &mut b);
        Some(RECT { left: a.x, top: a.y, right: b.x, bottom: b.y })
    }
}

// ---------------------------------------------------------------------------
// Drawing

fn smooth(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

/// Signed distance from (x, y) to a rounded square centred at c.
fn rounded(x: f32, y: f32, c: f32, half: f32, radius: f32) -> f32 {
    let qx = (x - c).abs() - (half - radius);
    let qy = (y - c).abs() - (half - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

/// A 32-bit top-down DIB section selected into a memory DC.
unsafe fn dib(w: i32, h: i32) -> Option<(HDC, HBITMAP, HGDIOBJ, *mut u32)> {
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -h;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB as _;
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(std::ptr::null_mut(), &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        return None;
    }
    let dc = CreateCompatibleDC(std::ptr::null_mut());
    let old = SelectObject(dc, bmp);
    Some((dc, bmp, old, bits as *mut u32))
}

/// The letter's coverage (0–1), `n`×`n`, centred on its ink.
fn letter(n: i32, em: i32, ch: char) -> Vec<f32> {
    let mut cov = vec![0f32; (n * n) as usize];
    unsafe {
        let big = n * 2;
        let Some((dc, bmp, old, bits)) = dib(big, big) else { return cov };
        let face = wide("Segoe UI Semibold");
        let font = CreateFontW(
            -em,
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            DEFAULT_CHARSET as _,
            OUT_DEFAULT_PRECIS as _,
            CLIP_DEFAULT_PRECIS as _,
            ANTIALIASED_QUALITY as _,
            (DEFAULT_PITCH | FF_SWISS) as _,
            face.as_ptr(),
        );
        let old_font = SelectObject(dc, font);
        SetTextColor(dc, 0x00FF_FFFF);
        SetBkMode(dc, TRANSPARENT as _);
        let text = [ch as u16];
        TextOutW(dc, n / 2, n / 4, text.as_ptr(), 1);
        GdiFlush();
        let px = std::slice::from_raw_parts(bits, (big * big) as usize);
        let at = |x: i32, y: i32| {
            let p = px[(y * big + x) as usize];
            ((p >> 16) & 0xFF).max((p >> 8) & 0xFF).max(p & 0xFF) as f32 / 255.0
        };
        // Centre the ink, not the font cell (capitals sit high in it).
        let (mut x0, mut y0, mut x1, mut y1) = (big, big, -1, -1);
        for y in 0..big {
            for x in 0..big {
                if at(x, y) > 0.0 {
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                }
            }
        }
        if x1 >= x0 {
            let (dx, dy) = ((x0 + x1 + 1) / 2 - n / 2, (y0 + y1 + 1) / 2 - n / 2);
            for y in 0..n {
                for x in 0..n {
                    let (sx, sy) = (x + dx, y + dy);
                    if (0..big).contains(&sx) && (0..big).contains(&sy) {
                        cov[(y * n + x) as usize] = at(sx, sy);
                    }
                }
            }
        }
        SelectObject(dc, old_font);
        DeleteObject(font);
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
    }
    cov
}

/// The badge: a rounded square in the mode colour with a white V or E, and
/// a soft shadow so it stands out on any background. Premultiplied BGRA.
fn render_badge(size: i32, on: bool) -> Option<Surface> {
    let s = size as f32;
    let blur = (s * 0.12).max(3.0);
    let drop = s * 0.04;
    let pad = (blur + drop).ceil() as i32 + 2;
    let n = size + 2 * pad;
    let text = letter(n, (s * 0.62).round() as i32, if on { 'V' } else { 'E' });
    let (r, g, b) = if on { VI } else { EN };
    unsafe {
        let (dc, bmp, old, bits) = dib(n, n)?;
        let px = std::slice::from_raw_parts_mut(bits, (n * n) as usize);
        let c = n as f32 / 2.0;
        let half = s / 2.0;
        let radius = s * 0.24;
        for y in 0..n {
            for x in 0..n {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let d = rounded(fx, fy, c, half, radius);
                let shape = smooth(0.5 - d);
                let ds = rounded(fx, fy - drop, c, half, radius);
                let shadow = 0.30 * smooth(1.0 - ds.max(0.0) / blur).powi(2);
                let t = text[(y * n + x) as usize] * shape;
                let a = shape + shadow * (1.0 - shape);
                let mix = |v: u8| ((v as f32 * (1.0 - t) + 255.0 * t) * shape).round() as u32;
                let alpha = (a * 255.0).round() as u32;
                px[(y * n + x) as usize] = alpha << 24 | mix(r) << 16 | mix(g) << 8 | mix(b);
            }
        }
        GdiFlush();
        Some(Surface { dc, bmp, old, size: n, pos: POINT { x: 0, y: 0 } })
    }
}

/// A short two-note chime as a WAV file (16-bit mono, 22 050 Hz).
fn chime(notes: &[(f32, u32)], volume: f32) -> Vec<u8> {
    const RATE: u32 = 22_050;
    let amp = 0.55 * volume * volume.sqrt() * 32767.0;
    let mut samples: Vec<i16> = Vec::new();
    for &(freq, ms) in notes {
        let len = RATE * ms / 1000;
        let attack = RATE as f32 * 0.004;
        for i in 0..len {
            let t = i as f32 / RATE as f32;
            let env = (i as f32 / attack).min(1.0) * (1.0 - i as f32 / len as f32).powf(1.6);
            let w = std::f32::consts::TAU * freq * t;
            let v = (w.sin() + 0.18 * (2.0 * w).sin()) / 1.18;
            samples.push((v * env * amp) as i16);
        }
    }
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chime_is_a_wav() {
        let w = chime(&[(784.0, 60), (1046.5, 110)], 0.5);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(&w[8..16], b"WAVEfmt ");
        let data = u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize;
        assert_eq!(w.len(), 44 + data);
        assert_eq!(data, 2 * (22_050 * 60 / 1000 + 22_050 * 110 / 1000) as usize);
    }

    #[test]
    fn rounded_square_distance() {
        assert!(rounded(50.0, 50.0, 50.0, 20.0, 5.0) < 0.0);
        assert!((rounded(70.0, 50.0, 50.0, 20.0, 5.0)).abs() < 1e-4);
        assert!(rounded(90.0, 90.0, 50.0, 20.0, 5.0) > 0.0);
    }
}
