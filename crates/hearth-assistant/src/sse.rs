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
    buf: String,
}

impl SseParser {
    pub fn push(&mut self, chunk: &str) -> Vec<SseEvent> {
        self.buf.push_str(chunk);
        let mut out = Vec::new();
        while let Some((end, sep)) = find_blank(&self.buf) {
            let raw = self.buf[..end].to_string();
            self.buf.drain(..end + sep);
            if let Some(event) = parse_block(&raw) {
                out.push(event);
            }
        }
        out
    }

    /// Flush a trailing event that arrived without a final blank line.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        if self.buf.trim().is_empty() {
            self.buf.clear();
            return Vec::new();
        }
        let raw = std::mem::take(&mut self.buf);
        parse_block(&raw).into_iter().collect()
    }
}

fn find_blank(buf: &str) -> Option<(usize, usize)> {
    let crlf = buf.find("\r\n\r\n").map(|index| (index, 4));
    let lf = buf.find("\n\n").map(|index| (index, 2));
    match (crlf, lf) {
        (Some(a), Some(b)) if a.0 <= b.0 => Some(a),
        (Some(_), Some(b)) => Some(b),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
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
