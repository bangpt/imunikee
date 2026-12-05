//! Raw clipboard access: lossless snapshots, restore, plain text get/set.
//!
//! Unlike `OleGetClipboard` (used by the earlier C++ attempt), a snapshot here
//! copies the bytes of every format eagerly. The OLE data object reads the
//! live clipboard lazily for non-OLE owners, so "restoring" it after we put
//! our own text there would restore our own text.

// Window handles are passed straight to the OS, never dereferenced here.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::time::Duration;
use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows_sys::Win32::Graphics::Gdi::{DeleteEnhMetaFile, GetEnhMetaFileBits, SetEnhMetaFileBits, HENHMETAFILE};
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Ole::*;

/// Snapshots bigger than this are not taken; the caller falls back to
/// direct input instead of risking a partial restore.
pub const MAX_SNAPSHOT_BYTES: usize = 64 << 20;

#[derive(Debug)]
pub enum ClipError {
    Busy,
    TooLarge,
    Unreadable,
    Write,
}

impl std::fmt::Display for ClipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ClipError::Busy => "the clipboard is locked by another program",
            ClipError::TooLarge => "the clipboard holds too much data to preserve safely",
            ClipError::Unreadable => "the clipboard content could not be read",
            ClipError::Write => "the clipboard could not be written",
        })
    }
}

/// Holds the clipboard open; closes it on drop.
pub struct Open(());

impl Open {
    /// `OpenClipboard` with retries: clipboard managers and the target app
    /// commonly hold it for a few milliseconds.
    pub fn new(owner: HWND) -> Result<Open, ClipError> {
        for attempt in 0..12u32 {
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Open(()));
            }
            wait_pumping_sent(2 + attempt * 3);
        }
        Err(ClipError::Busy)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}

/// Sleep, but keep handling messages other threads *send* to this one.
/// Whoever holds the clipboard may be blocked on us (asking us to render
/// our data, or telling us we lost ownership); plain sleeping would make
/// both sides wait for each other.
fn wait_pumping_sent(ms: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MsgWaitForMultipleObjects, PeekMessageW, MSG, PM_NOREMOVE, PM_QS_SENDMESSAGE, QS_SENDMESSAGE,
    };
    let deadline = std::time::Instant::now() + Duration::from_millis(ms as u64);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return;
        }
        unsafe {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, left.as_millis() as u32, QS_SENDMESSAGE);
            // Peeking dispatches pending sent messages; nothing is removed.
            let mut msg: MSG = std::mem::zeroed();
            PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
        }
    }
}

pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub fn owner() -> HWND {
    unsafe { GetClipboardOwner() }
}

fn registered(name: &str) -> u32 {
    let w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe { RegisterClipboardFormatW(w.as_ptr()) }
}

fn format_name(fmt: u32) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClipboardFormatNameW(fmt, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Formats that keep content out of clipboard history, cloud sync and
/// third-party clipboard managers.
pub struct PrivacyFormats {
    exclude_monitor: u32,
    history: u32,
    cloud: u32,
}

impl PrivacyFormats {
    pub fn get() -> &'static PrivacyFormats {
        use std::sync::OnceLock;
        static F: OnceLock<PrivacyFormats> = OnceLock::new();
        F.get_or_init(|| PrivacyFormats {
            exclude_monitor: registered("ExcludeClipboardContentFromMonitorProcessing"),
            history: registered("CanIncludeInClipboardHistory"),
            cloud: registered("CanUploadToCloudClipboard"),
        })
    }

    fn contains(&self, fmt: u32) -> bool {
        fmt == self.exclude_monitor || fmt == self.history || fmt == self.cloud
    }

    /// Must be called with the clipboard open and owned by us.
    pub fn set(&self) {
        for f in [self.exclude_monitor, self.history, self.cloud] {
            if let Some(h) = global_from(&0u32.to_le_bytes()) {
                if unsafe { SetClipboardData(f, h) }.is_null() {
                    unsafe { GlobalFree(h) };
                }
            }
        }
    }
}

