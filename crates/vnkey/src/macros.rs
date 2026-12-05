//! Macro (abbreviation) library: typing a key followed by a word stop
//! replaces the key with its text, e.g. `vn ` -> `Việt Nam `. Texts may use
//! placeholders (`[CustomerName]`, `[ShortDate]`) filled in at that moment.
//!
//! Stored as JSON (`MacroLibrary`); UniKey 3.x `key:text` files are imported.

use serde::{Deserialize, Serialize};
use crate::datetime::{self, LocalTime};
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;

pub const MAX_KEY_LEN: usize = 15;
pub const MAX_TEXT_LEN: usize = 10_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MacroTable {
    entries: BTreeMap<String, String>,
    placeholders: Vec<Placeholder>,
}

/// The file format: `{"version":1,"macros":[{"key","text"}],"placeholders":[{"name","value"}]}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MacroLibrary {
    pub version: u32,
    pub macros: Vec<MacroEntry>,
    pub placeholders: Vec<Placeholder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroEntry {
    pub key: String,
    pub text: String,
}

impl MacroTable {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Add or replace a macro. Keys and texts are cut to the limits; empty
    /// ones are ignored.
    pub fn insert(&mut self, key: &str, text: &str) -> bool {
        let key: String = key.trim().chars().take(MAX_KEY_LEN).collect();
        // Line breaks are stored as `\n`; output turns them into whatever the
        // target needs (CRLF on the clipboard, Enter when typing).
        let text: String = text.replace("\r\n", "\n").replace('\r', "\n").chars().take(MAX_TEXT_LEN).collect();
        if key.is_empty() || text.is_empty() || key.chars().any(char::is_whitespace) {
            return false;
        }
        self.entries.insert(key, text);
        true
    }

    pub fn remove(&mut self, key: &str) -> bool {
        self.entries.remove(key).is_some()
    }

    pub fn entries(&self) -> Vec<MacroEntry> {
        self.entries.iter().map(|(k, v)| MacroEntry { key: k.clone(), text: v.clone() }).collect()
    }

    pub fn from_entries(entries: &[MacroEntry]) -> Self {
        let mut t = MacroTable::default();
        for e in entries {
            t.insert(&e.key, &e.text);
        }
        t
    }

    pub fn placeholders(&self) -> &[Placeholder] {
        &self.placeholders
    }

    /// Replace the placeholders; ones without a valid name or a value are
    /// dropped, and of two with the same name the later one wins.
    pub fn set_placeholders(&mut self, list: &[Placeholder]) {
        let mut out: Vec<Placeholder> = Vec::new();
        for p in list {
            if !Placeholder::valid_name(&p.name) || p.value.is_empty() {
                continue;
            }
            let p = Placeholder::new(p.name.trim(), &p.value.chars().take(MAX_TEXT_LEN).collect::<String>());
            match out.iter_mut().find(|q| q.name.to_lowercase() == p.name.to_lowercase()) {
                Some(q) => *q = p,
                None => out.push(p),
            }
        }
        self.placeholders = out;
    }

    pub fn from_library(lib: &MacroLibrary) -> Self {
        let mut t = MacroTable::from_entries(&lib.macros);
        t.set_placeholders(&lib.placeholders);
        t
    }

    pub fn to_library(&self) -> MacroLibrary {
        MacroLibrary { version: 1, macros: self.entries(), placeholders: self.placeholders.clone() }
    }

    /// Find a macro and fill in its placeholders for the time `now`.
    pub fn expand(&self, typed: &str, now: &LocalTime) -> Option<String> {
        self.expand_in(typed, &Context::new(*now))
    }

    /// Find a macro and fill it in with `ctx` (clipboard, answers…).
    pub fn expand_in(&self, typed: &str, ctx: &Context) -> Option<String> {
        self.lookup_with(typed, |t| expand_in(t, &self.placeholders, ctx))
    }

