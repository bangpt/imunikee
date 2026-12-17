//! Clipboard-mode output, done on a dedicated worker thread.
//!
//! How a paste works and why:
//!
//! 1. The user's clipboard is snapshotted eagerly (every format, as bytes)
//!    once per typing burst.
//! 2. Our text is offered with *delayed rendering*: we announce the formats
//!    but hand over the data only in `WM_RENDERFORMAT`. That message tells us
//!    exactly when the target read the clipboard, so we never restore too
//!    early (the C++ attempt guessed with a 2 s timer and the Ctrl+V key-up)
//!    and we know for sure when the target did *not* paste: then nothing was
//!    inserted and we can type the text directly instead.
//! 3. The temporary text is marked to stay out of clipboard history, cloud
//!    sync and clipboard managers.
//! 4. While a paste is in flight the hook holds back later keys and queues
//!    them here, so nothing overtakes the paste. Mode-switch keys are never
//!    held back.
//! 5. When the queue runs dry the snapshot is put back, unless someone else
//!    changed the clipboard in the meantime (their content wins).

use crate::clipboard::{self, ClipError, Open, PrivacyFormats, Snapshot};
use crate::input::{self, Mods, PasteKey, VKey};
use crate::{Event, EventSink};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use vnkey::Edit;
use windows_sys::Win32::Foundation::{GetLastError, GlobalFree, SetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::DataExchange::{EmptyClipboard, GetOpenClipboardWindow, SetClipboardData};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Ole::{CF_TEXT, CF_UNICODETEXT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_JOB: u32 = WM_APP + 1;
const WM_RENDERED: u32 = WM_APP + 2;
const TIMER_TIMEOUT: usize = 1;
const TIMER_GRACE: usize = 2;
const TIMER_RETRY: usize = 3;
/// Restore attempts while another program keeps the clipboard locked.
const RESTORE_RETRIES: u32 = 20;
const RESTORE_RETRY_MS: u32 = 150;
/// The target has this long to read the clipboard after our Ctrl+V.
const PASTE_TIMEOUT_MS: u32 = 1000;
/// How long to keep waiting for a program that is not responding.
const MAX_WAIT_MS: u32 = 8000;
/// Ignored pastes in a row before a program gets direct output.
const MISSES_BEFORE_DIRECT: u32 = 3;
/// After the target read our text, give it a moment to read other formats.
const GRACE_MS: u32 = 25;
/// When only some other process (a clipboard monitor ignoring our privacy
/// flags, or a UWP app hosted by a different process) read the data.
const OTHER_READER_GRACE_MS: u32 = 150;

pub enum Job {
    /// Insert text through the clipboard.
    Paste(PasteJob),
    /// Direct (SendInput) output that must stay in order behind a paste.
    Send { edit: Edit, replay: Option<VKey>, suggests: bool },
    /// A real key event held back during a paste (replayed as is).
    Key { key: VKey, up: bool, mods: Mods },
    /// Put the user's clipboard back now (e.g. a mouse click could open a
    /// context menu with "Paste").
    Restore,
}

/// Our temporary paste text is on the clipboard (the user's is saved aside).
pub static TEMP_ON_CLIPBOARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub struct PasteJob {
    pub edit: Edit,
    /// `CF_TEXT` bytes for legacy charsets.
    pub legacy_bytes: Option<Vec<u8>>,
    /// Key to send after the text (Enter after a macro).
    pub replay: Option<VKey>,
    pub paste_key: PasteKey,
    pub target_pid: u32,
    pub target_hwnd: isize,
    pub target_exe: String,
    /// See `input::backspaces`.
    pub suggests: bool,
}

pub struct Shared {
    queue: Mutex<VecDeque<Job>>,
    busy: AtomicBool,
    hwnd: AtomicIsize,
    /// Programs that repeatedly ignored our paste key; typing into them
    /// switches to direct output for the rest of the session.
    pub paste_failed: Mutex<HashSet<String>>,
    /// Consecutive ignored pastes per program.
    misses: Mutex<HashMap<String, u32>>,
    sink: EventSink,
}

impl Shared {
    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    pub fn push(&self, job: Job) {
        {
            let mut q = self.queue.lock().unwrap();
            q.push_back(job);
            self.busy.store(true, Ordering::Release);
        }
        let hwnd = self.hwnd.load(Ordering::Acquire) as HWND;
        unsafe { PostMessageW(hwnd, WM_JOB, 0, 0) };
    }
}

pub struct Worker {
    pub shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(sink: EventSink) -> std::io::Result<Worker> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            busy: AtomicBool::new(false),
            hwnd: AtomicIsize::new(0),
            paste_failed: Mutex::new(HashSet::new()),
            misses: Mutex::new(HashMap::new()),
            sink,
        });
        let (tx, rx) = mpsc::channel();
        let sh = shared.clone();
        let thread = thread::Builder::new().name("unikey-clipboard".into()).spawn(move || run(sh, tx))?;
        match rx.recv() {
            Ok(true) => Ok(Worker { shared, thread: Some(thread) }),
            _ => Err(std::io::Error::other("could not create the clipboard window")),
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let hwnd = self.shared.hwnd.load(Ordering::Acquire) as HWND;
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct RenderData {
    unicode: Vec<u8>,
    legacy: Option<Vec<u8>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reader {
    None,
    Target,
    Other,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// What WM_RENDERFORMAT hands out. Separate from STATE because the
    /// message can arrive re-entrantly while STATE is borrowed.
    static RENDER: RefCell<Option<RenderData>> = const { RefCell::new(None) };
    static READER: Cell<Reader> = const { Cell::new(Reader::None) };
    static TARGET_PID: Cell<u32> = const { Cell::new(0) };
}

struct State {
    hwnd: HWND,
    shared: Arc<Shared>,
    snapshot: Option<Snapshot>,
    /// Our temporary text is (or was last) on the clipboard.
    temp: bool,
    awaiting: Option<InFlight>,
    restore_retries: u32,
}

struct InFlight {
    target: HWND,
    waited_ms: u32,
    edit: Edit,
    replay: Option<VKey>,
    exe: String,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn run(shared: Arc<Shared>, ready: mpsc::Sender<bool>) {
    unsafe {
        let class = wide("ImunikeeClipboardWorker");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(std::ptr::null()),
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            wc.hInstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            let _ = ready.send(false);
            return;
        }
        shared.hwnd.store(hwnd as isize, Ordering::Release);
        STATE.with(|s| *s.borrow_mut() = Some(State { hwnd, shared, snapshot: None, temp: false, awaiting: None, restore_retries: 0 }));
        let _ = ready.send(true);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}

fn with_state(f: impl FnOnce(&mut State)) -> bool {
    STATE.with(|s| match s.try_borrow_mut() {
        Ok(mut g) => {
            if let Some(st) = g.as_mut() {
                f(st);
            }
            true
        }
        Err(_) => false,
    })
}

unsafe fn render(fmt: u32) -> bool {
    RENDER.with(|r| {
        let r = r.borrow();
        let Some(d) = r.as_ref() else { return false };
        let bytes = if fmt == CF_UNICODETEXT as u32 {
            &d.unicode
        } else if fmt == CF_TEXT as u32 {
            match &d.legacy {
                Some(b) => b,
                None => return false,
            }
        } else {
            return false;
        };
        let Some(h) = clipboard::global_from(bytes) else { return false };
        if SetClipboardData(fmt, h).is_null() {
            GlobalFree(h);
            return false;
        }
        true
    })
}

fn reader_pid() -> u32 {
    let w = unsafe { GetOpenClipboardWindow() };
    if w.is_null() {
        return 0;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(w, &mut pid) };
    pid
}

/// The target's UI thread is processing messages (so it has had its chance
/// to handle our paste key).
fn responsive(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return true;
    }
    unsafe {
        if IsHungAppWindow(hwnd) != 0 {
            return false;
        }
        let mut r = 0usize;
        SendMessageTimeoutW(hwnd, WM_NULL, 0, 0, SMTO_ABORTIFHUNG | SMTO_BLOCK, 200, &mut r) != 0
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_RENDERFORMAT => {
            crate::trace::log(|| format!("worker WM_RENDERFORMAT fmt={wp} reader_pid={}", reader_pid()));
            if render(wp as u32) {
                let pid = reader_pid();
                let who = if pid == 0 || pid == TARGET_PID.get() { Reader::Target } else { Reader::Other };
                if READER.get() != Reader::Target {
                    READER.set(who);
                }
                PostMessageW(hwnd, WM_RENDERED, 0, 0);
            }
            0
        }
        WM_RENDERALLFORMATS => {
            // We are going away while still announcing text. Never leave
            // our temporary text behind: WM_CLOSE restored the user's
            // clipboard already, so this only happens if that failed.
            0
        }
        WM_JOB => {
            if !with_state(State::pump) {
                PostMessageW(hwnd, WM_JOB, 0, 0);
            }
            0
        }
        WM_RENDERED => {
            with_state(State::on_rendered);
            0
        }
        WM_TIMER => {
            KillTimer(hwnd, wp);
            with_state(|s| s.on_timer(wp));
            0
        }
        WM_CLOSE => {
            with_state(|s| {
                if s.temp || (clipboard::owner() == hwnd && RENDER.with(|r| r.borrow().is_some())) {
                    s.restore();
                }
            });
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

impl State {
    fn emit(&self, e: Event) {
        (self.shared.sink)(e);
    }

    fn pump(&mut self) {
        loop {
            if self.awaiting.is_some() {
                return;
            }
            let job = self.shared.queue.lock().unwrap().pop_front();
            let Some(job) = job else {
                // Burst over: give the user their clipboard back.
                if self.temp {
                    self.restore();
                }
                let q = self.shared.queue.lock().unwrap();
                if q.is_empty() {
                    self.shared.busy.store(false, Ordering::Release);
                    return;
                }
                continue;
            };
            match job {
                Job::Paste(p) => self.paste(p),
                Job::Send { edit, replay, suggests } => {
                    input::send_edit(&edit, replay, suggests);
                }
                Job::Key { key, up, mods } => {
                    // A held-back shortcut such as Ctrl+V, Ctrl+X or
                    // Shift+Insert must see the user's clipboard, not ours.
                    if self.temp && !up && (mods.ctrl || mods.alt || mods.win || key.vk == 0x2D) {
                        self.restore();
                    }
                    input::replay_raw(key, up);
                }
                Job::Restore => {
                    if self.temp {
                        self.restore();
                    }
                }
            }
        }
    }

    fn fallback(&self, edit: &Edit, replay: Option<VKey>, suggests: bool, why: impl std::fmt::Display) {
        input::send_edit(edit, replay, suggests);
        self.emit(Event::ClipboardFallback(why.to_string()));
    }

    fn paste(&mut self, job: PasteJob) {
        let PasteJob {
            edit,
            legacy_bytes: legacy,
            replay,
            paste_key: key,
            target_pid,
            target_hwnd,
            target_exe: exe,
            suggests,
        } = job;
        let target = target_hwnd as HWND;
        // Someone copied something in the middle of the burst: our snapshot
        // is stale, their content is what must come back.
        if self.temp && clipboard::owner() != self.hwnd {
            self.temp = false;
            TEMP_ON_CLIPBOARD.store(false, Ordering::Release);
            self.snapshot = None;
        }
        if !self.temp {
            match Snapshot::take(self.hwnd) {
                Ok(s) => {
                    if s.skipped > 0 {
                        log::debug!("clipboard snapshot skipped {} format(s)", s.skipped);
                    }
                    self.snapshot = Some(s);
                }
                Err(e) => return self.fallback(&edit, replay, suggests, e),
            }
        }

        RENDER.with(|r| {
            *r.borrow_mut() = Some(RenderData {
                unicode: clipboard::utf16z(&clipboard::crlf(&edit.insert)),
                legacy: legacy.as_deref().map(clipboard::bytesz),
            })
        });
        let offered = (|| -> Result<(), ClipError> {
            let _open = Open::new(self.hwnd)?;
            if unsafe { EmptyClipboard() } == 0 {
                return Err(ClipError::Write);
            }
            self.temp = true;
            TEMP_ON_CLIPBOARD.store(true, Ordering::Release);
            // Delayed rendering: NULL data, rendered on request. Success
            // also returns NULL, so only the last error tells.
            unsafe {
                SetLastError(0);
                SetClipboardData(CF_UNICODETEXT as u32, std::ptr::null_mut());
                if GetLastError() != 0 {
                    return Err(ClipError::Write);
                }
            }
            if legacy.is_some() {
                unsafe { SetClipboardData(CF_TEXT as u32, std::ptr::null_mut()) };
            }
            PrivacyFormats::get().set();
            Ok(())
        })();
        if let Err(e) = offered {
            if self.temp {
                self.restore();
            }
            return self.fallback(&edit, replay, suggests, e);
        }

        READER.set(Reader::None);
        TARGET_PID.set(target_pid);
        crate::trace::log(|| format!("worker paste bk={} {:?}", edit.backspaces, edit.insert));
        let mut inputs = input::backspaces(edit.backspaces, suggests);
        inputs.extend(input::paste_inputs(key));
        input::send(&inputs);
        self.awaiting = Some(InFlight { edit, replay, exe, target, waited_ms: 0 });
        unsafe { SetTimer(self.hwnd, TIMER_TIMEOUT, PASTE_TIMEOUT_MS, None) };
    }

    fn on_rendered(&mut self) {
        if self.awaiting.is_none() {
            return;
        }
        let grace = match READER.get() {
            Reader::Target => GRACE_MS,
            _ => OTHER_READER_GRACE_MS,
        };
        unsafe {
            KillTimer(self.hwnd, TIMER_TIMEOUT);
            KillTimer(self.hwnd, TIMER_GRACE);
            SetTimer(self.hwnd, TIMER_GRACE, grace, None);
        }
    }

    fn on_timer(&mut self, id: usize) {
        crate::trace::log(|| format!("worker timer {id} reader={}", READER.get() as u8));
        if id == TIMER_RETRY {
            if self.temp && self.awaiting.is_none() {
                self.restore();
            }
            return;
        }
        let Some(mut job) = self.awaiting.take() else { return };
        if id == TIMER_TIMEOUT && READER.get() == Reader::None {
            // A program that is busy may still act on our paste key later;
            // giving up now would let it paste the restored clipboard. Keep
            // waiting while it does not respond (up to a limit).
            job.waited_ms += PASTE_TIMEOUT_MS;
            if job.waited_ms < MAX_WAIT_MS && !responsive(job.target) {
                self.awaiting = Some(job);
                unsafe { SetTimer(self.hwnd, TIMER_TIMEOUT, PASTE_TIMEOUT_MS, None) };
                return;
            }
            // Nobody read the clipboard, so nothing was pasted (delayed
            // data cannot be read without us rendering it). The backspaces
            // did go through; type the text directly.
            self.restore();
            let rest = Edit { insert: job.edit.insert.clone(), caret_left: job.edit.caret_left, ..Edit::default() };
            input::send_edit(&rest, job.replay, false);
            let misses = {
                let mut m = self.shared.misses.lock().unwrap();
                let n = m.entry(job.exe.clone()).or_insert(0);
                *n += 1;
                *n
            };
            if misses >= MISSES_BEFORE_DIRECT && !job.exe.is_empty() {
                self.shared.paste_failed.lock().unwrap().insert(job.exe.clone());
                self.emit(Event::PasteUnsupported(job.exe));
            } else {
                self.emit(Event::ClipboardFallback(format!(
                    "{} did not read the clipboard in time",
                    if job.exe.is_empty() { "the program" } else { &job.exe }
                )));
            }
        } else {
            self.shared.misses.lock().unwrap().remove(&job.exe);
            if let Some(k) = job.replay {
                input::send(&input::edit_inputs(&Edit::default(), Some(k), false));
            }
            if job.edit.caret_left > 0 {
                input::send(&input::edit_inputs(&Edit { caret_left: job.edit.caret_left, ..Edit::default() }, None, false));
            }
        }
        self.pump();
    }

    /// Put the snapshot back if the clipboard still holds our text.
    fn restore(&mut self) {
        crate::trace::log(|| format!("worker restore owner_ok={}", clipboard::owner() == self.hwnd));
        self.temp = false;
        TEMP_ON_CLIPBOARD.store(false, Ordering::Release);
        let snapshot = self.snapshot.take();
        // Anyone who replaced our text had to empty the clipboard, which
        // made them the owner: an exact test, unlike WM_DESTROYCLIPBOARD,
        // which can be delivered late.
        if clipboard::owner() != self.hwnd {
            // Replaced by someone else since: theirs is newer, keep it.
            RENDER.with(|r| *r.borrow_mut() = None);
            return;
        }
        let result = match &snapshot {
            Some(s) => s.restore(self.hwnd),
            None => Open::new(self.hwnd).map(|_open| {
                unsafe { EmptyClipboard() };
            }),
        };
        match result {
            Ok(()) => {
                self.restore_retries = 0;
                RENDER.with(|r| *r.borrow_mut() = None);
            }
            Err(ClipError::Busy) if self.restore_retries < RESTORE_RETRIES => {
                // Someone holds the clipboard: our text is still there, try
                // again shortly.
                self.restore_retries += 1;
                self.snapshot = snapshot;
                self.temp = true;
                TEMP_ON_CLIPBOARD.store(true, Ordering::Release);
                unsafe { SetTimer(self.hwnd, TIMER_RETRY, RESTORE_RETRY_MS, None) };
            }
            Err(e) => {
                self.restore_retries = 0;
                RENDER.with(|r| *r.borrow_mut() = None);
                self.emit(Event::ClipboardRestoreFailed(e.to_string()));
            }
        }
    }
}
