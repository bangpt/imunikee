#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod settings;

use serde::Serialize;
use settings::Settings;
use std::sync::{mpsc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};
use tauri_plugin_dialog::DialogExt;
use unikey_win::{clipboard, Event, OutputMode, Service, Shortcut};
use vnkey::{convert, Charset, ConvertOptions, InputMethod, MacroLibrary, MacroTable};

const TRAY_V: &[u8] = include_bytes!("../icons/tray-v.png");
const TRAY_E: &[u8] = include_bytes!("../icons/tray-e.png");
const MAX_NOTICES: usize = 30;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Notice {
    time: u64,
    message: String,
}

struct AppState {
    settings: Mutex<Settings>,
    macros: Mutex<MacroTable>,
    service: Mutex<Option<Service>>,
    notices: Mutex<Vec<Notice>>,
    start_error: Mutex<Option<String>>,
    /// Engine for the settings window's own text fields (the system hook
    /// does not reach WebView2 input in our own window).
    ui_engine: Mutex<vnkey::Engine>,
    /// A macro waiting for answers, and the window it was typed in.
    asking: Mutex<Option<(vnkey::MacroQuestion, isize)>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Choice {
    id: serde_json::Value,
    name: &'static str,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    settings: Settings,
    vietnamese: bool,
    macros: Vec<vnkey::macros::MacroEntry>,
    placeholders: Vec<vnkey::Placeholder>,
    charsets: Vec<Choice>,
    input_methods: Vec<Choice>,
    notices: Vec<Notice>,
    version: &'static str,
    elevated: bool,
    start_error: Option<String>,
    /// Other Vietnamese input methods running alongside.
    conflicts: Vec<String>,
    /// Language of the windows: `en` or `vi` (see `Settings::language`).
    ui_lang: &'static str,
}

/// The English or the Vietnamese text, by the interface language.
fn tr(vi: bool, en: &'static str, viet: &'static str) -> &'static str {
    if vi {
        viet
    } else {
        en
    }
}

fn id_of<T: Serialize>(t: &T) -> String {
    serde_json::to_value(t).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn snapshot(app: &AppHandle) -> Snapshot {
    let st = app.state::<AppState>();
    let settings = st.settings.lock().unwrap().clone();
    let vietnamese = st.service.lock().unwrap().as_ref().map_or(settings.vietnamese, |s| s.vietnamese());
    let (macros, placeholders) = {
        let m = st.macros.lock().unwrap();
        (m.entries(), m.placeholders().to_vec())
    };
    let notices = st.notices.lock().unwrap().clone();
    let start_error = st.start_error.lock().unwrap().clone();
    Snapshot {
        vietnamese,
        macros,
        placeholders,
        charsets: Charset::ALL.iter().map(|c| Choice { id: serde_json::to_value(c).unwrap(), name: c.name() }).collect(),
        input_methods: InputMethod::ALL
            .iter()
            .map(|m| Choice { id: serde_json::to_value(m).unwrap(), name: m.name() })
            .collect(),
        notices,
        version: env!("CARGO_PKG_VERSION"),
        elevated: unikey_win::is_elevated(),
        conflicts: unikey_win::conflicting_input_methods(),
        start_error,
        ui_lang: if settings.vietnamese_ui() { "vi" } else { "en" },
        settings,
    }
}

/// Push state to the settings window, the tray icon and the tray menu.
fn refresh(app: &AppHandle) {
    let snap = snapshot(app);
    if let Some(tray) = app.tray_by_id("main") {
        let icon = if snap.vietnamese { TRAY_V } else { TRAY_E };
        if let Ok(img) = Image::from_bytes(icon) {
            let _ = tray.set_icon(Some(img));
        }
        let _ = tray.set_tooltip(Some(tooltip(&snap)));
        if let Ok(menu) = build_menu(app, &snap.settings, snap.vietnamese) {
            let _ = tray.set_menu(Some(menu));
        }
    }
    let vi = snap.ui_lang == "vi";
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_title(tr(vi, "Imunikee Settings", "Cài đặt Imunikee"));
    }
    if let Some(w) = app.get_webview_window("ask") {
        let _ = w.set_title(tr(vi, "Imunikee — fill in", "Imunikee — điền thông tin"));
    }
    let _ = app.emit("state", snap);
}

