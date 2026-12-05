//! The Vietnamese character sets UniKey can type in and convert between.
//!
//! Text is always held as Unicode inside UniKey. A charset turns that Unicode
//! text into *wire text*: the characters that must appear in the target
//! document. For Unicode-family charsets this is real text (`á`, `&#225;`,
//! `a\u{301}`...). For legacy 8-bit charsets (TCVN3, VNI...) the target holds
//! bytes that a special font draws as Vietnamese; wire text then carries each
//! byte as the Windows-1252 character with that value, which is how such
//! documents look to Unicode applications.

use crate::tables::{self, TOTAL};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Charset {
    Unicode,
    Tcvn3,
    VniWin,
    Viqr,
    Cp1258,
    Utf8Literal,
    NcrDecimal,
    NcrHex,
    UnicodeComposite,
    Viscii,
    Vps,
    Bkhcm2,
    Bkhcm1,
    VietwareX,
    VietwareF,
    UnicodeCString,
}

enum Table {
    Single(&'static [u8; TOTAL]),
    Double(&'static [u16; TOTAL]),
}

impl Charset {
    /// In the order UniKey lists them.
    pub const ALL: [Charset; 16] = [
        Charset::Unicode,
        Charset::Tcvn3,
        Charset::VniWin,
        Charset::Viqr,
        Charset::Cp1258,
        Charset::Utf8Literal,
        Charset::NcrDecimal,
        Charset::NcrHex,
        Charset::UnicodeComposite,
        Charset::Viscii,
        Charset::Vps,
        Charset::Bkhcm2,
        Charset::Bkhcm1,
        Charset::VietwareX,
        Charset::VietwareF,
        Charset::UnicodeCString,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Charset::Unicode => "Unicode",
            Charset::Tcvn3 => "TCVN3 (ABC)",
            Charset::VniWin => "VNI Windows",
            Charset::Viqr => "VIQR",
            Charset::Cp1258 => "Vietnamese locale CP 1258",
            Charset::Utf8Literal => "UTF-8 Literal",
            Charset::NcrDecimal => "NCR Decimal",
            Charset::NcrHex => "NCR Hex",
            Charset::UnicodeComposite => "Composite Unicode (Tổ hợp)",
            Charset::Viscii => "VISCII",
            Charset::Vps => "VPS",
            Charset::Bkhcm2 => "BK HCM 2",
            Charset::Bkhcm1 => "BK HCM 1",
            Charset::VietwareX => "Vietware X",
            Charset::VietwareF => "Vietware F",
            Charset::UnicodeCString => "Unicode C String",
        }
    }

    /// Legacy 8-bit charsets need a matching legacy font and are pasted as
    /// bytes (`CF_TEXT`) when the clipboard is used.
    pub fn is_legacy_bytes(self) -> bool {
        self.table().is_some() || matches!(self, Charset::Utf8Literal)
    }

    fn table(self) -> Option<Table> {
        Some(match self {
            Charset::Tcvn3 => Table::Single(&tables::TCVN3),
            Charset::Vps => Table::Single(&tables::VPS),
            Charset::Viscii => Table::Single(&tables::VISCII),
            Charset::Bkhcm1 => Table::Single(&tables::BKHCM1),
            Charset::VietwareF => Table::Single(&tables::VIETWARE_F),
            Charset::VniWin => Table::Double(&tables::VNI_WIN),
            Charset::Bkhcm2 => Table::Double(&tables::BKHCM2),
            Charset::VietwareX => Table::Double(&tables::VIETWARE_X),
            Charset::Cp1258 => Table::Double(&tables::CP1258),
            _ => return None,
        })
    }

    /// Unicode text -> wire text. Prefix-stable: `encode(a + b)` always starts
    /// with `encode(a)`, which the engine relies on to compute minimal edits.
    pub fn encode(self, text: &str) -> String {
        let mut out = String::with_capacity(text.len() * 2);
        match self {
            Charset::Unicode => out.push_str(text),
            Charset::UnicodeComposite => {
                for c in text.chars() {
                    match index_of(c) {
                        Some(i) => push_packed16(&mut out, tables::UNI_COMPOSITE[i]),
                        None => out.push(c),
                    }
                }
            }
            Charset::Utf8Literal => {
                for b in text.bytes() {
                    out.push(cp1252_to_char(b));
                }
            }
            Charset::NcrDecimal => {
                for c in text.chars() {
                    if (c as u32) < 0x80 {
                        out.push(c);
                    } else {
                        out.push_str(&format!("&#{};", c as u32));
                    }
                }
            }
            Charset::NcrHex => {
                for c in text.chars() {
                    if (c as u32) < 0x100 {
                        out.push(c);
                    } else {
                        out.push_str(&format!("&#x{:X};", c as u32));
                    }
                }
            }
            Charset::UnicodeCString => {
                // `\x` escapes swallow following hex digits in C, so a hex digit
                // right after an escape is escaped too.
                let mut after_escape = false;
                for c in text.chars() {
                    if (c as u32) < 0x80 && !(after_escape && c.is_ascii_hexdigit()) {
                        out.push(c);
                        after_escape = false;
                    } else {
                        out.push_str(&format!("\\x{:X}", c as u32));
                        after_escape = true;
                    }
                }
            }
            Charset::Viqr => {
                for c in text.chars() {
                    match index_of(c) {
                        Some(i) => {
                            let mut v = tables::VIQR[i];
                            while v != 0 {
                                out.push((v & 0xFF) as u8 as char);
                                v >>= 8;
                            }
                        }
                        None => out.push(c),
                    }
                }
            }
            _ => {
                let table = self.table().expect("byte charset");
                for c in text.chars() {
                    let packed = index_of(c).map(|i| match table {
                        Table::Single(t) => t[i] as u16,
                        Table::Double(t) => t[i],
                    });
                    match packed {
                        Some(p) if p != 0 => {
                            out.push(cp1252_to_char((p & 0xFF) as u8));
                            if p >> 8 != 0 {
                                out.push(cp1252_to_char((p >> 8) as u8));
                            }
                        }
                        _ => out.push(c),
                    }
                }
            }
        }
        out
    }

    /// Like [`encode`](Self::encode) but as the raw bytes a legacy application
    /// stores (`CF_TEXT`). `None` for charsets whose wire text is not bytes.
    pub fn encode_bytes(self, text: &str) -> Option<Vec<u8>> {
        if !self.is_legacy_bytes() {
            return None;
        }
        Some(self.encode(text).chars().map(|c| char_to_cp1252(c).unwrap_or(b'?')).collect())
    }

    /// Legacy clipboard bytes (`CF_TEXT`) -> wire text.
    pub fn wire_from_bytes(bytes: &[u8]) -> String {
        bytes.iter().map(|&b| cp1252_to_char(b)).collect()
    }

    /// Wire text of a legacy charset -> the bytes it stands for.
    pub fn wire_to_bytes(wire: &str) -> Vec<u8> {
        wire.chars().map(|c| char_to_cp1252(c).unwrap_or(b'?')).collect()
    }

    /// Wire text -> Unicode text.
    pub fn decode(self, wire: &str) -> String {
        match self {
            Charset::Unicode | Charset::UnicodeComposite => compose(wire),
            Charset::Utf8Literal => decode_utf8_literal(wire),
            Charset::NcrDecimal | Charset::NcrHex => decode_ncr(wire),
            Charset::UnicodeCString => decode_cstring(wire),
            Charset::Viqr => decode_viqr(wire),
            _ => decode_bytes(self, wire),
        }
    }
}

// ---------------------------------------------------------------------------
// lookups

fn unicode_index() -> &'static HashMap<char, usize> {
    static MAP: OnceLock<HashMap<char, usize>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = HashMap::with_capacity(TOTAL);
        for (i, &u) in tables::UNICODE.iter().enumerate() {
            m.entry(char::from_u32(u as u32).unwrap()).or_insert(i);
        }
        m
    })
}

