//! Persistent settings (`%APPDATA%\Imunikee\settings.json`) and the macro
//! file (`macros.json`: macros and their placeholders).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use unikey_win::HookConfig;
use vnkey::{Charset, ConvertOptions, MacroLibrary, MacroTable};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Toolkit {
    pub from: Charset,
    pub to: Charset,
    pub options: ConvertOptions,
}

impl Default for Toolkit {
    fn default() -> Self {
        Toolkit { from: Charset::Tcvn3, to: Charset::Unicode, options: ConvertOptions::default() }
    }
}

/// How Imunikee's windows look (the themes themselves live in `ui/theme.js`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Appearance {
    /// A theme id, or `system` to follow Windows' light or dark mode.
    pub theme: String,
    /// An accent preset id; empty for the theme's own accent.
    pub accent: String,
    /// `dense`, `compact` or `standard`.
    pub density: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance { theme: "system".into(), accent: String::new(), density: "compact".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub hook: HookConfig,
    pub vietnamese: bool,
    /// Charsets selected by Ctrl+Shift+F1..F4.
    pub charset_slots: [Charset; 4],
    pub autostart: bool,
    pub show_on_start: bool,
    pub notify_clipboard: bool,
    pub toolkit: Toolkit,
    /// Vietnamese (true) or English remembered for each program.
    pub app_modes: BTreeMap<String, bool>,
    pub appearance: Appearance,
    /// Language of Imunikee's windows and tray menu: `en`, `vi`, or empty
    /// to follow Windows' display language.
    pub language: String,
}

impl Settings {
    /// Imunikee's own windows and menus are shown in Vietnamese.
    pub fn vietnamese_ui(&self) -> bool {
        match self.language.as_str() {
            "vi" => true,
            "en" => false,
            _ => unikey_win::windows_in_vietnamese(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hook: HookConfig::default(),
            vietnamese: true,
            charset_slots: [Charset::Unicode, Charset::Tcvn3, Charset::VniWin, Charset::Viqr],
            autostart: false,
            show_on_start: true,
            notify_clipboard: true,
            toolkit: Toolkit::default(),
            app_modes: BTreeMap::new(),
            appearance: Appearance::default(),
            language: String::new(),
        }
    }
}

fn appdata() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn dir() -> PathBuf {
    appdata().join("Imunikee")
}

/// Earlier builds were named UniKey and kept their files in
/// `%APPDATA%\UniKey`: copy them over once (the old folder is left alone).
pub fn migrate() {
    let (old, new) = (appdata().join("UniKey"), dir());
    if new.exists() || !old.join("settings.json").exists() {
        return;
    }
    if std::fs::create_dir_all(&new).is_err() {
        return;
    }
    for name in ["settings.json", "macros.json", "macros.txt"] {
        let from = old.join(name);
        if from.exists() {
            if let Err(e) = std::fs::copy(&from, new.join(name)) {
                log::warn!("could not copy {}: {e}", from.display());
            }
        }
    }
}

fn write_atomic(path: &PathBuf, data: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, path)
}

pub fn load() -> Settings {
    match std::fs::read(dir().join("settings.json")) {
        Ok(bytes) => serde_json::from_slice(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes)).unwrap_or_else(|e| {
            log::warn!("settings.json is invalid ({e}); using defaults");
            Settings::default()
        }),
        Err(_) => Settings::default(),
    }
}

pub fn save(s: &Settings) -> std::io::Result<()> {
    write_atomic(&dir().join("settings.json"), &serde_json::to_vec_pretty(s).unwrap())
}

/// Read a macro file: our JSON library, or a UniKey 3.x `key:text` list
/// (whose text is TCVN3 bytes when it is not UTF-8).
pub fn parse_macro_file(bytes: &[u8]) -> MacroTable {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(lib) = serde_json::from_slice::<MacroLibrary>(bytes) {
        return MacroTable::from_library(&lib);
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => Charset::Tcvn3.decode(&Charset::wire_from_bytes(bytes)),
    };
    MacroTable::parse_unikey(&text)
}

pub fn macro_json(m: &MacroTable) -> Vec<u8> {
    serde_json::to_vec_pretty(&m.to_library()).unwrap()
}

/// `macros.json`. The first time, the macros of earlier builds
/// (`macros.txt`) are carried over, and the date placeholders are added.
pub fn load_macros() -> MacroTable {
    let json = dir().join("macros.json");
    if let Ok(bytes) = std::fs::read(&json) {
        return parse_macro_file(&bytes);
    }
    let mut table = std::fs::read(dir().join("macros.txt")).map(|b| parse_macro_file(&b)).unwrap_or_default();
    table.set_placeholders(&vnkey::macros::default_placeholders());
    if let Err(e) = save_macros(&table) {
        log::warn!("could not write macros.json: {e}");
    }
    table
}

pub fn save_macros(m: &MacroTable) -> std::io::Result<()> {
    write_atomic(&dir().join("macros.json"), &macro_json(m))
}
