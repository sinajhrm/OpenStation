//! OpenStation's icon: a robot arm over a rounded square, with an orange
//! target at its tool. It is drawn here by code, so no picture from
//! elsewhere enters the project (everything in it is free for commercial
//! use or written by the project).
//!
//! `examples/make_icons.rs` writes what [`draw`] paints into
//! `packaging/icons/`: PNGs of every size in [`PNG_SIZES`], `openstation.ico`
//! for Windows shortcuts and installers ([`ico`]), and `icon_256.rgba`, the
//! raw pixels the window takes as its icon ([`window_icon`]). The files are
//! committed. To use artwork instead, replace those files and remove the
//! test that compares them with the drawing
//! (`the_committed_icons_are_what_the_code_draws`); docs/decisions.md,
//! package REL-b1a.
//!
//! The drawing uses only additions, products, divisions and square roots,
//! which give the same bits on every system, so the committed files can be
//! compared with a new drawing exactly.

/// The sizes the PNGs are written in, in pixels (square).
pub const PNG_SIZES: [u32; 8] = [16, 24, 32, 48, 64, 128, 256, 512];

/// The sizes `openstation.ico` holds: Microsoft's guide names 16, 32, 48
/// and 256 for an application icon, and 24 and 64 for the classic look
/// ("Icons (Design basics)", Win32 apps).
pub const ICO_SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

/// The size of the window's icon, in pixels (square).
pub const WINDOW_SIZE: u32 = 256;

/// The window's icon as raw RGBA bytes (unmultiplied alpha, the top row
/// first), as `examples/make_icons.rs` wrote it.
pub const WINDOW_RGBA: &[u8] = include_bytes!("../../../packaging/icons/icon_256.rgba");

/// The window's icon for `egui::ViewportBuilder::with_icon` (the title bar,
/// the taskbar and Alt+Tab on Windows; the window list elsewhere).
#[must_use]
pub fn window_icon() -> eframe::egui::IconData {
    eframe::egui::IconData {
        rgba: WINDOW_RGBA.to_vec(),
        width: WINDOW_SIZE,
        height: WINDOW_SIZE,
    }
}

/// A colour, each channel 0..=1.
#[derive(Clone, Copy, Debug)]
struct Rgb(f64, f64, f64);

impl Rgb {
    const fn hex(v: u32) -> Self {
        Self(
            ((v >> 16) & 0xFF) as f64 / 255.0,
            ((v >> 8) & 0xFF) as f64 / 255.0,
            (v & 0xFF) as f64 / 255.0,
        )
    }

    fn mix(self, other: Self, t: f64) -> Self {
        Self(
            self.0 + (other.0 - self.0) * t,
            self.1 + (other.1 - self.1) * t,
            self.2 + (other.2 - self.2) * t,
        )
    }
}

/// The colours of the mark.
const BLUE_TOP: Rgb = Rgb::hex(0x2F6FB7);
const BLUE_BOTTOM: Rgb = Rgb::hex(0x173F73);
const BLUE_HUB: Rgb = Rgb::hex(0x22558F);
const ARM: Rgb = Rgb::hex(0xF3F6FA);
const TARGET: Rgb = Rgb::hex(0xF5A623);

/// A shape in the unit square (x to the right, y down).
#[derive(Clone, Copy, Debug)]
enum Shape {
    /// A rectangle with round corners: centre, half size, corner radius.
    RoundRect {
        c: (f64, f64),
        half: (f64, f64),
        r: f64,
    },
    /// A thick line with round ends: from, to, half thickness.
    Capsule {
        a: (f64, f64),
        b: (f64, f64),
        r: f64,
    },
    /// A filled circle: centre, radius.
    Disc { c: (f64, f64), r: f64 },
    /// A circle's outline: centre, radius of its middle, half its width.
    Ring { c: (f64, f64), r: f64, w: f64 },
}

fn length(x: f64, y: f64) -> f64 {
    (x * x + y * y).sqrt()
}

impl Shape {
    /// The signed distance from `p` to the shape's edge (negative inside).
    fn distance(self, p: (f64, f64)) -> f64 {
        match self {
            Self::RoundRect { c, half, r } => {
                let qx = (p.0 - c.0).abs() - half.0 + r;
                let qy = (p.1 - c.1).abs() - half.1 + r;
                length(qx.max(0.0), qy.max(0.0)) + qx.max(qy).min(0.0) - r
            }
            Self::Capsule { a, b, r } => {
                let (px, py) = (p.0 - a.0, p.1 - a.1);
                let (bx, by) = (b.0 - a.0, b.1 - a.1);
                let t = ((px * bx + py * by) / (bx * bx + by * by)).clamp(0.0, 1.0);
                length(px - bx * t, py - by * t) - r
            }
            Self::Disc { c, r } => length(p.0 - c.0, p.1 - c.1) - r,
            Self::Ring { c, r, w } => (length(p.0 - c.0, p.1 - c.1) - r).abs() - w,
        }
    }
}