/// Position of a character in the shared tables.
pub(crate) fn index_of(c: char) -> Option<usize> {
    unicode_index().get(&c).copied()
}

pub(crate) fn char_at(i: usize) -> char {
    char::from_u32(tables::UNICODE[i] as u32).unwrap()
}

/// The character with all Vietnamese diacritics removed (`ạ` -> `a`, `Đ` -> `D`).
pub fn strip_diacritics(c: char) -> char {
    match index_of(c) {
        Some(i) => char_at(tables::NO_TONE[i] as usize),
        None => c,
    }
}

fn push_packed16(out: &mut String, v: u32) {
    out.push(char::from_u32(v & 0xFFFF).unwrap());
    if v >> 16 != 0 {
        out.push(char::from_u32(v >> 16).unwrap());
    }
}

const CP1252_HIGH: [u16; 32] = [
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0x008D, 0x017D, 0x008F, 0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
];

pub(crate) fn cp1252_to_char(b: u8) -> char {
    if (0x80..0xA0).contains(&b) {
        char::from_u32(CP1252_HIGH[(b - 0x80) as usize] as u32).unwrap()
    } else {
        b as char
    }
}

pub(crate) fn char_to_cp1252(c: char) -> Option<u8> {
    let u = c as u32;
    if u < 0x80 || (0xA0..0x100).contains(&u) {
        return Some(u as u8);
    }
    CP1252_HIGH.iter().position(|&h| h as u32 == u).map(|p| 0x80 + p as u8)
}