    /// Find the expansion for a typed key. An exact match wins; otherwise a
    /// case-insensitive match follows the case the user typed: `VN` ->
    /// `VIỆT NAM`, `Vn` -> `Việt Nam`.
    pub fn lookup(&self, typed: &str) -> Option<String> {
        self.lookup_with(typed, str::to_string)
    }

    /// Like `lookup`, with `fill` applied to the stored text first (to put
    /// in placeholder values), so the typed case applies to them too.
    pub fn lookup_with(&self, typed: &str, fill: impl Fn(&str) -> String) -> Option<String> {
        if let Some(text) = self.entries.get(typed) {
            return Some(fill(text));
        }
        let (_, text) = self.entries.iter().find(|(k, _)| k.to_lowercase() == typed.to_lowercase())?;
        let text = &fill(text);
        let letters: Vec<char> = typed.chars().filter(|c| c.is_alphabetic()).collect();
        if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
            Some(text.to_uppercase())
        } else if letters.first().is_some_and(|c| c.is_uppercase()) {
            let mut chars = text.chars();
            Some(chars.next().map(|f| f.to_uppercase().chain(chars).collect()).unwrap_or_default())
        } else {
            Some(text.clone())
        }
    }

    /// Import UniKey's macro file format: one `key:text` per line (a line
    /// starting with a tab continues the text above, as earlier builds of
    /// this program wrote multi-line texts).
    pub fn parse_unikey(content: &str) -> Self {
        let mut pairs: Vec<(String, String)> = Vec::new();
        for line in content.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if let Some(rest) = line.strip_prefix('\t') {
                if let Some((_, text)) = pairs.last_mut() {
                    text.push('\n');
                    text.push_str(rest);
                }
            } else if let Some((k, v)) = line.split_once(':') {
                pairs.push((k.to_string(), v.to_string()));
            }
        }
        let mut t = MacroTable::default();
        for (k, v) in pairs {
            t.insert(&k, &v);
        }
        t
    }
}

/// A named value that macro texts refer to as `[Name]`, filled in when the
/// macro expands. The value may hold `{Now:format}` (see `datetime::format`)
/// and other placeholders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placeholder {
    pub name: String,
    pub value: String,
}

pub const MAX_PLACEHOLDER_NAME_LEN: usize = 32;

impl Placeholder {
    pub fn new(name: &str, value: &str) -> Self {
        Placeholder { name: name.into(), value: value.into() }
    }

    /// Names are used inside `[...]`, so they cannot hold brackets or braces,
    /// start with `?` (a question) or be a built-in name.
    pub fn valid_name(name: &str) -> bool {
        let n = name.trim();
        !n.is_empty()
            && n.chars().count() <= MAX_PLACEHOLDER_NAME_LEN
            && !n.contains(['[', ']', '{', '}'])
            && !n.starts_with('?')
            && !RESERVED.contains(&n.to_lowercase().as_str())
    }
}

pub fn default_placeholders() -> Vec<Placeholder> {
    vec![
        Placeholder::new("Time", "{Now:HH:mm}"),
        Placeholder::new("ShortDate", "{Now:yyyy-MM-dd}"),
        Placeholder::new("LongDate", "{Now:yyyy-MM-dd HH:mm:ss}"),
        Placeholder::new("Year", "{Now:yyyy}"),
    ]
}

/// Where `[Cursor]` was: the caret goes here after the text is put in.
pub const CURSOR: char = '\u{E000}';

/// What a macro expansion can draw on besides the placeholders.
pub struct Context<'a> {
    pub now: LocalTime,
    /// The clipboard text, read only if `[Clipboard]` is used.
    pub clipboard: &'a dyn Fn() -> Option<String>,
    /// Answers to `[?Question]`, by question (case ignored). `None`: the
    /// questions are collected in `asked` and left empty.
    pub answers: Option<&'a BTreeMap<String, String>>,
    /// Leave `[?Question]` as written when there are no answers (previews).
    pub keep_questions: bool,
    asked: RefCell<Vec<String>>,
    clip: OnceCell<Option<String>>,
}

