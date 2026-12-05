//! The Vietnamese composition engine (port of UniKey 3.62's `VietKey`).
//!
//! The engine keeps the recently typed characters as *cells* (a base letter
//! plus a diacritic mark and a tone). Each keystroke may change cells anywhere
//! in the current word; the resulting [`Edit`] is the minimal change to the
//! target document, computed by diffing the encoded text before and after.
//! That makes backspace counts exact for every output charset, including the
//! multi-unit ones (VNI, VIQR, NCR, composite Unicode...).

use crate::charset::{char_at, Charset};
use crate::datetime::{self, LocalTime};
use crate::macros::{Context, MacroTable, CURSOR};
use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

/// Cells kept for editing. When full, the oldest half is dropped.
const BUF_SIZE: usize = 40;
const BUF_KEEP: usize = 20;
/// How far back a modifier key (aa, w, 6, ...) may reach with free marking.
const MAX_MODIFY_LENGTH: usize = 6;
/// Consonants allowed after the vowel that receives a tone (ng, nh, ch).
const MAX_AFTER_VOWEL: usize = 2;
const MAX_VOWEL_SEQUENCE: usize = 3;
const MAX_MACRO_KEY_LEN: usize = 15;

/// Characters that end a word for macro expansion.
const WORD_STOPS: &str = ",;:.\"'!? <>=+-*/\\_~`@#$%^&(){}[]";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputMethod {
    Telex,
    Vni,
    Viqr,
    ViqrStar,
}

impl InputMethod {
    pub const ALL: [InputMethod; 4] =
        [InputMethod::Telex, InputMethod::Vni, InputMethod::Viqr, InputMethod::ViqrStar];

    pub fn name(self) -> &'static str {
        match self {
            InputMethod::Telex => "Telex",
            InputMethod::Vni => "VNI",
            InputMethod::Viqr => "VIQR",
            InputMethod::ViqrStar => "VIQR*",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EngineOptions {
    pub input_method: InputMethod,
    pub charset: Charset,
    /// Allow modifier keys (aa, dd, w...) to reach back over several letters
    /// ("Cho phép gõ tự do"). With it off they apply only to the last letter.
    pub free_marking: bool,
    /// Only accept a tone key typed directly after the vowel it marks.
    pub tone_next_to_vowel: bool,
    /// Put tones on the second vowel of oa, oe, uy (hoà, khoẻ, thuý).
    pub modern_style: bool,
    pub macro_enabled: bool,
    /// Expand macros even when Vietnamese mode is off.
    pub always_macro: bool,
    /// Telex: `[` `]` `{` `}` type ơ ư Ơ Ư.
    pub telex_brackets: bool,
}

impl Default for EngineOptions {
    fn default() -> Self {
        EngineOptions {
            input_method: InputMethod::Telex,
            charset: Charset::Unicode,
            free_marking: false,
            tone_next_to_vowel: false,
            modern_style: false,
            macro_enabled: false,
            always_macro: false,
            telex_brackets: true,
        }
    }
}

/// A typed character, as produced by the keyboard layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub ch: char,
    pub shift: bool,
    pub caps_lock: bool,
}

impl KeyEvent {
    pub fn new(ch: char) -> Self {
        KeyEvent { ch, shift: ch.is_ascii_uppercase(), caps_lock: false }
    }
}

pub const BACKSPACE: char = '\u{8}';
pub const ENTER: char = '\r';

/// What to do to the focused document instead of letting the key through.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Edit {
    /// Characters to delete before the caret.
    pub backspaces: usize,
    /// Wire text to type.
    pub insert: String,
    /// Send the original key again after `insert` (e.g. Enter after a macro).
    pub replay_key: bool,
    /// The edit expands a macro: a whole replacement text, better pasted
    /// than typed key by key.
    pub macro_expansion: bool,
    /// Move the caret this many characters left afterwards (`[Cursor]`).
    pub caret_left: usize,
    /// The macro asks questions (`[?Question]`): nothing is typed yet. The
    /// caller asks the user, then calls `Engine::finish_macro`.
    pub ask: Option<MacroQuestion>,
}

/// A macro waiting for answers to its `[?Question]`s.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroQuestion {
    /// The abbreviation as typed (its case shapes the text).
    pub key: String,
    pub questions: Vec<String>,
    /// Characters to delete: the abbreviation.
    pub backspaces: usize,
    /// The key that ended the abbreviation (space, punctuation, Enter).
    pub trigger: char,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    None,
    /// â ê ô
    Hat,
    /// ă
    Breve,
    /// ơ ư
    Horn,
    /// đ
    Bar,
}

