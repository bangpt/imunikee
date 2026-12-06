//! Windows side of Imunikee: a system-wide low-level keyboard hook that feeds
//! the `vnkey` engine, direct Unicode output with `SendInput`, and an
//! optional clipboard output mode that preserves the user's clipboard.
#![cfg(windows)]

pub mod clipboard;
mod foreground;
mod hook;
mod indicator;
pub mod input;
mod keymap;
mod paste;

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::collections::BTreeMap;
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use vnkey::{EngineOptions, MacroTable};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

pub use input::PasteKey;

/// Debug trace (enabled with the `UNIKEY_TRACE` environment variable),
/// buffered in memory so it does not disturb timing.
#[doc(hidden)]
pub mod trace {
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;
    static BUF: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static T0: OnceLock<Instant> = OnceLock::new();

    pub fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("UNIKEY_TRACE").is_some())
    }

    pub fn log(f: impl FnOnce() -> String) {
        if on() {
            let t = T0.get_or_init(Instant::now).elapsed();
            let line = format!("{:>9.3}ms {}", t.as_secs_f64() * 1000.0, f());
            if let Some(path) = std::env::var_os("UNIKEY_TRACE_FILE") {
                use std::io::Write;
                if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                    let _ = writeln!(file, "{line}");
                }
            }
            BUF.lock().unwrap().push(line);
        }
    }

    pub fn now_ms() -> f64 {
        T0.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
    }

    pub fn take() -> Vec<String> {
        std::mem::take(&mut *BUF.lock().unwrap())
    }
}

pub use foreground::conflicting_input_methods;

/// Imunikee runs with administrator rights (it can then type into elevated programs too).
pub fn is_elevated() -> bool {
    foreground::self_elevated()
}

/// Windows itself is shown in Vietnamese (its display language is vi-VN).
pub fn windows_in_vietnamese() -> bool {
    // LANG_VIETNAMESE is 0x2A, the low 10 bits of the language id.
    unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() & 0x3FF == 0x2A }
}

/// Bring a window (by handle) to the front with the keyboard focus.
pub fn activate_window(hwnd: isize) -> bool {
    foreground::activate(hwnd as windows_sys::Win32::Foundation::HWND)
}

