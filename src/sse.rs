//! Reads server-sent events while they stream by, also from compressed responses.

use bytes::Bytes;
use std::io::Write;

/// More than this of a single event is not kept.
const MAX_EVENT: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SseEvent {
    pub name: String,
    pub id: String,
    pub data: Bytes,
    pub len: u64,
}

#[derive(Default)]
pub struct Parser {
    line: Vec<u8>,
    /// The last byte was a carriage return, which may belong to a line feed.
    cr: bool,
    started: bool,
    name: String,
    id: String,
    data: Vec<u8>,
    len: u64,
    any: bool,
}

impl Parser {
    pub fn push(&mut self, mut bytes: &[u8]) -> Vec<SseEvent> {
        let mut out = vec![];
        while !bytes.is_empty() {
            if std::mem::take(&mut self.cr) && bytes[0] == b'\n' {
                bytes = &bytes[1..];
                continue;
            }
            match bytes.iter().position(|b| matches!(b, b'\n' | b'\r')) {
                Some(i) => {
                    self.add(&bytes[..i]);
                    self.cr = bytes[i] == b'\r';
                    bytes = &bytes[i + 1..];
                    let line = std::mem::take(&mut self.line);
                    out.extend(self.end_line(&line));
                }
                None => {
                    self.add(bytes);
                    break;
                }
            }
        }
        out
    }

    fn add(&mut self, part: &[u8]) {
        let room = (MAX_EVENT + 64).saturating_sub(self.line.len()).min(part.len());
        self.line.extend_from_slice(&part[..room]);
        self.len += (part.len() - room) as u64;
    }

    fn end_line(&mut self, line: &[u8]) -> Option<SseEvent> {
        let line = if std::mem::replace(&mut self.started, true) { line } else { line.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(line) };
        if line.is_empty() {
            let any = std::mem::take(&mut self.any);
            let (name, id, len) = (std::mem::take(&mut self.name), std::mem::take(&mut self.id), std::mem::take(&mut self.len));
            let mut data = std::mem::take(&mut self.data);
            data.pop();
            // Only comments, which servers send to keep the connection open.
            return any.then(|| SseEvent { name, id, len: len + data.len() as u64, data: data.into() });
        }
        let (field, value) = match line.iter().position(|b| *b == b':') {
            Some(0) => return None,
            Some(i) => (&line[..i], line[i + 1..].strip_prefix(b" ").unwrap_or(&line[i + 1..])),
            None => (line, &b""[..]),
        };
        let text = || String::from_utf8_lossy(value).into_owned();
        match field {
            b"data" => {
                let room = MAX_EVENT.saturating_sub(self.data.len()).min(value.len());
                self.data.extend_from_slice(&value[..room]);
                self.len += (value.len() - room) as u64;
                self.data.push(b'\n');
            }
            b"event" => self.name = text(),
            b"id" => self.id = text(),
            _ => return None,
        }
        self.any = true;
        None
    }
}

