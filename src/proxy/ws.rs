//! Passive WebSocket frame reader. It watches a byte stream and reports messages
//! without altering what is relayed.

use bytes::Bytes;

const MAX_STORED: usize = 1024 * 1024;

#[derive(Default)]
pub struct WsReader {
    head: Vec<u8>,
    frame: Option<Frame>,
    /// Data message being assembled from fragments.
    msg: Vec<u8>,
    msg_opcode: u8,
    msg_len: u64,
    control: Vec<u8>,
}

struct Frame {
    fin: bool,
    opcode: u8,
    mask: Option<[u8; 4]>,
    remaining: u64,
    pos: usize,
}

pub struct Message {
    pub opcode: u8,
    pub data: Bytes,
    pub len: u64,
}

impl WsReader {
    pub fn feed(&mut self, mut data: &[u8], mut emit: impl FnMut(Message)) {
        while !data.is_empty() || self.frame.as_ref().is_some_and(|f| f.remaining == 0) {
            let Some(frame) = &mut self.frame else {
                self.head.push(data[0]);
                data = &data[1..];
                self.frame = parse_head(&self.head);
                if let Some(f) = &self.frame {
                    self.head.clear();
                    if matches!(f.opcode, 1 | 2) {
                        self.msg.clear();
                        self.msg_len = 0;
                        self.msg_opcode = f.opcode;
                    }
                }
                continue;
            };
            let is_control = frame.opcode >= 8;
            let take = (frame.remaining.min(data.len() as u64)) as usize;
            let target = if is_control { &mut self.control } else { &mut self.msg };
            for (i, b) in data[..take].iter().enumerate() {
                if target.len() >= MAX_STORED {
                    break;
                }
                target.push(frame.mask.map_or(*b, |m| b ^ m[(frame.pos + i) % 4]));
            }
            frame.pos += take;
            frame.remaining -= take as u64;
            if !is_control {
                self.msg_len += take as u64;
            }
            data = &data[take..];
            if frame.remaining == 0 {
                let (fin, opcode) = (frame.fin, frame.opcode);
                self.frame = None;
                if is_control {
                    let data = std::mem::take(&mut self.control);
                    emit(Message { opcode, len: data.len() as u64, data: data.into() });
                } else if fin {
                    let mut data = std::mem::take(&mut self.msg);
                    data.shrink_to_fit();
                    emit(Message { opcode: self.msg_opcode, len: self.msg_len, data: data.into() });
                }
            }
        }
    }
}

fn parse_head(h: &[u8]) -> Option<Frame> {
    if h.len() < 2 {
        return None;
    }
    let masked = h[1] & 0x80 != 0;
    let (len, mut at) = match h[1] & 0x7f {
        126 if h.len() >= 4 => (u16::from_be_bytes([h[2], h[3]]) as u64, 4),
        127 if h.len() >= 10 => (u64::from_be_bytes(h[2..10].try_into().ok()?), 10),
        126 | 127 => return None,
        n => (n as u64, 2),
    };
    let mut mask = None;
    if masked {
        mask = Some(h.get(at..at + 4)?.try_into().ok()?);
        at += 4;
    }
    debug_assert_eq!(at, h.len());
    Some(Frame { fin: h[0] & 0x80 != 0, opcode: h[0] & 0x0f, mask, remaining: len, pos: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(fin: bool, op: u8, mask: Option<[u8; 4]>, data: &[u8]) -> Vec<u8> {
        let mut f = vec![(fin as u8) << 7 | op];
        let m = if mask.is_some() { 0x80 } else { 0 };
        if data.len() < 126 {
            f.push(m | data.len() as u8);
        } else {
            f.push(m | 126);
            f.extend((data.len() as u16).to_be_bytes());
        }
        match mask {
            Some(k) => {
                f.extend(k);
                f.extend(data.iter().enumerate().map(|(i, b)| b ^ k[i % 4]));
            }
            None => f.extend(data),
        }
        f
    }

    #[test]
    fn reads_frames_at_any_split() {
        let long = "x".repeat(300);
        let mut wire = frame(true, 1, Some([1, 2, 3, 4]), "chào".as_bytes());
        wire.extend(frame(false, 1, None, b"ab"));
        wire.extend(frame(true, 9, None, b"")); // ping between fragments
        wire.extend(frame(true, 0, None, b"cd"));
        wire.extend(frame(true, 2, None, long.as_bytes()));
        for chunk in [1, 2, 3, 7, 1000] {
            let mut got = vec![];
            let mut r = WsReader::default();
            for c in wire.chunks(chunk) {
                r.feed(c, |m| got.push((m.opcode, String::from_utf8(m.data.to_vec()).unwrap())));
            }
            assert_eq!(
                got,
                vec![(1, "chào".into()), (9, "".into()), (1, "abcd".into()), (2, long.clone())],
                "chunk size {chunk}"
            );
        }
    }
}