pub fn global_from(bytes: &[u8]) -> Option<HANDLE> {
    unsafe {
        let h: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
        if h.is_null() {
            return None;
        }
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            GlobalFree(h);
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        GlobalUnlock(h);
        Some(h)
    }
}

fn global_bytes(h: HANDLE) -> Option<Vec<u8>> {
    unsafe {
        let size = GlobalSize(h);
        if size == 0 {
            return None;
        }
        let p = GlobalLock(h) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, size).to_vec();
        GlobalUnlock(h);
        Some(v)
    }
}

#[derive(Debug, Clone)]
enum Data {
    Global(Vec<u8>),
    EnhMetafile(Vec<u8>),
}

/// An eager, owned copy of everything on the clipboard.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    items: Vec<(u32, Data)>,
    /// Formats present on the clipboard that could not be carried over.
    pub skipped: usize,
}

impl Snapshot {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Copy the clipboard. Formats Windows synthesises from another format
    /// are skipped (they come back automatically); GDI handles are converted
    /// to their memory equivalents (`CF_BITMAP` -> `CF_DIB`,
    /// `CF_METAFILEPICT` -> `CF_ENHMETAFILE`).
    pub fn take(owner: HWND) -> Result<Snapshot, ClipError> {
        let _open = Open::new(owner)?;
        let privacy = PrivacyFormats::get();
        let (data_object, ole_private) = (registered("DataObject"), registered("Ole Private Data"));
        let mut snap = Snapshot::default();
        let (mut text_seen, mut image_seen, mut meta_seen) = (false, false, false);
        let mut total = 0usize;
        let mut present = 0usize;
        let mut fmt = 0u32;
        loop {
            fmt = unsafe { EnumClipboardFormats(fmt) };
            if fmt == 0 {
                break;
            }
            present += 1;
            let f = fmt as u16;
            // Pick the source format of each synthesis group (it enumerates first).
            let read_as = match f {
                CF_TEXT | CF_OEMTEXT | CF_UNICODETEXT => {
                    if std::mem::replace(&mut text_seen, true) {
                        continue;
                    }
                    fmt
                }
                CF_BITMAP | CF_DIB | CF_DIBV5 => {
                    if std::mem::replace(&mut image_seen, true) {
                        continue;
                    }
                    if f == CF_BITMAP { CF_DIB as u32 } else { fmt }
                }
                CF_METAFILEPICT | CF_ENHMETAFILE => {
                    if std::mem::replace(&mut meta_seen, true) {
                        continue;
                    }
                    CF_ENHMETAFILE as u32
                }
                // Handles we cannot copy: palettes, owner-display, private
                // and GDI-object ranges.
                CF_PALETTE | 0x80..=0x8F | 0x200..=0x3FF => {
                    snap.skipped += 1;
                    continue;
                }
                _ => fmt,
            };
            // OLE object pointers die with their owner; the plain formats
            // beside them carry the content.
            if fmt >= 0xC000 && (fmt == data_object || fmt == ole_private || format_name(fmt).is_empty()) {
                snap.skipped += 1;
                continue;
            }
            if privacy.contains(fmt) {
                continue;
            }
            let h = unsafe { GetClipboardData(read_as) };
            if h.is_null() {
                snap.skipped += 1;
                continue;
            }
            let data = if read_as == CF_ENHMETAFILE as u32 {
                let size = unsafe { GetEnhMetaFileBits(h as HENHMETAFILE, 0, std::ptr::null_mut()) };
                let mut v = vec![0u8; size as usize];
                if size == 0 || unsafe { GetEnhMetaFileBits(h as HENHMETAFILE, size, v.as_mut_ptr()) } != size {
                    snap.skipped += 1;
                    continue;
                }
                Data::EnhMetafile(v)
            } else {
                match global_bytes(h) {
                    Some(v) => Data::Global(v),
                    None => {
                        snap.skipped += 1;
                        continue;
                    }
                }
            };
            total += match &data {
                Data::Global(v) | Data::EnhMetafile(v) => v.len(),
            };
            if total > MAX_SNAPSHOT_BYTES {
                return Err(ClipError::TooLarge);
            }
            snap.items.push((read_as, data));
        }
        if present > 0 && snap.items.is_empty() && snap.skipped > 0 {
            return Err(ClipError::Unreadable);
        }
        Ok(snap)
    }