/// Start of each vowel's group in the shared tables. A group lists
/// [no tone, sắc, huyền, hỏi, ngã, nặng], each as (upper, lower).
fn vowel_group(base: char, mark: Mark) -> Option<usize> {
    Some(match (base, mark) {
        ('a', Mark::None) => 0,
        ('a', Mark::Hat) => 12,
        ('a', Mark::Breve) => 24,
        ('e', Mark::None) => 44,
        ('e', Mark::Hat) => 56,
        ('i', Mark::None) => 74,
        ('o', Mark::None) => 96,
        ('o', Mark::Hat) => 108,
        ('o', Mark::Horn) => 120,
        ('u', Mark::None) => 142,
        ('u', Mark::Horn) => 154,
        ('y', Mark::None) => 172,
        _ => return None,
    })
}

/// Build a character from a lowercase base letter, mark, tone (0-5) and case.
pub fn compose_char(base: char, mark: Mark, tone: u8, upper: bool) -> char {
    if let Some(g) = vowel_group(base, mark) {
        return char_at(g + tone as usize * 2 + if upper { 0 } else { 1 });
    }
    if base == 'd' && mark == Mark::Bar {
        return if upper { 'Đ' } else { 'đ' };
    }
    if upper {
        base.to_ascii_uppercase()
    } else {
        base
    }
}

