//! The kind and the size of a picture file from its first bytes: PNG, JPEG,
//! GIF and WebP, the four kinds the providers take ("Claude supports JPEG,
//! PNG, GIF, and WebP images", Anthropic's vision page, read 2026-12-23).
//! OpenStation reads only the headers (it has no picture decoder): enough to
//! say what a file is, refuse one that is too large before it is sent, and
//! show its size.
//!
//! Where each size sits, by format:
//! - PNG (W3C PNG specification, third edition): the signature
//!   `89 50 4E 47 0D 0A 1A 0A`; "The IHDR chunk shall be the first chunk";
//!   its first fields are Width (4 bytes) and Height (4 bytes); "All
//!   integers that require more than one byte shall be in network byte
//!   order"; for both, "Zero is an invalid value".
//! - GIF (GIF89a specification, W3C copy): the header "GIF" and the version
//!   "87a" or "89a", then the Logical Screen Descriptor, whose Logical Screen
//!   Width and Height are its first two unsigned 2-byte fields;
//!   "Multi-byte numeric fields are ordered Least Significant Byte first."
//! - WebP (RFC 9649): "RIFF", the file size, "WEBP", then chunks of an
//!   8-byte header (FourCC, little-endian size) and the payload. `VP8X`:
//!   a flags byte, three reserved bytes, then "Canvas Width Minus One: 24
//!   bits" and "Canvas Height Minus One: 24 bits" (little-endian, "The
//!   format is defined using little-endian byte ordering"). `VP8L`: the
//!   "1-byte signature 0x2f", then `image_width = ReadBits(14) + 1` and
//!   `image_height = ReadBits(14) + 1`, bits read "least-significant-bit-
//!   first". `VP8 `: "the VP8 frame header contains the VP8 frame width and
//!   height" (RFC 9649); RFC 6386 section 9.1: a 3-byte frame tag whose
//!   frame type bit is "0 for key frames", then for key frames the start
//!   code `9d 01 2a` and two 16-bit fields "(2 bits Horizontal Scale << 14)
//!   | Width (14 bits)" and the same for the height.
//! - JPEG: see [`jpeg_size`].
//!
//! Every reader takes any bytes: a short or damaged header is an error that
//! says what is wrong, never a panic.

/// The picture formats OpenStation sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureKind {
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
    /// GIF.
    Gif,
    /// WebP.
    Webp,
}

impl PictureKind {
    /// The media type the providers are told.
    #[must_use]
    pub fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
        }
    }

    /// Its name in a sentence.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Gif => "GIF",
            Self::Webp => "WebP",
        }
    }

    /// The kind a media type names (`image/png` ...), if it is one of the
    /// four.
    #[must_use]
    pub fn of_media_type(media_type: &str) -> Option<Self> {
        match media_type.trim().to_ascii_lowercase().as_str() {
            "image/png" => Some(Self::Png),
            "image/jpeg" | "image/jpg" => Some(Self::Jpeg),
            "image/gif" => Some(Self::Gif),
            "image/webp" => Some(Self::Webp),
            _ => None,
        }
    }
}

/// The PNG signature.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// What a picture's header says, or why it says nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderError {
    /// Not one of the four formats.
    NotAPicture,
    /// One of them, damaged: what is wrong.
    Damaged(PictureKind, &'static str),
}

impl std::fmt::Display for HeaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAPicture => write!(f, "not a PNG, JPEG, GIF or WebP picture"),
            Self::Damaged(kind, why) => write!(f, "a damaged {} picture: {why}", kind.name()),
        }
    }
}

impl std::error::Error for HeaderError {}