/// The tray tooltip. English typing is plain, so the input method and the
/// charset are only shown in Vietnamese mode.
fn tooltip(snap: &Snapshot) -> String {
    if !snap.vietnamese {
        return format!("Imunikee {} — English", snap.version);
    }
    let e = &snap.settings.hook.engine;
    format!("Imunikee {} — Tiếng Việt\n{} · {}", snap.version, e.input_method.name(), e.charset.name())
}

fn notice(app: &AppHandle, message: String) {
    log::warn!("{message}");
    let st = app.state::<AppState>();
    let n = Notice { time: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()), message };
    {
        let mut list = st.notices.lock().unwrap();
        list.insert(0, n.clone());
        list.truncate(MAX_NOTICES);
    }
    let notify = st.settings.lock().unwrap().notify_clipboard;
    if notify {
        if let Some(tray) = app.tray_by_id("main") {
            let _ = tray.set_tooltip(Some(format!("Imunikee — {}", n.message)));
        }
    }
    let _ = app.emit("notice", n);
}

/// Apply settings to the running hook and persist them.
fn apply(app: &AppHandle, mut new: Settings) -> Result<(), String> {
    let st = app.state::<AppState>();
    // The hook owns the per-program modes; the window's copy may be stale.
    if let Some(svc) = st.service.lock().unwrap().as_ref() {
        new.app_modes = svc.app_modes();
    }
    let old = std::mem::replace(&mut *st.settings.lock().unwrap(), new.clone());
    if let Some(svc) = st.service.lock().unwrap().as_ref() {
        if old.hook != new.hook {
            svc.set_config(new.hook.clone());
        }
        if svc.vietnamese() != new.vietnamese {
            svc.set_vietnamese(new.vietnamese);
        }
    }
    if old.autostart != new.autostart {
        let al = app.autolaunch();
        let r = if new.autostart { al.enable() } else { al.disable() };
        if let Err(e) = r {
            notice(app, format!("Could not change start-with-Windows: {e}"));
        }
    }
    let saved = settings::save(&new).map_err(|e| format!("Could not save settings: {e}"));
    refresh(app);
    saved
}

fn update(app: &AppHandle, f: impl FnOnce(&mut Settings)) {
    let mut s = app.state::<AppState>().settings.lock().unwrap().clone();
    f(&mut s);
    if let Err(e) = apply(app, s) {
        notice(app, e);
    }
}

fn set_mode(app: &AppHandle, on: bool) {
    update(app, |s| s.vietnamese = on);
}

/// Open the settings window. It is made when it opens and destroyed when it
/// closes: WebView2 runs as several processes, and they all exit once no
/// window is left, so Imunikee in the tray is just `imunikee.exe`.
fn show_window(app: &AppHandle, tab: Option<&str>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        if let Some(tab) = tab {
            let _ = app.emit("open-tab", tab);
        }
        return;
    }
    // Not on this thread: a window built on the main thread (tray, menu and
    // hook events run there) never loads.
    let (app, tab) = (app.clone(), tab.map(str::to_owned));
    std::thread::spawn(move || build_main(&app, tab.as_deref()));
}

