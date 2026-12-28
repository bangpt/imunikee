# Imunikee (Rust + Tauri)

Imunikee is a rewrite of UniKey 3.62 (Phạm Kim Long) in Rust, with a Tauri settings window
and tray icon. Windows only.

```
crates/vnkey       engine, 16 charsets, macros, charset conversion (no OS code, unit-tested)
crates/unikey-win  keyboard hook, Unicode output, clipboard-safe paste
app/src-tauri      the application: tray icon, settings, shortcuts
app/ui             settings window (plain HTML/CSS/JS, no build step)
tools/             generators for the charset tables and the icons
```

## Build

```
cargo test --workspace
cargo build --release -p imunikee      # target/release/imunikee.exe (see CARGO_TARGET_DIR)
```

Installers (MSI/NSIS) need the Tauri CLI: `cargo install tauri-cli`, then
`cargo tauri build` in `app/src-tauri`.

The charset tables are generated from the original sources:
`python tools/gen_tables.py ../Uk362/vnconv/data.cpp crates/vnkey/src/tables.rs`.
Icons: `python tools/gen_icons.py app/src-tauri/icons`.

## What changed from 3.62

* **No DLL injection.** One low-level keyboard hook (`WH_KEYBOARD_LL`) runs
  inside Imunikee. Text is typed as Unicode with `SendInput`, which works in
  console windows, UWP and browser apps alike.
* **Exact edits in every charset.** The engine works in Unicode and computes
  each edit by comparing the encoded text before and after a key, so
  backspace counts are right for multi-byte charsets (VNI, VIQR, NCR…).
