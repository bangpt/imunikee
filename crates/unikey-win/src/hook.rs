//! Low-level keyboard and mouse hooks, running on their own thread in our
//! process (no DLL injected into other programs).

use crate::foreground::{self, Target};
use crate::input::{self, Mods, VKey, MAGIC};
use crate::keymap;
use crate::paste::{Job, PasteJob, Shared};
use crate::{AppMode, Control, Event, HookConfig, OutputMode, Shortcut, SwitchKey};
use std::cell::RefCell;
use std::sync::Arc;
use vnkey::engine::{BACKSPACE, ENTER};
use vnkey::{Charset, Edit, Engine, KeyEvent};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const WM_APPLY: u32 = WM_APP + 10;
/// Answers to a macro's questions are waiting in `Control::answers`.
pub const WM_FINISH: u32 = WM_APP + 11;

/// `[Clipboard]` in a macro: the text on the clipboard, unless it is our own
/// temporary paste text (a paste is in flight).
fn read_clipboard() -> Option<String> {
    if crate::paste::TEMP_ON_CLIPBOARD.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    crate::clipboard::get_text(false).ok().flatten()
}

/// Whether an edit goes through the clipboard instead of being typed.
fn by_clipboard(edit: &Edit, mode: Option<AppMode>, output: OutputMode, exe: &str) -> bool {
    match mode {
        Some(AppMode::Clipboard) => true,
        Some(AppMode::Direct) => false,
        // A macro expansion is a whole block of text: paste it in one go
        // (typing it key by key is slow and some programs drop or mangle
        // part of it), unless the user asked to type into this program.
        _ => {
            output == OutputMode::Clipboard
                || edit.macro_expansion
                || (foreground::garbles_unicode(exe) && edit.insert.encode_utf16().nth(1).is_some())
        }
    }
}