fn build_main(app: &AppHandle, tab: Option<&str>) {
    let vi = app.state::<AppState>().settings.lock().unwrap().vietnamese_ui();
    // The page opens this tab instead of the one it remembers.
    let init = format!("window.__openTab = {};", serde_json::to_string(&tab).unwrap_or_else(|_| "null".into()));
    let built = tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
        .title(tr(vi, "Imunikee Settings", "Cài đặt Imunikee"))
        .inner_size(900.0, 640.0)
        .min_inner_size(720.0, 480.0)
        .center()
        // Shown by `window_ready` once the page has drawn itself in its
        // theme, so it never flashes white.
        .visible(false)
        .initialization_script(&init)
        .build();
    match built {
        Ok(w) => {
            watch_own_window(app, &w);
            show_if_silent(w);
        }
        // Most likely opened twice at once: the other one is coming.
        Err(e) => log::warn!("settings window: {e}"),
    }
}

/// The hook must leave the window alone while it exists.
fn watch_own_window(app: &AppHandle, w: &tauri::WebviewWindow) {
    ignore_own_windows(app);
    let handle = app.clone();
    w.on_window_event(move |e| {
        if let WindowEvent::Destroyed = e {
            ignore_own_windows(&handle);
        }
    });
}

/// Show a window whose page never said it was ready (a script error, say),
/// rather than leave it invisible.
fn show_if_silent(w: tauri::WebviewWindow) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        if matches!(w.is_visible(), Ok(false)) {
            let _ = w.show();
            let _ = w.set_focus();
        }
    });
}

/// A page has drawn itself: show its window and give it the focus.
#[tauri::command]
fn window_ready(window: tauri::WebviewWindow) {
    if matches!(window.is_visible(), Ok(true)) {
        return;
    }
    let _ = window.unminimize();
    let _ = window.show();
    if let Ok(h) = window.hwnd() {
        unikey_win::activate_window(h.0 as isize);
    }
    let _ = window.set_focus();
}

// ---------------------------------------------------------------------------
// The question window: a macro's [?Question]s, asked when it expands.

const ASK_WIDTH: f64 = 420.0;

/// Made when a macro asks, and destroyed once it is answered (see
/// `show_window` for why). The page shows it when it has the questions.
fn build_ask(app: &AppHandle, height: f64) -> Option<tauri::WebviewWindow> {
    let vi = app.state::<AppState>().settings.lock().unwrap().vietnamese_ui();
    let w = tauri::WebviewWindowBuilder::new(app, "ask", tauri::WebviewUrl::App("ask.html".into()))
        .title(tr(vi, "Imunikee — fill in", "Imunikee — điền thông tin"))
        .inner_size(ASK_WIDTH, height)
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .center()
        .build()
        .map_err(|e| log::warn!("question window: {e}"))
        .ok()?;
    watch_own_window(app, &w);
    let handle = app.clone();
    w.on_window_event(move |e| {
        // Closed with its X: cancelled. The window goes as usual.
        if let WindowEvent::CloseRequested { .. } = e {
            answer_macro(&handle, None, false);
        }
    });
    show_if_silent(w.clone());
    Some(w)
}

/// The hook leaves Imunikee's own windows alone (they type Vietnamese
/// themselves, see `ui_key`).
fn ignore_own_windows(app: &AppHandle) {
    let hwnds: Vec<isize> = ["main", "ask", "guide"]
        .iter()
        .filter_map(|l| app.get_webview_window(l))
        .filter_map(|w| w.hwnd().ok())
        .map(|h| h.0 as isize)
        .collect();
    if let Some(svc) = app.state::<AppState>().service.lock().unwrap().as_ref() {
        svc.set_ignored_windows(hwnds);
    }
}

/// The date and time format guide (Vietnamese), in its own window. Async:
/// a window made from a synchronous command never loads on Windows.
#[tauri::command]
async fn open_guide(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("guide") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let w = tauri::WebviewWindowBuilder::new(&app, "guide", tauri::WebviewUrl::App("guide-datetime.html".into()))
        .title("Imunikee — Hướng dẫn định dạng ngày giờ")
        .inner_size(820.0, 720.0)
        .min_inner_size(560.0, 400.0)
        .center()
        .build()
        .map_err(|e| e.to_string())?;
    watch_own_window(&app, &w);
    Ok(())
}

