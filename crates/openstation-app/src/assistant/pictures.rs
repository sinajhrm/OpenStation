//! Pictures the user sends with a question (M8-2a9): a file dropped on the
//! window or chosen, the picture on the clipboard, a picture of the 3D view.
//!
//! The limits, all from Anthropic's vision page (read 2026-12-23), the one
//! provider whose limits were sourced: the four formats it takes ("Claude
//! supports JPEG, PNG, GIF, and WebP images"), at most 8000 pixels on a side
//! ("The maximum dimensions for each image are 8000x8000 px."), and the
//! smallest size cap it documents, "5 MB (base64-encoded) on Amazon
//! Bedrock" (the Claude API takes 10 MB), so one cap holds for every
//! provider. OpenAI's, Gemini's and local servers' own limits were not read:
//! OpenStation applies the same limits to them (an OpenStation choice).
//!
//! A picture's bytes are the user's data: they go to the provider and into
//! the kept chat, never into an error, a status line or a log. Errors and
//! `Debug` name the picture, its format and its size only.

use crate::i18n::{WorkText as W, fill, tw};
use crate::imgsize::{self, HeaderError, PictureKind};
use ai_core::chat::Part;
use std::io::Read as _;
use std::path::Path;

/// The most pixels on a side ("8000x8000 px", Anthropic's vision page).
pub const MAX_SIDE: u32 = 8000;

/// The most base64 characters of one picture: "5 MB (base64-encoded)", the
/// smallest documented cap.
// ASSUMPTION: "MB" read as 1 000 000 bytes, the smaller of the two readings
// (docs/decisions.md, package M8-2a9).
pub const MAX_BASE64: usize = 5_000_000;

/// The most bytes of one picture file: what encodes to [`MAX_BASE64`]
/// base64 characters (3 bytes become 4), 3.75 MB.
pub const MAX_BYTES: usize = MAX_BASE64 / 4 * 3;

/// The most pictures with one message.
// ASSUMPTION: an OpenStation choice, not a provider's documented limit (none
// was read for a count): each picture counts in the context meter as about
// 1 600 tokens, so ten fill a small context already.
pub const MAX_PICTURES: usize = 10;

/// The most visual tokens a pasted bitmap keeps: larger ones are made
/// smaller first, by the formula of Anthropic's vision page ("An image,
/// therefore, costs ⌈width / 28⌉ × ⌈height / 28⌉ visual tokens.").
pub const PASTE_TOKENS: u64 = 1_600;

/// One picture ready to send: its format and size, and its bytes as base64
/// (private: only [`Picture::part`] hands them on).
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// What the user sees it called: the file's name, "clipboard", "3D view".
    pub name: String,
    /// Its format.
    pub kind: PictureKind,
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// Its size in bytes (before base64).
    pub bytes: usize,
    data: String,
}

/// Names, formats and sizes only: never the picture itself.
impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

/// A size in bytes in a few characters: `820 bytes`, `410 KB`, `3.75 MB`
/// (1 KB = 1 000 bytes).
#[must_use]
pub fn shown_size(bytes: usize) -> String {
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{} KB", bytes / 1_000),
        _ => format!("{:.2} MB", bytes as f64 / 1_000_000.0),
    }
}

/// The visual tokens of a picture `w` x `h`: ⌈w / 28⌉ × ⌈h / 28⌉.
#[must_use]
pub fn visual_tokens(w: u32, h: u32) -> u64 {
    u64::from(w.div_ceil(28)) * u64::from(h.div_ceil(28))
}

/// The largest size of the same shape (each side scaled by one factor,
/// rounded down, at least 1) that costs at most `max` visual tokens and is
/// at most [`MAX_SIDE`] on a side; the size itself when it already does.
#[must_use]
pub fn fit_to_tokens(w: u32, h: u32, max: u64) -> (u32, u32) {
    let fits = |a: u32, b: u32| visual_tokens(a, b) <= max && a <= MAX_SIDE && b <= MAX_SIDE;
    if w == 0 || h == 0 || fits(w, h) {
        return (w, h);
    }
    let at = |s: f64| {
        let side = |n: u32| ((f64::from(n) * s).floor() as u32).max(1);
        (side(w), side(h))
    };
    // The tokens grow with the factor, so halving finds the largest that
    // fits; 1x1 always does.
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        let (a, b) = at(mid);
        if fits(a, b) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    at(lo)
}