thread_local! {
    static HOOK: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

pub struct HookState {
    engine: Engine,
    cfg: HookConfig,
    ctl: Arc<Control>,
    worker: Arc<Shared>,
    down: [bool; 256],
    caps: bool,
    switch_armed: bool,
    swallow_up: [bool; 256],
    /// Modifier state as delivered to the target (see `delivered`).
    app_down: [bool; 256],
    /// Modifiers our paste chord released (to be pressed again after it).
    released: [bool; 256],
    target: Option<Target>,
    /// The program last in front (see `foreground::app_of`): where a mode
    /// switch is remembered when per-program modes are on.
    app: Option<String>,
}

impl HookState {
    pub fn new(cfg: HookConfig, ctl: Arc<Control>, worker: Arc<Shared>) -> Self {
        let mut engine = Engine::new(cfg.engine.clone());
        engine.set_clock(crate::local_time);
        engine.set_clipboard(read_clipboard);
        engine.set_enabled(ctl.vietnamese());
        engine.set_macros(ctl.macros.lock().unwrap().clone());
        HookState {
            engine,
            cfg,
            ctl,
            worker,
            down: [false; 256],
            caps: unsafe { GetKeyState(VK_CAPITAL as i32) } & 1 != 0,
            switch_armed: false,
            swallow_up: [false; 256],
            app_down: [false; 256],
            released: [false; 256],
            target: None,
            app: foreground::app_of(unsafe { GetForegroundWindow() }),
        }
    }

    fn mods(&self) -> Mods {
        let d = |a: u16, b: u16| self.down[a as usize] || self.down[b as usize];
        Mods {
            ctrl: d(VK_LCONTROL, VK_RCONTROL),
            shift: d(VK_LSHIFT, VK_RSHIFT),
            alt: d(VK_LMENU, VK_RMENU),
            win: d(VK_LWIN, VK_RWIN),
        }
    }

    fn toggle_mode(&mut self) {
        let on = !self.ctl.vietnamese();
        crate::trace::log(|| format!("toggle -> {on}"));
        self.ctl.set_vietnamese_flag(on);
        crate::indicator::notify(on, crate::indicator::Kind::Switch);
        self.engine.reset();
        self.remember_mode();
        (self.ctl.sink)(Event::ModeChanged(on));
    }

    /// Record the current mode for the program in front.
    fn remember_mode(&mut self) {
        if !self.cfg.per_app_mode {
            return;
        }
        if let Some(app) = foreground::app_of(unsafe { GetForegroundWindow() }) {
            self.app = Some(app);
        }
        let Some(app) = &self.app else { return };
        let on = self.ctl.vietnamese();
        if self.ctl.app_modes.lock().unwrap().insert(app.clone(), on) != Some(on) {
            (self.ctl.sink)(Event::AppModesChanged);
        }
    }

    /// Another window came to the front: switch to the mode remembered for
    /// its program. A program seen for the first time keeps the current mode.
    pub fn on_foreground(&mut self, hwnd: HWND) {
        self.engine.reset();
        let Some(app) = foreground::app_of(hwnd) else { return };
        self.app = Some(app.clone());
        if !self.cfg.per_app_mode {
            return;
        }
        let current = self.ctl.vietnamese();
        let known = self.ctl.app_modes.lock().unwrap().get(&app).copied();
        let Some(want) = known else {
            self.ctl.app_modes.lock().unwrap().insert(app, current);
            (self.ctl.sink)(Event::AppModesChanged);
            return;
        };
        if want != current {
            self.ctl.set_vietnamese_flag(want);
            crate::indicator::notify(want, crate::indicator::Kind::Auto);
            (self.ctl.sink)(Event::ModeChanged(want));
        }
    }

    fn apply_pending(&mut self) {
        if let Some(cfg) = self.ctl.pending.lock().unwrap().take() {
            self.engine.set_options(cfg.engine.clone());
            self.cfg = cfg;
        }
        self.engine.set_macros(self.ctl.macros.lock().unwrap().clone());
        self.engine.reset();
        // The mode may have been set from the tray or the settings window.
        self.remember_mode();
    }

    fn refresh_target(&mut self) -> &Target {
        let fg: HWND = unsafe { GetForegroundWindow() };
        let stale = self.target.as_ref().is_none_or(|t| t.hwnd != fg);
        if stale {
            self.engine.reset();
            self.target = Some(foreground::current());
        } else if let Some(t) = self.target.as_mut() {
            t.layout = foreground::layout_of(fg);
        }
        self.target.as_ref().unwrap()
    }

    fn app_mode(&self, t: &Target) -> Option<AppMode> {
        self.cfg.app_rules.iter().find(|r| r.exe.eq_ignore_ascii_case(&t.exe)).map(|r| r.mode)
    }

    /// Queue a real key event behind the paste in flight; the worker
    /// replays it in order.
    fn hold_back(&mut self, key: VKey, up: bool, mods: Mods) -> bool {
        self.worker.push(Job::Key { key, up, mods });
        true
    }

    /// Track modifier state as the target application sees it: every event
    /// that reaches it passes through here in stream order.
    fn delivered(&mut self, vk: u16, up: bool) {
        if keymap::is_modifier(vk) {
            self.app_down[(vk & 0xFF) as usize] = !up;
        }
    }

    /// Returns true to swallow the event.
    fn on_key(&mut self, k: &KBDLLHOOKSTRUCT, msg: u32) -> bool {
        let vk = k.vkCode as u16;
        let idx = (vk & 0xFF) as usize;
        let up = k.flags & LLKHF_UP != 0 || msg == WM_KEYUP || msg == WM_SYSKEYUP;
        match k.dwExtraInfo {
            MAGIC => {
                self.delivered(vk, up);
                return false;
            }
            // Our modifier fix-ups, decided against the state the target
            // has at this exact point of the input stream.
            input::IF_DOWN => {
                let pass = self.app_down[idx];
                if pass {
                    self.delivered(vk, up);
                    self.released[idx] = true;
                }
                return !pass;
            }
            input::REPRESS => {
                let pass = std::mem::take(&mut self.released[idx]);
                if pass {
                    self.delivered(vk, up);
                }
                return !pass;
            }
            input::IF_UP => {
                let held = input::modifier_pair(vk).is_some_and(|p| p.iter().any(|&m| self.app_down[m as usize]));
                if !held {
                    self.delivered(vk, up);
                }
                return held;
            }
            _ => {}
        }
        let key = VKey { vk, scan: k.scanCode as u16, extended: k.flags & LLKHF_EXTENDED != 0 };
        crate::trace::log(|| format!("key vk={vk:#04x} up={up} armed={}", self.switch_armed));

        if keymap::is_modifier(vk) {
            if vk == VK_CAPITAL && !up && !self.down[idx] {
                self.caps = !self.caps;
            }
            self.down[idx] = !up;
        }
        let mods = self.mods();
        let busy = self.worker.busy();

        // --- mode switch: decided on raw key events, never delayed ----------
        match self.cfg.switch_key {
            SwitchKey::CtrlShift => {
                let is_cs = matches!(vk, VK_LCONTROL | VK_RCONTROL | VK_LSHIFT | VK_RSHIFT);
                if !up {
                    self.switch_armed = is_cs && mods.ctrl && mods.shift && !mods.alt && !mods.win
                        || (is_cs && self.switch_armed);
                } else if is_cs && self.switch_armed {
                    self.switch_armed = false;
                    self.toggle_mode();
                }
            }
            SwitchKey::AltZ => {
                if !up && vk == b'Z' as u16 && mods.alt && !mods.ctrl && !mods.shift && !mods.win {
                    self.toggle_mode();
                    self.swallow_up[idx] = true;
                    // Keep the lone Alt from opening the target's menu bar.
                    let mask = VKey { vk: input::MASK_KEY, scan: 0, extended: false };
                    if busy {
                        self.hold_back(mask, false, mods);
                        self.hold_back(mask, true, mods);
                    } else {
                        input::mask_alt_menu();
                    }
                    return true;
                }
            }
        }

        if up {
            if std::mem::take(&mut self.swallow_up[idx]) {
                return true;
            }
            if busy {
                return self.hold_back(key, true, mods);
            }
            self.delivered(vk, true);
            return false;
        }

        // --- global shortcuts ----------------------------------------------
        if self.cfg.shortcuts && mods.ctrl && mods.shift && !mods.alt && !mods.win {
            let sc = match vk {
                VK_F1..=VK_F4 => Some(Shortcut::CharsetSlot((vk - VK_F1) as u8)),
                VK_F5 => Some(Shortcut::Panel),
                VK_F6 => Some(Shortcut::Toolkit),
                VK_F9 => Some(Shortcut::ConvertClipboard),
                _ => None,
            };
            if let Some(sc) = sc {
                self.swallow_up[idx] = true;
                (self.ctl.sink)(Event::Shortcut(sc));
                return true;
            }
        }

        // While a paste is in flight every real event waits its turn, so
        // nothing (not even a modifier) can land inside our paste chord.
        if keymap::is_modifier(vk) {
            if busy {
                return self.hold_back(key, false, mods);
            }
            self.delivered(vk, false);
            return false;
        }
        let target = self.refresh_target().clone();
        let mode = self.app_mode(&target);
        let viet = self.ctl.vietnamese();
        if self.engine.is_enabled() != viet {
            self.engine.set_enabled(viet);
        }
        // The engine is also active in English mode when "always expand
        // macros" is on.
        let ignored = self.ctl.ignored.lock().unwrap().contains(&(target.hwnd as isize));
        let active = self.engine.is_active() && !target.blocked && !ignored && mode != Some(AppMode::Off);
        crate::trace::log(|| {
            format!(
                "target hwnd={:?} pid={} exe={} blocked={} active={} viet={}",
                target.hwnd, target.pid, target.exe, target.blocked, active, viet
            )
        });

        if !active || mods.any_command() || vk == VK_PACKET || keymap::moves_caret(vk) {
            if mods.any_command() || keymap::moves_caret(vk) {
                self.engine.reset();
            }
            return busy && self.hold_back(key, false, mods);
        }

        let ch = match vk {
            VK_BACK => Some(BACKSPACE),
            VK_RETURN => Some(ENTER),
            _ => keymap::char_for(vk, key.scan, mods.shift, self.caps, target.layout),
        };
        let Some(ch) = ch else {
            self.engine.reset();
            return busy && self.hold_back(key, false, mods);
        };

        match self.engine.key(KeyEvent { ch, shift: mods.shift, caps_lock: self.caps }) {
            None => busy && self.hold_back(key, false, mods),
            Some(Edit { ask: Some(question), .. }) => {
                // The abbreviation stays until the questions are answered.
                (self.ctl.sink)(Event::MacroQuestion { question, window: target.hwnd as isize });
                true
            }
            Some(edit) => {
                self.output(edit, key, &target, mode, busy);
                true
            }
        }
    }

    /// Type a macro whose questions were answered, into the window in front.
    pub fn finish_macros(&mut self) {
        let done: Vec<_> = std::mem::take(&mut *self.ctl.answers.lock().unwrap());
        for (question, answers) in done {
            let edit = self.engine.finish_macro(&question, answers.as_ref());
            let target = self.refresh_target().clone();
            let mode = self.app_mode(&target);
            if target.blocked || mode == Some(AppMode::Off) {
                continue;
            }
            let enter = VKey { vk: VK_RETURN, scan: 0x1C, extended: false };
            let busy = self.worker.busy();
            self.output(edit, enter, &target, mode, busy);
        }
    }

    fn output(&mut self, edit: Edit, key: VKey, target: &Target, mode: Option<AppMode>, busy: bool) {
        let replay = edit.replay_key.then_some(key);
        let suggests = foreground::is_browser(&target.exe);
        let failed = self.worker.paste_failed.lock().unwrap().contains(&target.exe);
        let clipboard = !failed && by_clipboard(&edit, mode, self.cfg.output, &target.exe);
        if clipboard && !edit.insert.is_empty() {
            let charset: Charset = self.cfg.engine.charset;
            let legacy_bytes = charset.is_legacy_bytes().then(|| Charset::wire_to_bytes(&crate::clipboard::crlf(&edit.insert)));
            self.worker.push(Job::Paste(PasteJob {
                edit,
                legacy_bytes,
                replay,
                paste_key: self.cfg.paste_key,
                target_pid: target.pid,
                target_hwnd: target.hwnd as isize,
                target_exe: target.exe.clone(),
                suggests,
            }));
        } else if busy {
            self.worker.push(Job::Send { edit, replay, suggests });
        } else {
            input::send_edit(&edit, replay, suggests);
        }
    }

    fn on_mouse(&mut self, msg: u32) {
        if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN) {
            self.engine.reset();
            self.switch_armed = false;
            if self.worker.busy() {
                self.worker.push(Job::Restore);
            }
        }
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lp as *const KBDLLHOOKSTRUCT);
        let swallow = HOOK.with(|h| match h.try_borrow_mut() {
            Ok(mut g) => g.as_mut().is_some_and(|s| s.on_key(k, wp as u32)),
            Err(_) => {
                crate::trace::log(|| "hook re-entered!".into());
                false
            }
        });
        crate::trace::log(|| {
            format!(
                "hook {:>8} vk={:02X} {} extra={:X} inj={} -> {}",
                k.time,
                k.vkCode,
                if k.flags & LLKHF_UP != 0 { "up  " } else { "down" },
                k.dwExtraInfo,
                (k.flags & LLKHF_INJECTED != 0) as u8,
                if swallow { "SWALLOW" } else { "pass" }
            )
        });
        if swallow {
            return 1;
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
}

unsafe extern "system" fn foreground_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    HOOK.with(|h| {
        if let Ok(mut g) = h.try_borrow_mut() {
            if let Some(s) = g.as_mut() {
                s.on_foreground(hwnd);
            }
        }
    });
}

unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let m = &*(lp as *const MSLLHOOKSTRUCT);
        if m.dwExtraInfo != MAGIC {
            HOOK.with(|h| {
                if let Ok(mut g) = h.try_borrow_mut() {
                    if let Some(s) = g.as_mut() {
                        s.on_mouse(wp as u32);
                    }
                }
            });
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
}

/// Body of the hook thread: install hooks, pump messages until WM_QUIT.
pub fn run(state: HookState, ready: std::sync::mpsc::Sender<Result<u32, String>>) {
    HOOK.with(|h| *h.borrow_mut() = Some(state));
    unsafe {
        // Make sure the thread has a message queue before anyone posts to it.
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
        let hmod = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmod, 0);
        let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0);
        if kb.is_null() || ms.is_null() {
            let _ = ready.send(Err("SetWindowsHookEx failed".into()));
            return;
        }
        // Foreground changes, for per-program modes (delivered through this
        // thread's message loop; our own windows are skipped).
        let fg = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            std::ptr::null_mut(),
            Some(foreground_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        let _ = ready.send(Ok(windows_sys::Win32::System::Threading::GetCurrentThreadId()));
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.hwnd.is_null() && msg.message == WM_FINISH {
                HOOK.with(|h| {
                    if let Some(s) = h.borrow_mut().as_mut() {
                        s.finish_macros();
                    }
                });
                continue;
            }
            if msg.hwnd.is_null() && msg.message == WM_APPLY {
                HOOK.with(|h| {
                    if let Some(s) = h.borrow_mut().as_mut() {
                        s.apply_pending();
                    }
                });
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnhookWindowsHookEx(kb);
        UnhookWindowsHookEx(ms);
        if !fg.is_null() {
            UnhookWinEvent(fg);
        }
    }
    HOOK.with(|h| *h.borrow_mut() = None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(insert: &str) -> Edit {
        Edit { backspaces: 2, insert: insert.into(), ..Edit::default() }
    }

    #[test]
    fn notepad_gets_several_characters_by_clipboard() {
        let by = |text: &str, mode, exe: &str| by_clipboard(&edit(text), mode, OutputMode::Direct, exe);
        assert!(by("ấy", None, "notepad.exe"));
        assert!(by("ươ", None, "notepad.exe"));
        // One character arrives intact; other programs are fine.
        assert!(!by("ấ", None, "notepad.exe"));
        assert!(!by("ấy", None, "notepad++.exe"));
        // The user's own rule wins.
        assert!(!by("ấy", Some(AppMode::Direct), "notepad.exe"));
        assert!(by("ấ", Some(AppMode::Clipboard), "notepad.exe"));
    }
}