/// The format of `bytes` by its first bytes (its "magic").
#[must_use]
pub fn kind_of(bytes: &[u8]) -> Option<PictureKind> {
    if bytes.starts_with(&PNG_SIGNATURE) {
        Some(PictureKind::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(PictureKind::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(PictureKind::Gif)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(PictureKind::Webp)
    } else {
        None
    }
}

/// The format, width and height of a picture, from its header.
///
/// # Errors
/// [`HeaderError::NotAPicture`] for any other file, [`HeaderError::Damaged`]
/// when the header is cut short or holds a size of zero.
pub fn size_of(bytes: &[u8]) -> Result<(PictureKind, u32, u32), HeaderError> {
    let kind = kind_of(bytes).ok_or(HeaderError::NotAPicture)?;
    let damaged = |why| HeaderError::Damaged(kind, why);
    let (w, h) = match kind {
        PictureKind::Png => png_size(bytes).map_err(damaged)?,
        PictureKind::Jpeg => jpeg_size(bytes).map_err(damaged)?,
        PictureKind::Gif => gif_size(bytes).map_err(damaged)?,
        PictureKind::Webp => webp_size(bytes).map_err(damaged)?,
    };
    if w == 0 || h == 0 {
        return Err(damaged("its size is zero"));
    }
    Ok((kind, w, h))
}

fn be16(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 2)?;
    Some(u32::from(u16::from_be_bytes([s[0], s[1]])))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn le16(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 2)?;
    Some(u32::from(u16::from_le_bytes([s[0], s[1]])))
}

fn le24(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 3)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], 0]))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// The IHDR chunk follows the signature: its length (4 bytes), its type,
/// then Width and Height.
fn png_size(b: &[u8]) -> Result<(u32, u32), &'static str> {
    if b.get(12..16) != Some(b"IHDR".as_slice()) {
        return Err(if b.len() < 16 {
            "it ends inside its header"
        } else {
            "its first chunk is not IHDR"
        });
    }
    match (be32(b, 16), be32(b, 20)) {
        (Some(w), Some(h)) => Ok((w, h)),
        _ => Err("it ends inside its header"),
    }
}

fn gif_size(b: &[u8]) -> Result<(u32, u32), &'static str> {
    match (le16(b, 6), le16(b, 8)) {
        (Some(w), Some(h)) => Ok((w, h)),
        _ => Err("it ends inside its header"),
    }
}

/// The first chunk after `RIFF size WEBP` says the size.
fn webp_size(b: &[u8]) -> Result<(u32, u32), &'static str> {
    const SHORT: &str = "it ends inside its first chunk";
    let fourcc = b.get(12..16).ok_or(SHORT)?;
    let payload = b.get(20..).ok_or(SHORT)?;
    match fourcc {
        b"VP8X" => match (le24(payload, 4), le24(payload, 7)) {
            (Some(w), Some(h)) => Ok((w + 1, h + 1)),
            _ => Err(SHORT),
        },
        b"VP8L" => {
            if payload.first() != Some(&0x2F) {
                return Err("its lossless image does not start with its signature");
            }
            let bits = le32(payload, 1).ok_or(SHORT)?;
            Ok(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
        }
        b"VP8 " => {
            let tag = payload.first().ok_or(SHORT)?;
            if tag & 1 != 0 {
                return Err("its first frame is not a key frame");
            }
            if payload.get(3..6) != Some([0x9D, 0x01, 0x2A].as_slice()) {
                return Err(if payload.len() < 6 {
                    SHORT
                } else {
                    "its key frame does not start with the start code"
                });
            }
            match (le16(payload, 6), le16(payload, 8)) {
                (Some(w), Some(h)) => Ok((w & 0x3FFF, h & 0x3FFF)),
                _ => Err(SHORT),
            }
        }
        _ => Err("its first chunk is not VP8, VP8L or VP8X"),
    }
}