/// The local date and time, for `{Now:...}` in macro placeholders.
pub fn local_time() -> vnkey::datetime::LocalTime {
    let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    vnkey::datetime::LocalTime {
        year: t.wYear as i32,
        month: t.wMonth as u32,
        day: t.wDay as u32,
        hour: t.wHour as u32,
        minute: t.wMinute as u32,
        second: t.wSecond as u32,
        millis: t.wMilliseconds as u32,
        weekday: t.wDayOfWeek as u32,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SwitchKey {
    #[default]
    CtrlShift,
    AltZ,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutputMode {
    /// Type Unicode characters directly (`SendInput`). Works almost everywhere.
    #[default]
    Direct,
    /// Paste through the clipboard (for programs that mishandle direct
    /// Unicode input, and for legacy-charset programs).
    Clipboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppMode {
    /// Imunikee leaves this program alone.
    Off,
    Direct,
    Clipboard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRule {
    /// Executable file name, e.g. `notepad.exe` (case-insensitive).
    pub exe: String,
    pub mode: AppMode,
}

/// Where the V/E badge appears when the mode switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlashPosition {
    /// Next to the text cursor (the middle of the window when a program has
    /// no system caret).
    #[default]
    Caret,
    Window,
    Screen,
}

/// When the coloured edge is drawn on the window being typed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeMode {
    #[default]
    Off,
    /// Red, in Vietnamese mode only.
    Vietnamese,
    /// Red in Vietnamese mode, blue in English mode.
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeSide {
    #[default]
    Bottom,
    Top,
}

/// The mode indicator: a badge that flashes when the mode switches, a
/// coloured edge on the window being typed in, and a short sound.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IndicatorConfig {
    pub flash: bool,
    pub flash_position: FlashPosition,
    /// Badge size in pixels at 100 % scaling.
    pub flash_size: u32,
    /// How long the badge stays before it fades, in milliseconds.
    pub flash_ms: u32,
    /// Also flash (and sound) when a program's remembered mode switches by
    /// itself as it comes to the front.
    pub on_auto_switch: bool,
    pub edge: EdgeMode,
    pub edge_side: EdgeSide,
    /// Edge thickness in pixels at 100 % scaling.
    pub edge_px: u32,
    pub sound: bool,
    /// 0–100.
    pub sound_volume: u32,
}

impl Default for IndicatorConfig {
    fn default() -> Self {
        IndicatorConfig {
            flash: true,
            flash_position: FlashPosition::Caret,
            flash_size: 56,
            flash_ms: 700,
            on_auto_switch: true,
            edge: EdgeMode::Off,
            edge_side: EdgeSide::Bottom,
            edge_px: 3,
            sound: false,
            sound_volume: 40,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HookConfig {
    pub engine: EngineOptions,
    pub switch_key: SwitchKey,
    pub output: OutputMode,
    pub paste_key: PasteKey,
    pub app_rules: Vec<AppRule>,
    /// Ctrl+Shift+F1..F6, F9.
    pub shortcuts: bool,
    /// Remember Vietnamese/English for each program and switch to it when
    /// that program comes to the front.
    pub per_app_mode: bool,
    pub indicator: IndicatorConfig,
}

impl Default for HookConfig {
    fn default() -> Self {
        HookConfig {
            engine: EngineOptions::default(),
            switch_key: SwitchKey::default(),
            output: OutputMode::default(),
            paste_key: PasteKey::default(),
            app_rules: Vec::new(),
            shortcuts: true,
            per_app_mode: true,
            indicator: IndicatorConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "slot")]
pub enum Shortcut {
    /// Ctrl+Shift+F1..F4: switch to charset slot 0..3.
    CharsetSlot(u8),
    /// Ctrl+Shift+F5: show the settings panel.
    Panel,
    /// Ctrl+Shift+F6: open the Toolkit.
    Toolkit,
    /// Ctrl+Shift+F9: convert the clipboard text.
    ConvertClipboard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    ModeChanged(bool),
    /// A macro asks questions (`[?Question]`): ask the user, then call
    /// `Service::finish_macro`. `window` is the program's window to give
    /// the focus back to.
    MacroQuestion { question: vnkey::MacroQuestion, window: isize },
    /// The per-program modes changed (see `Service::app_modes`).
    AppModesChanged,
    Shortcut(Shortcut),
    /// Clipboard output was not possible; the text was typed directly.
    ClipboardFallback(String),
    /// The user's clipboard could not be put back.
    ClipboardRestoreFailed(String),
    /// This program never read the clipboard after the paste key; it now
    /// gets direct output for the rest of the session.
    PasteUnsupported(String),
}

/// Answers to a macro's questions, by question.
pub type Answers = BTreeMap<String, String>;

pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Control {
    vietnamese: AtomicBool,
    pending: Mutex<Option<HookConfig>>,
    macros: Mutex<MacroTable>,
    /// Vietnamese (true) or English for each program, by lower-case exe name.
    app_modes: Mutex<BTreeMap<String, bool>>,
    /// Answered (or cancelled) macro questions for the hook thread.
    answers: Mutex<Vec<(vnkey::MacroQuestion, Option<Answers>)>>,
    /// Top-level windows the hook leaves alone (Imunikee's own settings
    /// window, which does its own Vietnamese typing).
    ignored: Mutex<Vec<isize>>,
    sink: EventSink,
}

impl Control {
    pub fn vietnamese(&self) -> bool {
        self.vietnamese.load(Ordering::Acquire)
    }

    fn set_vietnamese_flag(&self, on: bool) {
        self.vietnamese.store(on, Ordering::Release);
    }
}

/// The running hook. Dropping it removes the hook.
pub struct Service {
    ctl: Arc<Control>,
    tid: u32,
    thread: Option<JoinHandle<()>>,
    _worker: paste::Worker,
}

impl Service {
    pub fn start(cfg: HookConfig, macros: MacroTable, vietnamese: bool, sink: EventSink) -> std::io::Result<Service> {
        let worker = paste::Worker::start(sink.clone())?;
        let ctl = Arc::new(Control {
            vietnamese: AtomicBool::new(vietnamese),
            pending: Mutex::new(None),
            macros: Mutex::new(macros),
            app_modes: Mutex::new(BTreeMap::new()),
            answers: Mutex::new(Vec::new()),
            ignored: Mutex::new(Vec::new()),
            sink,
        });
        indicator::start(&cfg, vietnamese);
        let (tx, rx) = mpsc::channel();
        let (c, w) = (ctl.clone(), worker.shared.clone());
        let thread = std::thread::Builder::new()
            .name("unikey-hook".into())
            .spawn(move || hook::run(hook::HookState::new(cfg, c, w), tx))?;
        let tid = match rx.recv() {
            Ok(Ok(tid)) => tid,
            Ok(Err(e)) => return Err(std::io::Error::other(e)),
            Err(e) => return Err(std::io::Error::other(e)),
        };
        Ok(Service { ctl, tid, thread: Some(thread), _worker: worker })
    }

    fn poke(&self) {
        unsafe { PostThreadMessageW(self.tid, hook::WM_APPLY, 0, 0) };
    }

    pub fn set_config(&self, cfg: HookConfig) {
        indicator::configure(&cfg);
        *self.ctl.pending.lock().unwrap() = Some(cfg);
        self.poke();
    }

    pub fn set_macros(&self, macros: MacroTable) {
        *self.ctl.macros.lock().unwrap() = macros;
        self.poke();
    }

    pub fn vietnamese(&self) -> bool {
        self.ctl.vietnamese()
    }

    /// No paste in flight and nothing queued behind one.
    pub fn idle(&self) -> bool {
        !self._worker.shared.busy()
    }

    /// Windows (top-level handles) whose keys the hook must not touch.
    pub fn set_ignored_windows(&self, hwnds: Vec<isize>) {
        *self.ctl.ignored.lock().unwrap() = hwnds;
    }

    /// Complete a macro that asked questions (see `Event::MacroQuestion`),
    /// typing into the window in front; `answers` `None`: cancelled.
    pub fn finish_macro(&self, question: vnkey::MacroQuestion, answers: Option<BTreeMap<String, String>>) {
        self.ctl.answers.lock().unwrap().push((question, answers));
        unsafe { PostThreadMessageW(self.tid, hook::WM_FINISH, 0, 0) };
    }

    /// The mode remembered for each program (see `HookConfig::per_app_mode`).
    pub fn app_modes(&self) -> BTreeMap<String, bool> {
        self.ctl.app_modes.lock().unwrap().clone()
    }

    pub fn set_app_modes(&self, modes: BTreeMap<String, bool>) {
        *self.ctl.app_modes.lock().unwrap() = modes;
    }

    /// Set the mode from the UI (does not emit `ModeChanged`). With
    /// per-program modes it is remembered for the program last in front.
    pub fn set_vietnamese(&self, on: bool) {
        if self.ctl.vietnamese() != on {
            indicator::notify(on, indicator::Kind::Switch);
        }
        self.ctl.set_vietnamese_flag(on);
        self.poke();
    }

    /// Show the mode indicator as it is set up (the settings window's
    /// "Try it" button).
    pub fn preview_indicator(&self) {
        indicator::notify(self.vietnamese(), indicator::Kind::Preview);
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        indicator::stop();
        unsafe { PostThreadMessageW(self.tid, WM_QUIT, 0, 0) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
