//! Clipboard access that never destroys what the user had copied.
//!
//! Upstream thaikeyfix saved and restored only `get_text()`. Converting text
//! while an image, a copied file or formatted (rich) text sat on the
//! clipboard therefore wiped it, and a copy that failed could leave an
//! internal sentinel string behind for the user to paste later.
//!
//! This module instead:
//! * snapshots EVERY memory-backed clipboard format and restores them all;
//! * detects a finished Ctrl+C through the clipboard sequence number, so no
//!   sentinel text is ever written;
//! * marks everything it writes as private, so the temporary text never
//!   shows up in Windows clipboard history (Win+V) or cloud clipboard sync.

use std::{fmt, iter, ptr, thread, time::Duration};

use winapi::shared::minwindef::{HGLOBAL, UINT};
use winapi::shared::windef::HWND;
use winapi::um::winbase::{GlobalAlloc, GlobalFree, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use winapi::um::winuser::{
    CloseClipboard, CreateWindowExW, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    HWND_MESSAGE,
};

const CF_UNICODETEXT: UINT = 13;

/// Formats whose handle is a GDI object (or holds one), not plain memory —
/// their bytes cannot be copied and restored. Windows re-synthesizes the
/// common ones (e.g. CF_BITMAP from CF_DIB) on its own.
const CF_BITMAP: UINT = 2;
const CF_METAFILEPICT: UINT = 3;
const CF_PALETTE: UINT = 9;
const CF_ENHMETAFILE: UINT = 14;
const CF_OWNERDISPLAY: UINT = 0x0080;
const CF_DSPBITMAP: UINT = 0x0082;
const CF_DSPMETAFILEPICT: UINT = 0x0083;
const CF_DSPENHMETAFILE: UINT = 0x008E;
const CF_PRIVATE_RANGE: (UINT, UINT) = (0x0200, 0x02FF);
const CF_GDIOBJ_RANGE: (UINT, UINT) = (0x0300, 0x03FF);

/// Registered formats documented by Microsoft that keep clipboard content
/// out of clipboard history and cloud clipboard.
const PRIVATE_MARKERS: [&str; 3] = [
    "ExcludeClipboardContentFromMonitorProcessing",
    "CanIncludeInClipboardHistory",
    "CanUploadToCloudClipboard",
];

/// Another app may hold the clipboard open for a moment; retry this long.
const OPEN_ATTEMPTS: u32 = 25;
const OPEN_RETRY_MS: u64 = 8;

#[derive(Debug)]
pub enum ClipError {
    /// Another program kept the clipboard open.
    Busy,
    /// Windows refused the data we tried to put on the clipboard.
    Write,
}

impl fmt::Display for ClipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClipError::Busy => write!(f, "the clipboard is busy (another program has it open)"),
            ClipError::Write => write!(f, "could not write to the clipboard"),
        }
    }
}

impl std::error::Error for ClipError {}

/// Everything that was on the clipboard, format by format.
pub struct Snapshot {
    items: Vec<(UINT, Vec<u8>)>,
}

thread_local! {
    /// Hidden message-only window that owns the clipboard while we write to
    /// it (SetClipboardData is documented to need a real owner window).
    static OWNER: HWND = create_owner_window();
}

fn create_owner_window() -> HWND {
    let class = wide("STATIC");
    unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    }
}

/// RAII guard: the clipboard is open while this lives.
struct OpenClipboardGuard;

impl OpenClipboardGuard {
    fn open() -> Result<Self, ClipError> {
        let owner = OWNER.with(|h| *h);
        for _ in 0..OPEN_ATTEMPTS {
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(OpenClipboardGuard);
            }
            thread::sleep(Duration::from_millis(OPEN_RETRY_MS));
        }
        Err(ClipError::Busy)
    }
}

impl Drop for OpenClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

/// True for formats whose data is plain global memory we can copy back.
pub fn is_memory_format(fmt: UINT) -> bool {
    let in_range = |(lo, hi): (UINT, UINT)| (lo..=hi).contains(&fmt);
    !matches!(
        fmt,
        CF_BITMAP
            | CF_METAFILEPICT
            | CF_PALETTE
            | CF_ENHMETAFILE
            | CF_OWNERDISPLAY
            | CF_DSPBITMAP
            | CF_DSPMETAFILEPICT
            | CF_DSPENHMETAFILE
    ) && !in_range(CF_PRIVATE_RANGE)
        && !in_range(CF_GDIOBJ_RANGE)
}