/// How a shape is filled.
#[derive(Clone, Copy, Debug)]
enum Paint {
    Solid(Rgb),
    /// From the first colour at the top of the square to the second at its
    /// bottom.
    Vertical(Rgb, Rgb),
}

impl Paint {
    fn at(self, y: f64) -> Rgb {
        match self {
            Self::Solid(c) => c,
            Self::Vertical(top, bottom) => top.mix(bottom, y.clamp(0.0, 1.0)),
        }
    }
}

/// The mark's shapes, back to front, for an icon of `size` pixels: the
/// small sizes leave out the hubs, which would only blur there.
fn shapes(size: u32) -> Vec<(Shape, Paint)> {
    let shoulder = (0.36, 0.75);
    let elbow = (0.43, 0.39);
    let wrist = (0.74, 0.50);
    let tool = (0.74, 0.60);
    let mut out = vec![
        (
            Shape::RoundRect {
                c: (0.5, 0.5),
                half: (0.47, 0.47),
                r: 0.2,
            },
            Paint::Vertical(BLUE_TOP, BLUE_BOTTOM),
        ),
        // The base on the floor.
        (
            Shape::RoundRect {
                c: (0.36, 0.83),
                half: (0.17, 0.055),
                r: 0.03,
            },
            Paint::Solid(ARM),
        ),
        // The upper arm, the forearm and the tool.
        (
            Shape::Capsule {
                a: shoulder,
                b: elbow,
                r: 0.072,
            },
            Paint::Solid(ARM),
        ),
        (
            Shape::Capsule {
                a: elbow,
                b: wrist,
                r: 0.056,
            },
            Paint::Solid(ARM),
        ),
        (
            Shape::Capsule {
                a: wrist,
                b: tool,
                r: 0.034,
            },
            Paint::Solid(ARM),
        ),
        (Shape::Disc { c: elbow, r: 0.095 }, Paint::Solid(ARM)),
        // The target the tool points at.
        (
            Shape::Ring {
                c: (0.74, 0.75),
                r: 0.062,
                w: 0.024,
            },
            Paint::Solid(TARGET),
        ),
        (
            Shape::Disc {
                c: (0.74, 0.75),
                r: 0.018,
            },
            Paint::Solid(TARGET),
        ),
    ];
    if size >= 32 {
        out.push((Shape::Disc { c: elbow, r: 0.038 }, Paint::Solid(BLUE_HUB)));
        out.push((
            Shape::Disc {
                c: shoulder,
                r: 0.03,
            },
            Paint::Solid(BLUE_HUB),
        ));
    }
    out
}

