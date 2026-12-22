/// One server-sent event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SseEvent {
    pub event: Option<String>,
    pub id: Option<String>,
    pub data: String,
}

/// Incremental parser for `text/event-stream` bodies.
///
/// Feed it raw bytes in whatever pieces the network delivers. It works on bytes
/// until a line is complete, so a multi-byte character may span two pieces.
#[derive(Debug, Default)]
pub struct SseParser {
    line: Vec<u8>,
    after_cr: bool,
    current: SseEvent,
    has_data: bool,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        let mut events = Vec::new();
        for &byte in bytes {
            let was_cr = std::mem::replace(&mut self.after_cr, byte == b'\r');
            match byte {
                b'\n' if was_cr => {}
                b'\n' | b'\r' => self.end_line(&mut events),
                _ => self.line.push(byte),
            }
        }
        events
    }

    /// Call at the end of the body: some servers omit the final blank line.
    pub fn finish(&mut self) -> Option<SseEvent> {
        let mut events = Vec::new();
        if !self.line.is_empty() {
            self.end_line(&mut events);
        }
        self.dispatch(&mut events);
        events.pop()
    }

    fn end_line(&mut self, events: &mut Vec<SseEvent>) {
        let line = std::mem::take(&mut self.line);
        if line.is_empty() {
            self.dispatch(events);
            return;
        }
        let line = String::from_utf8_lossy(&line);
        let (field, value) = line.split_once(':').unwrap_or((&line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "data" => {
                if self.has_data {
                    self.current.data.push('\n');
                }
                self.current.data.push_str(value);
                self.has_data = true;
            }
            "event" => self.current.event = Some(value.to_owned()),
            "id" => self.current.id = Some(value.to_owned()),
            _ => {}
        }
    }

    fn dispatch(&mut self, events: &mut Vec<SseEvent>) {
        let event = std::mem::take(&mut self.current);
        if std::mem::take(&mut self.has_data) {
            events.push(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(events: &[SseEvent]) -> Vec<&str> {
        events.iter().map(|event| event.data.as_str()).collect()
    }

    #[test]
    fn parses_events_split_at_any_byte() {
        let body = "event: a\r\ndata: h\u{e9}llo\r\n\r\n: comment\ndata: one\ndata:two\n\ndata: x\r\r";
        let whole = SseParser::new().feed(body.as_bytes());
        assert_eq!(data(&whole), ["h\u{e9}llo", "one\ntwo", "x"]);
        assert_eq!(whole[0].event.as_deref(), Some("a"));
        assert_eq!(whole[1].event, None);

        let mut parser = SseParser::new();
        let bytewise: Vec<_> = body.bytes().flat_map(|byte| parser.feed(&[byte])).collect();
        assert_eq!(bytewise, whole);
    }

    #[test]
    fn finish_returns_an_unterminated_event_once() {
        let mut parser = SseParser::new();
        assert!(parser.feed(b"data: [DONE]").is_empty());
        assert_eq!(parser.finish().unwrap().data, "[DONE]");
        assert_eq!(parser.finish(), None);
    }

    #[test]
    fn events_without_data_are_dropped() {
        assert!(SseParser::new().feed(b"event: ping\n\n").is_empty());
    }
}