impl<'a> Context<'a> {
    pub fn new(now: LocalTime) -> Self {
        Context {
            now,
            clipboard: &|| None,
            answers: None,
            keep_questions: false,
            asked: RefCell::new(Vec::new()),
            clip: OnceCell::new(),
        }
    }

    pub fn with_clipboard(mut self, clipboard: &'a dyn Fn() -> Option<String>) -> Self {
        self.clipboard = clipboard;
        self
    }

    pub fn with_answers(mut self, answers: &'a BTreeMap<String, String>) -> Self {
        self.answers = Some(answers);
        self
    }

    /// The `[?Question]`s met so far without an answer, in order, once each.
    pub fn asked(&self) -> Vec<String> {
        self.asked.borrow().clone()
    }

    fn clipboard_text(&self) -> String {
        self.clip
            .get_or_init(|| (self.clipboard)().map(|t| t.replace("\r\n", "\n")))
            .clone()
            .unwrap_or_default()
    }

    fn answer(&self, question: &str) -> Option<String> {
        let q = question.trim();
        if let Some(answers) = self.answers {
            let a = answers.iter().find(|(k, _)| k.trim().to_lowercase() == q.to_lowercase());
            return Some(a.map(|(_, v)| v.replace("\r\n", "\n")).unwrap_or_default());
        }
        if self.keep_questions {
            return None;
        }
        let mut asked = self.asked.borrow_mut();
        if !asked.iter().any(|a| a.to_lowercase() == q.to_lowercase()) {
            asked.push(q.to_string());
        }
        Some(String::new())
    }
}

/// Fill in a macro text: every `[Name]` of a known placeholder (names match
/// without regard to case) becomes its value, and every `{Now:format}` (or
/// bare `{Now}`) the time `now`. Anything else in brackets stays as typed.
pub fn expand(text: &str, placeholders: &[Placeholder], now: &LocalTime) -> String {
    fill(text, placeholders, &Context::new(*now), 0)
}

/// `expand` with the clipboard, answers and `[Cursor]` (see `Context`).
pub fn expand_in(text: &str, placeholders: &[Placeholder], ctx: &Context) -> String {
    fill(text, placeholders, ctx, 0)
}

/// Placeholders may use other placeholders, to this depth (a loop between
/// them stops here instead of running forever).
const MAX_DEPTH: usize = 4;

/// Built-in names, which placeholders cannot take.
const RESERVED: [&str; 2] = ["cursor", "clipboard"];

/// `{Now+1d:format|vi}`: the time (shifted), formatted (in a language).
fn now_token(inner: &str, now: &LocalTime) -> Option<String> {
    let (head, fmt) = inner.split_once(':').unwrap_or((inner, "yyyy-MM-dd HH:mm"));
    let head = head.trim();
    if head.len() < 3 || !head[..3].eq_ignore_ascii_case("now") {
        return None;
    }
    let t = now.shifted_by(&head[3..])?;
    let (fmt, lang) = match fmt.rsplit_once('|') {
        Some((f, l)) if datetime::Lang::parse(l).is_some() => (f, datetime::Lang::parse(l).unwrap()),
        _ => (fmt, datetime::Lang::En),
    };
    Some(datetime::format_in(fmt, &t, lang))
}

