//! Text conversion between Vietnamese charsets (the UniKey Toolkit).

use crate::charset::{strip_diacritics, Charset};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConvertOptions {
    pub to_upper: bool,
    pub to_lower: bool,
    pub remove_tones: bool,
}

/// Convert wire text in charset `from` to wire text in charset `to`.
pub fn convert(text: &str, from: Charset, to: Charset, opts: &ConvertOptions) -> String {
    let mut s = from.decode(text);
    if opts.remove_tones {
        s = s.chars().map(strip_diacritics).collect();
    }
    if opts.to_upper {
        s = s.to_uppercase();
    } else if opts.to_lower {
        s = s.to_lowercase();
    }
    to.encode(&s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcvn3_to_unicode() {
        let tcvn = Charset::Tcvn3.encode("Tiếng Việt");
        assert_eq!(convert(&tcvn, Charset::Tcvn3, Charset::Unicode, &Default::default()), "Tiếng Việt");
    }

    #[test]
    fn options() {
        let o = ConvertOptions { remove_tones: true, to_upper: true, ..Default::default() };
        assert_eq!(convert("Đường phố", Charset::Unicode, Charset::Unicode, &o), "DUONG PHO");
    }

    #[test]
    fn decomposed_input_is_recognised() {
        let none = ConvertOptions::default();
        // UniKey composite form (precomposed base + tone mark).
        assert_eq!(convert("Ti\u{EA}\u{301}ng", Charset::UnicodeComposite, Charset::Unicode, &none), "Tiếng");
        // Canonical NFD: dot below sorts before the circumflex.
        assert_eq!(convert("Vie\u{323}\u{302}t", Charset::Unicode, Charset::Unicode, &none), "Việt");
        assert_eq!(
            convert("Vie\u{323}\u{302}t", Charset::Unicode, Charset::Tcvn3, &none),
            Charset::Tcvn3.encode("Việt")
        );
    }
}
