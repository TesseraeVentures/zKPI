//! WebSocket frames (RFC 6455), as much of them as the relayer's stream needs: the opening
//! handshake's answer, text messages, ping, pong and close. On the standard library alone, as
//! the relayer's HTTP is. A message is bounded in size, so a client cannot make the relayer
//! hold much.

use base64::Engine;

/// What the handshake's key is joined to before it is hashed. The protocol's own constant.
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub const CONTINUATION: u8 = 0;
pub const TEXT: u8 = 1;
pub const BINARY: u8 = 2;
pub const CLOSE: u8 = 8;
pub const PING: u8 = 9;
pub const PONG: u8 = 10;

/// SHA-1, which the handshake names. It is used for nothing else: no secret is kept by it.
pub fn sha1(bytes: &[u8]) -> [u8; 20] {
    let mut state: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut padded = bytes.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend(((bytes.len() as u64) * 8).to_be_bytes());
    for block in padded.as_chunks::<64>().0 {
        let mut words = [0u32; 80];
        for (at, word) in block.as_chunks::<4>().0.iter().enumerate() {
            words[at] = u32::from_be_bytes(*word);
        }
        for at in 16..80 {
            words[at] =
                (words[at - 3] ^ words[at - 8] ^ words[at - 14] ^ words[at - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (at, word) in words.iter().enumerate() {
            let (mix, constant) = match at {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(mix)
                .wrapping_add(e)
                .wrapping_add(constant)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = next;
        }
        for (kept, turned) in state.iter_mut().zip([a, b, c, d, e]) {
            *kept = kept.wrapping_add(turned);
        }
    }
    let mut out = [0u8; 20];
    for (at, word) in state.iter().enumerate() {
        out[at * 4..at * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// What a server answers a client's `Sec-WebSocket-Key` with.
pub fn accept_key(key: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(sha1(format!("{key}{GUID}").as_bytes()))
}

/// One whole frame. A client's frames are masked and a server's are not.
pub fn frame(opcode: u8, payload: &[u8], mask: Option<[u8; 4]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | (opcode & 0x0f));
    let masked = if mask.is_some() { 0x80 } else { 0 };
    match payload.len() {
        len if len < 126 => out.push(masked | len as u8),
        len if len <= u16::MAX as usize => {
            out.push(masked | 126);
            out.extend((len as u16).to_be_bytes());
        }
        len => {
            out.push(masked | 127);
            out.extend((len as u64).to_be_bytes());
        }
    }
    match mask {
        Some(mask) => {
            out.extend(mask);
            out.extend(
                payload
                    .iter()
                    .enumerate()
                    .map(|(at, byte)| byte ^ mask[at % 4]),
            );
        }
        None => out.extend(payload),
    }
    out
}

/// A text message as a server sends one.
pub fn text(message: &str) -> Vec<u8> {
    frame(TEXT, message.as_bytes(), None)
}

/// What one side has said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close,
}

/// One frame: whether it ends its message, its kind, and its payload without its mask.
type Frame = (bool, u8, Vec<u8>);

/// Frames read from bytes as they arrive, and put together into messages.
#[derive(Debug)]
pub struct Reader {
    buffer: Vec<u8>,
    /// A message that is arriving in more than one frame: its kind, and what has come.
    partial: Option<(u8, Vec<u8>)>,
    /// A server reads a client's frames, which must be masked. A client reads a server's,
    /// which must not be.
    from_client: bool,
    most: usize,
}

impl Reader {
    /// `from_client` is true for a server's reader. No message may be longer than `most`.
    pub fn new(from_client: bool, most: usize) -> Self {
        Reader {
            buffer: Vec::new(),
            partial: None,
            from_client,
            most,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next whole message, if all of it has arrived. `Err` says why the bytes are not
    /// ones this reads, and the connection is then closed.
    pub fn message(&mut self) -> Result<Option<Message>, &'static str> {
        loop {
            let Some((fin, opcode, payload)) = self.frame()? else {
                return Ok(None);
            };
            match opcode {
                CLOSE => return Ok(Some(Message::Close)),
                PING | PONG if !fin => return Err("a control frame in parts"),
                PING => return Ok(Some(Message::Ping(payload))),
                PONG => return Ok(Some(Message::Pong(payload))),
                TEXT | BINARY => {
                    if self.partial.is_some() {
                        return Err("a new message inside another");
                    }
                    if fin {
                        return Self::whole(opcode, payload).map(Some);
                    }
                    self.partial = Some((opcode, payload));
                }
                CONTINUATION => {
                    let Some((kind, mut so_far)) = self.partial.take() else {
                        return Err("a continuation of nothing");
                    };
                    if so_far.len() + payload.len() > self.most {
                        return Err("a message too long");
                    }
                    so_far.extend(payload);
                    if fin {
                        return Self::whole(kind, so_far).map(Some);
                    }
                    self.partial = Some((kind, so_far));
                }
                _ => return Err("a frame of no known kind"),
            }
        }
    }

    fn whole(kind: u8, payload: Vec<u8>) -> Result<Message, &'static str> {
        if kind != TEXT {
            return Err("a binary message");
        }
        String::from_utf8(payload)
            .map(Message::Text)
            .map_err(|_| "text that is not UTF-8")
    }

    /// One frame off the front of the buffer: whether it ends its message, its kind and its
    /// payload, unmasked.
    fn frame(&mut self) -> Result<Option<Frame>, &'static str> {
        let bytes = &self.buffer;
        if bytes.len() < 2 {
            return Ok(None);
        }
        if bytes[0] & 0x70 != 0 {
            return Err("an extension that was not agreed");
        }
        let (fin, opcode) = (bytes[0] & 0x80 != 0, bytes[0] & 0x0f);
        let masked = bytes[1] & 0x80 != 0;
        if masked != self.from_client {
            return Err("a frame masked the wrong way");
        }
        let (len, mut at) = match bytes[1] & 0x7f {
            126 => {
                if bytes.len() < 4 {
                    return Ok(None);
                }
                (u16::from_be_bytes([bytes[2], bytes[3]]) as u64, 4)
            }
            127 => {
                if bytes.len() < 10 {
                    return Ok(None);
                }
                (
                    u64::from_be_bytes(bytes[2..10].try_into().expect("eight bytes")),
                    10,
                )
            }
            short => (short as u64, 2),
        };
        if len > self.most as u64 || (opcode >= CLOSE && len > 125) {
            return Err("a frame too long");
        }
        let len = len as usize;
        let mask = if masked {
            if bytes.len() < at + 4 {
                return Ok(None);
            }
            let mask: [u8; 4] = bytes[at..at + 4].try_into().expect("four bytes");
            at += 4;
            Some(mask)
        } else {
            None
        };
        if bytes.len() < at + len {
            return Ok(None);
        }
        let mut payload = bytes[at..at + len].to_vec();
        if let Some(mask) = mask {
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index % 4];
            }
        }
        self.buffer.drain(..at + len);
        Ok(Some((fin, opcode, payload)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn sha1_is_the_standards() {
        // the examples of FIPS 180: nothing, "abc", and a message longer than one block
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        assert_eq!(
            hex(&sha1(&[b'a'; 1_000])),
            "291e9a6c66994949b57ba5e650361e98fc36b1ba"
        );
    }

    #[test]
    fn the_handshake_is_answered_as_the_protocol_says() {
        // the example of RFC 6455, section 1.3
        assert_eq!(
            accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn a_message_is_read_whole_however_its_bytes_arrive() {
        let mask = [0x37, 0xfa, 0x21, 0x3d];
        // the example of RFC 6455, section 5.7: "Hello", masked
        let hello = frame(TEXT, b"Hello", Some(mask));
        assert_eq!(
            hello,
            [0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58]
        );
        assert_eq!(text("Hello"), [0x81, 0x05, b'H', b'e', b'l', b'l', b'o']);

        let mut reader = Reader::new(true, 4_096);
        // a byte at a time: nothing until the last
        for (at, byte) in hello.iter().enumerate() {
            assert_eq!(reader.message(), Ok(None), "{at}");
            reader.push(&[*byte]);
        }
        assert_eq!(reader.message(), Ok(Some(Message::Text("Hello".into()))));
        assert_eq!(reader.message(), Ok(None));

        // two messages and a ping in one read, the first of them in two frames
        let mut bytes = frame(TEXT, b"Hel", Some(mask));
        bytes[0] &= 0x7f;
        bytes.extend(frame(PING, b"?", Some(mask)));
        bytes.extend(frame(CONTINUATION, b"lo", Some(mask)));
        let long = "x".repeat(300);
        bytes.extend(frame(TEXT, long.as_bytes(), Some(mask)));
        bytes.extend(frame(CLOSE, &[], Some(mask)));
        reader.push(&bytes);
        assert_eq!(reader.message(), Ok(Some(Message::Ping(b"?".to_vec()))));
        assert_eq!(reader.message(), Ok(Some(Message::Text("Hello".into()))));
        assert_eq!(reader.message(), Ok(Some(Message::Text(long.clone()))));
        assert_eq!(reader.message(), Ok(Some(Message::Close)));

        // a server's frames, as a client reads them
        let mut client = Reader::new(false, 100_000);
        let large = "y".repeat(70_000);
        client.push(&text(&large));
        client.push(&frame(PONG, b"", None));
        assert_eq!(client.message(), Ok(Some(Message::Text(large))));
        assert_eq!(client.message(), Ok(Some(Message::Pong(Vec::new()))));
    }

    #[test]
    fn what_is_not_a_message_is_refused() {
        let mask = [1, 2, 3, 4];
        let refused = |bytes: Vec<u8>| {
            let mut reader = Reader::new(true, 64);
            reader.push(&bytes);
            reader.message().expect_err("a refusal")
        };
        assert_eq!(refused(text("unmasked")), "a frame masked the wrong way");
        assert_eq!(
            refused(frame(TEXT, &[b'z'; 65], Some(mask))),
            "a frame too long"
        );
        assert_eq!(
            refused(frame(BINARY, b"\x00", Some(mask))),
            "a binary message"
        );
        assert_eq!(
            refused(frame(TEXT, &[0xff, 0xfe], Some(mask))),
            "text that is not UTF-8"
        );
        assert_eq!(
            refused(frame(CONTINUATION, b"lo", Some(mask))),
            "a continuation of nothing"
        );
        assert_eq!(
            refused(frame(3, b"", Some(mask))),
            "a frame of no known kind"
        );
        let mut compressed = frame(TEXT, b"hi", Some(mask));
        compressed[0] |= 0x40;
        assert_eq!(refused(compressed), "an extension that was not agreed");
        // a message in parts may not grow past the limit either
        let mut first = frame(TEXT, &[b'a'; 40], Some(mask));
        first[0] &= 0x7f;
        first.extend(frame(CONTINUATION, &[b'a'; 40], Some(mask)));
        assert_eq!(refused(first), "a message too long");
        // and a client's reader refuses a masked frame
        let mut client = Reader::new(false, 64);
        client.push(&frame(TEXT, b"hi", Some(mask)));
        assert!(client.message().is_err());
    }
}