/// Inverse of [`compose_char`] for Vietnamese vowels and ASCII letters.
pub fn decompose_char(c: char) -> Option<(char, Mark, u8, bool)> {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    static MAP: OnceLock<HashMap<char, (char, Mark, u8, bool)>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        let mut m = HashMap::new();
        let marks = [Mark::None, Mark::Hat, Mark::Breve, Mark::Horn];
        for base in "aeiouy".chars() {
            for mark in marks {
                if vowel_group(base, mark).is_none() {
                    continue;
                }
                for tone in 0..6 {
                    for upper in [false, true] {
                        m.insert(compose_char(base, mark, tone, upper), (base, mark, tone, upper));
                    }
                }
            }
        }
        m
    });
    if let Some(&d) = map.get(&c) {
        return Some(d);
    }
    c.is_ascii_alphabetic().then(|| (c.to_ascii_lowercase(), Mark::None, 0, c.is_ascii_uppercase()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    /// Lowercase for ASCII letters; any other character as typed.
    base: char,
    mark: Mark,
    tone: u8,
    upper: bool,
}

impl Cell {
    fn raw(c: char) -> Cell {
        Cell { base: c.to_ascii_lowercase(), mark: Mark::None, tone: 0, upper: c.is_ascii_uppercase() }
    }
    fn render(self) -> char {
        compose_char(self.base, self.mark, self.tone, self.upper)
    }
    fn is_letter(self) -> bool {
        self.base.is_ascii_lowercase()
    }
    fn is_vowel(self) -> bool {
        matches!(self.base, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
    }
    /// A vowel with neither diacritic nor tone.
    fn is_plain_vowel(self) -> bool {
        self.is_vowel() && self.mark == Mark::None && self.tone == 0
    }
    /// Characters a tone or mark cannot reach across: non-letters and
    /// consonants that never end a Vietnamese syllable.
    fn is_stop(self) -> bool {
        if self.is_letter() {
            self.mark == Mark::None && "bdfjklqrsvwxz".contains(self.base)
        } else {
            true
        }
    }
    fn is_word_stop(self) -> bool {
        WORD_STOPS.contains(self.base)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Tone key: 1-5, or 0 to remove the tone.
    Tone(u8),
    /// Telex aa ee oo dd: double the same letter.
    Double,
    /// Telex w: breve on a, horn on o/u; standalone ư.
    TelexW,
    /// VNI/VIQR modifier keys.
    Modifier(Mark),
    /// Telex [ ] { }.
    Shortcut,
    /// VIQR backslash: type the next key literally.
    Escape,
    Other,
}

pub struct Engine {
    opts: EngineOptions,
    enabled: bool,
    macros: MacroTable,
    cells: Vec<Cell>,
    last_w_converted: bool,
    last_escape: bool,
    /// Set after undoing a modifier (e.g. "aaa"): the rest of the word is raw.
    temp_off: bool,
    /// Local time for `{Now:...}` in placeholders.
    clock: fn() -> LocalTime,
    /// Clipboard text for `[Clipboard]`.
    clipboard: fn() -> Option<String>,
}

impl Engine {
    pub fn new(opts: EngineOptions) -> Self {
        Engine {
            opts,
            enabled: true,
            macros: MacroTable::default(),
            cells: Vec::with_capacity(BUF_SIZE),
            last_w_converted: false,
            last_escape: false,
            temp_off: false,
            clock: datetime::utc_now,
            clipboard: || None,
        }
    }

    /// Where `{Now}` gets the time (the OS layer supplies local time).
    pub fn set_clock(&mut self, clock: fn() -> LocalTime) {
        self.clock = clock;
    }

    /// Where `[Clipboard]` gets its text (the OS layer supplies it).
    pub fn set_clipboard(&mut self, clipboard: fn() -> Option<String>) {
        self.clipboard = clipboard;
    }

    /// Complete a macro that asked questions. With `answers` `None` (the
    /// user cancelled) only the key that ended the abbreviation is typed, as
    /// if there were no macro.
    pub fn finish_macro(&mut self, q: &MacroQuestion, answers: Option<&BTreeMap<String, String>>) -> Edit {
        self.reset();
        let plain = || Edit {
            insert: if q.trigger == ENTER { String::new() } else { self.opts.charset.encode(&q.trigger.to_string()) },
            replay_key: q.trigger == ENTER,
            ..Edit::default()
        };
        let Some(answers) = answers else { return plain() };
        let clipboard = self.clipboard;
        let read = move || clipboard();
        let ctx = Context::new((self.clock)()).with_clipboard(&read).with_answers(answers);
        match self.macros.expand_in(&q.key, &ctx) {
            Some(text) => self.macro_edit(&text, q.backspaces, q.trigger),
            None => plain(),
        }
    }

    /// The edit for an expanded macro text: delete the abbreviation, put in
    /// the text and the key that ended it, or, with `[Cursor]`, put the
    /// caret there instead (the ending key only triggered the macro).
    fn macro_edit(&self, text: &str, backspaces: usize, trigger: char) -> Edit {
        let cs = self.opts.charset;
        match text.find(CURSOR) {
            Some(at) => {
                let after = text[at..].replace(CURSOR, "");
                let before = text[..at].to_string();
                let after_wire = cs.encode(&after);
                Edit {
                    backspaces,
                    insert: cs.encode(&before) + &after_wire,
                    caret_left: after_wire.chars().count(),
                    macro_expansion: true,
                    ..Edit::default()
                }
            }
            None => {
                let replay_key = trigger == ENTER;
                let mut insert = cs.encode(text);
                if !replay_key {
                    insert.push(trigger);
                }
                Edit { backspaces, insert, replay_key, macro_expansion: true, ..Edit::default() }
            }
        }
    }

    pub fn options(&self) -> &EngineOptions {
        &self.opts
    }

    pub fn set_options(&mut self, opts: EngineOptions) {
        self.opts = opts;
        self.reset();
    }

    pub fn set_macros(&mut self, macros: MacroTable) {
        self.macros = macros;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        self.reset();
    }

    /// Forget the current word (caret moved, window changed, mouse click...).
    pub fn reset(&mut self) {
        self.cells.clear();
        self.last_w_converted = false;
        self.last_escape = false;
        self.temp_off = false;
    }

    /// Whether keystrokes are currently processed at all.
    pub fn is_active(&self) -> bool {
        self.enabled || (self.opts.macro_enabled && self.opts.always_macro)
    }

    /// Process one typed character. `None` means the key should reach the
    /// application unchanged; the engine has already accounted for it.
    pub fn key(&mut self, ev: KeyEvent) -> Option<Edit> {
        if !self.is_active() {
            return None;
        }
        let c = ev.ch;
        if c == BACKSPACE {
            return self.backspace();
        }
        if c == ENTER {
            let edit = self.try_macro(ev);
            self.reset();
            return edit;
        }
        if !(' '..='~').contains(&c) || c == '|' {
            // Separators outside the Vietnamese keyboard clear the word.
            self.reset();
            return None;
        }
        if self.cells.len() >= BUF_SIZE {
            self.cells.drain(..BUF_SIZE - BUF_KEEP);
        }
        let before = self.wire();
        if WORD_STOPS.contains(c) {
            if let Some(edit) = self.try_macro(ev) {
                return Some(edit);
            }
        }
        if self.enabled {
            self.process(ev);
        } else {
            self.cells.push(Cell::raw(c));
        }
        let after = self.wire();
        let edit = diff(&before, &after);
        let native = edit.backspaces == 0 && edit.insert.len() == 1 && edit.insert.starts_with(c);
        (!native).then_some(edit)
    }

    fn wire(&self) -> String {
        let text: String = self.cells.iter().map(|c| c.render()).collect();
        self.opts.charset.encode(&text)
    }

    fn backspace(&mut self) -> Option<Edit> {
        if self.cells.is_empty() {
            return None;
        }
        let before = self.wire();
        self.cells.pop();
        self.last_escape = false;
        self.last_w_converted = false;
        let edit = diff(&before, &self.wire());
        // A native backspace removes one character; only multi-unit
        // characters (VNI, NCR...) need extra ones.
        (edit.backspaces != 1).then_some(edit)
    }

    fn role(&self, c: char) -> Role {
        let lc = c.to_ascii_lowercase();
        match self.opts.input_method {
            InputMethod::Telex => match lc {
                's' => Role::Tone(1),
                'f' => Role::Tone(2),
                'r' => Role::Tone(3),
                'x' => Role::Tone(4),
                'j' => Role::Tone(5),
                'z' => Role::Tone(0),
                'a' | 'e' | 'o' | 'd' => Role::Double,
                'w' => Role::TelexW,
                '[' | ']' | '{' | '}' if self.opts.telex_brackets => Role::Shortcut,
                _ => Role::Other,
            },
            InputMethod::Vni => match c {
                '1'..='5' => Role::Tone(c as u8 - b'0'),
                '0' => Role::Tone(0),
                '6' => Role::Modifier(Mark::Hat),
                '7' => Role::Modifier(Mark::Horn),
                '8' => Role::Modifier(Mark::Breve),
                '9' => Role::Modifier(Mark::Bar),
                _ => Role::Other,
            },
            InputMethod::Viqr | InputMethod::ViqrStar => {
                let horn = if self.opts.input_method == InputMethod::Viqr { '+' } else { '*' };
                match c {
                    '\'' => Role::Tone(1),
                    '`' => Role::Tone(2),
                    '?' => Role::Tone(3),
                    '~' => Role::Tone(4),
                    '.' => Role::Tone(5),
                    '0' => Role::Tone(0),
                    '^' => Role::Modifier(Mark::Hat),
                    '(' => Role::Modifier(Mark::Breve),
                    'd' | 'D' => Role::Modifier(Mark::Bar),
                    '\\' => Role::Escape,
                    _ if c == horn => Role::Modifier(Mark::Horn),
                    _ => Role::Other,
                }
            }
        }
    }

    fn process(&mut self, ev: KeyEvent) {
        let c = ev.ch;
        let role = self.role(c);

        if self.last_escape {
            self.last_escape = false;
            self.last_w_converted = false;
            if let Some(last) = self.cells.last_mut() {
                if last.base == '\\' && !c.is_whitespace() {
                    *last = Cell::raw(c);
                    return;
                }
            }
        }

        if self.temp_off {
            if !c.is_ascii_alphabetic() {
                self.temp_off = false;
            }
            self.cells.push(Cell::raw(c));
            self.last_w_converted = false;
            return;
        }

        let mut this_w = false;
        let done = match role {
            Role::Tone(t) => self.put_tone(t, c),
            Role::Double => {
                let lc = c.to_ascii_lowercase();
                let mark = if lc == 'd' { Mark::Bar } else { Mark::Hat };
                self.apply_mark(c, &[lc], mark)
            }
            Role::TelexW => {
                if self.last_w_converted {
                    self.short_key(ev)
                } else if self.apply_mark(c, &['a', 'o', 'u'], Mark::Horn) {
                    true
                } else {
                    this_w = true;
                    self.short_key(ev)
                }
            }
            Role::Modifier(Mark::Hat) => self.apply_mark(c, &['a', 'e', 'o'], Mark::Hat),
            Role::Modifier(Mark::Horn) => self.apply_mark(c, &['o', 'u'], Mark::Horn),
            Role::Modifier(Mark::Breve) => self.apply_mark(c, &['a'], Mark::Breve),
            Role::Modifier(Mark::Bar) => self.apply_mark(c, &['d'], Mark::Bar),
            Role::Modifier(Mark::None) => false,
            Role::Shortcut => self.short_key(ev),
            Role::Escape => {
                self.last_escape = true;
                false
            }
            Role::Other => false,
        };
        self.last_w_converted = this_w;

        if !done {
            self.cells.push(Cell::raw(c));
            if c.is_ascii_alphabetic() {
                self.fix_horn_pair();
                self.fix_tone_position();
            }
        }
    }

    /// Diacritic keys: find the nearest suitable letter and mark it. `families`
    /// are the base letters the key applies to; `mark` is the mark to apply
    /// (Horn means breve for `a` when typed with Telex w).
    fn apply_mark(&mut self, key: char, families: &[char], mark: Mark) -> bool {
        let n = self.cells.len();
        if n == 0 {
            return false;
        }
        let left = if self.opts.free_marking { n.saturating_sub(MAX_MODIFY_LENGTH) } else { n - 1 };
        let mut found = None;
        for i in (left..n).rev() {
            let cell = self.cells[i];
            if cell.is_letter() && families.contains(&cell.base) {
                found = Some(i);
                break;
            }
            if cell.is_stop() {
                break;
            }
        }
        let Some(mut i) = found else { return false };

        // With free marking a horn typed after "uu"/"ou" belongs to the
        // first vowel: hưu, rươu (-> rượu, via the ươ rule below).
        if mark == Mark::Horn && self.opts.free_marking && self.cells[i].base == 'u' && i >= 1 {
            let prev = self.cells[i - 1];
            if matches!(prev.base, 'u' | 'o') && prev.mark == Mark::None && !(i >= 2 && self.cells[i - 2].base == 'q') {
                i -= 1;
            }
        }

        // Telex "oeo": the second o does not turn the first into ô.
        if self.opts.input_method == InputMethod::Telex
            && key.eq_ignore_ascii_case(&'o')
            && i + 1 < n
            && self.cells[i + 1].base == 'e'
        {
            return false;
        }

        let base = self.cells[i].base;
        let mark = if mark == Mark::Horn && base == 'a' { Mark::Breve } else { mark };
        if self.cells[i].mark == mark {
            // Typed twice: undo the mark and type the key itself.
            self.cells[i].mark = Mark::None;
            if mark == Mark::Horn && base == 'o' && self.is_uo_pair(i) {
                self.cells[i - 1].mark = Mark::None;
            }
            self.cells.push(Cell::raw(key));
            self.temp_off = true;
            return true;
        }
        self.cells[i].mark = mark;
        // ươ: a horn on the o of "uo" also goes on the u when the word
        // continues after the o (người, hương); "thuở" keeps a plain u.
        if mark == Mark::Horn && base == 'o' && i + 1 < n && self.is_uo_pair(i) {
            self.cells[i - 1].mark = Mark::Horn;
        }
        true
    }

    /// `cells[o]` is the o of "uo" (not "quo").
    fn is_uo_pair(&self, o: usize) -> bool {
        o >= 1
            && self.cells[o - 1].base == 'u'
            && (o < 2 || self.cells[o - 2].base != 'q')
    }

    /// "huơ" + letter -> "hươ..." (the user typed the horn before the final).
    fn fix_horn_pair(&mut self) {
        let n = self.cells.len();
        if n >= 3 {
            let (u, o) = (self.cells[n - 3], self.cells[n - 2]);
            if u.base == 'u' && u.mark == Mark::None && o.base == 'o' && o.mark == Mark::Horn && self.is_uo_pair(n - 2) {
                self.cells[n - 3].mark = Mark::Horn;
            }
        }
    }

    /// Telex shortcuts: w -> ư, [ -> ơ, ] -> ư, { -> Ơ, } -> Ư.
    fn short_key(&mut self, ev: KeyEvent) -> bool {
        let c = ev.ch;
        let (base, upper) = match c {
            '[' => ('o', ev.caps_lock),
            ']' => ('u', ev.caps_lock),
            '{' => ('o', !ev.caps_lock),
            '}' => ('u', !ev.caps_lock),
            'w' | 'W' => ('u', c == 'W'),
            _ => return false,
        };
        if let Some(last) = self.cells.last_mut() {
            if last.base == base && last.mark == Mark::Horn {
                *last = Cell::raw(c);
                self.temp_off = true;
                return true;
            }
        }
        self.cells.push(Cell { base, mark: Mark::Horn, tone: 0, upper });
        true
    }

    fn put_tone(&mut self, tone: u8, key: char) -> bool {
        let n = self.cells.len();
        if n == 0 {
            return false;
        }
        let Some(last_vowel) = self.find_tone_vowel() else { return false };
        let target = self.tone_target(last_vowel);
        let current = self.cells[target].tone;
        if tone == 0 {
            if current == 0 {
                return false;
            }
            self.cells[target].tone = 0;
            return true;
        }
        if current == tone {
            self.cells[target].tone = 0;
            self.cells.push(Cell::raw(key));
            self.temp_off = true;
            return true;
        }
        self.clear_cluster_tones(target);
        self.cells[target].tone = tone;
        true
    }

    /// The last vowel of the word, if at most two consonants follow it.
    fn find_tone_vowel(&self) -> Option<usize> {
        let n = self.cells.len();
        let mut left = if self.opts.tone_next_to_vowel { n - 1 } else { 0 };
        left = left.max((n - 1).saturating_sub(MAX_AFTER_VOWEL));
        for i in (left..n).rev() {
            let cell = self.cells[i];
            if cell.is_vowel() {
                return Some(i);
            }
            if cell.is_stop() {
                return None;
            }
        }
        None
    }

    /// Which vowel of the cluster ending at `last` carries the tone.
    fn tone_target(&self, last: usize) -> usize {
        let mut left = if self.opts.tone_next_to_vowel { last } else { 0 };
        left = left.max((last + 1).saturating_sub(MAX_VOWEL_SEQUENCE));
        // Walk back over plain vowels; a vowel with a diacritic or tone wins.
        let mut i = last as isize;
        while i >= left as isize && self.cells[i as usize].is_plain_vowel() {
            i -= 1;
        }
        if i >= left as isize && self.cells[i as usize].is_vowel() {
            return i as usize;
        }
        let len = last as isize - i;
        match len {
            2 => {
                let (a, b) = (self.cells[last - 1].base, self.cells[last].base);
                if self.opts.modern_style && matches!((a, b), ('o', 'a') | ('o', 'e') | ('u', 'y')) {
                    return last;
                }
                if i >= 0 {
                    let before = self.cells[i as usize].base;
                    if before == 'q' || (before == 'g' && a == 'i') {
                        return last;
                    }
                }
                if self.cells.len() > last + 1 {
                    last // a final consonant follows
                } else {
                    last - 1
                }
            }
            3 => last - 1,
            _ => last,
        }
    }

    fn clear_cluster_tones(&mut self, at: usize) {
        let mut i = at;
        while i > 0 && self.cells[i - 1].is_vowel() {
            i -= 1;
        }
        while i < self.cells.len() && self.cells[i].is_vowel() {
            self.cells[i].tone = 0;
            i += 1;
        }
    }

    /// After a letter is added, move an existing tone to where it now belongs
    /// ("hóa" + n -> "hoán").
    fn fix_tone_position(&mut self) {
        let n = self.cells.len();
        let word_start = self.cells.iter().rposition(|c| !c.is_letter()).map_or(0, |p| p + 1);
        let toned: Vec<usize> = (word_start..n).filter(|&i| self.cells[i].tone != 0).collect();
        let [k] = toned[..] else { return };
        let Some(last) = self.find_tone_vowel() else { return };
        let tone = self.cells[k].tone;
        self.cells[k].tone = 0;
        let target = self.tone_target(last);
        let same_cluster = (k.min(target)..=k.max(target)).all(|j| self.cells[j].is_vowel());
        let dest = if same_cluster { target } else { k };
        self.cells[dest].tone = tone;
    }

    fn try_macro(&mut self, ev: KeyEvent) -> Option<Edit> {
        if !self.opts.macro_enabled || self.macros.is_empty() || (ev.shift && ev.ch == ' ') {
            return None;
        }
        let text: Vec<char> = self.cells.iter().map(|c| c.render()).collect();
        let n = text.len();
        for start in (n.saturating_sub(MAX_MACRO_KEY_LEN)..n).rev() {
            let at_boundary =
                start == 0 || self.cells[start - 1].is_word_stop() || self.cells[start].is_word_stop();
            if !at_boundary {
                continue;
            }
            let key: String = text[start..].iter().collect();
            let clipboard = self.clipboard;
            let read = move || clipboard();
            let ctx = Context::new((self.clock)()).with_clipboard(&read);
            if let Some(expansion) = self.macros.expand_in(&key, &ctx) {
                let cs = self.opts.charset;
                let prefix: String = text[..start].iter().collect();
                let backspaces = self.wire().chars().count() - cs.encode(&prefix).chars().count();
                let questions = ctx.asked();
                let edit = if questions.is_empty() {
                    self.macro_edit(&expansion, backspaces, ev.ch)
                } else {
                    let ask = MacroQuestion { key, questions, backspaces, trigger: ev.ch };
                    Edit { ask: Some(ask), ..Edit::default() }
                };
                self.reset();
                return Some(edit);
            }
        }
        None
    }
}

fn diff(before: &str, after: &str) -> Edit {
    let common = before.chars().zip(after.chars()).take_while(|(a, b)| a == b).count();
    let byte_at = after.char_indices().nth(common).map_or(after.len(), |(i, _)| i);
    Edit { backspaces: before.chars().count() - common, insert: after[byte_at..].to_string(), ..Edit::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Type `keys` into a simulated document and return its text.
    /// `<` in `keys` is a backspace.
    fn typed_with(opts: EngineOptions, macros: Option<MacroTable>, keys: &str) -> String {
        let mut engine = Engine::new(opts);
        if let Some(m) = macros {
            engine.set_macros(m);
        }
        let mut doc: Vec<char> = Vec::new();
        for ch in keys.chars() {
            let ch = if ch == '<' { BACKSPACE } else { ch };
            match engine.key(KeyEvent::new(ch)) {
                None if ch == BACKSPACE => {
                    doc.pop();
                }
                None if ch == ENTER => doc.push('\n'),
                None => doc.push(ch),
                Some(edit) => {
                    assert!(edit.backspaces <= doc.len(), "deleting past start: {keys:?} at {ch:?}");
                    doc.truncate(doc.len() - edit.backspaces);
                    doc.extend(edit.insert.chars());
                    if edit.replay_key {
                        doc.push('\n');
                    }
                }
            }
        }
        doc.into_iter().collect()
    }

    fn opts(method: InputMethod) -> EngineOptions {
        EngineOptions { input_method: method, ..Default::default() }
    }

    fn telex(keys: &str) -> String {
        typed_with(opts(InputMethod::Telex), None, keys)
    }

    #[test]
    fn telex_basics() {
        let cases = [
            ("vieetj", "việt"),
            ("tieengs vieetj", "tiếng việt"),
            ("Vieejt Nam", "Việt Nam"),
            ("nguwowif", "người"),
            ("nguowif", "người"),
            ("huowng", "hương"),
            ("thuowr", "thuở"),
            ("quas", "quá"),
            ("gias", "giá"),
            ("khuyeens", "khuyến"),
            ("dd", "đ"),
            ("ddi", "đi"),
            ("DDaay", "Đây"),
            ("aw", "ă"),
            ("w", "ư"),
            ("tw", "tư"),
            ("nhw", "như"),
            ("[", "ơ"),
            ("]", "ư"),
            ("cuar", "của"),
            ("muaf", "mùa"),
            ("hoaf", "hòa"),
            ("hoafn", "hoàn"),
            ("toasn", "toán"),
            ("thuyr", "thủy"),
        ];
        for (keys, want) in cases {
            assert_eq!(telex(keys), want, "keys {keys:?}");
        }
    }

    #[test]
    fn telex_undo() {
        assert_eq!(telex("aaa"), "aa");
        assert_eq!(telex("ddd"), "dd");
        assert_eq!(telex("ass"), "as");
        assert_eq!(telex("ww"), "w");
        assert_eq!(telex("aww"), "aw");
        assert_eq!(telex("assa"), "asa"); // rest of the word stays raw
        assert_eq!(telex("asz"), "a");
        assert_eq!(telex("z"), "z");
    }

    #[test]
    fn modern_style() {
        let o = EngineOptions { modern_style: true, ..opts(InputMethod::Telex) };
        assert_eq!(typed_with(o.clone(), None, "hoaf"), "hoà");
        assert_eq!(typed_with(o.clone(), None, "khoer"), "khoẻ");
        assert_eq!(typed_with(o, None, "thuys"), "thuý");
    }

    #[test]
    fn free_marking() {
        assert_eq!(telex("did"), "did");
        let o = EngineOptions { free_marking: true, ..opts(InputMethod::Telex) };
        assert_eq!(typed_with(o.clone(), None, "did"), "đi");
        assert_eq!(typed_with(o.clone(), None, "vietej"), "việt");
        assert_eq!(typed_with(o.clone(), None, "nguoiwf"), "người");
        assert_eq!(typed_with(o.clone(), None, "huongw"), "hương");
        assert_eq!(typed_with(o.clone(), None, "nguoiww"), "nguoiw");
        assert_eq!(typed_with(o.clone(), None, "ruouwj"), "rượu");
        assert_eq!(typed_with(o, None, "huuw"), "hưu");
    }

    #[test]
    fn vni_and_viqr() {
        let vni = |k: &str| typed_with(opts(InputMethod::Vni), None, k);
        assert_eq!(vni("vie65t"), "việt");
        assert_eq!(vni("d9i"), "đi");
        assert_eq!(vni("nguo72i"), "người");
        assert_eq!(vni("a8"), "ă");
        assert_eq!(vni("a11"), "a1");
        let viqr = |k: &str| typed_with(opts(InputMethod::Viqr), None, k);
        assert_eq!(viqr("Vie^.t"), "Việt");
        assert_eq!(viqr("ddi"), "đi");
        assert_eq!(viqr("u+o+'c"), "ước");
        assert_eq!(viqr("a\\'"), "a'");
        let star = |k: &str| typed_with(opts(InputMethod::ViqrStar), None, k);
        assert_eq!(star("o*`"), "ờ");
    }

    #[test]
    fn backspace() {
        assert_eq!(telex("vieetj<"), "việ");
        assert_eq!(telex("vieetj<s"), "viế");
        assert_eq!(telex("vieetj<<s"), "ví");
        assert_eq!(telex("<<a"), "a");
    }

    #[test]
    fn legacy_charsets_use_exact_backspaces() {
        let o = EngineOptions { charset: Charset::VniWin, ..opts(InputMethod::Telex) };
        // VNI-Win "á" is two units: base 'a' + tone byte.
        assert_eq!(typed_with(o.clone(), None, "as"), "aù");
        assert_eq!(typed_with(o.clone(), None, "as<"), "");
        assert_eq!(typed_with(o, None, "vieetj"), Charset::VniWin.encode("việt"));
        let o = EngineOptions { charset: Charset::NcrDecimal, ..opts(InputMethod::Telex) };
        assert_eq!(typed_with(o, None, "vieetj"), "vi&#7879;t");
    }

    #[test]
    fn every_charset_matches_unicode_result() {
        let words = ["tieengs vieetj", "nguowif ddepj", "khuyeens khichs", "Thuowr"];
        for cs in Charset::ALL {
            for w in words {
                let o = EngineOptions { charset: cs, ..opts(InputMethod::Telex) };
                assert_eq!(typed_with(o, None, w), cs.encode(&telex(w)), "{cs:?} {w}");
            }
        }
    }

    #[test]
    fn macros() {
        let mut m = MacroTable::default();
        m.insert("vn", "Việt Nam");
        m.insert("k.t", "kế toán");
        let o = EngineOptions { macro_enabled: true, ..opts(InputMethod::Telex) };
        assert_eq!(typed_with(o.clone(), Some(m.clone()), "o vn "), "o Việt Nam ");
        assert_eq!(typed_with(o.clone(), Some(m.clone()), "VN,"), "VIỆT NAM,");
        assert_eq!(typed_with(o.clone(), Some(m.clone()), "Vn."), "Việt Nam.");
        assert_eq!(typed_with(o.clone(), Some(m.clone()), "k.t "), "kế toán ");
        assert_eq!(typed_with(o.clone(), Some(m.clone()), "vn\r"), "Việt Nam\n");
        assert_eq!(typed_with(o, Some(m), "vnx "), "vnx ");
    }

    fn macro_engine(key: &str, text: &str) -> Engine {
        fn fixed() -> LocalTime {
            LocalTime { year: 2026, month: 12, day: 5, hour: 21, minute: 7, second: 3, millis: 0, weekday: 6 }
        }
        let mut m = MacroTable::default();
        m.insert(key, text);
        let mut e = Engine::new(EngineOptions { macro_enabled: true, ..opts(InputMethod::Telex) });
        e.set_macros(m);
        e.set_clock(fixed);
        e.set_clipboard(|| Some("copied".into()));
        e
    }

    fn type_keys(e: &mut Engine, keys: &str) -> Option<Edit> {
        keys.chars().map(|ch| e.key(KeyEvent::new(ch))).last().flatten()
    }

    #[test]
    fn macro_cursor_and_clipboard() {
        let mut e = macro_engine("kg", "Kính gửi [Cursor],\n[Clipboard] {Now:dd/MM|vi}");
        let edit = type_keys(&mut e, "kg ").unwrap();
        // The space only triggers: the caret goes back to [Cursor].
        assert_eq!(edit.insert, "Kính gửi ,\ncopied 05/12");
        assert_eq!(edit.caret_left, ",\ncopied 05/12".chars().count());
        assert!(!edit.replay_key && edit.ask.is_none());
        // Enter as the trigger is not sent again either.
        let mut e = macro_engine("kg", "A[Cursor]B");
        let edit = type_keys(&mut e, "kg\r").unwrap();
        assert_eq!((edit.insert.as_str(), edit.caret_left, edit.replay_key), ("AB", 1, false));
    }

    #[test]
    fn macro_questions_round_trip() {
        let mut e = macro_engine("bg", "Báo giá cho [?Khách hàng], hạn [?Hạn].");
        let edit = type_keys(&mut e, "x bg,").unwrap();
        assert_eq!(edit.insert, "");
        assert_eq!(edit.backspaces, 0);
        let q = edit.ask.clone().unwrap();
        assert_eq!((q.key.as_str(), q.backspaces, q.trigger), ("bg", 2, ','));
        assert_eq!(q.questions, ["Khách hàng", "Hạn"]);
        let answers = BTreeMap::from([("Khách hàng".into(), "Anh Nam".into()), ("hạn".into(), "thứ Hai".into())]);
        let done = e.finish_macro(&q, Some(&answers));
        assert_eq!((done.backspaces, done.insert.as_str()), (2, "Báo giá cho Anh Nam, hạn thứ Hai.,"));
        // Cancelled: only the ending key, as if no macro.
        let cancel = e.finish_macro(&q, None);
        assert_eq!((cancel.backspaces, cancel.insert.as_str()), (0, ","));
        // Typed in capitals, the answers are capitalised too.
        let edit = type_keys(&mut e, " BG ").unwrap();
        let done = e.finish_macro(edit.ask.as_ref().unwrap(), Some(&answers));
        assert_eq!(done.insert, "BÁO GIÁ CHO ANH NAM, HẠN THỨ HAI. ");
    }

    #[test]
    fn macros_fill_placeholders_at_expansion_time() {
        fn fixed() -> LocalTime {
            LocalTime { year: 2026, month: 12, day: 5, hour: 21, minute: 7, second: 3, millis: 0, weekday: 6 }
        }
        let mut m = MacroTable::default();
        m.insert("kh", "Kính gửi [CustomerName] ([ProjectName]), [ShortDate] [Time]");
        let mut p = crate::macros::default_placeholders();
        p.push(crate::Placeholder::new("CustomerName", "Andrew Ng."));
        p.push(crate::Placeholder::new("ProjectName", "Moonlight"));
        m.set_placeholders(&p);
        let mut e = Engine::new(EngineOptions { macro_enabled: true, ..opts(InputMethod::Telex) });
        e.set_macros(m);
        e.set_clock(fixed);
        let mut last = None;
        for ch in "kh ".chars() {
            last = e.key(KeyEvent::new(ch));
        }
        let edit = last.expect("macro expands");
        assert_eq!(edit.backspaces, 2);
        assert_eq!(edit.insert, "Kính gửi Andrew Ng. (Moonlight), 2026-12-05 21:07 ");
    }
}