/// Undoes the compression of a response piece by piece.
enum Unpack {
    Plain,
    Gzip(flate2::write::MultiGzDecoder<Vec<u8>>),
    Deflate(flate2::write::ZlibDecoder<Vec<u8>>),
    Brotli(Box<brotli::DecompressorWriter<Vec<u8>>>),
    Zstd(zstd::stream::write::Decoder<'static, Vec<u8>>),
}

pub struct Reader {
    unpack: Unpack,
    parser: Parser,
}

impl Reader {
    /// `None` when the encoding is unknown.
    pub fn new(encoding: &str) -> Option<Self> {
        let unpack = match encoding.trim().to_ascii_lowercase().as_str() {
            "" | "identity" => Unpack::Plain,
            "gzip" | "x-gzip" => Unpack::Gzip(flate2::write::MultiGzDecoder::new(vec![])),
            "deflate" => Unpack::Deflate(flate2::write::ZlibDecoder::new(vec![])),
            "br" => Unpack::Brotli(Box::new(brotli::DecompressorWriter::new(vec![], 4096))),
            "zstd" => Unpack::Zstd(zstd::stream::write::Decoder::new(vec![]).ok()?),
            _ => return None,
        };
        Some(Self { unpack, parser: Parser::default() })
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        fn through<W: Write>(w: &mut W, bytes: &[u8]) {
            // A broken stream shows what came before; the app gets it untouched anyway.
            let _ = w.write_all(bytes).and_then(|_| w.flush());
        }
        let plain = match &mut self.unpack {
            Unpack::Plain => return self.parser.push(bytes),
            Unpack::Gzip(w) => { through(w, bytes); std::mem::take(w.get_mut()) }
            Unpack::Deflate(w) => { through(w, bytes); std::mem::take(w.get_mut()) }
            Unpack::Brotli(w) => { through(w.as_mut(), bytes); std::mem::take(w.get_mut()) }
            Unpack::Zstd(w) => { through(w, bytes); std::mem::take(w.get_mut()) }
        };
        self.parser.push(&plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &[u8], step: usize) -> Vec<(String, String, String)> {
        let mut p = Parser::default();
        text.chunks(step).flat_map(|c| p.push(c)).map(|e| (e.name, e.id, String::from_utf8_lossy(&e.data).into_owned())).collect()
    }

    #[test]
    fn reads_events_however_they_are_cut() {
        let text = "\u{FEFF}: hello\n\nevent: price\r\nid: 7\r\ndata: {\"a\":1}\r\n\r\ndata: Căn\ndata:  hộ\n\nretry: 10\n\nevent:done\rdata\r\rdata: unfinished";
        for step in 1..text.len() {
            let got = all(text.as_bytes(), step);
            let want = [("price", "7", "{\"a\":1}"), ("", "", "Căn\n hộ"), ("done", "", "")];
            assert_eq!(got.iter().map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str())).collect::<Vec<_>>(), want, "cut every {step}");
        }
    }

    #[test]
    fn reads_compressed_streams_as_they_arrive() {
        let send = |w: &mut dyn Write, i: usize| { write!(w, "data: {i}\n\n").unwrap(); w.flush().unwrap(); };
        for encoding in ["gzip", "deflate", "br", "zstd"] {
            let mut reader = Reader::new(encoding).unwrap();
            let mut got = vec![];
            macro_rules! run { ($w:expr, $sent:expr) => {{
                let mut w = $w;
                let mut read = 0;
                for i in 0..5 {
                    send(&mut w, i);
                    let sent: Vec<u8> = $sent(&w);
                    let new = reader.push(&sent[read..]);
                    read = sent.len();
                    assert_eq!(new.len(), 1, "{encoding}: event {i} must not wait for the next one");
                    got.extend(new);
                }
            }}; }
            match encoding {
                "gzip" => run!(flate2::write::GzEncoder::new(vec![], Default::default()), |w: &flate2::write::GzEncoder<Vec<u8>>| w.get_ref().clone()),
                "deflate" => run!(flate2::write::ZlibEncoder::new(vec![], Default::default()), |w: &flate2::write::ZlibEncoder<Vec<u8>>| w.get_ref().clone()),
                "br" => run!(brotli::CompressorWriter::new(vec![], 4096, 5, 22), |w: &brotli::CompressorWriter<Vec<u8>>| w.get_ref().clone()),
                _ => run!(zstd::stream::write::Encoder::new(vec![], 3).unwrap(), |w: &zstd::stream::write::Encoder<'static, Vec<u8>>| w.get_ref().clone()),
            }
            assert_eq!(got[4].data, "4");
        }
        assert!(Reader::new("lzma").is_none());
    }

    #[test]
    fn a_huge_event_is_cut_not_kept() {
        let mut p = Parser::default();
        p.push(b"data: ");
        for _ in 0..40 {
            p.push(&vec![b'x'; 100_000]);
        }
        let e = p.push(b"\n\ndata: ok\n\n");
        assert!(e[0].data.len() <= MAX_EVENT && e[0].len >= 3_999_000 && e[1].data == "ok", "{} {}", e[0].data.len(), e[0].len);
    }
}
