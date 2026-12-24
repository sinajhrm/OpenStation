//! The operating system's clipboard, for text: what OpenStation copies
//! reaches other programs (RAPID for targets, paths and moves; the text of
//! any field), and what other programs copied pastes here.
//!
//! eframe's own clipboard support (its `clipboard` feature, through
//! `arboard`) brings in crates under the Boost licence, which
//! `docs/conventions.md` does not allow; so on Windows this module talks
//! to the Win32 clipboard itself, through `windows-sys` (already in the
//! build through winit and wgpu). On other systems it has no clipboard
//! and the app keeps egui's in-app one (`docs/decisions.md`, ADR-012).
//!
//! A picture on the clipboard (M8-2a9, for the assistant) is read as the
//! Win32 format CF_DIB, "A memory object containing a BITMAPINFO structure
//! followed by the bitmap bits" (Microsoft's "Standard Clipboard Formats"
//! page, read 2026-12-24), and turned into pixels by [`rgba_from_dib`],
//! which is plain Rust and tested on every system with bitmaps the test
//! writes. Other systems have no picture from the clipboard here: drop the
//! file on the window instead.
//!
//! This and `osconsole` hold the application's `unsafe` code: Win32 calls,
//! each with the reason it is sound beside it, exercised by the module's
//! tests.

/// Whether this build reaches the system clipboard.
pub const AVAILABLE: bool = cfg!(windows);

/// The most bytes a clipboard bitmap may have to be read: a picture of
/// 8 192 x 8 192 pixels of 4 bytes and its header. Larger ones are refused
/// before they are copied.
// ASSUMPTION: an OpenStation choice (memory), not a documented limit.
pub const MAX_DIB_BYTES: usize = 8_192 * 8_192 * 4 + 4_096;

/// The most pixels a clipboard bitmap may have (an OpenStation choice: it
/// is made smaller before it is sent anyway).
const MAX_DIB_PIXELS: u64 = 8_192 * 8_192;

/// A bitmap's pixels: width, height and RGBA bytes, the top row first.
pub type Pixels = (usize, usize, Vec<u8>);

/// The picture on the system clipboard as pixels. `None` when the
/// clipboard holds no picture, or on a system without one here.
///
/// # Errors
/// (Inside the `Some`.) A picture this reader does not take: its format,
/// its size, or a damaged header; the sentence says which.
#[must_use]
pub fn get_image() -> Option<Result<Pixels, String>> {
    imp::get_dib().map(|r| r.and_then(|dib| rgba_from_dib(&dib)))
}

/// Whether the system clipboard holds a picture now (false on a system
/// without one here).
#[must_use]
pub fn holds_image() -> bool {
    imp::holds_dib()
}

fn dib_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn dib_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// One colour of a pixel by its mask, as 0..=255 (`None`: no such mask).
fn channel(px: u32, mask: u32) -> Option<u8> {
    if mask == 0 {
        return None;
    }
    let v = u64::from((px & mask) >> mask.trailing_zeros());
    let max = (1u64 << mask.count_ones()) - 1;
    u8::try_from(v * 255 / max).ok()
}

