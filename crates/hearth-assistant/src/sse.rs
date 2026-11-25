//! Server-sent events, as Anthropic streams them.
//!
//! Blocks are split on a blank line. A chunk may end in the middle of a line
//! or an event, so the parser keeps a remainder.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

#[derive(Debug, Default)]
pub struct SseParser {
    buf: Vec<u8>,
}

impl SseParser {
    pub fn push(&mut self, chunk: impl AsRef<[u8]>) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk.as_ref());
        let mut out = Vec::new();
        let mut consumed = 0;
        while let Some((end, sep)) = find_blank(&self.buf[consumed..]) {
            let end = consumed + end;
            let raw = String::from_utf8_lossy(&self.buf[consumed..end]);
            consumed = end + sep;
            if let Some(event) = parse_block(&raw) {
                out.push(event);
            }
        }
        self.buf.drain(..consumed);
        out
    }

    /// Flush a trailing event that arrived without a final blank line.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let raw = std::mem::take(&mut self.buf);
        parse_block(&String::from_utf8_lossy(&raw)).into_iter().collect()
    }
}

fn find_blank(buf: &[u8]) -> Option<(usize, usize)> {
    buf.iter().enumerate().find_map(|(index, byte)| {
        if *byte != b'\n' {
            return None;
        }
        let rest = &buf[index + 1..];
        if rest.starts_with(b"\n") {
            Some((index, 2))
        } else if rest.starts_with(b"\r\n") {
            Some((index, 3))
        } else {
            None
        }
    })
}

fn parse_block(raw: &str) -> Option<SseEvent> {
    let mut event = String::new();
    let mut data = Vec::new();
    for line in raw.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            event = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("data:") {
            data.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
        }
    }
    if data.is_empty() {
        return None;
    }
    let data = data.join("\n");
    if data == "[DONE]" {
        return None;
    }
    Some(SseEvent { event, data })
}