/// Copy every memory-backed format currently on the clipboard.
pub fn snapshot() -> Result<Snapshot, ClipError> {
    let _open = OpenClipboardGuard::open()?;
    let mut items = Vec::new();
    let mut fmt: UINT = 0;
    loop {
        fmt = unsafe { EnumClipboardFormats(fmt) };
        if fmt == 0 {
            break;
        }
        if !is_memory_format(fmt) {
            continue;
        }
        let handle = unsafe { GetClipboardData(fmt) };
        if handle.is_null() {
            continue;
        }
        if let Some(bytes) = unsafe { read_global(handle) } {
            items.push((fmt, bytes));
        }
    }
    Ok(Snapshot { items })
}

/// Put a snapshot back exactly (an empty snapshot leaves the clipboard empty).
pub fn restore(snapshot: &Snapshot) -> Result<(), ClipError> {
    let _open = OpenClipboardGuard::open()?;
    unsafe {
        EmptyClipboard();
        if snapshot.items.is_empty() {
            return Ok(());
        }
        for (fmt, bytes) in &snapshot.items {
            put(*fmt, bytes);
        }
        // The original copy is already in Win+V history; don't add a duplicate.
        mark_private();
    }
    Ok(())
}

/// Replace the clipboard with `text`, hidden from history and cloud sync.
pub fn set_text_private(text: &str) -> Result<(), ClipError> {
    let _open = OpenClipboardGuard::open()?;
    unsafe {
        EmptyClipboard();
        if !put(CF_UNICODETEXT, &encode_utf16z(text)) {
            return Err(ClipError::Write);
        }
        mark_private();
    }
    Ok(())
}

/// The clipboard's plain text, if it has any.
pub fn get_text() -> Option<String> {
    let _open = OpenClipboardGuard::open().ok()?;
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) };
    if handle.is_null() {
        return None;
    }
    unsafe { read_global(handle) }.map(|bytes| decode_utf16z(&bytes))
}

/// Changes every time any program writes to the clipboard.
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// UTF-16LE bytes with a terminating NUL, as CF_UNICODETEXT expects.
pub fn encode_utf16z(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Decode CF_UNICODETEXT bytes, stopping at the first NUL.
pub fn decode_utf16z(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

unsafe fn mark_private() {
    for name in PRIVATE_MARKERS {
        let fmt = RegisterClipboardFormatW(wide(name).as_ptr());
        if fmt != 0 {
            put(fmt, &0u32.to_le_bytes());
        }
    }
}

/// Copy `bytes` into a new global block and hand it to the clipboard.
/// Must be called while the clipboard is open and emptied by us.
unsafe fn put(fmt: UINT, bytes: &[u8]) -> bool {
    let handle: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
    if handle.is_null() {
        return false;
    }
    let dst = GlobalLock(handle) as *mut u8;
    if dst.is_null() {
        GlobalFree(handle);
        return false;
    }
    ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
    GlobalUnlock(handle);
    if SetClipboardData(fmt, handle).is_null() {
        // Ownership did not pass to the clipboard, so the block is still ours.
        GlobalFree(handle);
        return false;
    }
    true
}

unsafe fn read_global(handle: HGLOBAL) -> Option<Vec<u8>> {
    let size = GlobalSize(handle);
    if size == 0 {
        return None;
    }
    let src = GlobalLock(handle) as *const u8;
    if src.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(src, size).to_vec();
    GlobalUnlock(handle);
    Some(bytes)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_roundtrip_keeps_thai_and_english() {
        let text = "สวัสดี hello ๑๒๓";
        assert_eq!(decode_utf16z(&encode_utf16z(text)), text);
    }

    #[test]
    fn decode_stops_at_first_nul() {
        let mut bytes = encode_utf16z("abc");
        bytes.extend(encode_utf16z("junk"));
        assert_eq!(decode_utf16z(&bytes), "abc");
    }

    #[test]
    fn gdi_formats_are_skipped_memory_formats_kept() {
        assert!(is_memory_format(CF_UNICODETEXT));
        assert!(is_memory_format(8)); // CF_DIB
        assert!(is_memory_format(15)); // CF_HDROP (copied files)
        assert!(is_memory_format(0xC0FF)); // a registered format (HTML, RTF...)
        assert!(!is_memory_format(CF_BITMAP));
        assert!(!is_memory_format(CF_ENHMETAFILE));
        assert!(!is_memory_format(0x0250)); // private range
        assert!(!is_memory_format(0x0350)); // GDI object range
    }

    /// Touches the REAL clipboard, so it is opt-in:
    /// `cargo test -- --ignored`. It saves and restores whatever you had.
    #[test]
    #[ignore]
    fn snapshot_restore_roundtrip_on_real_clipboard() {
        let original = snapshot().expect("snapshot original");
        set_text_private("thaikeyfix test ทดสอบ").expect("set");
        let saved = snapshot().expect("snapshot test text");
        set_text_private("overwritten").expect("overwrite");
        restore(&saved).expect("restore");
        assert_eq!(get_text().as_deref(), Some("thaikeyfix test ทดสอบ"));
        restore(&original).expect("restore original");
    }
}