/// `rgba` (`w` x `h`, 4 bytes a pixel, the top row first) made `nw` x `nh`
/// by averaging the pixels each new one covers (whole numbers only, so the
/// result is the same on every system).
#[must_use]
pub fn shrink_rgba(w: usize, h: usize, rgba: &[u8], nw: usize, nh: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(nw * nh * 4);
    if w == 0 || h == 0 || nw == 0 || nh == 0 || rgba.len() < w * h * 4 {
        return out;
    }
    let span = |i: usize, n: usize, of: usize| {
        let a = i * of / n;
        let b = ((i + 1) * of / n).max(a + 1).min(of);
        (a, b)
    };
    for y in 0..nh {
        let (y0, y1) = span(y, nh, h);
        for x in 0..nw {
            let (x0, x1) = span(x, nw, w);
            let mut sum = [0u64; 4];
            for row in y0..y1 {
                for col in x0..x1 {
                    let p = (row * w + col) * 4;
                    for (s, v) in sum.iter_mut().zip(&rgba[p..p + 4]) {
                        *s += u64::from(*v);
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u64;
            out.extend(sum.iter().map(|s| u8::try_from(s / n).unwrap_or(u8::MAX)));
        }
    }
    out
}

/// More pictures than one message takes: the sentence that says so.
///
/// # Errors
/// More than [`MAX_PICTURES`].
pub fn check_count(n: usize) -> Result<(), String> {
    if n > MAX_PICTURES {
        return Err(fill(
            tw(W::PicTooMany),
            &[&MAX_PICTURES.to_string(), &n.to_string()],
        ));
    }
    Ok(())
}

/// A file name the window sends to the assistant when it is dropped: one of
/// the four formats by its extension (its bytes are checked when it is
/// read).
#[must_use]
pub fn is_picture_path(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp"
        )
    })
}

