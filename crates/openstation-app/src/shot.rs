//! Minimal dependency-free PNG writer for `--smoke-shot` screenshots, and
//! a compressing one ([`encode_png_small`]) for pictures of the 3D view sent
//! to AI applications (M8).
//!
//! Writes a valid 8-bit RGBA PNG using zlib *stored* (uncompressed) deflate
//! blocks — larger files than a real compressor, but the format stays fully
//! standard (PNG 1.2: IHDR, IDAT, IEND; zlib per RFC 1950; stored blocks per
//! RFC 1951). Screenshots are a development/CI verification aid, not a user
//! feature, so simplicity beats size here.

/// Why a screenshot could not be written.
#[derive(Debug)]
pub enum ShotError {
    /// Width or height is zero, or the pixel slice length is not
    /// `width * height * 4`.
    BadDimensions {
        /// Image width in pixels.
        width: usize,
        /// Image height in pixels.
        height: usize,
        /// Length of the pixel byte slice.
        len: usize,
    },
    /// Writing the file failed.
    Io(std::io::Error),
}

impl std::fmt::Display for ShotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadDimensions { width, height, len } => write!(
                f,
                "cannot encode a {width}x{height} RGBA image from {len} bytes \
                 (expected width*height*4)"
            ),
            Self::Io(e) => write!(f, "cannot write the screenshot: {e}"),
        }
    }
}

impl std::error::Error for ShotError {}

// The checksums come from the shared `codec` crate (decision D11): CRC-32
// as PNG requires it over a chunk's type and data (two slices, so the
// iterator form), and Adler-32 (RFC 1950) at the end of the zlib stream.
use codec::checksum::{adler32, crc32_iter as crc32};

fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    let crc = crc32(kind.iter().copied().chain(payload.iter().copied()));
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encode `rgba` (row-major, 4 bytes per pixel, top row first) as a PNG.
///
/// # Errors
/// [`ShotError::BadDimensions`] when the slice does not match the size.
pub fn encode_png(width: usize, height: usize, rgba: &[u8]) -> Result<Vec<u8>, ShotError> {
    let expected = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .unwrap_or(usize::MAX);
    if width == 0 || height == 0 || rgba.len() != expected || width > u32::MAX as usize {
        return Err(ShotError::BadDimensions {
            width,
            height,
            len: rgba.len(),
        });
    }

    // Raw PNG scanlines: filter byte 0 (None) before each row.
    let stride = width * 4;
    let mut raw = Vec::with_capacity(height * (stride + 1));
    for row in rgba.chunks_exact(stride) {
        raw.push(0u8);
        raw.extend_from_slice(row);
    }

    // zlib stream: 0x78 0x01 header, stored deflate blocks, Adler-32.
    let mut idat = vec![0x78, 0x01];
    let mut rest: &[u8] = &raw;
    loop {
        let take = rest.len().min(0xFFFF);
        let (block, tail) = rest.split_at(take);
        let last = tail.is_empty();
        idat.push(u8::from(last));
        idat.extend_from_slice(&(take as u16).to_le_bytes());
        idat.extend_from_slice(&(!(take as u16)).to_le_bytes());
        idat.extend_from_slice(block);
        if last {
            break;
        }
        rest = tail;
    }
    idat.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    // 8-bit, color type 6 (RGBA), deflate, filter method 0, no interlace.
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);

    let mut png = Vec::with_capacity(idat.len() + 128);
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n']);
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &idat);
    push_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