/// A packed device-independent bitmap (what CF_DIB holds) as pixels: width,
/// height and RGBA bytes, the top row first.
///
/// What is read, from Microsoft's pages on BITMAPINFOHEADER and
/// BITMAPV5HEADER (read 2026-12-24): the header's size `biSize` first
/// ("Applications should use this member to determine which bitmap
/// information header structure is being used"), then the width, the
/// height ("if biHeight is positive, the bitmap is a bottom-up DIB ... If
/// biHeight is negative, the bitmap is a top-down DIB"), the bits per pixel
/// and the compression. Taken: 24 and 32 bits per pixel uncompressed
/// (BI_RGB: blue, green, red, and for 32 bits "The high byte in each DWORD
/// is not used"), and 32 bits with colour masks (BI_BITFIELDS: "three DWORD
/// color masks (red, green, and blue, respectively)" after a 40-byte
/// header, or the header's own bV5RedMask ... bV5AlphaMask in a larger
/// one). A colour table of `biClrUsed` entries may sit before the bits.
/// Each row takes "the image width in bytes, rounded up to the nearest
/// DWORD". Other formats (a palette, 16 bits, compressed) are refused.
///
/// # Errors
/// A sentence that says what this bitmap is and why it is not read.
pub fn rgba_from_dib(dib: &[u8]) -> Result<Pixels, String> {
    use crate::i18n::{WorkText as W, fill, tw};
    let damaged = |why: &str| fill(tw(W::ClipPictureDamaged), &[why]);
    let short = || damaged("its header is cut short");
    let header = dib_u32(dib, 0).ok_or_else(short)? as usize;
    if header < 40 || header > dib.len() {
        return Err(damaged("its header size is not one Windows writes"));
    }
    let width = dib_u32(dib, 4).ok_or_else(short)? as i32;
    let height = dib_u32(dib, 8).ok_or_else(short)? as i32;
    let bits = dib_u16(dib, 14).ok_or_else(short)?;
    let compression = dib_u32(dib, 16).ok_or_else(short)?;
    let colours = dib_u32(dib, 32).ok_or_else(short)? as usize;
    if width <= 0 || height == 0 {
        return Err(damaged("its size is zero or negative"));
    }
    let (w, h) = (
        width.unsigned_abs() as usize,
        height.unsigned_abs() as usize,
    );
    if (w as u64) * (h as u64) > MAX_DIB_PIXELS {
        return Err(fill(
            tw(W::ClipPictureTooLarge),
            &[&w.to_string(), &h.to_string()],
        ));
    }
    const BI_RGB: u32 = 0;
    const BI_BITFIELDS: u32 = 3;
    // The masks (red, green, blue, alpha) and where the bits start.
    let (masks, after) = match (compression, bits) {
        (BI_RGB, 24) => (None, header),
        (BI_RGB, 32) => (Some([0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0]), header),
        (BI_BITFIELDS, 32) if header == 40 => {
            let m = |i: usize| dib_u32(dib, 40 + 4 * i).ok_or_else(short);
            (Some([m(0)?, m(1)?, m(2)?, 0]), 52)
        }
        (BI_BITFIELDS, 32) => {
            let m = |i: usize| dib_u32(dib, 40 + 4 * i).ok_or_else(short);
            let alpha = if header >= 56 { m(3)? } else { 0 };
            (Some([m(0)?, m(1)?, m(2)?, alpha]), header)
        }
        _ => {
            return Err(fill(
                tw(W::ClipPictureFormat),
                &[&bits.to_string(), &compression.to_string()],
            ));
        }
    };
    let start = colours
        .checked_mul(4)
        .and_then(|t| t.checked_add(after))
        .ok_or_else(short)?;
    let stride = (w * usize::from(bits)).div_ceil(32) * 4;
    let end = stride
        .checked_mul(h)
        .and_then(|n| n.checked_add(start))
        .ok_or_else(short)?;
    let pixels = dib
        .get(start..end)
        .ok_or_else(|| damaged("its pixels are cut short"))?;
    let mut rgba = Vec::with_capacity(w * h * 4);
    let mut any_alpha = false;
    for y in 0..h {
        // Bottom-up when the height is positive: the last row comes first.
        let row = if height > 0 { h - 1 - y } else { y };
        let line = &pixels[row * stride..row * stride + stride];
        for x in 0..w {
            match masks {
                None => {
                    let p = &line[x * 3..x * 3 + 3];
                    rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
                }
                Some([r, g, b, a]) => {
                    let p = &line[x * 4..x * 4 + 4];
                    let px = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                    let alpha = channel(px, a).unwrap_or(255);
                    any_alpha |= alpha != 0;
                    rgba.extend_from_slice(&[
                        channel(px, r).unwrap_or(0),
                        channel(px, g).unwrap_or(0),
                        channel(px, b).unwrap_or(0),
                        alpha,
                    ]);
                }
            }
        }
    }
    // ASSUMPTION: a bitmap whose alpha mask gives every pixel an alpha of
    // zero was written by a program that does not fill alpha, not meant to
    // be invisible: it is shown opaque (docs/decisions.md, package M8-2a9).
    if masks.is_some_and(|m| m[3] != 0) && !any_alpha {
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }
    Ok((w, h, rgba))
}

/// The text on the system clipboard, if it holds text (line ends as
/// `\n`).
#[must_use]
pub fn get_text() -> Option<String> {
    imp::get_text().map(|t| t.replace("\r\n", "\n"))
}