impl Picture {
    /// Its media type (`image/png` ...).
    #[must_use]
    pub fn media_type(&self) -> &'static str {
        self.kind.media_type()
    }

    /// The picture as a message part, for the provider.
    #[must_use]
    pub fn part(&self) -> Part {
        Part::Image {
            media_type: self.media_type().to_owned(),
            data: self.data.clone(),
        }
    }

    /// What the panel shows of it: `photo.png, 1280 x 800, 410 KB`.
    #[must_use]
    pub fn label(&self) -> String {
        format!(
            "{}, {} x {}, {}",
            self.name,
            self.width,
            self.height,
            shown_size(self.bytes)
        )
    }

    /// A picture from a file's bytes: one of the four formats, within the
    /// limits.
    ///
    /// # Errors
    /// Not a picture, a damaged header, too many pixels or too many bytes;
    /// the sentence names `name`.
    pub fn from_bytes(name: &str, bytes: &[u8]) -> Result<Self, String> {
        let (kind, width, height) = imgsize::size_of(bytes).map_err(|e| match e {
            HeaderError::NotAPicture => fill(tw(W::PicNotPicture), &[name]),
            HeaderError::Damaged(..) => fill(tw(W::PicDamaged), &[name, &e.to_string()]),
        })?;
        if width > MAX_SIDE || height > MAX_SIDE {
            return Err(fill(
                tw(W::PicTooWide),
                &[
                    name,
                    &width.to_string(),
                    &height.to_string(),
                    &MAX_SIDE.to_string(),
                ],
            ));
        }
        if bytes.len() > MAX_BYTES {
            return Err(too_big(name, bytes.len()));
        }
        Ok(Self {
            name: name.to_owned(),
            kind,
            width,
            height,
            bytes: bytes.len(),
            data: codec::base64::encode(bytes),
        })
    }

    /// A picture file: its size is checked before it is read.
    ///
    /// # Errors
    /// The file cannot be read, or [`Picture::from_bytes`]'s.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let cannot = |e: std::io::Error| fill(tw(W::PicCannotRead), &[&name, &e.to_string()]);
        let file = std::fs::File::open(path).map_err(cannot)?;
        let len = file.metadata().map_err(cannot)?.len();
        if len > MAX_BYTES as u64 {
            return Err(too_big(&name, usize::try_from(len).unwrap_or(usize::MAX)));
        }
        let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
        file.take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(cannot)?;
        Self::from_bytes(&name, &bytes)
    }

    /// A bitmap (the clipboard's): made smaller until it costs at most
    /// [`PASTE_TOKENS`] visual tokens, then written as a PNG; a PNG still
    /// over [`MAX_BYTES`] (a noisy photo compresses little) is made smaller
    /// again, half the tokens each time, a few times at most.
    ///
    /// # Errors
    /// `rgba` does not hold `w` x `h` pixels, or the PNG is over the limits.
    pub fn from_rgba(name: &str, w: usize, h: usize, rgba: &[u8]) -> Result<Self, String> {
        let (Ok(w32), Ok(h32)) = (u32::try_from(w), u32::try_from(h)) else {
            return Err(fill(tw(W::PicDamaged), &[name, "its size is out of range"]));
        };
        if w == 0 || h == 0 || w.checked_mul(h).and_then(|n| n.checked_mul(4)) != Some(rgba.len()) {
            return Err(fill(
                tw(W::PicDamaged),
                &[name, "its pixels do not match its size"],
            ));
        }
        let mut budget = PASTE_TOKENS;
        loop {
            let (nw, nh) = fit_to_tokens(w32, h32, budget);
            let png = if (nw, nh) == (w32, h32) {
                crate::shot::encode_png_small(w, h, rgba)
            } else {
                let (nw, nh) = (nw as usize, nh as usize);
                crate::shot::encode_png_small(nw, nh, &shrink_rgba(w, h, rgba, nw, nh))
            }
            .map_err(|e| fill(tw(W::PicDamaged), &[name, &e.to_string()]))?;
            // Half the tokens is about half the pixels and half the bytes:
            // six halvings (25 tokens, about 140 x 140) fit any bitmap.
            if png.len() <= MAX_BYTES || budget <= PASTE_TOKENS / 64 || (nw, nh) == (1, 1) {
                return Self::from_bytes(name, &png);
            }
            budget /= 2;
        }
    }

    /// A picture already in a message (a declined request's, a picture of
    /// the 3D view), to attach again.
    #[must_use]
    pub fn from_part(part: &Part, name: &str) -> Option<Self> {
        let Part::Image { data, .. } = part else {
            return None;
        };
        let bytes = codec::base64::decode(data)?;
        Self::from_bytes(name, &bytes).ok()
    }
}

/// The sentence for a picture over [`MAX_BYTES`]: both sizes short, or in
/// whole bytes when the short forms read the same (`3.75 MB` both).
fn too_big(name: &str, bytes: usize) -> String {
    let (mut have, mut cap) = (shown_size(bytes), shown_size(MAX_BYTES));
    if have == cap {
        have = format!("{bytes} bytes");
        cap = format!("{MAX_BYTES} bytes");
    }
    fill(tw(W::PicTooBig), &[name, &have, &cap])
}

