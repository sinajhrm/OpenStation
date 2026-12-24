//! M8-2a11: `view` without the window. A headless OpenStation
//! (`mcpserve::Headless`, as `--mcp --headless` and `--serve` run it)
//! answers `view` with a picture drawn offscreen by the window's own
//! renderer, and that picture is the window's: it is compared with the 3D
//! region of a real window's screenshot of the same station, camera and
//! size (`--demo-menu viewref`), kept in `tests/data/view-iso-sample.png`.
//!
//! Tolerances (OpenStation's, docs/decisions.md, package M8-2a11): per
//! colour channel the mean absolute difference is at most 4 of 255, and
//! at most 1 % of the pixels differ by more than 32 in any channel. Two
//! graphics adapters may round and blend the last bits differently; a
//! moved part, another side or another theme is far outside both.
//!
//! Graphics: where `OPENSTATION_TEST_GPU=1` is set the test requires a
//! picture; elsewhere a computer without a graphics adapter answers the
//! no-adapter sentence, which the test accepts and says so ("no adapter"),
//! so it never fails for want of one and never passes unseen.
//!
//! The reference is written again only with `OPENSTATION_BLESS=1`: the
//! test then starts the program with `--demo-menu viewref --smoke-shot`
//! (a real window on this computer's desktop, closed by itself), takes the
//! window's 3D region and shrinks it as `view` shrinks its pictures.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// The test says what it saw ("picture" or "no adapter", the statistics).
#![allow(clippy::print_stdout)]

use mcp::{NoPeer, Session, Value, json};
use openstation_app::api::{self, Call, Ctx};
use openstation_app::hook::AppAutomation;
use openstation_app::i18n::{WorkText, tw};
use openstation_app::mcpserve::Headless;
use openstation_app::render::offscreen::{DRAW_H, DRAW_W, MAX_PICTURE};
use openstation_app::settings::PermissionMode;
use std::path::PathBuf;

/// Mean absolute difference per channel allowed, of 255.
const MEAN_MAX: f64 = 4.0;
/// A pixel is far off when a channel differs by more than this …
const FAR: u8 = 32;
/// … and at most this share of the pixels may be.
const FAR_SHARE_MAX: f64 = 0.01;

fn reference_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("view-iso-sample.png")
}

fn env_on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1")
}

// ---- A small PNG reader (8-bit RGBA, stored or fixed-Huffman deflate) ----

/// The bits of a deflate stream, least significant first.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> u32 {
        let b = (self.data[self.pos / 8] >> (self.pos % 8)) & 1;
        self.pos += 1;
        u32::from(b)
    }
    fn bits(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |acc, i| acc | (self.bit() << i))
    }
    /// A Huffman code of `n` bits, most significant bit first.
    fn code(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |acc, _| (acc << 1) | self.bit())
    }
}

const LEN_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// Inflate (RFC 1951) of stored and fixed-Huffman blocks: what OpenStation's
/// two PNG writers (`shot::encode_png`, `shot::encode_png_small`) write.
fn inflate(data: &[u8]) -> Vec<u8> {
    let mut b = Bits { data, pos: 0 };
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = b.bits(1) == 1;
        match b.bits(2) {
            0 => {
                b.pos = b.pos.div_ceil(8) * 8;
                let at = b.pos / 8;
                let len = usize::from(u16::from_le_bytes([data[at], data[at + 1]]));
                out.extend_from_slice(&data[at + 4..at + 4 + len]);
                b.pos = (at + 4 + len) * 8;
            }
            1 => loop {
                let mut code = b.code(7);
                let sym = if code <= 0x17 {
                    256 + code
                } else {
                    code = (code << 1) | b.bit();
                    if (0x30..=0xBF).contains(&code) {
                        code - 0x30
                    } else if (0xC0..=0xC7).contains(&code) {
                        280 + code - 0xC0
                    } else {
                        code = (code << 1) | b.bit();
                        144 + code - 0x190
                    }
                } as usize;
                match sym {
                    0..=255 => out.push(sym as u8),
                    256 => break,
                    _ => {
                        let li = sym - 257;
                        let len = LEN_BASE[li] + b.bits(LEN_EXTRA[li]) as usize;
                        let di = b.code(5) as usize;
                        let dist = DIST_BASE[di] + b.bits(DIST_EXTRA[di]) as usize;
                        let start = out.len() - dist;
                        for k in 0..len {
                            out.push(out[start + k]);
                        }
                    }
                }
            },
            other => panic!("deflate block type {other}: not written by OpenStation"),
        }
        if last {
            return out;
        }
    }
}

