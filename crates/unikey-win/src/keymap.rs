//! Virtual key -> character, using the keyboard layout of the window that
//! receives the key.

use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

/// `ToUnicodeEx` flag (Windows 10 1607+): do not touch the kernel keyboard
/// state, so dead keys keep working in the target application.
const NO_STATE_CHANGE: u32 = 0x4;

pub fn char_for(vk: u16, scan: u16, shift: bool, caps: bool, layout: HKL) -> Option<char> {
    match vk {
        VK_NUMPAD0..=VK_NUMPAD9 => return char::from_digit((vk - VK_NUMPAD0) as u32, 10),
        VK_BACK | VK_RETURN | VK_TAB | VK_ESCAPE => return None,
        _ => {}
    }
    let mut state = [0u8; 256];
    if shift {
        state[VK_SHIFT as usize] = 0x80;
        state[VK_LSHIFT as usize] = 0x80;
    }
    if caps {
        state[VK_CAPITAL as usize] = 0x01;
    }
    let mut buf = [0u16; 8];
    let n = unsafe {
        ToUnicodeEx(vk as u32, scan as u32, state.as_ptr(), buf.as_mut_ptr(), buf.len() as i32, NO_STATE_CHANGE, layout)
    };
    if n == 1 {
        let c = char::from_u32(buf[0] as u32)?;
        if !c.is_control() {
            return Some(c);
        }
        return None;
    }
    if n < 0 {
        // Dead key: let the layout handle it natively.
        return None;
    }
    us_fallback(vk, shift, caps)
}

/// US layout, used if the target's layout cannot be queried.
fn us_fallback(vk: u16, shift: bool, caps: bool) -> Option<char> {
    let c = match vk {
        0x41..=0x5A => {
            let c = (vk as u8 + 32) as char;
            return Some(if shift ^ caps { c.to_ascii_uppercase() } else { c });
        }
        0x30..=0x39 => {
            let d = (vk - 0x30) as usize;
            return Some(if shift { b")!@#$%^&*("[d] as char } else { (b'0' + d as u8) as char });
        }
        VK_SPACE => ' ',
        VK_OEM_1 => if shift { ':' } else { ';' },
        VK_OEM_PLUS => if shift { '+' } else { '=' },
        VK_OEM_COMMA => if shift { '<' } else { ',' },
        VK_OEM_MINUS => if shift { '_' } else { '-' },
        VK_OEM_PERIOD => if shift { '>' } else { '.' },
        VK_OEM_2 => if shift { '?' } else { '/' },
        VK_OEM_3 => if shift { '~' } else { '`' },
        VK_OEM_4 => if shift { '{' } else { '[' },
        VK_OEM_5 => if shift { '|' } else { '\\' },
        VK_OEM_6 => if shift { '}' } else { ']' },
        VK_OEM_7 => if shift { '"' } else { '\'' },
        _ => return None,
    };
    Some(c)
}

/// Keys that move the caret or otherwise invalidate what the engine knows
/// about the text before it.
pub fn moves_caret(vk: u16) -> bool {
    matches!(
        vk,
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT | VK_DELETE
            | VK_INSERT | VK_TAB | VK_ESCAPE
    )
}

pub fn is_modifier(vk: u16) -> bool {
    matches!(
        vk,
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_CONTROL | VK_LCONTROL | VK_RCONTROL | VK_MENU | VK_LMENU
            | VK_RMENU | VK_LWIN | VK_RWIN | VK_CAPITAL | VK_NUMLOCK | VK_SCROLL
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_fallback_letters_and_symbols() {
        assert_eq!(us_fallback(b'A' as u16, false, false), Some('a'));
        assert_eq!(us_fallback(b'A' as u16, true, false), Some('A'));
        assert_eq!(us_fallback(b'A' as u16, true, true), Some('a'));
        assert_eq!(us_fallback(b'6' as u16, true, false), Some('^'));
        assert_eq!(us_fallback(VK_OEM_4, false, false), Some('['));
        assert_eq!(us_fallback(VK_F1, false, false), None);
    }

    #[test]
    fn numpad_digits() {
        assert_eq!(char_for(VK_NUMPAD7, 0, false, false, std::ptr::null_mut()), Some('7'));
    }
}