/// A channel value 0..=1 as a byte.
fn byte(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The icon as `size` x `size` RGBA bytes (unmultiplied alpha, the top row
/// first). Each shape's edge is smoothed over one pixel by its distance.
#[must_use]
pub fn draw(size: u32) -> Vec<u8> {
    let n = size as usize;
    let s = f64::from(size.max(1));
    let shapes = shapes(size);
    let mut rgba = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let p = ((x as f64 + 0.5) / s, (y as f64 + 0.5) / s);
            // Premultiplied colour and coverage, painted back to front.
            let (mut r, mut g, mut b, mut a) = (0.0, 0.0, 0.0, 0.0);
            for (shape, paint) in &shapes {
                let k = (0.5 - shape.distance(p) * s).clamp(0.0, 1.0);
                if k > 0.0 {
                    let c = paint.at(p.1);
                    r = c.0 * k + r * (1.0 - k);
                    g = c.1 * k + g * (1.0 - k);
                    b = c.2 * k + b * (1.0 - k);
                    a = k + a * (1.0 - k);
                }
            }
            if a > 0.0 {
                rgba.extend_from_slice(&[byte(r / a), byte(g / a), byte(b / a), byte(a)]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    rgba
}

/// One image of an ICO file as Microsoft's "Icons" article (John Hornick,
/// 1995) lays it out: a BITMAPINFOHEADER whose height is that of the colour
/// and mask bitmaps together, the colour bitmap (32 bits per pixel, the
/// bottom row first), then the 1-bit AND mask, set where the picture lets
/// the background show ("to preserve or remove destination pixels").
// ASSUMPTION: the high byte of each 32-bit pixel is read as its alpha, as
// Windows has done since Windows XP; the article predates it and says
// nothing of alpha. docs/decisions.md, package REL-b1a.
fn ico_dib(size: u32, rgba: &[u8]) -> Vec<u8> {
    let n = size as usize;
    let mask_stride = n.div_ceil(32) * 4;
    let colour_len = n * n * 4;
    let mask_len = mask_stride * n;
    let mut out = Vec::with_capacity(40 + colour_len + mask_len);
    // BITMAPINFOHEADER: "Only the following members are used: biSize,
    // biWidth, biHeight, biPlanes, biBitCount, biSizeImage. All other
    // members must be 0."
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&(size * 2).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&((colour_len + mask_len) as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for y in (0..n).rev() {
        for px in rgba[y * n * 4..(y + 1) * n * 4].as_chunks::<4>().0 {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    for y in (0..n).rev() {
        let mut row = vec![0u8; mask_stride];
        for x in 0..n {
            if rgba[(y * n + x) * 4 + 3] == 0 {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend_from_slice(&row);
    }
    out
}

/// An ICO file of `images` (size, RGBA bytes), in the layout of Microsoft's
/// "Icons" article: ICONDIR (reserved 0, type 1, the count), one 16-byte
/// ICONDIRENTRY per image, then the images. The 256-pixel image is a PNG,
/// as Microsoft's design guide asks ("only the 256x256 pixel image should be
/// compressed"); the others are bitmaps ([`ico_dib`]).
///
/// # Errors
/// An image whose bytes do not match its size, a size over 256, or a PNG
/// that cannot be written; the sentence says which.
// ASSUMPTION: a compressed image in an ICO file is a whole PNG file, and a
// width or height of 256 is written as 0 in the entry's one byte; neither
// page read says so. docs/decisions.md, package REL-b1a.
pub fn ico(images: &[(u32, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut bodies = Vec::with_capacity(images.len());
    for (size, rgba) in images {
        let n = *size as usize;
        if *size == 0 || *size > 256 || rgba.len() != n * n * 4 {
            return Err(format!(
                "an icon image of {size} pixels needs {} bytes, not {}",
                n * n * 4,
                rgba.len()
            ));
        }
        bodies.push(if *size == 256 {
            crate::shot::encode_png_small(n, n, rgba).map_err(|e| e.to_string())?
        } else {
            ico_dib(*size, rgba)
        });
    }
    let count = u16::try_from(images.len()).map_err(|_| "too many icon images".to_owned())?;
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for ((size, _), body) in images.iter().zip(&bodies) {
        let side = if *size == 256 { 0 } else { *size as u8 };
        // Width, height, colour count (0 at 8 bits per pixel or more),
        // reserved, planes, bits per pixel, bytes, offset.
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += body.len();
    }
    for body in bodies {
        out.extend_from_slice(&body);
    }
    Ok(out)
}

/// `openstation.ico`: the icon in every size of [`ICO_SIZES`].
///
/// # Errors
/// As [`ico`].
pub fn ico_file() -> Result<Vec<u8>, String> {
    let images: Vec<(u32, Vec<u8>)> = ICO_SIZES.iter().map(|&s| (s, draw(s))).collect();
    ico(&images)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn px(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    fn u16_at(b: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([b[at], b[at + 1]])
    }

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
    }

    /// The corners are clear (the square is rounded), the background is
    /// opaque blue, the arm white and the target orange.
    #[test]
    fn the_mark_has_its_parts_where_they_belong() {
        let size = 64;
        let rgba = draw(size);
        assert_eq!(rgba.len(), 64 * 64 * 4);
        assert_eq!(px(&rgba, size, 0, 0)[3], 0, "a corner is drawn");
        assert_eq!(px(&rgba, size, 63, 63)[3], 0, "a corner is drawn");
        let bg = px(&rgba, size, 54, 16);
        assert_eq!(bg[3], 255);
        assert!(bg[2] > bg[0] + 60, "the background is not blue: {bg:?}");
        // The forearm's middle.
        let arm = px(&rgba, size, (0.58 * 64.0) as u32, (0.445 * 64.0) as u32);
        assert!(
            arm.iter().all(|&c| c > 230),
            "the arm is not white: {arm:?}"
        );
        // The target's ring, on its right.
        let ring = px(&rgba, size, (0.802 * 64.0) as u32, (0.75 * 64.0) as u32);
        assert!(
            ring[0] > 200 && ring[1] > 120 && ring[2] < 90,
            "the target is not orange: {ring:?}"
        );
        // Edges are smoothed: some pixels are part covered.
        assert!(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[3] > 0 && p[3] < 255)
        );
    }

    /// The ICO file lists every size with its own image: bitmaps with the
    /// doubled height and their mask, and a PNG for 256 pixels.
    #[test]
    fn the_icon_file_lists_every_size_with_its_image() {
        let file = ico_file().unwrap();
        assert_eq!(u16_at(&file, 0), 0);
        assert_eq!(u16_at(&file, 2), 1);
        assert_eq!(usize::from(u16_at(&file, 4)), ICO_SIZES.len());
        for (i, &size) in ICO_SIZES.iter().enumerate() {
            let e = 6 + 16 * i;
            let side = if size == 256 { 0 } else { size as u8 };
            assert_eq!(&file[e..e + 4], &[side, side, 0, 0], "entry {size}");
            assert_eq!(u16_at(&file, e + 4), 1);
            assert_eq!(u16_at(&file, e + 6), 32);
            let len = u32_at(&file, e + 8) as usize;
            let at = u32_at(&file, e + 12) as usize;
            let body = &file[at..at + len];
            if size == 256 {
                assert_eq!(&body[..8], b"\x89PNG\r\n\x1a\n");
                assert_eq!(u32::from_be_bytes(body[16..20].try_into().unwrap()), 256);
            } else {
                let n = size as usize;
                assert_eq!(u32_at(body, 0), 40);
                assert_eq!(u32_at(body, 4), size);
                assert_eq!(u32_at(body, 8), size * 2);
                assert_eq!(u16_at(body, 14), 32);
                let mask_stride = n.div_ceil(32) * 4;
                assert_eq!(len, 40 + n * n * 4 + mask_stride * n);
                // The top-left pixel is clear: in the last colour row (the
                // bitmap starts at the bottom), and set in the mask.
                let top_row = 40 + (n - 1) * n * 4;
                assert_eq!(body[top_row + 3], 0);
                let mask_top = 40 + n * n * 4 + (n - 1) * mask_stride;
                assert_eq!(body[mask_top] & 0x80, 0x80);
                // A pixel inside the square (a quarter in, half way up) is
                // opaque, with its mask bit clear.
                let (x, row) = (n / 4, n / 2);
                let colour = 40 + row * n * 4 + x * 4;
                assert_eq!(body[colour + 3], 255, "size {size}");
                let mask = 40 + n * n * 4 + row * mask_stride + x / 8;
                assert_eq!(body[mask] & (0x80 >> (x % 8)), 0, "size {size}");
            }
        }
        // The last image ends the file.
        let last = 6 + 16 * (ICO_SIZES.len() - 1);
        assert_eq!(
            (u32_at(&file, last + 12) + u32_at(&file, last + 8)) as usize,
            file.len()
        );
        // A wrong image is refused with a sentence.
        assert!(
            ico(&[(16, vec![0; 10])])
                .unwrap_err()
                .contains("1024 bytes")
        );
        assert!(ico(&[(512, draw(16))]).is_err());
    }

    /// The window's icon is the 256-pixel drawing, whole.
    #[test]
    fn the_window_icon_is_a_whole_picture() {
        let icon = window_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        assert!(icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 255));
    }

    /// The files in `packaging/icons/` are what this code draws now, byte
    /// for byte (the drawing gives the same bits on every system). When the
    /// drawing changes, run `cargo run -p openstation-app --example
    /// make_icons`; when the icon becomes artwork, remove this test.
    #[test]
    fn the_committed_icons_are_what_the_code_draws() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/icons");
        let stale =
            "is not what appicon draws: run cargo run -p openstation-app --example make_icons";
        assert!(WINDOW_RGBA == draw(256).as_slice(), "icon_256.rgba {stale}");
        let read = |name: &str| {
            std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("packaging/icons/{name}: {e}"))
        };
        assert!(
            read("openstation.ico") == ico_file().unwrap(),
            "openstation.ico {stale}"
        );
        for size in PNG_SIZES {
            let n = size as usize;
            let png = crate::shot::encode_png_small(n, n, &draw(size)).unwrap();
            let name = format!("icon_{size}.png");
            assert!(read(&name) == png, "{name} {stale}");
        }
    }
}