fn show_ask(app: &AppHandle, questions: usize) {
    let height = (96.0 + 62.0 * questions as f64).min(560.0);
    let Some(w) = app.get_webview_window("ask") else {
        // Built off the main thread (see `show_window`); its page asks for
        // the questions and calls `window_ready`.
        let app = app.clone();
        std::thread::spawn(move || build_ask(&app, height));
        return;
    };
    let _ = w.set_size(tauri::LogicalSize::new(ASK_WIDTH, height));
    let _ = w.center();
    let _ = w.show();
    let _ = app.emit_to("ask", "ask", ());
    if let Ok(h) = w.hwnd() {
        unikey_win::activate_window(h.0 as isize);
    }
    let _ = w.set_focus();
}

#[derive(Serialize)]
struct AskView {
    key: String,
    questions: Vec<String>,
}

#[tauri::command]
fn ask_get(app: AppHandle) -> Option<AskView> {
    let asking = app.state::<AppState>().asking.lock().unwrap().clone();
    asking.map(|(q, _)| AskView { key: q.key, questions: q.questions })
}

#[tauri::command]
fn ask_answer(app: AppHandle, answers: Option<std::collections::BTreeMap<String, String>>) {
    answer_macro(&app, answers, true);
}

/// Close the question window (unless it is closing already), give the focus
/// back to the program the macro was typed in, and have the hook type the
/// text there.
fn answer_macro(app: &AppHandle, answers: Option<std::collections::BTreeMap<String, String>>, close: bool) {
    if close {
        if let Some(w) = app.get_webview_window("ask") {
            let _ = w.destroy();
        }
    }
    let Some((question, window)) = app.state::<AppState>().asking.lock().unwrap().take() else { return };
    let app = app.clone();
    std::thread::spawn(move || {
        if !unikey_win::activate_window(window) {
            log::warn!("could not give the focus back to the program; the macro was not typed");
            return;
        }
        if let Some(svc) = app.state::<AppState>().service.lock().unwrap().as_ref() {
            svc.finish_macro(question, answers);
        }
    });
}

fn convert_clipboard_now(app: &AppHandle) -> Result<String, String> {
    let tk = app.state::<AppState>().settings.lock().unwrap().toolkit.clone();
    convert_clipboard_with(tk.from, tk.to, tk.options)
}

fn convert_clipboard_with(from: Charset, to: Charset, opts: ConvertOptions) -> Result<String, String> {
    let text = clipboard::get_text(from.is_legacy_bytes())
        .map_err(|e| e.to_string())?
        .ok_or("The clipboard holds no text.")?;
    let out = convert(&text, from, to, &opts);
    let bytes = to.is_legacy_bytes().then(|| Charset::wire_to_bytes(&out));
    clipboard::set_text(&out, bytes.as_deref()).map_err(|e| e.to_string())?;
    Ok(format!("Converted {} characters: {} → {}.", text.chars().count(), from.name(), to.name()))
}

fn on_hook_event(app: &AppHandle, e: Event) {
    match e {
        Event::ModeChanged(_) | Event::AppModesChanged => {
            // Already applied by the hook; persist and redraw.
            let st = app.state::<AppState>();
            let mut s = st.settings.lock().unwrap().clone();
            if let Some(svc) = st.service.lock().unwrap().as_ref() {
                s.vietnamese = svc.vietnamese();
                s.app_modes = svc.app_modes();
            }
            *st.settings.lock().unwrap() = s.clone();
            let _ = settings::save(&s);
            refresh(app);
        }
        Event::Shortcut(Shortcut::Panel) => show_window(app, None),
        Event::Shortcut(Shortcut::Toolkit) => show_window(app, Some("toolkit")),
        Event::Shortcut(Shortcut::ConvertClipboard) => match convert_clipboard_now(app) {
            Ok(m) => {
                if let Some(tray) = app.tray_by_id("main") {
                    let _ = tray.set_tooltip(Some(format!("Imunikee — {m}")));
                }
            }
            Err(m) => notice(app, format!("Clipboard conversion failed: {m}")),
        },
        Event::Shortcut(Shortcut::CharsetSlot(i)) => {
            update(app, |s| s.hook.engine.charset = s.charset_slots[i as usize % 4]);
        }
        Event::ClipboardFallback(why) => {
            notice(app, format!("Clipboard output unavailable ({why}); the text was typed directly."))
        }
        Event::ClipboardRestoreFailed(why) => notice(app, format!("Your clipboard could not be restored: {why}.")),
        Event::MacroQuestion { question, window } => {
            let n = question.questions.len();
            // A newer question replaces one still open (its abbreviation
            // simply stays as typed).
            *app.state::<AppState>().asking.lock().unwrap() = Some((question, window));
            show_ask(app, n);
        }
        Event::PasteUnsupported(exe) => notice(
            app,
            format!(
                "{} did not accept the paste; the text was typed directly and Imunikee will type directly into it for the rest of this session.",
                if exe.is_empty() { "The active program".to_string() } else { exe }
            ),
        ),
    }
}

