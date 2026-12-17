//! Synthetic keyboard input. Everything we inject carries [`MAGIC`] in
//! `dwExtraInfo` so our own hook can recognise and ignore it.

use vnkey::Edit;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

/// "UK4" tag on injected events.
pub const MAGIC: usize = 0x0055_4B34;

/// A virtual key with enough detail to replay it faithfully.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VKey {
    pub vk: u16,
    pub scan: u16,
    pub extended: bool,
}

/// Modifier state at the moment a key was pressed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
}

impl Mods {
    pub fn any_command(self) -> bool {
        self.ctrl || self.alt || self.win
    }
}

fn ki(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    let mut i = INPUT { r#type: INPUT_KEYBOARD, ..Default::default() };
    i.Anonymous.ki = KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: MAGIC };
    i
}

fn is_extended(vk: u16) -> bool {
    matches!(
        vk,
        VK_RCONTROL | VK_RMENU | VK_LWIN | VK_RWIN | VK_INSERT | VK_DELETE | VK_HOME | VK_END
            | VK_PRIOR | VK_NEXT | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN
    )
}

fn vk_event(vk: u16, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    let mut flags = if up { KEYEVENTF_KEYUP } else { 0 };
    if is_extended(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    ki(vk, scan, flags)
}

fn vkey_event(k: VKey, up: bool) -> INPUT {
    let mut flags = if up { KEYEVENTF_KEYUP } else { 0 };
    if k.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    ki(k.vk, k.scan, flags)
}

fn push_tap(out: &mut Vec<INPUT>, vk: u16) {
    out.push(vk_event(vk, false));
    out.push(vk_event(vk, true));
}

/// UTF-16 units typed with `KEYEVENTF_UNICODE` (arrives as `VK_PACKET`).
/// A line break is a real Enter: programs ignore a `VK_PACKET` U+000A.
fn push_text(out: &mut Vec<INPUT>, text: &str) {
    for unit in text.encode_utf16() {
        match unit {
            0x0D => continue,
            0x0A => {
                push_tap(out, VK_RETURN);
                continue;
            }
            _ => {}
        }
        out.push(ki(0, unit, KEYEVENTF_UNICODE));
        out.push(ki(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }
}

/// Inject a batch atomically (no real input can interleave with it).
pub fn send(inputs: &[INPUT]) -> bool {
    if inputs.is_empty() {
        return true;
    }
    let n = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
    n as usize == inputs.len()
}

pub fn is_down(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

/// Typed over an address bar's suggestion to make it go away (see
/// [`backspaces`]). A narrow no-break space: it matches no suggestion, and
/// unlike zero-width characters browsers do not drop it.
const PLACEHOLDER: u16 = 0x202F;

/// Backspaces + Unicode text + optionally the original key again.
/// `suggests`: see [`backspaces`].
pub fn edit_inputs(edit: &Edit, replay: Option<VKey>, suggests: bool) -> Vec<INPUT> {
    let mut v = backspaces(edit.backspaces, suggests);
    push_text(&mut v, &edit.insert);
    if let Some(k) = replay {
        v.push(vkey_event(k, false));
        v.push(vkey_event(k, true));
    }
    // `[Cursor]` in a macro: back to where it was.
    for _ in 0..edit.caret_left {
        push_tap(&mut v, VK_LEFT);
    }
    v
}

pub fn send_edit(edit: &Edit, replay: Option<VKey>, suggests: bool) -> bool {
    send(&edit_inputs(edit, replay, suggests))
}

/// Delete the `n` characters before the caret.
///
/// `suggests`: the program may complete what is typed with selected text
/// (a browser's address bar: `o[penai.com]`). The first Backspace would only
/// delete that selection, leaving "oô" for "oo". So a placeholder is typed
/// first, which replaces the selection if there is one, and is then deleted
/// along with the rest. A held Shift is released meanwhile: Firefox takes
/// Shift+Backspace in the address bar as "forget this suggestion" and
/// deletes nothing ("D " for "DD").
///
/// Known limit: a web page field already at its `maxlength` refuses the
/// placeholder (in Chromium), and one character too many is deleted. The
/// usual alternative, selecting with Shift+Left, is no better: Firefox's
/// suggestion would shrink, and web apps may act on that shortcut.
pub fn backspaces(n: usize, suggests: bool) -> Vec<INPUT> {
    let shifts = if suggests && n > 0 { held(&[VK_LSHIFT, VK_RSHIFT]) } else { Vec::new() };
    erase(n, suggests, &shifts)
}

fn erase(n: usize, suggests: bool, shifts: &[u16]) -> Vec<INPUT> {
    let mut v = Vec::with_capacity(n * 2 + 8);
    let mut n = n;
    if suggests && n > 0 {
        v.extend(shifts.iter().map(|&m| tagged(m, true, IF_DOWN)));
        v.push(ki(0, PLACEHOLDER, KEYEVENTF_UNICODE));
        v.push(ki(0, PLACEHOLDER, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        n += 1;
    }
    for _ in 0..n {
        push_tap(&mut v, VK_BACK);
    }
    v.extend(shifts.iter().map(|&m| tagged(m, false, REPRESS)));
    v
}

/// Which of these keys look held right now. Only candidates for an
/// [`IF_DOWN`] release (normally none, so nothing extra is injected); the
/// hook makes the exact decision.
fn held(keys: &[u16]) -> Vec<u16> {
    keys.iter().copied().filter(|&m| is_down(m)).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PasteKey {
    #[default]
    CtrlV,
    ShiftInsert,
}

/// Injected modifier events whose fate the hook decides. Another thread
/// cannot know the modifier state at the point in the input stream where its
/// injected events land (real events already queued come first), but the
/// hook, which sees the stream in order, can:
/// * [`IF_DOWN`]: pass only if that exact key is really held there;
/// * [`IF_UP`]: pass only if neither key of that modifier pair is held.
/// * [`REPRESS`]: pass only if the hook let our matching `IF_DOWN` release
///   through.
pub const IF_DOWN: usize = MAGIC + 1;
pub const IF_UP: usize = MAGIC + 2;
pub const REPRESS: usize = MAGIC + 3;

const PAIRS: [[u16; 2]; 4] =
    [[VK_LCONTROL, VK_RCONTROL], [VK_LSHIFT, VK_RSHIFT], [VK_LMENU, VK_RMENU], [VK_LWIN, VK_RWIN]];

/// The other key of a modifier pair (both, for `IF_UP` checks).
pub fn modifier_pair(vk: u16) -> Option<[u16; 2]> {
    PAIRS.iter().copied().find(|p| p.contains(&vk))
}

fn tagged(vk: u16, up: bool, tag: usize) -> INPUT {
    let mut i = vk_event(vk, up);
    i.Anonymous.ki.dwExtraInfo = tag;
    i
}

/// The paste chord, with any held Shift/Ctrl released around it (a held
/// Shift would turn Ctrl+V into Ctrl+Shift+V: "paste special" or nothing in
/// some programs). Alt and Win are never held while UniKey edits text.
pub fn paste_inputs(key: PasteKey) -> Vec<INPUT> {
    let mods = held(&[VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL]);
    let mut v: Vec<INPUT> = mods.iter().map(|&m| tagged(m, true, IF_DOWN)).collect();
    match key {
        PasteKey::CtrlV => {
            v.push(vk_event(VK_LCONTROL, false));
            push_tap(&mut v, b'V' as u16);
            v.push(vk_event(VK_LCONTROL, true));
        }
        PasteKey::ShiftInsert => {
            v.push(vk_event(VK_LSHIFT, false));
            push_tap(&mut v, VK_INSERT);
            v.push(vk_event(VK_LSHIFT, true));
        }
    }
    v.extend(mods.iter().map(|&m| tagged(m, false, REPRESS)));
    v
}

/// Replay a held-back key exactly as it was pressed. The modifier state is
/// right by construction: modifier events are held back and replayed in the
/// same order.
pub fn replay_raw(k: VKey, up: bool) -> bool {
    send(&[vkey_event(k, up)])
}

/// A harmless key event that stops a lone Alt press/release from activating
/// the target window's menu bar after we swallowed the key between them.
pub fn mask_alt_menu() {
    send(&[ki(MASK_KEY, 0, 0), ki(MASK_KEY, 0, KEYEVENTF_KEYUP)]);
}

/// An unassigned virtual key.
pub const MASK_KEY: u16 = 0xE8;

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(v: &[INPUT]) -> Vec<(u16, u16, bool)> {
        v.iter()
            .map(|i| unsafe { (i.Anonymous.ki.wVk, i.Anonymous.ki.wScan, i.Anonymous.ki.dwFlags & KEYEVENTF_KEYUP != 0) })
            .collect()
    }

    #[test]
    fn edit_is_backspaces_then_utf16_units() {
        let e = Edit { backspaces: 2, insert: "ế😀".into(), replay_key: false, ..Edit::default() };
        let k = keys(&edit_inputs(&e, None, false));
        assert_eq!(k.len(), 2 * 2 + 3 * 2); // 2 backspaces, 3 UTF-16 units
        assert_eq!((k[0].0, k[0].2, k[1].2), (VK_BACK, false, true));
        assert_eq!(k[4], (0, 'ế' as u16, false));
        assert!(edit_inputs(&e, None, false).iter().all(|i| unsafe { i.Anonymous.ki.dwExtraInfo } == MAGIC));
    }

    #[test]
    fn suggestion_is_typed_over_before_deleting() {
        let e = Edit { backspaces: 1, insert: "ô".into(), ..Edit::default() };
        let k = keys(&edit_inputs(&e, None, true));
        let downs: Vec<(u16, u16)> = k.iter().filter(|x| !x.2).map(|x| (x.0, if x.0 == 0 { x.1 } else { 0 })).collect();
        assert_eq!(downs, [(0, PLACEHOLDER), (VK_BACK, 0), (VK_BACK, 0), (0, 'ô' as u16)]);
        // Nothing to delete: typing replaces a suggestion by itself.
        let e = Edit { insert: "ô".into(), ..Edit::default() };
        assert_eq!(edit_inputs(&e, None, true).len(), 2);
    }

    #[test]
    fn held_shift_is_released_around_deleting() {
        let v = erase(1, true, &[VK_LSHIFT]);
        let k: Vec<(u16, bool)> = keys(&v).iter().map(|x| (x.0, x.2)).collect();
        assert_eq!((k[0], k[k.len() - 1]), ((VK_LSHIFT, true), (VK_LSHIFT, false)));
        assert_eq!(k.iter().filter(|x| **x == (VK_BACK, false)).count(), 2);
        let tag = |i: &INPUT| unsafe { i.Anonymous.ki.dwExtraInfo };
        assert_eq!((tag(&v[0]), tag(&v[v.len() - 1])), (IF_DOWN, REPRESS));
    }

    #[test]
    fn caret_goes_back_after_text() {
        let e = Edit { insert: "ab".into(), caret_left: 1, ..Edit::default() };
        let k = keys(&edit_inputs(&e, None, false));
        assert_eq!(k.len(), 2 * 2 + 2);
        assert_eq!((k[4].0, k[4].2, k[5].2), (VK_LEFT, false, true));
    }

    #[test]
    fn line_breaks_are_typed_as_enter() {
        let e = Edit { backspaces: 0, insert: "a\r\nb\nc".into(), replay_key: false, macro_expansion: true, ..Edit::default() };
        let k = keys(&edit_inputs(&e, None, false));
        let downs: Vec<(u16, u16)> = k.iter().filter(|x| !x.2).map(|x| (x.0, if x.0 == 0 { x.1 } else { 0 })).collect();
        assert_eq!(downs, [(0, 'a' as u16), (VK_RETURN, 0), (0, 'b' as u16), (VK_RETURN, 0), (0, 'c' as u16)]);
    }

    #[test]
    fn replay_key_follows_text() {
        let enter = VKey { vk: VK_RETURN, scan: 0x1C, extended: false };
        let e = Edit { backspaces: 0, insert: "a".into(), replay_key: true, ..Edit::default() };
        let k = keys(&edit_inputs(&e, Some(enter), false));
        assert_eq!(&k[2..], &[(VK_RETURN, 0x1C, false), (VK_RETURN, 0x1C, true)]);
    }
}