/// Put text on the system clipboard. False when the clipboard could not
/// be opened or written (another program holding it, say), or on a
/// system without one here.
pub fn set_text(text: &str) -> bool {
    // Windows programs expect CRLF line ends on the clipboard.
    let text = if cfg!(windows) {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_owned()
    };
    imp::set_text(&text)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
        OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

    /// The clipboard, open until dropped.
    struct Opened;

    impl Opened {
        /// Open it, trying for a moment: another program may be holding it.
        fn new() -> Option<Self> {
            for _ in 0..20 {
                // SAFETY: OpenClipboard takes an optional owner window; null
                // ties the clipboard to this task. Nothing is read through
                // a pointer.
                if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                    return Some(Self);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            None
        }
    }

    impl Drop for Opened {
        fn drop(&mut self) {
            // SAFETY: an `Opened` exists only after OpenClipboard
            // succeeded on this thread; closing it once is required.
            unsafe {
                CloseClipboard();
            }
        }
    }

    fn format() -> u32 {
        u32::from(CF_UNICODETEXT)
    }

    pub(super) fn get_text() -> Option<String> {
        // SAFETY: a query by format number; no pointers.
        if unsafe { IsClipboardFormatAvailable(format()) } == 0 {
            return None;
        }
        let _open = Opened::new()?;
        // SAFETY: the clipboard is open (`_open`); the handle it returns
        // belongs to the clipboard and stays valid until it is closed. We
        // only read through it.
        let handle = unsafe { GetClipboardData(format()) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: `handle` is the clipboard's global memory for
        // CF_UNICODETEXT; GlobalLock gives its first byte, or null.
        let ptr = unsafe { GlobalLock(handle) }.cast::<u16>();
        if ptr.is_null() {
            return None;
        }
        // SAFETY: GlobalSize is the size of that allocation in bytes; the
        // slice covers whole UTF-16 units inside it and lives only while
        // the memory is locked.
        let text = unsafe {
            let units = std::slice::from_raw_parts(ptr, GlobalSize(handle) / 2);
            let len = units.iter().position(|u| *u == 0).unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..len]);
            GlobalUnlock(handle);
            text
        };
        Some(text)
    }

    pub(super) fn set_text(text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let Some(_open) = Opened::new() else {
            return false;
        };
        // SAFETY: the clipboard is open (`_open`), as EmptyClipboard needs.
        if unsafe { EmptyClipboard() } == 0 {
            return false;
        }
        // SAFETY: a fresh movable allocation of the text's size in bytes;
        // null when the system has no memory for it.
        let mem: HGLOBAL = unsafe { GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) };
        if mem.is_null() {
            return false;
        }
        // SAFETY: `mem` is ours and unlocked; GlobalLock gives its first
        // byte, or null.
        let dst = unsafe { GlobalLock(mem) }.cast::<u16>();
        if dst.is_null() {
            // SAFETY: we still own `mem`; free it once.
            unsafe {
                GlobalFree(mem);
            }
            return false;
        }
        // SAFETY: `dst` holds `wide.len()` u16s (allocated above); the
        // source is our own vector, so the two do not overlap.
        unsafe {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            GlobalUnlock(mem);
        }
        // SAFETY: on success the system owns `mem`; on failure we still
        // do and free it.
        if unsafe { SetClipboardData(format(), mem) }.is_null() {
            unsafe {
                GlobalFree(mem);
            }
            return false;
        }
        true
    }

    fn dib_format() -> u32 {
        u32::from(windows_sys::Win32::System::Ole::CF_DIB)
    }

    pub(super) fn holds_dib() -> bool {
        // SAFETY: a query by format number; no pointers.
        unsafe { IsClipboardFormatAvailable(dib_format()) != 0 }
    }

    /// The clipboard's CF_DIB bytes, copied out while it is open.
    pub(super) fn get_dib() -> Option<Result<Vec<u8>, String>> {
        if !holds_dib() {
            return None;
        }
        let Some(_open) = Opened::new() else {
            return Some(Err(
                crate::i18n::tw(crate::i18n::WorkText::ClipPictureBusy).to_owned()
            ));
        };
        // SAFETY: the clipboard is open (`_open`); the handle it returns
        // belongs to the clipboard and stays valid until it is closed. We
        // only read through it.
        let handle = unsafe { GetClipboardData(dib_format()) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: the size in bytes of the clipboard's global memory; no
        // pointer is read.
        let size = unsafe { GlobalSize(handle) };
        if size > super::MAX_DIB_BYTES {
            return Some(Err(crate::i18n::fill(
                crate::i18n::tw(crate::i18n::WorkText::ClipPictureTooMany),
                &[&size.to_string()],
            )));
        }
        // SAFETY: `handle` is the clipboard's global memory for CF_DIB;
        // GlobalLock gives its first byte, or null.
        let ptr = unsafe { GlobalLock(handle) }.cast::<u8>();
        if ptr.is_null() {
            return None;
        }
        // SAFETY: `size` is the allocation's size (GlobalSize above); the
        // slice covers it only while the memory is locked and is copied out
        // before the unlock.
        let bytes = unsafe {
            let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
            GlobalUnlock(handle);
            bytes
        };
        Some(Ok(bytes))
    }

    /// Whether the clipboard holds something that is not text (an image,
    /// files): the test does not overwrite that.
    #[cfg(test)]
    pub(super) fn holds_other_than_text() -> bool {
        use windows_sys::Win32::System::DataExchange::CountClipboardFormats;
        // SAFETY: queries by number; no pointers.
        unsafe { CountClipboardFormats() > 0 && IsClipboardFormatAvailable(format()) == 0 }
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn get_text() -> Option<String> {
        None
    }

    pub(super) fn set_text(_text: &str) -> bool {
        false
    }

    /// No picture from the clipboard on this system: the panel says so and
    /// offers dropping the file instead.
    pub(super) fn holds_dib() -> bool {
        false
    }

    pub(super) fn get_dib() -> Option<Result<Vec<u8>, String>> {
        None
    }

    #[cfg(test)]
    pub(super) fn holds_other_than_text() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// A packed DIB written here: a BITMAPINFOHEADER of `header` bytes
    /// (40, or 124 for BITMAPV5HEADER), `extra` bytes after it (masks, a
    /// colour table), then rows of `bits` per pixel padded to 4 bytes.
    fn dib(
        header: u32,
        w: i32,
        h: i32,
        bits: u16,
        compression: u32,
        extra: &[u8],
        rows: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut b = vec![0u8; header as usize];
        b[0..4].copy_from_slice(&header.to_le_bytes());
        b[4..8].copy_from_slice(&w.to_le_bytes());
        b[8..12].copy_from_slice(&h.to_le_bytes());
        b[12..14].copy_from_slice(&1u16.to_le_bytes());
        b[14..16].copy_from_slice(&bits.to_le_bytes());
        b[16..20].copy_from_slice(&compression.to_le_bytes());
        b.extend_from_slice(extra);
        for r in rows {
            let mut r = r.clone();
            while r.len() % 4 != 0 {
                r.push(0xEE);
            }
            b.extend_from_slice(&r);
        }
        b
    }

    /// 24 bits, bottom-up: the last row in memory is the top row; rows are
    /// padded to whole DWORDs; blue, green, red become red, green, blue.
    #[test]
    fn a_24_bit_bottom_up_bitmap_reads_top_row_first() {
        // 2 x 2: memory row 0 is the bottom row.
        let bottom = vec![255, 0, 0, 0, 255, 0]; // blue, green
        let top = vec![0, 0, 255, 10, 20, 30]; // red, (30,20,10)
        let d = dib(40, 2, 2, 24, 0, &[], &[bottom, top]);
        let (w, h, rgba) = rgba_from_dib(&d).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(
            rgba,
            [
                255, 0, 0, 255, 30, 20, 10, 255, // top: red, (30,20,10)
                0, 0, 255, 255, 0, 255, 0, 255, // bottom: blue, green
            ]
        );
    }

    /// 32 bits BI_RGB, top-down (a negative height): the high byte is not
    /// used, so every pixel is opaque; a colour table before the bits is
    /// stepped over.
    #[test]
    fn a_32_bit_top_down_bitmap_ignores_the_high_byte() {
        let rows = vec![vec![1, 2, 3, 0, 4, 5, 6, 77]];
        let mut d = dib(40, 2, -1, 32, 0, &[9; 8], &rows);
        d[32..36].copy_from_slice(&2u32.to_le_bytes()); // two table entries
        let (w, h, rgba) = rgba_from_dib(&d).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(rgba, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    /// BI_BITFIELDS: three masks after a 40-byte header; inside a V5 header
    /// with its alpha mask; an alpha of zero everywhere is shown opaque.
    #[test]
    fn colour_masks_are_read_from_where_the_header_puts_them() {
        // 8-bit fields in another order than BI_RGB's: red in the low
        // byte, green next, blue in the third.
        let mut masks = Vec::new();
        for m in [0x0000_00FFu32, 0x0000_FF00, 0x00FF_0000] {
            masks.extend_from_slice(&m.to_le_bytes());
        }
        let rows = vec![vec![10, 20, 30, 0]];
        let d = dib(40, 1, 1, 32, 3, &masks, &rows);
        assert_eq!(rgba_from_dib(&d).unwrap().2, [10, 20, 30, 255]);
        // A V5 header: masks at bytes 40..56 of the header, alpha included.
        let rows = vec![vec![30, 20, 10, 128, 1, 2, 3, 0]];
        let mut d = dib(124, 2, 1, 32, 3, &[], &rows);
        for (i, m) in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000]
            .iter()
            .enumerate()
        {
            d[40 + 4 * i..44 + 4 * i].copy_from_slice(&m.to_le_bytes());
        }
        assert_eq!(rgba_from_dib(&d).unwrap().2, [10, 20, 30, 128, 3, 2, 1, 0]);
        // The same with no alpha anywhere: opaque.
        d[124 + 3] = 0;
        assert_eq!(
            rgba_from_dib(&d).unwrap().2,
            [10, 20, 30, 255, 3, 2, 1, 255]
        );
        // A 5-bit mask is scaled to 0..=255.
        assert_eq!(channel(0b11111, 0b11111), Some(255));
        assert_eq!(channel(0, 0), None);
    }

    /// Formats this reader does not take, and damaged bitmaps, are refused
    /// with a sentence; any cut of a good one is an error, not a panic.
    #[test]
    fn other_or_damaged_bitmaps_are_refused() {
        use crate::i18n::{WorkText as W, fill, tw};
        let eight = dib(40, 1, 1, 8, 0, &[0; 1024], &[vec![0]]);
        assert_eq!(
            rgba_from_dib(&eight).unwrap_err(),
            fill(tw(W::ClipPictureFormat), &["8", "0"])
        );
        let rle = dib(40, 1, 1, 24, 1, &[], &[vec![0, 0, 0]]);
        assert!(rgba_from_dib(&rle).is_err());
        let fields24 = dib(40, 1, 1, 24, 3, &[0; 12], &[vec![0, 0, 0]]);
        assert!(rgba_from_dib(&fields24).is_err());
        let zero = dib(40, 0, 1, 24, 0, &[], &[]);
        assert!(rgba_from_dib(&zero).unwrap_err().contains("zero"));
        let huge = dib(40, 100_000, 100_000, 24, 0, &[], &[]);
        assert_eq!(
            rgba_from_dib(&huge).unwrap_err(),
            fill(tw(W::ClipPictureTooLarge), &["100000", "100000"])
        );
        let good = dib(40, 3, 2, 24, 0, &[], &[vec![1; 9], vec![2; 9]]);
        assert!(rgba_from_dib(&good).is_ok());
        for n in 0..good.len() {
            assert!(rgba_from_dib(&good[..n]).is_err(), "cut to {n} bytes");
        }
        // A colour table count that runs past the end.
        let mut lost = good.clone();
        lost[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(rgba_from_dib(&lost).is_err());
    }

    /// Text goes out and comes back, Unicode included; the text that was
    /// there is put back afterwards. A clipboard holding an image or files
    /// is left alone (only reading is checked then).
    ///
    /// The system clipboard is the user's on a developer's computer: the
    /// probe would show in its clipboard history, and an empty clipboard
    /// would be left holding it. So the round trip runs only where
    /// `OPENSTATION_TEST_CLIPBOARD=1` says the clipboard is nobody's (CI's
    /// Windows job sets it for this one test); every other run returns
    /// here without reading or writing it.
    #[test]
    fn text_round_trips_through_the_system_clipboard_when_asked() {
        if !AVAILABLE {
            assert!(!set_text("x"));
            assert_eq!(get_text(), None);
            return;
        }
        if std::env::var_os("OPENSTATION_TEST_CLIPBOARD").is_none_or(|v| v != "1") {
            return;
        }
        let before = get_text();
        if imp::holds_other_than_text() {
            assert_eq!(before, None);
            return;
        }
        let probe = "MoveL Target_10, v200, z1, tool0; ! ° → ✓\nsecond line";
        assert!(set_text(probe));
        assert_eq!(get_text().as_deref(), Some(probe));
        if let Some(t) = before {
            assert!(set_text(&t));
            assert_eq!(get_text(), Some(t));
        }
    }
}
