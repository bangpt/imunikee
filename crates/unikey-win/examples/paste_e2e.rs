//! End-to-end check of clipboard-mode output on a real desktop.
//!
//!     cargo run -p unikey-win --example paste_e2e
//!
//! Opens a small window with an EDIT control, starts the hook in clipboard
//! mode, types into it with synthetic (untagged) key events, and verifies:
//!   * the text arrives correctly even when typed in one burst,
//!   * Ctrl+Shift switches mode in the middle of in-flight pastes,
//!   * the clipboard (text + HTML + a private format) is restored byte-exact.
//!
//! Your own clipboard is saved first and put back at the end.
//! Do not touch the keyboard or mouse for the ~8 seconds it runs, and close
//! other input methods or key remappers first: they act on the test's keys.
//!
//! Environment: `UNIKEY_TRACE=1` prints a hook/worker trace on failure;
//! `E2E_NOHOOK=1` types without UniKey to check the machine itself;
//! `E2E_ENGLISH=1` runs with UniKey in English mode; `NO_WARMUP=1` skips the
//! warm-up key.

use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;
use unikey_win::clipboard::{self, Snapshot};
use unikey_win::{Event, HookConfig, OutputMode, Service};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const EM_SETSEL: u32 = 0x00B1;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn key(vk: u16, up: bool) -> INPUT {
    let mut i = INPUT { r#type: INPUT_KEYBOARD, ..Default::default() };
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    i.Anonymous.ki = KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 };
    i
}

fn type_ascii(s: &str) -> Vec<INPUT> {
    let mut v = Vec::new();
    for c in s.chars() {
        let vk = match c {
            'a'..='z' => c.to_ascii_uppercase() as u16,
            ' ' => VK_SPACE,
            ',' => VK_OEM_COMMA,
            _ => panic!("unsupported {c}"),
        };
        v.push(key(vk, false));
        v.push(key(vk, true));
    }
    v
}