fn build_menu(app: &AppHandle, s: &Settings, vietnamese: bool) -> tauri::Result<Menu<tauri::Wry>> {
    let check = |id: &str, text: &str, on: bool| CheckMenuItem::with_id(app, id, text, true, on, None::<&str>);
    let item = |id: &str, text: &str, accel: Option<&str>| MenuItem::with_id(app, id, text, true, accel);
    let sep = || PredefinedMenuItem::separator(app);
    let vi = s.vietnamese_ui();

    let im_items: Vec<CheckMenuItem<_>> = InputMethod::ALL
        .iter()
        .map(|m| check(&format!("im:{}", id_of(m)), m.name(), *m == s.hook.engine.input_method))
        .collect::<Result<_, _>>()?;
    let im_refs: Vec<&dyn tauri::menu::IsMenuItem<_>> = im_items.iter().map(|i| i as _).collect();
    let input_menu = Submenu::with_items(app, tr(vi, "Input method", "Kiểu gõ"), true, &im_refs)?;

    let cs_items: Vec<CheckMenuItem<_>> = Charset::ALL
        .iter()
        .map(|c| check(&format!("cs:{}", id_of(c)), c.name(), *c == s.hook.engine.charset))
        .collect::<Result<_, _>>()?;
    let cs_refs: Vec<&dyn tauri::menu::IsMenuItem<_>> = cs_items.iter().map(|i| i as _).collect();
    let charset_menu = Submenu::with_items(app, tr(vi, "Charset", "Bảng mã"), true, &cs_refs)?;

    let clip = s.hook.output == OutputMode::Clipboard;
    let output_menu = Submenu::with_items(
        app,
        tr(vi, "Output", "Cách xuất chữ"),
        true,
        &[&check("out:direct", tr(vi, "Type directly (recommended)", "Gõ trực tiếp (khuyên dùng)"), !clip)?, &check("out:clipboard", tr(vi, "Paste via clipboard", "Dán qua clipboard"), clip)?],
    )?;

    Menu::with_items(
        app,
        &[
            &check("toggle", tr(vi, "Vietnamese typing", "Gõ tiếng Việt"), vietnamese)?,
            &sep()?,
            &input_menu,
            &charset_menu,
            &output_menu,
            &check("macros", tr(vi, "Enable macros", "Bật gõ tắt"), s.hook.engine.macro_enabled)?,
            &sep()?,
            &item("panel", tr(vi, "Settings…", "Cài đặt…"), Some("Ctrl+Shift+F5"))?,
            &item("toolkit", tr(vi, "Toolkit…", "Công cụ…"), Some("Ctrl+Shift+F6"))?,
            &item("convert", tr(vi, "Convert clipboard", "Chuyển mã clipboard"), Some("Ctrl+Shift+F9"))?,
            &sep()?,
            &item("about", tr(vi, "About Imunikee", "Thông tin về Imunikee"), None)?,
            &item("quit", tr(vi, "Exit", "Thoát"), None)?,
        ],
    )
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "toggle" => {
            let on = !snapshot(app).vietnamese;
            set_mode(app, on);
        }
        "macros" => update(app, |s| s.hook.engine.macro_enabled = !s.hook.engine.macro_enabled),
        "out:direct" => update(app, |s| s.hook.output = OutputMode::Direct),
        "out:clipboard" => update(app, |s| s.hook.output = OutputMode::Clipboard),
        "panel" => show_window(app, None),
        "toolkit" => show_window(app, Some("toolkit")),
        "about" => show_window(app, Some("about")),
        "convert" => on_hook_event(app, Event::Shortcut(Shortcut::ConvertClipboard)),
        "quit" => {
            app.state::<AppState>().service.lock().unwrap().take();
            app.exit(0);
        }
        _ => {
            if let Some(v) = id.strip_prefix("im:") {
                if let Some(m) = InputMethod::ALL.iter().find(|m| id_of(*m) == v) {
                    let m = *m;
                    update(app, |s| s.hook.engine.input_method = m);
                }
            } else if let Some(v) = id.strip_prefix("cs:") {
                if let Some(c) = Charset::ALL.iter().find(|c| id_of(*c) == v) {
                    let c = *c;
                    update(app, |s| s.hook.engine.charset = c);
                }
            }
        }
    }
    // A CheckMenuItem flips itself on click; redraw so it matches the state.
    refresh(app);
}