/// A JPEG's size: the number of samples per line (X) and of lines (Y) of
/// its frame header, found by walking the marker segments from the start
/// of the file to the first start-of-frame marker.
// ASSUMPTION: the marker layout of ITU-T T.81 Annex B as it is widely
// implemented (the copy of the standard could not be read in this session;
// docs/decisions.md, package M8-2a9): markers are 0xFF then a code; fill
// bytes 0xFF may come before a marker; SOI (D8), EOI (D9), TEM (01) and
// RST0..7 (D0..D7) stand alone; every other marker is followed by a
// big-endian 16-bit length that counts itself; the start-of-frame markers
// are C0..CF except C4 (DHT), C8 (JPG) and CC (DAC), and their segment
// holds P (8 bits), Y (16 bits), X (16 bits); a Y of zero means the height
// comes later in a DNL segment.
pub fn jpeg_size(b: &[u8]) -> Result<(u32, u32), &'static str> {
    const SHORT: &str = "it ends before its frame header";
    let mut at = 2; // after SOI
    loop {
        if *b.get(at).ok_or(SHORT)? != 0xFF {
            return Err("a marker is missing between its segments");
        }
        while b.get(at) == Some(&0xFF) {
            at += 1;
        }
        let marker = *b.get(at).ok_or(SHORT)?;
        at += 1;
        match marker {
            0xD8 | 0x01 | 0xD0..=0xD7 => {}
            0xD9 | 0xDA => return Err("its image data starts before its frame header"),
            0x00 => return Err("a marker is missing between its segments"),
            _ => {
                let len = be16(b, at).ok_or(SHORT)? as usize;
                if len < 2 {
                    return Err("a segment is shorter than its own length field");
                }
                let is_frame =
                    matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
                if is_frame {
                    let (y, x) = (be16(b, at + 3).ok_or(SHORT)?, be16(b, at + 5).ok_or(SHORT)?);
                    if y == 0 {
                        return Err("its height is not in its frame header");
                    }
                    return Ok((x, y));
                }
                at += len;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod samples {
    //! Smallest headers of each format, written here from the layouts named
    //! in the module comment (no picture file of anyone's).

    /// A PNG's signature and IHDR chunk (its CRC not checked here) for a
    /// picture `w` x `h`.
    pub fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = super::PNG_SIGNATURE.to_vec();
        b.extend_from_slice(&13u32.to_be_bytes());
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        b
    }

    /// A GIF89a header and logical screen descriptor.
    pub fn gif(w: u16, h: u16) -> Vec<u8> {
        let mut b = b"GIF89a".to_vec();
        b.extend_from_slice(&w.to_le_bytes());
        b.extend_from_slice(&h.to_le_bytes());
        b.extend_from_slice(&[0, 0, 0]);
        b
    }

    /// A JPEG: SOI, an APP0 segment, fill bytes, then SOF0 (baseline) with
    /// three components.
    pub fn jpeg(w: u16, h: u16) -> Vec<u8> {
        let mut b = vec![0xFF, 0xD8];
        // APP0 of 16 bytes (its length counts itself).
        b.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        b.extend_from_slice(b"JFIF\0");
        b.extend_from_slice(&[1, 2, 0, 0, 1, 0, 1, 0, 0]);
        // Fill bytes, then SOF0: length 17, P 8, Y, X, 3 components.
        b.extend_from_slice(&[0xFF, 0xFF, 0xC0, 0x00, 0x11, 8]);
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        b.extend_from_slice(&[0xFF, 0xD9]);
        b
    }

    /// RIFF and WEBP around one chunk.
    fn riff(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut b = b"RIFF".to_vec();
        b.extend_from_slice(&((4 + 8 + payload.len()) as u32).to_le_bytes());
        b.extend_from_slice(b"WEBP");
        b.extend_from_slice(fourcc);
        b.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        b.extend_from_slice(payload);
        b
    }

    /// A lossy WebP: a key frame's tag, start code and sizes.
    pub fn webp_lossy(w: u16, h: u16) -> Vec<u8> {
        let mut p = vec![0x10, 0x02, 0x00, 0x9D, 0x01, 0x2A];
        p.extend_from_slice(&w.to_le_bytes());
        p.extend_from_slice(&h.to_le_bytes());
        riff(b"VP8 ", &p)
    }

    /// A lossless WebP: the signature and the 14-bit sizes minus one.
    pub fn webp_lossless(w: u32, h: u32) -> Vec<u8> {
        let bits = (w - 1) | ((h - 1) << 14);
        let mut p = vec![0x2F];
        p.extend_from_slice(&bits.to_le_bytes());
        riff(b"VP8L", &p)
    }

    /// An extended WebP: flags, reserved, the canvas sizes minus one.
    pub fn webp_extended(w: u32, h: u32) -> Vec<u8> {
        let mut p = vec![0x10, 0, 0, 0];
        p.extend_from_slice(&(w - 1).to_le_bytes()[..3]);
        p.extend_from_slice(&(h - 1).to_le_bytes()[..3]);
        riff(b"VP8X", &p)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::samples::*;
    use super::*;

    /// Each format's header gives its size; the media types are the four
    /// the providers take.
    #[test]
    fn image_headers_give_sizes() {
        let cases: Vec<(Vec<u8>, PictureKind, u32, u32)> = vec![
            (png(1280, 800), PictureKind::Png, 1280, 800),
            (png(1, 8000), PictureKind::Png, 1, 8000),
            (jpeg(4032, 3024), PictureKind::Jpeg, 4032, 3024),
            (gif(320, 200), PictureKind::Gif, 320, 200),
            (webp_lossy(550, 368), PictureKind::Webp, 550, 368),
            (webp_lossless(16383, 2), PictureKind::Webp, 16383, 2),
            (webp_extended(9000, 1), PictureKind::Webp, 9000, 1),
        ];
        for (bytes, kind, w, h) in cases {
            assert_eq!(size_of(&bytes), Ok((kind, w, h)), "{kind:?} {w}x{h}");
        }
        assert_eq!(PictureKind::Png.media_type(), "image/png");
        assert_eq!(PictureKind::Jpeg.media_type(), "image/jpeg");
        assert_eq!(PictureKind::Gif.media_type(), "image/gif");
        assert_eq!(PictureKind::Webp.media_type(), "image/webp");
        assert_eq!(
            PictureKind::of_media_type("IMAGE/JPG"),
            Some(PictureKind::Jpeg)
        );
        assert_eq!(PictureKind::of_media_type("image/bmp"), None);
        // The 2-bit scale of a lossy WebP is not part of its size.
        let mut scaled = webp_lossy(550, 368);
        scaled[27] |= 0b0100_0000;
        assert_eq!(size_of(&scaled), Ok((PictureKind::Webp, 550, 368)));
    }

    /// Other files, and cut or damaged headers, are errors with a reason.
    #[test]
    fn damaged_headers_are_refused_with_a_reason() {
        assert_eq!(size_of(b""), Err(HeaderError::NotAPicture));
        assert_eq!(size_of(b"BM\x36\x00"), Err(HeaderError::NotAPicture));
        assert_eq!(
            size_of(b"solid part\nfacet normal 0 0 1\n"),
            Err(HeaderError::NotAPicture)
        );
        for (bytes, kind) in [
            (png(10, 10), PictureKind::Png),
            (gif(10, 10), PictureKind::Gif),
            (jpeg(10, 10), PictureKind::Jpeg),
            (webp_lossy(10, 10), PictureKind::Webp),
            (webp_lossless(10, 10), PictureKind::Webp),
            (webp_extended(10, 10), PictureKind::Webp),
        ] {
            // Every cut that keeps the magic but loses the size.
            let magic = match kind {
                PictureKind::Png => 8,
                PictureKind::Jpeg => 3,
                PictureKind::Gif => 6,
                PictureKind::Webp => 12,
            };
            let needed = (magic..=bytes.len())
                .find(|&n| size_of(&bytes[..n]).is_ok())
                .unwrap_or_else(|| panic!("{kind:?}: no cut reads"));
            for n in magic..needed {
                match size_of(&bytes[..n]) {
                    Err(HeaderError::Damaged(k, why)) => {
                        assert_eq!(k, kind);
                        assert!(!why.is_empty());
                    }
                    other => panic!("{kind:?} cut to {n}: {other:?}"),
                }
            }
        }
        let zero = size_of(&png(0, 5)).unwrap_err();
        assert_eq!(zero.to_string(), "a damaged PNG picture: its size is zero");
        // A JPEG whose height comes later (DNL) cannot be measured here.
        let mut dnl = jpeg(10, 10);
        let sof = dnl.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        dnl[sof + 5] = 0;
        dnl[sof + 6] = 0;
        assert_eq!(
            size_of(&dnl),
            Err(HeaderError::Damaged(
                PictureKind::Jpeg,
                "its height is not in its frame header"
            ))
        );
        // Image data before any frame header.
        let mut sos = vec![0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02];
        sos.extend_from_slice(&[0; 8]);
        assert!(matches!(
            size_of(&sos),
            Err(HeaderError::Damaged(PictureKind::Jpeg, _))
        ));
        // A huge segment length runs off the end: an error, not a panic.
        let lost = [0xFF, 0xD8, 0xFF, 0xE1, 0xFF, 0xFF, 0, 0];
        assert!(size_of(&lost).is_err());
        // A lossy WebP whose first frame is no key frame.
        let mut inter = webp_lossy(10, 10);
        inter[20] |= 1;
        assert_eq!(
            size_of(&inter),
            Err(HeaderError::Damaged(
                PictureKind::Webp,
                "its first frame is not a key frame"
            ))
        );
    }
}