/// A decoded picture: width, height and RGBA rows, the top first.
struct Picture {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}

fn decode_png(png: &[u8]) -> Picture {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "a PNG file");
    let (mut w, mut h) = (0usize, 0usize);
    let mut idat = Vec::new();
    let mut at = 8;
    while at + 8 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        let kind = &png[at + 4..at + 8];
        let body = &png[at + 8..at + 8 + len];
        match kind {
            b"IHDR" => {
                w = u32::from_be_bytes(body[0..4].try_into().unwrap()) as usize;
                h = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                assert_eq!(&body[8..10], &[8, 6], "8-bit RGBA");
            }
            b"IDAT" => idat.extend_from_slice(body),
            _ => {}
        }
        at += 12 + len;
    }
    let raw = inflate(&idat[2..]);
    let stride = w * 4;
    assert_eq!(raw.len(), h * (stride + 1), "scanlines");
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let line = &raw[y * (stride + 1)..(y + 1) * (stride + 1)];
        for x in 0..stride {
            let left = if x >= 4 { rgba[y * stride + x - 4] } else { 0 };
            let up = if y > 0 { rgba[(y - 1) * stride + x] } else { 0 };
            let ul = if x >= 4 && y > 0 {
                rgba[(y - 1) * stride + x - 4]
            } else {
                0
            };
            let v = line[1 + x];
            rgba[y * stride + x] = match line[0] {
                0 => v,
                1 => v.wrapping_add(left),
                2 => v.wrapping_add(up),
                3 => v.wrapping_add(((u16::from(left) + u16::from(up)) / 2) as u8),
                4 => {
                    let p = i16::from(left) + i16::from(up) - i16::from(ul);
                    let (pa, pb, pc) = (
                        (p - i16::from(left)).abs(),
                        (p - i16::from(up)).abs(),
                        (p - i16::from(ul)).abs(),
                    );
                    let pred = if pa <= pb && pa <= pc {
                        left
                    } else if pb <= pc {
                        up
                    } else {
                        ul
                    };
                    v.wrapping_add(pred)
                }
                f => panic!("PNG filter {f}"),
            };
        }
    }
    Picture { w, h, rgba }
}

// ---- The comparison -------------------------------------------------------

/// How far two pictures of one size are apart.
#[derive(Debug)]
struct Apart {
    /// Mean absolute difference per channel (red, green, blue), of 255.
    mean: [f64; 3],
    /// The share of pixels with a channel more than [`FAR`] off.
    far: f64,
}

impl Apart {
    /// The first statistic outside the tolerance, if any.
    fn failing(&self) -> Option<String> {
        for (c, m) in ["red", "green", "blue"].iter().zip(self.mean) {
            if m > MEAN_MAX {
                return Some(format!(
                    "mean difference of {c} is {m:.2} of 255 (at most {MEAN_MAX})"
                ));
            }
        }
        (self.far > FAR_SHARE_MAX).then(|| {
            format!(
                "{:.2} % of the pixels differ by more than {FAR} (at most {:.0} %)",
                self.far * 100.0,
                FAR_SHARE_MAX * 100.0
            )
        })
    }
}

fn apart(a: &Picture, b: &Picture) -> Apart {
    assert_eq!((a.w, a.h), (b.w, b.h), "the same size");
    let mut sum = [0u64; 3];
    let mut far = 0usize;
    for (p, q) in a
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba.as_chunks::<4>().0)
    {
        let mut is_far = false;
        for c in 0..3 {
            let d = p[c].abs_diff(q[c]);
            sum[c] += u64::from(d);
            is_far |= d > FAR;
        }
        far += usize::from(is_far);
    }
    let n = (a.w * a.h) as f64;
    Apart {
        mean: sum.map(|s| s as f64 / n),
        far: far as f64 / n,
    }
}

// ---- The headless side -----------------------------------------------------

/// A headless OpenStation on the station `station.new table=true` builds
/// (made through the engine: a client would be asked to approve it).
fn table_station() -> Headless {
    let mut app = AppAutomation::default();
    let mut ctx = Ctx {
        app: &mut app,
        settings: None,
    };
    api::run(&mut ctx, &Call::parse("station.new table=true").unwrap()).unwrap();
    Headless {
        app,
        mode: PermissionMode::Auto,
    }
}

