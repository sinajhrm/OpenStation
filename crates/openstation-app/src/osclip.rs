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
//! This is the only `unsafe` code of the project: Win32 calls, each with
//! the reason it is sound beside it, exercised by this module's test.

/// Whether this build reaches the system clipboard.
pub const AVAILABLE: bool = cfg!(windows);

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

    #[cfg(test)]
    pub(super) fn holds_other_than_text() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// Text goes out and comes back, Unicode included; the user's text is
    /// put back afterwards. A clipboard holding an image or files is left
    /// alone (only reading is checked then).
    #[test]
    fn text_round_trips_through_the_system_clipboard() {
        if !AVAILABLE {
            assert!(!set_text("x"));
            assert_eq!(get_text(), None);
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