* **Browser address bars.** They complete what you type with a selected
  suggestion (`o[penai.com]`), and a Backspace would delete only that,
  leaving `oô` for `oo`. In browsers each edit that deletes text first types
  a placeholder (U+202F) over the suggestion and deletes it with the rest.
  A held Shift is released meanwhile (Shift+Backspace means something else
  in Firefox's address bar).
  Known limit: in Chromium browsers, a page field that is already at its
  `maxlength` refuses the placeholder and loses one character too many.
* **Per-program rules.** Switch Imunikee off, or choose direct or clipboard
  output, per executable.
* **Per-program mode.** Vietnamese/English is remembered for each program
  and comes back when that program is brought to the front (a
  `EVENT_SYSTEM_FOREGROUND` WinEvent hook on the hook thread). Switching from
  the tray or the settings window applies to the program last in front.
* **Elevated programs** are detected and left alone: Windows silently drops
  input sent from a normal program to an administrator one, which used to
  eat keys. Run Imunikee as administrator to type in them.
* **Another Vietnamese input method running** (UniKeyNT, EVKey, OpenKey…) is
  reported in the settings window; two input methods garble each other.
* Settings live in `%APPDATA%\Imunikee\settings.json` (copied once from
  `%APPDATA%\UniKey`, where builds named UniKey kept them).
* **Macro library** (`%APPDATA%\Imunikee\macros.json`): macros and dynamic
  placeholders together, so an exported library keeps working elsewhere.
  ```json
  { "version": 1,
    "macros": [{ "key": "kg", "text": "Kính gửi [CustomerName],\n[ShortDate]" }],
    "placeholders": [{ "name": "ShortDate", "value": "{Now:yyyy-MM-dd}" }] }
  ```
  `[Name]` is filled in when the macro expands (names ignore case; unknown
  ones stay as typed; placeholders may use other placeholders).
  `{Now:format}` takes .NET date codes (`yyyy MM dd HH mm ss tt ddd MMMM`…).
  Shifts go after `Now` (`{Now+1d:dd/MM}`, `{Now-2h+30m:HH:mm}`; units
  `y M w d h m`), and `|vi` gives Vietnamese day and month names
  (`{Now:dddd, dd/MM/yyyy|vi}` → "Thứ Bảy, 05/12/2026"; `|en` is the default).
  Built-ins: `[Cursor]` puts the caret there after the expansion,
  `[Clipboard]` inserts the clipboard text, and `[?Question]` asks for a
  value in a small window before typing (each question is asked once, even
  if it is used several times; Esc types just the trigger key). The typed case
  of the key applies to the whole result, answers included.
  Texts may span lines; they are pasted with CRLF line breaks (or typed with
  Enter where a program has a "Type directly" rule). UniKey 3.x `key:text`
  files (UTF-8 or TCVN3) still import, and the old `macros.txt` is converted
  on first start.
* **Interface language:** English or Tiếng Việt (General › Language; Auto
  follows Windows). The pages hold both texts side by side
  (`<span lang="en">…</span><span lang="vi">…</span>`, script text through
  `t()` in `app/ui/i18n.js`); the tray menu uses `tr()` in `main.rs`.
* **Themes** (Appearance): System, Light, Paper, Sand, Linen, Dark, Gray,
  Nord, Noctua, Vampire, Ink, with accent presets and three densities
  (`app/ui/theme.js`, after Kitab's design). The Tiếng Việt / English switch
  keeps UniKey's red and blue in every theme.
* **Mode indicator** (General › Mode indicator,
  `crates/unikey-win/src/indicator.rs`, on its own thread):
  * a red V or blue E flashes at the text cursor, in the middle of the window
    or of the screen, then fades (a layered, click-through window that never
    takes the focus). Programs without a system caret, which includes most
    browsers, get it in the middle of the window;
  * optionally, a coloured edge along the window being typed in: red in
    Vietnamese mode, and blue in English if you choose Both. It follows the
    window through WinEvent hooks and is left out for the desktop, the
    taskbar, full-screen programs and programs Imunikee does not type in;
  * optionally, a short chime, rising for Vietnamese and falling for English
    (a WAV generated in memory, played with `PlaySoundW`).
  Each part can be set up there, and "Try it" shows the result. Automatic
  switches (per-program modes) can flash too, or stay quiet.
* **Date and time guide** (`app/ui/guide-datetime.html`, Vietnamese): opened
  from Macros and About; every example is worked out live by the formatter.
* **Windows only while they are open.** The settings, question and guide
  windows are made when they open and destroyed when they close (built
  off the main thread, shown by the page's `window_ready` once drawn).
  WebView2 runs as about six processes, and they all exit with the last
  window, so Imunikee in the tray is just `imunikee.exe`.
* Keys typed in Imunikee's own windows never reach the keyboard hook
  (WebView2 takes them), so those pages run the engine and the switch key
  themselves (`app/ui/typing.js`).
* The settings window's assets are embedded at compile time, and Cargo does
  not notice changes to `app/ui` alone: `touch app/src-tauri/src/main.rs`
  before building after editing only the UI.

## Clipboard output

Direct output is the default. It uses the clipboard only for macros and, in
Windows 11's Notepad, for edits that insert two or more characters: Notepad
reads injected characters late and gets the last one twice ("yy" for "ấy"). A
"Type directly" rule for `notepad.exe` turns that off. Clipboard
output exists for programs that mishandle injected Unicode and for legacy
charsets. It now works like this (`crates/unikey-win/src/paste.rs`):

1. **Lossless snapshot.** Every clipboard format is copied eagerly as bytes
   (enhanced metafiles as metafile bits; `CF_BITMAP` as `CF_DIB`), once per
   typing burst. Snapshots over 64 MiB, or ones that cannot be read, fall
   back to direct output rather than risk losing data.
2. **Delayed rendering.** Our text is announced, not placed: Windows asks for
   it (`WM_RENDERFORMAT`) at the moment the target reads it. So Imunikee knows
   when the paste happened (no guessing with timers) and, if the target
   never read it, knows nothing was pasted and types the text directly.
3. **Kept out of history.** The temporary text carries
   `ExcludeClipboardContentFromMonitorProcessing`,
   `CanIncludeInClipboardHistory=0` and `CanUploadToCloudClipboard=0`, so it
   does not show up in Win+V history, cloud clipboard or clipboard managers.
4. **Order preserved.** While a paste is in flight, every key is held back
   and replayed in order afterwards, modifiers included, so nothing can land
   in the middle of the paste chord. Mode switching (Ctrl+Shift, Alt+Z) is
   decided on the raw keys and is never delayed or lost.
5. **Modifiers.** A held Shift or Ctrl is released around the paste chord
   and pressed again afterwards. The hook decides each of these events
   against the modifier state the target has at that point in the input
   stream, so a real key release that overtakes us cannot leave a key stuck.
6. **Restore.** When the burst ends the snapshot goes back, only if the
   clipboard still holds our text (`GetClipboardOwner`). If you copied
   something in the meantime, your copy is kept. A clipboard locked by
   another program is retried for a few seconds. A held-back Ctrl+V,
   Shift+Insert or mouse click restores first, so it sees your clipboard.
7. **Failures are reported** in the settings window (Output & clipboard). A
   program that ignores the paste three times in a row gets direct output
   for the rest of the session.

The earlier C++ attempt (`Uk362`) snapshotted with `OleGetClipboard`. For
clipboards not set through OLE, the returned data object reads the *live*
clipboard lazily, so after UniKey 3.62 put its own text there, "restoring" it put
back UniKey's text. It also restored on a 2-second timer or the Ctrl+V
key-up, too early for programs that read the clipboard asynchronously.

### End-to-end test

`cargo run -p unikey-win --example paste_e2e` opens a test window and types
into it through the real hook in clipboard mode. It checks burst typing, a
mode switch during a paste, Shift held across a paste, copying during a
burst, and byte-exact restore of text, HTML and a private format. Your
clipboard is saved and put back. Close other input methods (and keyboard
remappers) first, and do not type while it runs. `UNIKEY_TRACE=1` prints a
hook/worker trace on failure.

## Not carried over

* RTF clipboard conversion: the original `rtfio` library is closed source.
* The "X UTF-8" charset.
* Windows 9x/ANSI-window code paths.
