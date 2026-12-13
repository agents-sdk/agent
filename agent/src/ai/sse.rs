//! Incremental server-sent-events decoding. Pure: bytes in, events out.
//!
//! Network chunks can split anywhere — inside a line, inside a UTF-8 character, between `\r` and
//! `\n` — so bytes are buffered and only complete lines are decoded. This is where stream-parsing bugs
//! usually live; the tests split input at every byte position.

#![cfg_attr(
    not(feature = "reqwest"),
    allow(dead_code, reason = "driven by the HTTP shell, which needs `reqwest`")
)]

/// One dispatched SSE event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SseEvent {
    /// The `event:` field, if any.
    pub(crate) event: Option<String>,
    /// The `data:` lines joined with `\n`.
    pub(crate) data: String,
}

/// Decoder state between chunks.
#[derive(Clone, Debug, Default)]
pub(crate) struct SseDecoder {
    /// Bytes after the last complete line.
    pending: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

impl SseDecoder {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Consumes one network chunk, returning every event it completes.
    pub(crate) fn feed(mut self, chunk: &[u8]) -> (Self, Vec<SseEvent>) {
        self.pending.extend_from_slice(chunk);
        let mut out = Vec::new();
        let mut start = 0;
        while let Some(offset) = self.pending[start..].iter().position(|&b| b == b'\n') {
            let end = start + offset;
            let line = self.pending[start..end]
                .strip_suffix(b"\r")
                .unwrap_or(&self.pending[start..end]);
            let line = String::from_utf8_lossy(line).into_owned();
            if let Some(event) = self.line(&line) {
                out.push(event);
            }
            start = end + 1;
        }
        self.pending.drain(..start);
        (self, out)
    }

    /// The stream ended. An event whose lines all arrived but whose trailing blank line did not is
    /// still dispatched (servers commonly omit it, and dropping it would lose the stop reason or
    /// usage). An unterminated last line is a truncated write and is discarded, so a cut connection
    /// surfaces as "ended early" rather than as garbage.
    pub(crate) fn finish(mut self) -> Vec<SseEvent> {
        self.dispatch().into_iter().collect()
    }

    fn line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "data" => self.data.push(value.to_owned()),
            "event" => self.event = Some(value.to_owned()),
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        if self.data.is_empty() {
            self.event = None;
            return None;
        }
        Some(SseEvent {
            event: self.event.take(),
            data: std::mem::take(&mut self.data).join("\n"),
        })
    }
}

/// Decodes a complete body in one go.
#[cfg(test)]
pub(crate) fn decode_all(chunks: &[&[u8]]) -> Vec<SseEvent> {
    let (decoder, mut out) =
        chunks
            .iter()
            .fold((SseDecoder::new(), Vec::new()), |(d, mut acc), chunk| {
                let (d, events) = d.feed(chunk);
                acc.extend(events);
                (d, acc)
            });
    out.extend(decoder.finish());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ev(event: Option<&str>, data: &str) -> SseEvent {
        SseEvent {
            event: event.map(str::to_owned),
            data: data.to_owned(),
        }
    }

    #[test]
    fn decodes_fields_comments_and_multiline_data() {
        let body = b": keep-alive\r\nevent: message_start\r\ndata: {\"a\":1}\r\n\r\ndata: line1\ndata: line2\nid: 7\n\ndata:no-space\n\n";
        assert_eq!(
            decode_all(&[body]),
            vec![
                ev(Some("message_start"), "{\"a\":1}"),
                ev(None, "line1\nline2"),
                ev(None, "no-space"),
            ]
        );
    }

    #[test]
    fn dispatches_a_final_event_without_trailing_blank_line() {
        assert_eq!(decode_all(&[b"data: x\n"]), vec![ev(None, "x")]);
    }

    #[test]
    fn discards_an_unterminated_last_line() {
        assert_eq!(
            decode_all(&[b"data: a\n\ndata: {\"trunc"]),
            vec![ev(None, "a")]
        );
    }

    #[test]
    fn blank_lines_without_data_dispatch_nothing() {
        assert_eq!(
            decode_all(&[b"\n\nevent: ping\n\n"]),
            Vec::<SseEvent>::new()
        );
    }

    proptest! {
        /// Splitting the body at arbitrary byte positions (inside lines, inside UTF-8 characters,
        /// between `\r` and `\n`) yields the same events.
        #[test]
        fn chunk_boundaries_do_not_matter(
            datas in prop::collection::vec("[^\r\n]{0,12}", 1..6),
            crlf in any::<bool>(),
            cuts in prop::collection::vec(any::<prop::sample::Index>(), 0..10),
        ) {
            let nl = if crlf { "\r\n" } else { "\n" };
            let body = datas.iter().fold(String::new(), |acc, d| acc + "data: " + d + nl + nl);
            let bytes = body.as_bytes();
            let mut points: Vec<usize> = cuts.iter().map(|i| i.index(bytes.len() + 1)).collect();
            points.sort_unstable();
            points.dedup();
            let mut chunks = Vec::new();
            let mut last = 0;
            for p in points.into_iter().chain([bytes.len()]) {
                chunks.push(&bytes[last..p]);
                last = p;
            }
            let whole = decode_all(&[bytes]);
            prop_assert_eq!(decode_all(&chunks), whole.clone());
            let expected: Vec<_> = datas.iter().map(|d| ev(None, d)).collect();
            prop_assert_eq!(whole, expected);
        }
    }
}