/// What `view` answers through MCP: the picture, or the no-adapter
/// sentence (`Err`); any other answer fails the test.
fn view(h: &mut Headless, args: Value) -> Result<Picture, String> {
    let params = json!({
        "name": "view",
        "arguments": args,
        "_meta": {
            "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
            "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": {"name": "Test client", "version": "1"},
        }
    });
    let r = Session::new()
        .request("tools/call", &params, h, &mut NoPeer)
        .unwrap();
    let content = r["content"].as_array().unwrap();
    let text = content[0]["text"].as_str().unwrap().to_owned();
    if r["isError"] == true {
        assert_eq!(
            text,
            tw(WorkText::ViewNoAdapter),
            "the only refusal allowed"
        );
        return Err(text);
    }
    let image = content
        .iter()
        .find(|c| c["type"] == "image")
        .unwrap_or_else(|| panic!("no picture in {r}"));
    assert_eq!(image["mimeType"], "image/png");
    let png = codec::base64::decode(image["data"].as_str().unwrap()).unwrap();
    let p = decode_png(&png);
    assert_eq!(text, format!("The 3D view ({} × {} px)", p.w, p.h));
    Ok(p)
}

/// The window's picture, taken again: the program shows `--demo-menu
/// viewref` in a real window, writes its screenshot and closes; its 3D
/// region (the window's top-left 1280 x 800 pixels) is shrunk as `view`
/// shrinks and written as the reference.
fn bless() {
    let scratch = std::env::temp_dir().join(format!(
        "openstation-viewref-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let home = scratch.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let shot = scratch.join("viewref.png");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_openstation-app"))
        .arg("--smoke-shot")
        .arg(&shot)
        .args(["--demo-menu", "viewref"])
        .env("APPDATA", &scratch)
        .env("LOCALAPPDATA", scratch.join("local"))
        .env("XDG_CONFIG_HOME", &scratch)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "the reference window: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let window = decode_png(&std::fs::read(&shot).unwrap());
    let (w, h) = (DRAW_W as usize, DRAW_H as usize);
    assert!(
        window.w >= w && window.h >= h,
        "the window's picture is {} x {}, smaller than its 3D region",
        window.w,
        window.h
    );
    let mut region = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        region.extend_from_slice(&window.rgba[y * window.w * 4..(y * window.w + w) * 4]);
    }
    let (nw, nh) = (MAX_PICTURE, MAX_PICTURE * h / w);
    let small = openstation_app::assistant::pictures::shrink_rgba(w, h, &region, nw, nh);
    let png = openstation_app::shot::encode_png_small(nw, nh, &small).unwrap();
    std::fs::create_dir_all(reference_path().parent().unwrap()).unwrap();
    std::fs::write(reference_path(), png).unwrap();
    let _ = std::fs::remove_dir_all(&scratch);
    println!("blessed {}", reference_path().display());
}

#[test]
fn offscreen_view_matches_the_window_picture() {
    // GIVEN the station `station.new table=true` builds, seen from the iso
    // side with the camera a new station has.
    let mut h = table_station();
    let camera = h.app.state.camera;
    // WHEN `view view=iso` is called through the headless MCP server.
    let picture = match view(&mut h, json!({"view": "iso"})) {
        Ok(p) => p,
        Err(said) => {
            assert!(
                !env_on("OPENSTATION_TEST_GPU"),
                "OPENSTATION_TEST_GPU=1 needs a picture: {said}"
            );
            println!("no adapter: {said}");
            return;
        }
    };
    println!("picture");
    // The station's own camera did not move.
    assert_eq!(h.app.state.camera, camera);
    if env_on("OPENSTATION_BLESS") {
        bless();
    }
    // THEN it has the reference's size, the size `view` gives in the
    // window …
    let reference = decode_png(&std::fs::read(reference_path()).unwrap());
    assert_eq!((picture.w, picture.h), (1024, 640));
    assert_eq!((picture.w, picture.h), (reference.w, reference.h));
    // … and is the window's picture within the tolerances.
    let same = apart(&picture, &reference);
    println!("iso against the window's picture: {same:?}");
    if let Some(why) = same.failing() {
        panic!("the offscreen picture is not the window's: {why}");
    }
    // The comparison tells another picture apart: the same station from
    // the front is far outside the tolerances.
    let front = view(&mut h, json!({"view": "front"})).unwrap();
    let other = apart(&front, &reference);
    println!("front against the window's iso picture: {other:?}");
    assert!(other.failing().is_some(), "{other:?}");
}