// ---------------------------------------------------------------------------
// commands for the settings window

#[tauri::command]
fn get_state(app: AppHandle) -> Snapshot {
    snapshot(&app)
}

#[tauri::command]
fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    apply(&app, settings)
}

#[tauri::command]
fn set_vietnamese(app: AppHandle, on: bool) {
    set_mode(&app, on);
}

/// Show the mode indicator once, with the settings in use.
#[tauri::command]
fn preview_indicator(app: AppHandle) {
    if let Some(svc) = app.state::<AppState>().service.lock().unwrap().as_ref() {
        svc.preview_indicator();
    }
}

/// Save the macro library (macros and placeholders) and hand it to the hook.
#[tauri::command]
fn save_macros(app: AppHandle, library: MacroLibrary) -> Result<(), String> {
    let table = MacroTable::from_library(&library);
    let st = app.state::<AppState>();
    if let Some(svc) = st.service.lock().unwrap().as_ref() {
        svc.set_macros(table.clone());
    }
    *st.macros.lock().unwrap() = table.clone();
    let r = settings::save_macros(&table).map_err(|e| format!("Could not save macros: {e}"));
    refresh(&app);
    r
}

#[tauri::command]
async fn import_macros(app: AppHandle) -> Result<Option<MacroLibrary>, String> {
    let Some(path) = app
        .dialog()
        .file()
        .add_filter("Macro library", &["json"])
        .add_filter("UniKey 3.x macro file", &["txt", "ukm"])
        .add_filter("All files", &["*"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    Ok(Some(settings::parse_macro_file(&bytes).to_library()))
}

#[tauri::command]
async fn export_macros(app: AppHandle, library: MacroLibrary) -> Result<bool, String> {
    let Some(path) = app
        .dialog()
        .file()
        .add_filter("Macro library", &["json"])
        .set_file_name("macros.json")
        .blocking_save_file()
    else {
        return Ok(false);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    std::fs::write(path, settings::macro_json(&MacroTable::from_library(&library))).map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
fn convert_text(text: String, from: Charset, to: Charset, options: ConvertOptions) -> String {
    convert(&text, from, to, &options)
}

/// What each text becomes right now with the placeholders `placeholders`
/// (the window shows unsaved edits too).
#[tauri::command]
fn expand_preview(texts: Vec<String>, placeholders: Vec<vnkey::Placeholder>) -> Vec<String> {
    use vnkey::macros::{expand_in, Context, CURSOR};
    let clip = || clipboard::get_text(false).ok().flatten();
    let mut ctx = Context::new(unikey_win::local_time()).with_clipboard(&clip);
    ctx.keep_questions = true;
    texts.iter().map(|t| expand_in(t, &placeholders, &ctx).replace(CURSOR, "‸")).collect()
}

#[tauri::command]
fn convert_clipboard(from: Charset, to: Charset, options: ConvertOptions) -> Result<String, String> {
    convert_clipboard_with(from, to, options)
}

/// Options for typing inside the settings window: the user's input method
/// and rules, always Unicode, never expanding macros.
fn ui_options(s: &Settings) -> vnkey::EngineOptions {
    vnkey::EngineOptions { charset: Charset::Unicode, macro_enabled: false, always_macro: false, ..s.hook.engine.clone() }
}

#[tauri::command]
fn ui_key(app: AppHandle, ch: String, shift: bool) -> Option<vnkey::Edit> {
    let st = app.state::<AppState>();
    let opts = ui_options(&st.settings.lock().unwrap());
    let c = ch.chars().next()?;
    let mut e = st.ui_engine.lock().unwrap();
    if *e.options() != opts {
        e.set_options(opts);
    }
    e.key(vnkey::KeyEvent { ch: c, shift, caps_lock: false })
}

/// Dark or light native title bar for the calling window (`None`: as Windows).
#[tauri::command]
fn set_window_theme(window: tauri::WebviewWindow, dark: Option<bool>) {
    let _ = window.set_theme(dark.map(|d| if d { tauri::Theme::Dark } else { tauri::Theme::Light }));
}

/// Pages the About section links to; nothing else can be opened from the UI.
const LINKS: &[(&str, &str)] = &[
    ("source", "https://github.com/bangpt/imunikee"),
    ("changes", "https://github.com/bangpt/imunikee/commits/main"),
    ("issue", "https://github.com/bangpt/imunikee/issues/new"),
    ("license", "https://github.com/bangpt/imunikee/blob/main/LICENSE"),
    ("unikey", "https://www.unikey.org"),
    ("kitab", "https://github.com/t21dev/kitab"),
];

/// Open one of `LINKS` in the default browser.
#[tauri::command]
fn open_link(which: String) -> Result<(), String> {
    let url = LINKS.iter().find(|(k, _)| *k == which).map(|(_, u)| *u).ok_or("Unknown link.")?;
    std::process::Command::new("explorer").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Show `%APPDATA%\Imunikee` in Explorer.
#[tauri::command]
fn open_data_folder() -> Result<(), String> {
    let dir = settings::dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::process::Command::new("explorer").arg(&dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
fn ui_reset(app: AppHandle) {
    app.state::<AppState>().ui_engine.lock().unwrap().reset();
}

/// Change the mode remembered for one program (`exe`), forget it (`on` is
/// null), or forget every program (`exe` is null).
#[tauri::command]
fn set_app_mode(app: AppHandle, exe: Option<String>, on: Option<bool>) -> Result<(), String> {
    let st = app.state::<AppState>();
    let mut s = st.settings.lock().unwrap().clone();
    let mut modes = match st.service.lock().unwrap().as_ref() {
        Some(svc) => svc.app_modes(),
        None => s.app_modes.clone(),
    };
    match (exe, on) {
        (None, _) => modes.clear(),
        (Some(exe), Some(on)) => {
            modes.insert(exe.to_lowercase(), on);
        }
        (Some(exe), None) => {
            modes.remove(&exe.to_lowercase());
        }
    }
    if let Some(svc) = st.service.lock().unwrap().as_ref() {
        svc.set_app_modes(modes.clone());
    }
    s.app_modes = modes;
    apply(&app, s)
}

#[tauri::command]
fn clear_notices(app: AppHandle) {
    app.state::<AppState>().notices.lock().unwrap().clear();
    refresh(&app);
}

#[tauri::command]
fn close_window(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.destroy();
    }
}

#[tauri::command]
fn quit(app: AppHandle) {
    on_menu(&app, "quit");
}

fn start_service(app: &AppHandle) {
    let st = app.state::<AppState>();
    let s = st.settings.lock().unwrap().clone();
    let macros = st.macros.lock().unwrap().clone();
    // Hook callbacks must return fast: hand events to a dispatcher thread.
    let (tx, rx) = mpsc::channel::<Event>();
    let handle = app.clone();
    std::thread::spawn(move || {
        for e in rx {
            let h = handle.clone();
            let _ = handle.run_on_main_thread(move || on_hook_event(&h, e));
        }
    });
    let tx = Mutex::new(tx);
    let sink: unikey_win::EventSink = std::sync::Arc::new(move |e| {
        let _ = tx.lock().unwrap().send(e);
    });
    match Service::start(s.hook.clone(), macros, s.vietnamese, sink) {
        Ok(svc) => {
            svc.set_app_modes(s.app_modes.clone());
            *st.service.lock().unwrap() = Some(svc);
        }
        Err(e) => {
            *st.start_error.lock().unwrap() = Some(format!("The keyboard hook could not be installed: {e}"));
        }
    }
}

fn main() {
    settings::migrate();
    tauri::Builder::default()
        // Starting Imunikee again opens the window, unless that start comes
        // from Windows' startup list (a second autostart entry, say).
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !args.iter().any(|a| a == "--minimized") {
                show_window(app, None);
            }
        }))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--minimized"])))
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState {
            settings: Mutex::new(settings::load()),
            macros: Mutex::new(settings::load_macros()),
            service: Mutex::new(None),
            notices: Mutex::new(Vec::new()),
            start_error: Mutex::new(None),
            ui_engine: Mutex::new(vnkey::Engine::new(vnkey::EngineOptions::default())),
            asking: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            save_settings,
            set_vietnamese,
            preview_indicator,
            save_macros,
            import_macros,
            export_macros,
            convert_text,
            convert_clipboard,
            expand_preview,
            clear_notices,
            set_app_mode,
            ui_key,
            ui_reset,
            set_window_theme,
            open_link,
            open_data_folder,
            open_guide,
            ask_get,
            ask_answer,
            close_window,
            window_ready,
            quit
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            // Show whether Windows will really start us (the entry can be
            // removed elsewhere, and builds named UniKey used another one).
            if let Ok(on) = handle.autolaunch().is_enabled() {
                let st = handle.state::<AppState>();
                let mut s = st.settings.lock().unwrap();
                if s.autostart != on {
                    s.autostart = on;
                    let _ = settings::save(&s);
                }
            }
            start_service(&handle);
            let s = handle.state::<AppState>().settings.lock().unwrap().clone();
            let menu = build_menu(&handle, &s, s.vietnamese)?;
            TrayIconBuilder::with_id("main")
                .icon(Image::from_bytes(if s.vietnamese { TRAY_V } else { TRAY_E })?)
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| on_menu(app, e.id().as_ref()))
                .on_tray_icon_event(|tray, e| match e {
                    TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => {
                        let app = tray.app_handle();
                        let on = !snapshot(app).vietnamese;
                        set_mode(app, on);
                    }
                    TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => show_window(tray.app_handle(), None),
                    _ => {}
                })
                .build(app)?;
            refresh(&handle);
            let failed = handle.state::<AppState>().start_error.lock().unwrap().is_some();
            // Imunikee starts in the tray: the window opens from the tray,
            // the shortcut, or by starting Imunikee again. Only a failure
            // to start shows it at once.
            if failed {
                show_window(&handle, None);
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running Imunikee")
        .run(|_app, e| {
            // Closing the last window must not end Imunikee: it lives in the
            // tray until Quit (which exits with a code).
            if let tauri::RunEvent::ExitRequested { api, code: None, .. } = e {
                api.prevent_exit();
            }
        });
}