fn send(v: &[INPUT]) {
    unsafe { SendInput(v.len() as u32, v.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
}

fn edit_text(edit: HWND) -> String {
    let mut buf = vec![0u16; 4096];
    let n = unsafe { SendMessageW(edit, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as LPARAM) };
    String::from_utf16_lossy(&buf[..n as usize])
}

fn set_test_clipboard(html_fmt: u32, private_fmt: u32) {
    unsafe {
        assert!(OpenClipboard(std::ptr::null_mut()) != 0);
        EmptyClipboard();
        for (fmt, data) in [
            (13u32, clipboard::utf16z("ORIGINAL clipboard ✓")),
            (html_fmt, b"Version:0.9\r\nStartHTML:0\r\n<b>rich</b>\0".to_vec()),
            (private_fmt, vec![1, 2, 3, 0, 255, 7]),
        ] {
            SetClipboardData(fmt, clipboard::global_from(&data).unwrap());
        }
        CloseClipboard();
    }
}

fn read_format(fmt: u32) -> Option<Vec<u8>> {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let h = GetClipboardData(fmt);
        let out = if h.is_null() {
            None
        } else {
            let size = windows_sys::Win32::System::Memory::GlobalSize(h);
            let p = windows_sys::Win32::System::Memory::GlobalLock(h) as *const u8;
            let v = std::slice::from_raw_parts(p, size).to_vec();
            windows_sys::Win32::System::Memory::GlobalUnlock(h);
            Some(v)
        };
        CloseClipboard();
        out
    }
}

fn main() {
    let saved = Snapshot::take(std::ptr::null_mut()).expect("save the user's clipboard");
    let html = unsafe { RegisterClipboardFormatW(wide("HTML Format").as_ptr()) };
    let private = unsafe { RegisterClipboardFormatW(wide("UniKeyE2EPrivate").as_ptr()) };
    let result = std::panic::catch_unwind(|| run(html, private));
    saved.restore(std::ptr::null_mut()).expect("restore the user's clipboard");
    match result {
        Ok(true) => println!("\nALL CHECKS PASSED"),
        Ok(false) => {
            println!("\nSOME CHECKS FAILED");
            std::process::exit(1)
        }
        Err(_) => std::process::exit(2),
    }
}

fn run(html: u32, private: u32) -> bool {
    set_test_clipboard(html, private);
    let before_html = read_format(html);
    let before_private = read_format(private);

    // Test window on its own thread.
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let frame = CreateWindowExW(
            WS_EX_TOPMOST,
            wide("STATIC").as_ptr(),
            wide("UniKey paste test").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            200,
            200,
            500,
            160,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        let edit = CreateWindowExW(
            0,
            wide("EDIT").as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_VISIBLE | WS_BORDER | ES_MULTILINE as u32,
            10,
            10,
            460,
            100,
            frame,
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        // Foreground rights: synthetic input lets SetForegroundWindow work.
        // (An unassigned key, not Alt: a lone Alt tap opens menu mode.)
        send(&[key(0xE8, false), key(0xE8, true)]);
        SetForegroundWindow(frame);
        SetFocus(edit);
        tx.send((frame as isize, edit as isize)).unwrap();
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    let (frame, edit) = rx.recv().unwrap();
    let (frame, edit) = (frame as HWND, edit as HWND);
    thread::sleep(Duration::from_millis(300));
    let focused = || unsafe {
        let mut gui: GUITHREADINFO = std::mem::zeroed();
        gui.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        GetGUIThreadInfo(0, &mut gui) != 0 && gui.hwndFocus == edit
    };
    for _ in 0..20 {
        if focused() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    if unsafe { GetForegroundWindow() } != frame || !focused() {
        println!("could not focus the test window; not typing anything");
        return false;
    }

    // 0. Warm-up key before the hook starts (the first key after a window
    // activation is sometimes dropped by the test window itself).
    if std::env::var_os("NO_WARMUP").is_none() {
        send(&type_ascii("x"));
    }
    thread::sleep(Duration::from_millis(300));
    println!("  after x: {:?}", edit_text(edit));
    unsafe { SendMessageW(edit, WM_SETTEXT, 0, wide("").as_ptr() as LPARAM) };

    if std::env::var_os("E2E_NOHOOK").is_some() {
        send(&type_ascii("tieengs vieetj nam "));
        thread::sleep(Duration::from_millis(800));
        println!("without any UniKey hook: {:?}", edit_text(edit));
        unsafe { PostMessageW(frame, WM_CLOSE, 0, 0) };
        return true;
    }
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev2 = events.clone();
    let t0 = std::time::Instant::now();
    let cfg = HookConfig { output: OutputMode::Clipboard, ..Default::default() };
    let svc = Service::start(cfg, Default::default(), std::env::var_os("E2E_ENGLISH").is_none(), Arc::new(move |e: Event| {
        println!("  event at {:?}: {e:?}", t0.elapsed());
        ev2.lock().unwrap().push(e)
    }))
        .expect("start hook");
    thread::sleep(Duration::from_millis(200));

    // Wait until UniKey has typed everything and put the clipboard back
    // (instead of a fixed sleep, which is too short on a busy machine).
    let settle = |svc: &Service| {
        thread::sleep(Duration::from_millis(150));
        for _ in 0..200 {
            if svc.idle() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        thread::sleep(Duration::from_millis(150));
    };
    let mut ok = true;
    let mut check = |name: &str, cond: bool, detail: String| {
        println!("  [{:?}]", t0.elapsed());
        println!("{} {name}{}", if cond { "PASS" } else { "FAIL" }, if cond { String::new() } else { format!(": {detail}") });
        ok &= cond;
    };

    // 1. A whole sentence in one burst: later keys arrive while pastes are in flight.
    let watch = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let w2 = watch.clone();
    let edit_i = edit as isize;
    let watcher = thread::spawn(move || {
        let mut last = String::new();
        let mut seen = Vec::new();
        while w2.load(std::sync::atomic::Ordering::Relaxed) {
            let t = edit_text(edit_i as HWND);
            if t != last {
                seen.push(format!("{:>9.3}ms text {:?}", unikey_win::trace::now_ms(), t));
                last = t;
            }
            thread::sleep(Duration::from_millis(1));
        }
        seen
    });
    send(&type_ascii("tieengs vieetj nam "));
    settle(&svc);
    watch.store(false, std::sync::atomic::Ordering::Relaxed);
    for l in watcher.join().unwrap() {
        unikey_win::trace::log(|| l);
    }
    let t = edit_text(edit);
    check("burst typing", t == "tiếng việt nam ", format!("{t:?}"));

    // 2. Mode switch right behind a pending paste must not be lost.
    let mut v = type_ascii("aa");
    v.extend([key(VK_LCONTROL, false), key(VK_LSHIFT, false), key(VK_LSHIFT, true), key(VK_LCONTROL, true)]);
    v.extend(type_ascii("aa"));
    send(&v);
    settle(&svc);
    let t = edit_text(edit);
    check("Ctrl+Shift during paste", t == "tiếng việt nam âaa", format!("{t:?}"));
    check("mode is now English", !svc.vietnamese(), String::new());

    // 3. Shift held across a paste (capital letters), still English -> back to Vietnamese.
    send(&[key(VK_LCONTROL, false), key(VK_LSHIFT, false), key(VK_LSHIFT, true), key(VK_LCONTROL, true)]);
    let mut v = type_ascii(" ");
    v.push(key(VK_LSHIFT, false));
    v.extend(type_ascii("dd"));
    v.push(key(VK_LSHIFT, true));
    v.extend(type_ascii("aj"));
    send(&v);
    settle(&svc);
    let t = edit_text(edit);
    check("Shift held during paste", t == "tiếng việt nam âaa Đạ", format!("{t:?}"));
    let stuck: Vec<u16> = [VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL]
        .into_iter()
        .filter(|&vk| unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0)
        .collect();
    check("no stuck modifiers", stuck.is_empty(), format!("{stuck:?}"));

    // 4. Clipboard restored byte-exact.
    let text = clipboard::get_text(false).ok().flatten();
    check("clipboard text restored", text.as_deref() == Some("ORIGINAL clipboard ✓"), format!("{text:?}"));
    check("HTML format restored", read_format(html) == before_html, String::new());
    check("private format restored", read_format(private) == before_private, String::new());

    // 5. The user copies something while a burst is being pasted: their new
    //    copy must survive (no stale restore).
    send(&type_ascii(" ddoongf ddoongf ddoongf"));
    thread::sleep(Duration::from_millis(15));
    let _ = clipboard::set_text("NEW COPY", None);
    settle(&svc);
    let t = edit_text(edit);
    check("typing during a copy", t.ends_with(" đồng đồng đồng"), format!("{t:?}"));
    let text = clipboard::get_text(false).ok().flatten();
    check("newer clipboard kept", text.as_deref() == Some("NEW COPY"), format!("{text:?}"));

    // 6. Direct output: a (multi-line) macro expansion is pasted in one go,
    //    with its line breaks, and the clipboard is left exactly as it was.
    let mut macros = vnkey::MacroTable::default();
    macros.insert("vnx", "Việt Nam —\nxin chào [Who] [Year]");
    macros.insert("pqc", "<[Cursor]> [Clipboard]");
    macros.insert("pqh", "Gửi [?Tên], [?Việc].");
    let mut placeholders = vnkey::macros::default_placeholders();
    placeholders.push(vnkey::Placeholder::new("Who", "thế giới"));
    macros.set_placeholders(&placeholders);
    let year = unikey_win::local_time().year;
    svc.set_macros(macros);
    let mut direct = HookConfig { output: OutputMode::Direct, ..Default::default() };
    direct.engine.macro_enabled = true;
    svc.set_config(direct);
    thread::sleep(Duration::from_millis(200));
    send(&type_ascii(" vnx "));
    settle(&svc);
    let t = edit_text(edit);
    let want = format!(" Việt Nam —\r\nxin chào thế giới {year} ");
    check("multi-line macro with placeholders pasted", t.ends_with(&want), format!("{t:?}"));
    let text = clipboard::get_text(false).ok().flatten();
    check("clipboard untouched by macro", text.as_deref() == Some("NEW COPY"), format!("{text:?}"));

    // 7. [Cursor] puts the caret back inside the pasted text; [Clipboard]
    //    is what the user had copied (not our temporary paste text).
    send(&type_ascii(" pqc"));
    send(&type_ascii(" "));
    settle(&svc);
    send(&type_ascii("ok"));
    settle(&svc);
    let t = edit_text(edit);
    check("cursor placed and clipboard inserted", t.ends_with(" <ok> NEW COPY"), format!("{t:?}"));

    // 8. [?Question]: the hook asks (an event), nothing is typed; the
    //    answers then complete the macro in the same window.
    unsafe {
        // The caret is still inside "<ok>": move it to the end.
        let len = GetWindowTextLengthW(edit) as usize;
        SendMessageW(edit, EM_SETSEL, len, len as isize);
    }
    send(&type_ascii(" pqh,"));
    settle(&svc);
    let asked = events.lock().unwrap().iter().find_map(|e| match e {
        Event::MacroQuestion { question, .. } => Some(question.clone()),
        _ => None,
    });
    let t = edit_text(edit);
    check("question asked, abbreviation kept", asked.is_some() && t.ends_with(" pqh"), format!("{asked:?} {t:?}"));
    if let Some(q) = asked {
        check("questions in order", q.questions == ["Tên", "Việc"], format!("{:?}", q.questions));
        let answers = [("Tên".to_string(), "anh Nam".to_string()), ("Việc".to_string(), "báo giá".to_string())];
        svc.finish_macro(q, Some(answers.into_iter().collect()));
        thread::sleep(Duration::from_millis(100));
        settle(&svc);
        let t = edit_text(edit);
        check("answered macro typed", t.ends_with(" Gửi anh Nam, báo giá.,"), format!("{t:?}"));
    }

    let evs = events.lock().unwrap().clone();
    // A fallback (the text was typed directly because the target did not
    // read the clipboard in time) is correct behaviour, not a failure.
    for e in evs.iter().filter(|e| matches!(e, Event::ClipboardFallback(_))) {
        println!("info: {e:?}");
    }
    let problems: Vec<_> =
        evs.iter().filter(|e| !matches!(e, Event::ModeChanged(_) | Event::AppModesChanged | Event::MacroQuestion { .. } | Event::ClipboardFallback(_))).collect();
    check("no restore errors", problems.is_empty(), format!("{problems:?}"));

    drop(svc);
    if !ok {
        for line in unikey_win::trace::take() {
            println!("{line}");
        }
    }
    unsafe { PostMessageW(frame, WM_CLOSE, 0, 0) };
    ok
}