/// The picture files of `ai.ask images=`: paths separated by `;`, each read
/// and checked.
///
/// # Errors
/// The first file that cannot be sent, or more than [`MAX_PICTURES`].
pub fn from_list(list: &str) -> Result<Vec<Picture>, String> {
    let paths: Vec<&str> = list
        .split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    check_count(paths.len())?;
    paths
        .iter()
        .map(|p| Picture::from_file(Path::new(p)))
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::imgsize::samples;

    /// A real (decodable) PNG `w` x `h` from the app's own writer.
    fn png(w: usize, h: usize) -> Vec<u8> {
        let rgba: Vec<u8> = (0..w * h)
            .flat_map(|i| [(i % 251) as u8, 40, 90, 255])
            .collect();
        crate::shot::encode_png_small(w, h, &rgba).unwrap()
    }

    /// Over 8000 pixels on a side, or over 3.75 MB, is refused with a
    /// sentence that names the picture and its size, never its bytes; at
    /// the limits it is taken.
    #[test]
    fn oversized_picture_is_refused() {
        let wide = samples::png(8001, 10);
        let e = Picture::from_bytes("wide.png", &wide).unwrap_err();
        assert_eq!(
            e,
            fill(tw(W::PicTooWide), &["wide.png", "8001", "10", "8000"])
        );
        let tall = samples::webp_extended(20, 9000);
        assert!(
            Picture::from_bytes("tall.webp", &tall)
                .unwrap_err()
                .contains("9000")
        );
        let ok = samples::png(8000, 8000);
        assert_eq!(Picture::from_bytes("ok.png", &ok).unwrap().width, 8000);
        // One byte over the cap: refused; at the cap: taken.
        let mut big = samples::jpeg(100, 100);
        big.resize(4_200_000, 0);
        let e = Picture::from_bytes("photo.jpg", &big).unwrap_err();
        assert_eq!(
            e,
            fill(tw(W::PicTooBig), &["photo.jpg", "4.20 MB", "3.75 MB"])
        );
        big.truncate(MAX_BYTES + 1);
        // Just over the cap, both sizes would read 3.75 MB: whole bytes.
        assert_eq!(
            Picture::from_bytes("photo.jpg", &big).unwrap_err(),
            fill(
                tw(W::PicTooBig),
                &["photo.jpg", "3750001 bytes", "3750000 bytes"]
            )
        );
        big.truncate(MAX_BYTES);
        let p = Picture::from_bytes("photo.jpg", &big).unwrap();
        assert_eq!(p.part_len(), MAX_BASE64);
        assert_eq!((p.kind, p.width, p.height), (PictureKind::Jpeg, 100, 100));
        // Neither the error nor Debug carries the bytes.
        let shown = format!("{p:?}");
        assert!(
            shown.contains("photo.jpg") && !shown.contains(&p.data[..16]),
            "{shown}"
        );
        // Not a picture, a damaged one.
        assert_eq!(
            Picture::from_bytes("part.stl", b"solid x\n").unwrap_err(),
            fill(tw(W::PicNotPicture), &["part.stl"])
        );
        let e = Picture::from_bytes("cut.png", &samples::png(5, 5)[..14]).unwrap_err();
        assert!(e.starts_with("cut.png: a damaged PNG picture"), "{e}");
        // Too many for one message.
        assert!(check_count(MAX_PICTURES).is_ok());
        assert_eq!(
            check_count(MAX_PICTURES + 1).unwrap_err(),
            fill(tw(W::PicTooMany), &["10", "11"])
        );
    }

    /// A file larger than the cap is refused from its size, before it is
    /// read; a good file is read and sent as it is.
    #[test]
    fn picture_files_are_checked_before_reading() {
        let dir = std::env::temp_dir().join(format!("openstation-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("view.png");
        let bytes = png(30, 20);
        std::fs::write(&good, &bytes).unwrap();
        let p = Picture::from_file(&good).unwrap();
        assert_eq!((p.name.as_str(), p.width, p.height), ("view.png", 30, 20));
        let Part::Image { media_type, data } = p.part() else {
            panic!("not a picture part");
        };
        assert_eq!(media_type, "image/png");
        assert_eq!(codec::base64::decode(&data).unwrap(), bytes);
        let huge = dir.join("huge.png");
        let f = std::fs::File::create(&huge).unwrap();
        f.set_len(MAX_BYTES as u64 + 10).unwrap();
        drop(f);
        let e = Picture::from_file(&huge).unwrap_err();
        assert!(e.starts_with("huge.png: 3750010 bytes is more than"), "{e}");
        let missing = Picture::from_file(&dir.join("none.png")).unwrap_err();
        assert!(missing.starts_with("none.png: cannot be read"), "{missing}");
        // The list of `ai.ask images=`.
        let both = from_list(&format!(" {} ;{};", good.display(), good.display())).unwrap();
        assert_eq!(both.len(), 2);
        assert!(from_list(&format!("{};{}", good.display(), huge.display())).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(is_picture_path(Path::new("a/B.JPEG")));
        assert!(!is_picture_path(Path::new("a/b.stl")));
    }

    /// Visual tokens by the documented formula; a large bitmap is made
    /// smaller to fit them, keeping its shape.
    #[test]
    fn pasted_bitmaps_fit_the_token_budget() {
        assert_eq!(visual_tokens(28, 28), 1);
        assert_eq!(visual_tokens(29, 28), 2);
        assert_eq!(visual_tokens(1120, 1120), 1600);
        assert_eq!(fit_to_tokens(1120, 1120, 1600), (1120, 1120));
        assert_eq!(fit_to_tokens(800, 600, 1600), (800, 600));
        let (w, h) = fit_to_tokens(3840, 2160, 1600);
        // Within the budget and close to it (the largest that fits is at
        // most one row or column of tiles below it).
        assert!(visual_tokens(w, h) <= 1600, "{w}x{h}");
        assert!(visual_tokens(w, h) > 1500, "{w}x{h} is not the largest");
        // Its shape is kept to within a pixel.
        assert!((f64::from(w) / f64::from(h) - 3840.0 / 2160.0).abs() < 0.01);
        // A thin strip is limited by the side limit and the tokens.
        let (w, h) = fit_to_tokens(100_000, 1, 1600);
        assert!(w <= MAX_SIDE && h == 1 && visual_tokens(w, h) <= 1600);
        // A 4x2 picture averaged into 2x1: whole numbers only.
        let rgba = [
            10, 0, 0, 255, 20, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, //
            30, 0, 0, 255, 40, 0, 0, 255, 100, 100, 100, 100, 200, 200, 200, 200,
        ];
        assert_eq!(
            shrink_rgba(4, 2, &rgba, 2, 1),
            [25, 0, 0, 255, 75, 75, 75, 75]
        );
        // From pixels to a PNG under the budget.
        let rgba: Vec<u8> = (0..2400 * 1200)
            .flat_map(|i| [(i % 7) as u8, 1, 2, 255])
            .collect();
        let p = Picture::from_rgba("clipboard", 2400, 1200, &rgba).unwrap();
        assert!(visual_tokens(p.width, p.height) <= PASTE_TOKENS, "{p:?}");
        assert_eq!(p.kind, PictureKind::Png);
        assert!(Picture::from_rgba("clipboard", 3, 3, &[0; 8]).is_err());
        // A picture of a message comes back as the same picture.
        let again = Picture::from_part(&p.part(), "clipboard").unwrap();
        assert_eq!(again, p);
        assert!(Picture::from_part(&Part::Text("x".into()), "x").is_none());
    }

    /// A noisy bitmap at the token budget (1120 x 1120) compresses so little
    /// that its PNG is over 3.75 MB: the paste makes it smaller again
    /// instead of refusing it with a sentence the user cannot act on.
    #[test]
    fn a_noisy_pasted_bitmap_is_made_smaller_until_it_fits() {
        let (w, h) = (1120_usize, 1120_usize);
        // Pseudo-random bytes (xorshift), the same on every system.
        let mut x: u32 = 0x9E37_79B9;
        let rgba: Vec<u8> = (0..w * h * 4)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8
            })
            .collect();
        // At the budget already, and too many bytes as one PNG.
        assert_eq!(visual_tokens(1120, 1120), PASTE_TOKENS);
        let whole = crate::shot::encode_png_small(w, h, &rgba).unwrap();
        assert!(whole.len() > MAX_BYTES, "{} bytes", whole.len());
        let p = Picture::from_rgba("clipboard", w, h, &rgba).unwrap();
        assert!(p.bytes <= MAX_BYTES, "{p:?}");
        assert!(p.width < 1120 && p.height < 1120, "{p:?}");
        // Halved once is enough here: the largest that fits, not a thumbnail.
        assert!(visual_tokens(p.width, p.height) > PASTE_TOKENS / 4, "{p:?}");
    }

    impl Picture {
        /// The base64 characters it sends.
        fn part_len(&self) -> usize {
            self.data.len()
        }
    }
}