// ---------------------------------------------------------------------------
// decoders

/// Precompose Vietnamese letters written with combining marks, in any order
/// (UniKey's "base + tone" composite form as well as canonical NFD).
fn compose(text: &str) -> String {
    use crate::engine::{compose_char, decompose_char, Mark};
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let Some((base, mut mark, mut tone, upper)) = decompose_char(c) else {
            out.push(c);
            continue;
        };
        let mut consumed = String::new();
        while let Some(&m) = chars.peek() {
            let ok = match m {
                '\u{302}' if mark == Mark::None && "aeo".contains(base) => {
                    mark = Mark::Hat;
                    true
                }
                '\u{306}' if mark == Mark::None && base == 'a' => {
                    mark = Mark::Breve;
                    true
                }
                '\u{31B}' if mark == Mark::None && "ou".contains(base) => {
                    mark = Mark::Horn;
                    true
                }
                '\u{301}' | '\u{300}' | '\u{309}' | '\u{303}' | '\u{323}' if tone == 0 => {
                    tone = match m {
                        '\u{301}' => 1,
                        '\u{300}' => 2,
                        '\u{309}' => 3,
                        '\u{303}' => 4,
                        _ => 5,
                    };
                    true
                }
                _ => false,
            };
            if !ok {
                break;
            }
            consumed.push(m);
            chars.next();
        }
        if consumed.is_empty() {
            out.push(c);
        } else {
            out.push(compose_char(base, mark, tone, upper));
        }
    }
    out
}

fn decode_utf8_literal(wire: &str) -> String {
    let mut out = String::new();
    let mut bytes = Vec::new();
    for c in wire.chars() {
        match char_to_cp1252(c) {
            Some(b) => bytes.push(b),
            None => {
                out.push_str(&String::from_utf8_lossy(&bytes));
                bytes.clear();
                out.push(c);
            }
        }
    }
    out.push_str(&String::from_utf8_lossy(&bytes));
    out
}

