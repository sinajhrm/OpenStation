//! WebSocket frames as the mock controller writes and reads them (RFC 6455
//! section 5.2): a server's frames go out unmasked, a client's frames come
//! in masked.

/// A text message.
pub(crate) const TEXT: u8 = 0x1;
/// The connection is closing.
pub(crate) const CLOSE: u8 = 0x8;
/// "Are you there?"
pub(crate) const PING: u8 = 0x9;
/// The answer to a ping.
pub(crate) const PONG: u8 = 0xA;

/// The largest frame the mock reads from a client, in payload bytes. A
/// client sends pings, pongs and a close; nothing of it is large.
pub(crate) const MAX_PAYLOAD: usize = 64 * 1024;

/// Status 1000, "normal closure" (RFC 6455 section 7.4.1).
pub(crate) const NORMAL: u16 = 1000;
/// Status 1002, "protocol error" (RFC 6455 section 7.4.1).
pub(crate) const PROTOCOL_ERROR: u16 = 1002;

/// One whole (unfragmented) frame from the server: the FIN bit, the
/// opcode, the length in its shortest form, then the payload as it is.
/// "A server MUST NOT mask any frames that it sends to the client" (RFC
/// 6455 section 5.1).
pub(crate) fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.push(0x80 | (opcode & 0x0f));
    match (u8::try_from(payload.len()), u16::try_from(payload.len())) {
        (Ok(short), _) if short < 126 => out.push(short),
        (_, Ok(medium)) => {
            out.push(126);
            out.extend_from_slice(&medium.to_be_bytes());
        }
        _ => {
            out.push(127);
            out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
    out
}

/// A close frame with its status code.
pub(crate) fn close(status: u16) -> Vec<u8> {
    frame(CLOSE, &status.to_be_bytes())
}

/// A frame a client sent, unmasked.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    /// The opcode: [`TEXT`], [`CLOSE`], [`PING`], [`PONG`], or another.
    pub opcode: u8,
    /// The payload with the mask taken off.
    pub payload: Vec<u8>,
}

/// Why a client's bytes are not a frame the mock goes on with.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FrameError {
    /// The frame is not masked: "a client MUST mask all frames that it
    /// sends to the server", and a server that gets an unmasked one closes
    /// the connection (RFC 6455 section 5.1).
    Unmasked,
    /// The frame says it is longer than [`MAX_PAYLOAD`].
    TooLarge,
}