fn fill(text: &str, placeholders: &[Placeholder], ctx: &Context, depth: usize) -> String {
    let now = &ctx.now;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find(['[', '{']) {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        let close = if tail.starts_with('[') { ']' } else { '}' };
        let Some(end) = tail.find(close) else {
            rest = tail;
            break;
        };
        let inner = &tail[1..end];
        let name = inner.trim().to_lowercase();
        let replaced = if close == '}' {
            now_token(inner, now)
        } else if name == "cursor" {
            Some(CURSOR.to_string())
        } else if name == "clipboard" {
            Some(ctx.clipboard_text())
        } else if let Some(question) = inner.trim().strip_prefix('?').filter(|q| !q.trim().is_empty()) {
            ctx.answer(question)
        } else {
            placeholders
                .iter()
                .find(|p| p.name.trim().to_lowercase() == name)
                .map(|p| if depth < MAX_DEPTH { fill(&p.value, placeholders, ctx, depth + 1) } else { p.value.clone() })
        };
        match replaced {
            Some(v) => {
                out.push_str(&v);
                rest = &tail[end + 1..];
            }
            None => {
                // Not ours: keep the bracket and look again just after it.
                out.push_str(&tail[..1]);
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: LocalTime = LocalTime { year: 2026, month: 12, day: 5, hour: 9, minute: 7, second: 3, millis: 0, weekday: 6 };

    fn user_placeholders() -> Vec<Placeholder> {
        let mut p = default_placeholders();
        p.push(Placeholder::new("CustomerName", "Andrew Ng."));
        p.push(Placeholder::new("ProjectName", "Moonlight"));
        p
    }

    #[test]
    fn placeholders_are_filled_in() {
        let p = user_placeholders();
        assert_eq!(
            expand("Gửi [CustomerName], dự án [ProjectName] ngày [ShortDate] lúc [Time].", &p, &T),
            "Gửi Andrew Ng., dự án Moonlight ngày 2026-12-05 lúc 09:07."
        );
        assert_eq!(expand("[LongDate] / [Year]", &p, &T), "2026-12-05 09:07:03 / 2026");
        // Names ignore case; unknown names, lone brackets and braces stay.
        assert_eq!(expand("[customername] [Nope] [x {y} a[b", &p, &T), "Andrew Ng. [Nope] [x {y} a[b");
        // The time can also be used directly, and placeholders can nest.
        assert_eq!(expand("{Now:dd/MM} {Now}", &p, &T), "05/12 2026-12-05 09:07");
        let mut p = p;
        p.push(Placeholder::new("Sig", "[CustomerName] – [Year]"));
        p.push(Placeholder::new("Loop", "<[Loop]>"));
        assert_eq!(expand("[Sig]", &p, &T), "Andrew Ng. – 2026");
        assert!(expand("[Loop]", &p, &T).starts_with("<<<<"));
    }

    #[test]
    fn built_ins_and_dates() {
        let p = user_placeholders();
        let clip = || Some("Dòng 1\r\nDòng 2".to_string());
        let ctx = Context::new(T).with_clipboard(&clip);
        assert_eq!(expand_in("Xin chào [Cursor]!", &p, &ctx), "Xin chào \u{E000}!");
        assert_eq!(expand_in("<[CLIPBOARD]>", &p, &ctx), "<Dòng 1\nDòng 2>");
        assert_eq!(expand_in("{Now+1d:dddd|vi} / {Now:dddd} / {Now-1M:MMM yyyy|en}", &p, &ctx), "Chủ Nhật / Saturday / Nov 2026");
        // A bad shift or language is not ours: left as typed.
        assert_eq!(expand_in("{Now+1q:dd} {Now:dd|xx}", &p, &ctx), "{Now+1q:dd} 05|xx");
        // No clipboard reader: empty.
        assert_eq!(expand_in("[Clipboard]", &p, &Context::new(T)), "");
    }

    #[test]
    fn questions() {
        let mut p = user_placeholders();
        p.push(Placeholder::new("Greeting", "Kính gửi [?Tên khách]"));
        let text = "[Greeting], về [?Việc] ([?tên KHÁCH])";
        // Without answers the questions are collected once each.
        let ctx = Context::new(T);
        assert_eq!(expand_in(text, &p, &ctx), "Kính gửi , về  ()");
        assert_eq!(ctx.asked(), ["Tên khách", "Việc"]);
        // With answers they are filled in (case ignored); missing ones empty.
        let answers = BTreeMap::from([("tên khách".to_string(), "Anh Nam".to_string())]);
        let ctx = Context::new(T).with_answers(&answers);
        assert_eq!(expand_in(text, &p, &ctx), "Kính gửi Anh Nam, về  (Anh Nam)");
        assert!(ctx.asked().is_empty());
        // Previews show them as written.
        let mut ctx = Context::new(T);
        ctx.keep_questions = true;
        assert_eq!(expand_in("[?Việc]", &p, &ctx), "[?Việc]");
    }

    #[test]
    fn placeholder_names() {
        assert!(!Placeholder::valid_name("Cursor"));
        assert!(!Placeholder::valid_name("clipboard"));
        assert!(!Placeholder::valid_name("?Hỏi"));
        assert!(Placeholder::valid_name("CustomerName"));
        assert!(Placeholder::valid_name("Tên khách"));
        assert!(!Placeholder::valid_name(" "));
        assert!(!Placeholder::valid_name("a]b"));
        assert!(!Placeholder::valid_name(&"x".repeat(33)));
    }

    #[test]
    fn typed_case_applies_to_filled_text() {
        let mut t = MacroTable::default();
        t.insert("kh", "khách hàng [CustomerName]");
        let p = user_placeholders();
        let f = |s: &str| expand(s, &p, &T);
        assert_eq!(t.lookup_with("kh", f).unwrap(), "khách hàng Andrew Ng.");
        assert_eq!(t.lookup_with("KH", f).unwrap(), "KHÁCH HÀNG ANDREW NG.");
    }

    #[test]
    fn unikey_files_import() {
        let t = MacroTable::parse_unikey("vn:Việt Nam\r\nhcm:Hồ Chí Minh\nbad line\nurl:http://a.b");
        assert_eq!(t.len(), 3);
        assert_eq!(t.lookup("url").as_deref(), Some("http://a.b"));
        // Multi-line texts as earlier builds wrote them.
        let t = MacroTable::parse_unikey("addr:\n\t12 Lê Lợi\n\tHà Nội\nx:y");
        assert_eq!(t.lookup("addr").unwrap(), "\n12 Lê Lợi\nHà Nội");
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn library_round_trip() {
        let mut t = MacroTable::default();
        t.insert("sig", "Thân mến,\r\n\n[CustomerName]\n");
        t.insert("vn", "Việt Nam");
        t.set_placeholders(&user_placeholders());
        assert_eq!(t.lookup("sig").unwrap(), "Thân mến,\n\n[CustomerName]\n");
        let json = serde_json::to_string(&t.to_library()).unwrap();
        assert!(json.starts_with(r#"{"version":1,"macros":[{"key":"sig","text":"Thân mến,\n\n[CustomerName]\n"}"#), "{json}");
        let back: MacroLibrary = serde_json::from_str(&json).unwrap();
        assert_eq!(MacroTable::from_library(&back), t);
        assert_eq!(t.expand("sig", &T).unwrap(), "Thân mến,\n\nAndrew Ng.\n");
        // Missing parts are fine; bad or duplicate placeholders are dropped.
        let lib: MacroLibrary = serde_json::from_str(
            r#"{"placeholders":[{"name":"A","value":"1"},{"name":"[x]","value":"2"},{"name":"a","value":"3"},{"name":"B","value":""}]}"#,
        )
        .unwrap();
        assert_eq!(MacroTable::from_library(&lib).placeholders(), &[Placeholder::new("a", "3")]);
    }

    #[test]
    fn case_follows_typing() {
        let mut t = MacroTable::default();
        t.insert("hcm", "thành phố Hồ Chí Minh");
        assert_eq!(t.lookup("Hcm").unwrap(), "Thành phố Hồ Chí Minh");
        assert_eq!(t.lookup("HCM").unwrap(), "THÀNH PHỐ HỒ CHÍ MINH");
        assert_eq!(t.lookup("hc"), None);
    }
}