fn decode_ncr(wire: &str) -> String {
    let mut out = String::with_capacity(wire.len());
    let mut rest = wire;
    while let Some(pos) = rest.find("&#") {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos + 2..];
        let (hex, digits) = match tail.strip_prefix(['x', 'X']) {
            Some(t) => (true, t),
            None => (false, tail),
        };
        let len = digits
            .find(|c: char| !(if hex { c.is_ascii_hexdigit() } else { c.is_ascii_digit() }))
            .unwrap_or(digits.len());
        let value = u32::from_str_radix(&digits[..len], if hex { 16 } else { 10 }).ok();
        match (value.and_then(char::from_u32), digits[len..].starts_with(';')) {
            (Some(c), true) if len > 0 => {
                out.push(c);
                rest = &digits[len + 1..];
            }
            _ => {
                out.push_str("&#");
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn decode_cstring(wire: &str) -> String {
    let mut out = String::with_capacity(wire.len());
    let mut rest = wire;
    while let Some(pos) = rest.find("\\x") {
        out.push_str(&rest[..pos]);
        let digits = &rest[pos + 2..];
        let len = digits.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(digits.len()).min(4);
        match u32::from_str_radix(&digits[..len], 16).ok().and_then(char::from_u32) {
            Some(c) if len > 0 => {
                out.push(c);
                rest = &digits[len..];
            }
            _ => {
                out.push_str("\\x");
                rest = digits;
            }
        }
    }
    out.push_str(rest);
    out
}

fn decode_viqr(wire: &str) -> String {
    use crate::engine::{compose_char, Mark};
    let chars: Vec<char> = wire.chars().collect();
    let mut out = String::with_capacity(wire.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() && "'`?~.^(+*\\".contains(chars[i + 1]) {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        let lower = c.to_ascii_lowercase();
        let upper = c.is_ascii_uppercase();
        if lower == 'd' && matches!(chars.get(i + 1), Some('d') | Some('D')) {
            out.push(if upper { 'Đ' } else { 'đ' });
            i += 2;
            continue;
        }
        if !"aeiouy".contains(lower) || !c.is_ascii() {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        let mut mark = Mark::None;
        if let Some(&m) = chars.get(i) {
            mark = match (lower, m) {
                ('a' | 'e' | 'o', '^') => Mark::Hat,
                ('a', '(') => Mark::Breve,
                ('o' | 'u', '+' | '*') => Mark::Horn,
                _ => Mark::None,
            };
            if mark != Mark::None {
                i += 1;
            }
        }
        let mut tone = 0;
        if let Some(&t) = chars.get(i) {
            tone = match t {
                '\'' => 1,
                '`' => 2,
                '?' => 3,
                '~' => 4,
                '.' => 5,
                _ => 0,
            };
            // A '.' or '?' followed by space/end is usually punctuation, but
            // VIQR has no way to tell; UniKey treats it as a tone too.
            if tone != 0 {
                i += 1;
            }
        }
        out.push(compose_char(lower, mark, tone, upper));
    }
    out
}

fn decode_bytes(cs: Charset, wire: &str) -> String {
    struct Maps {
        single: HashMap<u16, usize>,
        double: HashMap<u16, usize>,
    }
    fn build(cs: Charset) -> Maps {
        let mut single = HashMap::new();
        let mut double = HashMap::new();
        for i in 0..TOTAL {
            let v = match cs.table().unwrap() {
                Table::Single(t) => t[i] as u16,
                Table::Double(t) => t[i],
            };
            if v == 0 {
                continue;
            }
            let m = if v >> 8 == 0 { &mut single } else { &mut double };
            // Some charsets share a code between cases; prefer lowercase
            // (odd positions in the alphabetic part of the tables).
            match m.get(&v) {
                Some(&prev) if !(prev % 2 == 0 && i % 2 == 1 && i < 186) => {}
                _ => {
                    m.insert(v, i);
                }
            }
        }
        Maps { single, double }
    }
    static CACHE: OnceLock<HashMap<Charset, Maps>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        Charset::ALL.iter().filter(|c| c.table().is_some()).map(|&c| (c, build(c))).collect()
    });
    let maps = &cache[&cs];

    let units: Vec<Result<u8, char>> = wire.chars().map(|c| char_to_cp1252(c).ok_or(c)).collect();
    let mut out = String::with_capacity(wire.len());
    let mut i = 0;
    while i < units.len() {
        match units[i] {
            Err(c) => {
                out.push(c);
                i += 1;
            }
            Ok(b0) => {
                if let Some(Ok(b1)) = units.get(i + 1) {
                    if let Some(&idx) = maps.double.get(&(b0 as u16 | (*b1 as u16) << 8)) {
                        out.push(char_at(idx));
                        i += 2;
                        continue;
                    }
                }
                match maps.single.get(&(b0 as u16)) {
                    Some(&idx) => out.push(char_at(idx)),
                    None => out.push(cp1252_to_char(b0)),
                }
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "Tiếng Việt có dấu: Đồng hồ, người ướt át, khuỷu tay, THƯỞNG Ấm Ức.";

    #[test]
    fn round_trips_every_charset() {
        for cs in Charset::ALL {
            let wire = cs.encode(SAMPLE);
            let back = cs.decode(&wire);
            // TCVN3 and Vietware-F have no capital letters with tones: those
            // documents use a separate all-capitals font instead.
            if matches!(cs, Charset::Tcvn3 | Charset::VietwareF) {
                assert_eq!(back.to_lowercase(), SAMPLE.to_lowercase(), "{cs:?} via {wire:?}");
            } else {
                assert_eq!(back, SAMPLE, "{cs:?} via {wire:?}");
            }
        }
    }

    #[test]
    fn known_encodings() {
        assert_eq!(Charset::VniWin.encode("á"), "aù");
        assert_eq!(Charset::Viqr.encode("Việt"), "Vie^.t");
        assert_eq!(Charset::NcrDecimal.encode("ạ"), "&#7841;");
        assert_eq!(Charset::NcrHex.encode("ạb"), "&#x1EA1;b");
        assert_eq!(Charset::UnicodeComposite.encode("ạ"), "a\u{323}");
        assert_eq!(Charset::Utf8Literal.encode("đ"), "Ä‘");
        assert_eq!(Charset::UnicodeCString.encode("ạb1 b"), "\\x1EA1\\x62\\x31 b");
        assert_eq!(Charset::Tcvn3.encode("đá"), "®¸");
    }

    #[test]
    fn strip() {
        let s: String = "Đường Ấy".chars().map(strip_diacritics).collect();
        assert_eq!(s, "Duong Ay");
    }
}