/// The first frame in `buffer` and the number of bytes it took; `None`
/// while the frame is not all there yet.
pub(crate) fn parse(buffer: &[u8]) -> Result<Option<(Frame, usize)>, FrameError> {
    let [first, second, rest @ ..] = buffer else {
        return Ok(None);
    };
    if second & 0x80 == 0 {
        return Err(FrameError::Unmasked);
    }
    let (length, rest) = match second & 0x7f {
        126 => {
            let Some((bytes, rest)) = rest.split_first_chunk::<2>() else {
                return Ok(None);
            };
            (u64::from(u16::from_be_bytes(*bytes)), rest)
        }
        127 => {
            let Some((bytes, rest)) = rest.split_first_chunk::<8>() else {
                return Ok(None);
            };
            (u64::from_be_bytes(*bytes), rest)
        }
        short => (u64::from(short), rest),
    };
    let length = usize::try_from(length)
        .ok()
        .filter(|length| *length <= MAX_PAYLOAD)
        .ok_or(FrameError::TooLarge)?;
    let Some((mask, rest)) = rest.split_first_chunk::<4>() else {
        return Ok(None);
    };
    let Some(masked) = rest.get(..length) else {
        return Ok(None);
    };
    let payload = masked
        .iter()
        .zip(mask.iter().cycle())
        .map(|(byte, key)| byte ^ key)
        .collect();
    let used = buffer.len() - rest.len() + length;
    Ok(Some((
        Frame {
            opcode: first & 0x0f,
            payload,
        },
        used,
    )))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The examples of RFC 6455 section 5.7.
    #[test]
    fn frames_of_rfc6455_examples() {
        // "A single-frame unmasked text message" holding "Hello".
        assert_eq!(
            frame(TEXT, b"Hello"),
            [0x81, 0x05, 0x48, 0x65, 0x6c, 0x6c, 0x6f]
        );
        // "Unmasked Ping request" with the body "Hello".
        assert_eq!(
            frame(PING, b"Hello"),
            [0x89, 0x05, 0x48, 0x65, 0x6c, 0x6c, 0x6f]
        );
        // "256 bytes binary message in a single unmasked frame":
        // 0x82 0x7E 0x0100, then the data.
        let medium = frame(0x2, &[7u8; 256]);
        assert_eq!(medium[..4], [0x82, 0x7e, 0x01, 0x00]);
        assert_eq!(medium.len(), 4 + 256);
        // "64KiB binary message in a single unmasked frame":
        // 0x82 0x7F 0x0000000000010000, then the data.
        let large = frame(0x2, &vec![7u8; 65_536]);
        assert_eq!(large[..10], [0x82, 0x7f, 0, 0, 0, 0, 0, 1, 0, 0]);
        assert_eq!(large.len(), 10 + 65_536);
        // The longest short form is 125 bytes.
        assert_eq!(frame(TEXT, &[b'a'; 125])[1], 125);
        assert_eq!(frame(TEXT, &[b'a'; 126])[1], 126);

        // "A single-frame masked text message" holding "Hello".
        let masked = [
            0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58,
        ];
        assert_eq!(
            parse(&masked),
            Ok(Some((
                Frame {
                    opcode: TEXT,
                    payload: b"Hello".to_vec()
                },
                11
            )))
        );
        // "Masked Pong response" with the same body.
        let mut pong = masked;
        pong[0] = 0x8a;
        let (read, used) = parse(&pong).unwrap().unwrap();
        assert_eq!(
            (read.opcode, read.payload.as_slice(), used),
            (PONG, &b"Hello"[..], 11)
        );
    }

    /// A frame cut anywhere is "not all there yet", never a shorter frame;
    /// what follows a frame is left for the next call.
    #[test]
    fn client_frames_are_read_piece_by_piece() {
        let mask = [0x11, 0x22, 0x33, 0x44];
        let masked = |opcode: u8, payload: &[u8]| {
            let mut out = vec![0x80 | opcode];
            if payload.len() < 126 {
                out.push(0x80 | payload.len() as u8);
            } else {
                out.push(0x80 | 126);
                out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            }
            out.extend_from_slice(&mask);
            out.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, k)| b ^ k));
            out
        };
        let long: Vec<u8> = (0..300u16).map(|i| (i % 251) as u8).collect();
        let mut wire = masked(PING, b"are you there");
        let first = wire.len();
        wire.extend(masked(TEXT, &long));
        for cut in 0..first {
            assert_eq!(parse(&wire[..cut]), Ok(None), "cut at {cut}");
        }
        let (ping, used) = parse(&wire).unwrap().unwrap();
        assert_eq!(used, first);
        assert_eq!(ping.opcode, PING);
        assert_eq!(ping.payload, b"are you there");
        for cut in first..wire.len() {
            assert_eq!(parse(&wire[first..cut]), Ok(None), "cut at {cut}");
        }
        let (text, used) = parse(&wire[first..]).unwrap().unwrap();
        assert_eq!(used, wire.len() - first);
        assert_eq!(text.payload, long);

        // An empty payload is a whole frame.
        assert_eq!(
            parse(&masked(CLOSE, b"")),
            Ok(Some((
                Frame {
                    opcode: CLOSE,
                    payload: vec![]
                },
                6
            )))
        );
    }

    #[test]
    fn unmasked_and_oversized_client_frames_are_refused() {
        assert_eq!(parse(&frame(TEXT, b"Hello")), Err(FrameError::Unmasked));
        // A length of 64 KiB + 1 in the 64-bit form, refused from its
        // header alone.
        let mut huge = vec![0x82, 0x80 | 127];
        huge.extend_from_slice(&(MAX_PAYLOAD as u64 + 1).to_be_bytes());
        assert_eq!(parse(&huge), Err(FrameError::TooLarge));
        let mut absurd = vec![0x82, 0x80 | 127];
        absurd.extend_from_slice(&u64::MAX.to_be_bytes());
        assert_eq!(parse(&absurd), Err(FrameError::TooLarge));
        // The largest allowed length waits for its bytes.
        let mut most = vec![0x82, 0x80 | 127];
        most.extend_from_slice(&(MAX_PAYLOAD as u64).to_be_bytes());
        assert_eq!(parse(&most), Ok(None));
        assert_eq!(close(NORMAL), [0x88, 0x02, 0x03, 0xe8]);
        assert_eq!(close(PROTOCOL_ERROR), [0x88, 0x02, 0x03, 0xea]);
    }
}