    /// Put the snapshot back. The restored content is marked so clipboard
    /// history and managers do not record it a second time.
    pub fn restore(&self, owner: HWND) -> Result<(), ClipError> {
        let _open = Open::new(owner)?;
        if unsafe { EmptyClipboard() } == 0 {
            return Err(ClipError::Write);
        }
        let mut ok = true;
        for (fmt, data) in &self.items {
            let h: HANDLE = match data {
                Data::Global(v) => match global_from(v) {
                    Some(h) => h,
                    None => {
                        ok = false;
                        continue;
                    }
                },
                Data::EnhMetafile(v) => unsafe { SetEnhMetaFileBits(v.len() as u32, v.as_ptr()) as HANDLE },
            };
            if h.is_null() || unsafe { SetClipboardData(*fmt, h) }.is_null() {
                ok = false;
                if !h.is_null() {
                    match data {
                        Data::Global(_) => unsafe { GlobalFree(h) },
                        Data::EnhMetafile(_) => {
                            unsafe { DeleteEnhMetaFile(h as HENHMETAFILE) };
                            std::ptr::null_mut()
                        }
                    };
                }
            }
        }
        if !self.items.is_empty() {
            PrivacyFormats::get().set();
        }
        if ok { Ok(()) } else { Err(ClipError::Write) }
    }
}

/// Text currently on the clipboard. With `legacy`, the `CF_TEXT` bytes are
/// returned as wire text (each byte as its cp1252 character), which is what
/// legacy Vietnamese charsets need.
pub fn get_text(legacy: bool) -> Result<Option<String>, ClipError> {
    let _open = Open::new(std::ptr::null_mut())?;
    unsafe {
        if legacy {
            let h = GetClipboardData(CF_TEXT as u32);
            if h.is_null() {
                return Ok(None);
            }
            let bytes = global_bytes(h).ok_or(ClipError::Unreadable)?;
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            Ok(Some(vnkey::Charset::wire_from_bytes(&bytes[..end])))
        } else {
            let h = GetClipboardData(CF_UNICODETEXT as u32);
            if h.is_null() {
                return Ok(None);
            }
            let bytes = global_bytes(h).ok_or(ClipError::Unreadable)?;
            let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
            Ok(Some(String::from_utf16_lossy(&units[..end])))
        }
    }
}

/// Clipboard text uses CRLF line breaks; a lone LF pastes as nothing (or
/// as one long line) in older programs.
pub fn crlf(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\n') {
        text.replace("\r\n", "\n").replace('\n', "\r\n").into()
    } else {
        text.into()
    }
}

pub fn utf16z(text: &str) -> Vec<u8> {
    text.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect()
}

pub fn bytesz(bytes: &[u8]) -> Vec<u8> {
    let mut v = bytes.to_vec();
    v.push(0);
    v
}

/// Replace the clipboard with text (explicit conversions: Toolkit, Ctrl+Shift+F9).
pub fn set_text(unicode: &str, legacy_bytes: Option<&[u8]>) -> Result<(), ClipError> {
    let _open = Open::new(std::ptr::null_mut())?;
    unsafe {
        if EmptyClipboard() == 0 {
            return Err(ClipError::Write);
        }
        let mut items = vec![(CF_UNICODETEXT as u32, utf16z(unicode))];
        if let Some(b) = legacy_bytes {
            items.push((CF_TEXT as u32, bytesz(b)));
        }
        for (fmt, data) in items {
            let h = global_from(&data).ok_or(ClipError::Write)?;
            if SetClipboardData(fmt, h).is_null() {
                GlobalFree(h);
                return Err(ClipError::Write);
            }
        }
    }
    Ok(())
}