/// Bits out, least significant first (deflate's order).
#[derive(Default)]
struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl BitWriter {
    fn bits(&mut self, value: u32, count: u32) {
        self.acc |= u64::from(value) << self.n;
        self.n += count;
        while self.n >= 8 {
            self.out.push((self.acc & 0xff) as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    /// A Huffman code: written most significant bit first.
    fn code(&mut self, code: u32, len: u32) {
        let mut rev = 0;
        for i in 0..len {
            if code & (1 << i) != 0 {
                rev |= 1 << (len - 1 - i);
            }
        }
        self.bits(rev, len);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push((self.acc & 0xff) as u8);
        }
        self.out
    }
}

/// Lengths and distances of deflate (RFC 1951 §3.2.5).
const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// A literal/length symbol in the fixed code (RFC 1951 §3.2.6).
fn fixed_symbol(w: &mut BitWriter, sym: u32) {
    match sym {
        0..=143 => w.code(0x30 + sym, 8),
        144..=255 => w.code(0x190 + sym - 144, 9),
        256..=279 => w.code(sym - 256, 7),
        _ => w.code(0xC0 + sym - 280, 8),
    }
}

/// Deflate with the fixed Huffman code and LZ77 matches (a 32 KiB window,
/// a hash chain of up to 48 steps): one final block.
fn deflate_fixed(data: &[u8]) -> Vec<u8> {
    const WINDOW: usize = 32_768;
    const HASH_BITS: usize = 15;
    const NONE: usize = usize::MAX;
    let mut w = BitWriter::default();
    w.bits(1, 1); // final block
    w.bits(1, 2); // fixed Huffman codes
    let mut head = vec![NONE; 1 << HASH_BITS];
    let mut prev = vec![NONE; WINDOW];
    let hash = |i: usize| {
        ((usize::from(data[i]) << 10) ^ (usize::from(data[i + 1]) << 5) ^ usize::from(data[i + 2]))
            & ((1 << HASH_BITS) - 1)
    };
    let insert = |i: usize, head: &mut Vec<usize>, prev: &mut Vec<usize>| {
        if i + 2 < data.len() {
            let h = hash(i);
            prev[i % WINDOW] = head[h];
            head[h] = i;
        }
    };
    let mut i = 0;
    while i < data.len() {
        let (mut best, mut dist) = (0usize, 0usize);
        if i + 2 < data.len() {
            let max = (data.len() - i).min(258);
            let mut cand = head[hash(i)];
            let mut steps = 0;
            while cand != NONE && cand < i && i - cand <= WINDOW && steps < 48 {
                let mut l = 0;
                while l < max && data[cand + l] == data[i + l] {
                    l += 1;
                }
                if l > best {
                    best = l;
                    dist = i - cand;
                    if l == max {
                        break;
                    }
                }
                cand = prev[cand % WINDOW];
                steps += 1;
            }
        }
        if best >= 3 {
            let li = LEN_BASE
                .iter()
                .rposition(|&b| usize::from(b) <= best)
                .unwrap_or(0);
            fixed_symbol(&mut w, 257 + li as u32);
            w.bits(
                (best - usize::from(LEN_BASE[li])) as u32,
                u32::from(LEN_EXTRA[li]),
            );
            let di = DIST_BASE
                .iter()
                .rposition(|&b| usize::from(b) <= dist)
                .unwrap_or(0);
            w.code(di as u32, 5);
            w.bits(
                (dist - usize::from(DIST_BASE[di])) as u32,
                u32::from(DIST_EXTRA[di]),
            );
            for k in i..i + best {
                insert(k, &mut head, &mut prev);
            }
            i += best;
        } else {
            fixed_symbol(&mut w, u32::from(data[i]));
            insert(i, &mut head, &mut prev);
            i += 1;
        }
    }
    fixed_symbol(&mut w, 256);
    w.finish()
}

/// Encode `rgba` as a compressed PNG (M8: pictures of the 3D view sent to
/// AI applications): each row filtered (None, Sub or Up, whichever leaves
/// the smallest values), then deflated. Several times smaller than
/// [`encode_png`] for pictures of the 3D view.
///
/// # Errors
/// [`ShotError::BadDimensions`] when the slice does not match the size.
pub fn encode_png_small(width: usize, height: usize, rgba: &[u8]) -> Result<Vec<u8>, ShotError> {
    let expected = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .unwrap_or(usize::MAX);
    if width == 0 || height == 0 || rgba.len() != expected || width > u32::MAX as usize {
        return Err(ShotError::BadDimensions {
            width,
            height,
            len: rgba.len(),
        });
    }
    let stride = width * 4;
    let mut raw = Vec::with_capacity(height * (stride + 1));
    let zero = vec![0u8; stride];
    let mut up_row: &[u8] = &zero;
    let mut sub = vec![0u8; stride];
    let mut up = vec![0u8; stride];
    for row in rgba.chunks_exact(stride) {
        for x in 0..stride {
            let left = if x >= 4 { row[x - 4] } else { 0 };
            sub[x] = row[x].wrapping_sub(left);
            up[x] = row[x].wrapping_sub(up_row[x]);
        }
        let cost = |v: &[u8]| {
            v.iter()
                .map(|&b| u64::from((b as i8).unsigned_abs()))
                .sum::<u64>()
        };
        let (kind, bytes) = [(0u8, row), (1, sub.as_slice()), (2, up.as_slice())]
            .into_iter()
            .min_by_key(|(_, v)| cost(v))
            .unwrap_or((0, row));
        raw.push(kind);
        raw.extend_from_slice(bytes);
        up_row = row;
    }
    let mut idat = vec![0x78, 0x01];
    idat.extend_from_slice(&deflate_fixed(&raw));
    idat.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut png = Vec::with_capacity(idat.len() + 128);
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n']);
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &idat);
    push_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

/// Encode and write a PNG file.
///
/// # Errors
/// [`ShotError`] for bad dimensions or I/O failure.
pub fn write_png(
    path: &std::path::Path,
    width: usize,
    height: usize,
    rgba: &[u8],
) -> Result<(), ShotError> {
    let png = encode_png(width, height, rgba)?;
    std::fs::write(path, png).map_err(ShotError::Io)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// Every byte value at every place: `width * height * 4` bytes, integer
    /// arithmetic only.
    fn pattern(width: usize, height: usize) -> Vec<u8> {
        (0..width * height * 4)
            .map(|i| (i * 7 + i / 13) as u8)
            .collect()
    }

    /// A picture like the 3D view: a gradient background and a block.
    fn gradient(w: usize, h: usize) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let inside = (100..180).contains(&x) && (60..140).contains(&y);
                let g = (40 + y / 4) as u8;
                let px: [u8; 4] = if inside {
                    [200, 140, 60, 255]
                } else {
                    [g, g, g + 8, 255]
                };
                rgba.extend_from_slice(&px);
            }
        }
        rgba
    }

    /// SHA-256 of the bytes as lowercase hex.
    fn sha256_hex(bytes: &[u8]) -> String {
        codec::hex::encode(&codec::hash::sha256(bytes))
    }

    #[test]
    fn written_bytes_are_pinned() {
        // The bytes both writers gave before their checksums moved to the
        // shared `codec` crate (docs/decisions.md, package ENG-2c): whole
        // files for two small pictures, the SHA-256 of three larger ones.
        // Pixels, filters and checksums are integer arithmetic, so the
        // same bytes come out on every system.
        #[rustfmt::skip]
        let stored: [u8; 77] = [
            137, 80, 78, 71, 13, 10, 26, 10,
            0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1, 8, 6, 0, 0, 0,
            244, 34, 127, 138,
            0, 0, 0, 20, 73, 68, 65, 84, 120, 1, 1, 9, 0, 246, 255,
            0, 1, 2, 3, 4, 250, 251, 252, 253, 10, 19, 3, 249,
            204, 42, 52, 236,
            0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ];
        assert_eq!(
            encode_png(2, 1, &[1, 2, 3, 4, 250, 251, 252, 253]).unwrap(),
            stored
        );
        #[rustfmt::skip]
        let small: [u8; 80] = [
            137, 80, 78, 71, 13, 10, 26, 10,
            0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 3, 0, 0, 0, 2, 8, 6, 0, 0, 0,
            157, 116, 102, 26,
            0, 0, 0, 23, 73, 68, 65, 84, 120, 1, 99, 100, 96, 231, 19, 149, 129,
            2, 198, 144, 152, 228, 44, 89, 40, 7, 0, 38, 189, 3, 107,
            23, 173, 241, 2,
            0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ];
        assert_eq!(encode_png_small(3, 2, &pattern(3, 2)).unwrap(), small);
        assert_eq!(
            sha256_hex(&encode_png(200, 90, &pattern(200, 90)).unwrap()),
            "08775076e231dd552cfd35ddf95cf233557b5c10e8e57d6d1e99c58f98ba736a"
        );
        assert_eq!(
            sha256_hex(&encode_png_small(320, 200, &gradient(320, 200)).unwrap()),
            "e57b0c78576f5948f287ee1fcc7b6458c3a06b486eabbc5c1bf3a3e5c635748a"
        );
        assert_eq!(
            sha256_hex(&encode_png_small(200, 90, &pattern(200, 90)).unwrap()),
            "07e2d648fdcd456ff40805916c8b26f2ac2d4cb4d46d5270e734a80870bcd154"
        );
    }

    /// The chunks of a PNG file, `(type, data)` in order, each one's CRC
    /// checked.
    fn chunks_of(png: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
        assert_eq!(
            &png[..8],
            &[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'],
            "PNG signature"
        );
        let mut out = Vec::new();
        let mut at = 8;
        while at < png.len() {
            let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
            let kind: [u8; 4] = png[at + 4..at + 8].try_into().unwrap();
            let data = png[at + 8..at + 8 + len].to_vec();
            let crc = u32::from_be_bytes(png[at + 8 + len..at + 12 + len].try_into().unwrap());
            assert_eq!(
                crc,
                codec::checksum::crc32(&png[at + 4..at + 8 + len]),
                "CRC of {}",
                String::from_utf8_lossy(&kind)
            );
            out.push((kind, data));
            at += 12 + len;
        }
        assert_eq!(at, png.len(), "the last chunk ends the file");
        out
    }

    /// The scanlines in a zlib stream of stored deflate blocks, its
    /// Adler-32 checked.
    fn unstore(zlib: &[u8]) -> Vec<u8> {
        assert_eq!(&zlib[..2], &[0x78, 0x01], "zlib header");
        assert_eq!(u16::from_be_bytes([zlib[0], zlib[1]]) % 31, 0, "FCHECK");
        let mut raw = Vec::new();
        let mut at = 2;
        loop {
            let last = zlib[at] & 1 == 1;
            assert_eq!(zlib[at] >> 1, 0, "a stored block");
            let len = u16::from_le_bytes([zlib[at + 1], zlib[at + 2]]);
            let nlen = u16::from_le_bytes([zlib[at + 3], zlib[at + 4]]);
            assert_eq!(nlen, !len, "NLEN is the complement of LEN");
            raw.extend_from_slice(&zlib[at + 5..at + 5 + usize::from(len)]);
            at += 5 + usize::from(len);
            if last {
                break;
            }
        }
        let adler = u32::from_be_bytes(zlib[at..at + 4].try_into().unwrap());
        assert_eq!(adler, codec::checksum::adler32(&raw), "Adler-32");
        assert_eq!(at + 4, zlib.len(), "the Adler-32 ends the stream");
        raw
    }

    #[test]
    fn a_written_screenshot_file_reads_back() {
        // The `--smoke-shot` path: write_png to a file, read the file the
        // way an image viewer does (chunks and their CRCs, the zlib stream
        // and its Adler-32, the scanlines) and get the pixels back. Two
        // stored blocks, so the block boundary is crossed too.
        let (w, h) = (200usize, 90usize);
        let rgba = pattern(w, h);
        let dir = std::env::temp_dir().join(format!("openstation-shot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shot.png");
        write_png(&path, w, h, &rgba).unwrap();
        let png = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let chunks = chunks_of(&png);
        let kinds: Vec<&[u8; 4]> = chunks.iter().map(|(k, _)| k).collect();
        assert_eq!(kinds, [b"IHDR", b"IDAT", b"IEND"]);
        let ihdr = &chunks[0].1;
        assert_eq!(&ihdr[..4], &(w as u32).to_be_bytes());
        assert_eq!(&ihdr[4..8], &(h as u32).to_be_bytes());
        assert_eq!(&ihdr[8..], &[8, 6, 0, 0, 0]);
        let raw = unstore(&chunks[1].1);
        let stride = w * 4;
        assert_eq!(raw.len(), h * (stride + 1));
        let mut back = Vec::with_capacity(rgba.len());
        for line in raw.chunks_exact(stride + 1) {
            assert_eq!(line[0], 0, "filter None");
            back.extend_from_slice(&line[1..]);
        }
        assert_eq!(back, rgba);
        // The compressed writer's file has valid chunks too.
        let small = encode_png_small(w, h, &rgba).unwrap();
        let kinds: Vec<[u8; 4]> = chunks_of(&small).into_iter().map(|(k, _)| k).collect();
        assert_eq!(kinds, [*b"IHDR", *b"IDAT", *b"IEND"]);
    }

    #[test]
    fn known_crc_and_adler_vectors() {
        // Published check values: CRC-32("123456789") and Adler-32 of the
        // same string (RFC 1950's algorithm).
        let nine = b"123456789";
        assert_eq!(crc32(nine.iter().copied()), 0xCBF4_3926);
        assert_eq!(adler32(nine), 0x091E_01DE);
        // IEND's CRC is a fixed constant in every PNG ever written.
        assert_eq!(crc32(*b"IEND"), 0xAE42_6082);
    }

    #[test]
    fn one_pixel_png_has_the_expected_layout() {
        let png = encode_png(1, 1, &[255, 0, 0, 255]).unwrap();
        // Signature.
        assert_eq!(
            &png[..8],
            &[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n']
        );
        // IHDR: length 13, then dimensions 1x1.
        assert_eq!(&png[8..12], &13u32.to_be_bytes());
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[16..20], &1u32.to_be_bytes());
        assert_eq!(&png[20..24], &1u32.to_be_bytes());
        // Bit depth 8, RGBA.
        assert_eq!(&png[24..26], &[8, 6]);
        // The file ends with the constant IEND chunk.
        assert_eq!(
            &png[png.len() - 12..],
            &[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]
        );
        // Chunk layout: IHDR spans bytes 8..33 (len + tag + 13 + CRC), so
        // IDAT's length field is 33..37 and its tag 37..41. The payload is
        // zlib header + one stored block of 5 bytes (filter + 4 channel
        // bytes) + Adler: 2 + 5 + 5 + 4 = 16 bytes.
        assert_eq!(&png[33..37], &16u32.to_be_bytes());
        assert_eq!(&png[37..41], b"IDAT");
        // zlib header, then the stored block: final flag 1, LEN 5 (le),
        // NLEN = !5, filter byte 0, the red pixel.
        assert_eq!(&png[41..43], &[0x78, 0x01]);
        assert_eq!(&png[43..53], &[1, 5, 0, 0xFA, 0xFF, 0, 255, 0, 0, 255]);
    }

    #[test]
    fn multi_block_images_round_the_block_boundary() {
        // 100x50 RGBA = 20 050 raw bytes with filters: needs one 65 535-byte
        // block? No — fits one block; force two with 200x90 (72 090 bytes).
        let w = 200;
        let h = 90;
        let pixels = vec![127u8; w * h * 4];
        let png = encode_png(w, h, &pixels).unwrap();
        let raw_len = h * (w * 4 + 1);
        assert!(raw_len > 0xFFFF);
        // IDAT length: 2 (zlib hdr) + 2 blocks' 5-byte headers + raw + 4.
        let idat_len = u32::from_be_bytes([png[33], png[34], png[35], png[36]]) as usize;
        assert_eq!(idat_len, 2 + 5 * 2 + raw_len + 4);
    }

    /// Inflate of one fixed-Huffman block (enough to read back what
    /// [`deflate_fixed`] writes).
    fn inflate_fixed(data: &[u8]) -> Vec<u8> {
        let mut pos = 0usize; // bit position
        let mut bit = |pos: &mut usize| -> u32 {
            let b = (data[*pos / 8] >> (*pos % 8)) & 1;
            *pos += 1;
            u32::from(b)
        };
        let bits = |pos: &mut usize, n: u32, bit: &mut dyn FnMut(&mut usize) -> u32| -> u32 {
            (0..n).fold(0, |acc, i| acc | (bit(pos) << i))
        };
        assert_eq!(bits(&mut pos, 1, &mut bit), 1, "final block");
        assert_eq!(bits(&mut pos, 2, &mut bit), 1, "fixed codes");
        let mut out: Vec<u8> = Vec::new();
        loop {
            // Codes are read most significant bit first.
            let mut code = 0u32;
            for _ in 0..7 {
                code = (code << 1) | bit(&mut pos);
            }
            let sym = if code <= 0x17 {
                256 + code
            } else {
                code = (code << 1) | bit(&mut pos);
                if (0x30..=0xBF).contains(&code) {
                    code - 0x30
                } else if (0xC0..=0xC7).contains(&code) {
                    280 + code - 0xC0
                } else {
                    code = (code << 1) | bit(&mut pos);
                    144 + code - 0x190
                }
            };
            match sym {
                0..=255 => out.push(sym as u8),
                256 => return out,
                _ => {
                    let li = (sym - 257) as usize;
                    let len = usize::from(LEN_BASE[li])
                        + bits(&mut pos, u32::from(LEN_EXTRA[li]), &mut bit) as usize;
                    let mut dc = 0u32;
                    for _ in 0..5 {
                        dc = (dc << 1) | bit(&mut pos);
                    }
                    let di = dc as usize;
                    let dist = usize::from(DIST_BASE[di])
                        + bits(&mut pos, u32::from(DIST_EXTRA[di]), &mut bit) as usize;
                    let start = out.len() - dist;
                    for k in 0..len {
                        out.push(out[start + k]);
                    }
                }
            }
        }
    }

    #[test]
    fn compressed_pngs_read_back_and_are_small() {
        // Text with repeats, runs, and every byte value.
        let mut data: Vec<u8> = b"abcabcabcabcabc hello hello hello ".to_vec();
        data.extend(std::iter::repeat_n(7u8, 1000));
        data.extend(0..=255u8);
        data.extend(std::iter::repeat_n(b"xyz".to_vec(), 400).flatten());
        assert_eq!(inflate_fixed(&deflate_fixed(&data)), data);
        // A picture like the 3D view: a gradient background and a block.
        let (w, h) = (320usize, 200usize);
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let inside = (100..180).contains(&x) && (60..140).contains(&y);
                let g = (40 + y / 4) as u8;
                let px: [u8; 4] = if inside {
                    [200, 140, 60, 255]
                } else {
                    [g, g, g + 8, 255]
                };
                rgba.extend_from_slice(&px);
            }
        }
        let small = encode_png_small(w, h, &rgba).unwrap();
        let stored = encode_png(w, h, &rgba).unwrap();
        assert!(
            small.len() * 20 < stored.len(),
            "{} vs {}",
            small.len(),
            stored.len()
        );
        // Its IDAT reads back to filtered rows of the right size whose
        // Adler-32 is the one written.
        let idat_len = u32::from_be_bytes([small[33], small[34], small[35], small[36]]) as usize;
        let idat = &small[41..41 + idat_len];
        let raw = inflate_fixed(&idat[2..idat.len() - 4]);
        assert_eq!(raw.len(), h * (w * 4 + 1));
        assert_eq!(&idat[idat.len() - 4..], &adler32(&raw).to_be_bytes());
        // Undo the filters: the pixels come back.
        let stride = w * 4;
        let mut back: Vec<u8> = Vec::with_capacity(w * h * 4);
        for (y, line) in raw.chunks_exact(stride + 1).enumerate() {
            let kind = line[0];
            for x in 0..stride {
                let left = if x >= 4 { back[y * stride + x - 4] } else { 0 };
                let up = if y > 0 { back[(y - 1) * stride + x] } else { 0 };
                let v = match kind {
                    0 => line[1 + x],
                    1 => line[1 + x].wrapping_add(left),
                    2 => line[1 + x].wrapping_add(up),
                    _ => panic!("filter {kind}"),
                };
                back.push(v);
            }
        }
        assert_eq!(back, rgba);
    }

    #[test]
    fn bad_dimensions_are_refused() {
        assert!(matches!(
            encode_png(2, 2, &[0; 3]),
            Err(ShotError::BadDimensions { .. })
        ));
        assert!(matches!(
            encode_png(0, 5, &[]),
            Err(ShotError::BadDimensions { .. })
        ));
    }
}
