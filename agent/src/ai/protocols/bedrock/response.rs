//! Converse stream → `StreamEvent`s. Pure.
//!
//! A streamed reply is an AWS event stream: binary frames, each carrying headers and one JSON
//! payload. The frames are cut apart here ([`EventStream`]) and translated one by one
//! ([`ConverseMapper`]). The mapper only translates. It does not emit `Start` first for an
//! exception, and it does not close plain text blocks; the normalizer does. It sends `BlockDone`
//! itself only where the wire carries a value the deltas cannot: a reasoning signature, an
//! encrypted block, or a block this version does not know.

use std::collections::{BTreeMap, BTreeSet};

use super::PROVIDER;
use super::error::exception;
use crate::provider::{
    Content, Error, ErrorKind, Executor, Json, Meta, Reasoning, StopReason, StreamEvent,
    ToolCallId, Unknown, Usage,
};

// ---- The framing ----

/// The bytes before the headers of a frame: its total length, the length of its headers and a
/// checksum of both.
const PRELUDE: usize = 12;
/// The checksum at the end of a frame.
const TRAILER: usize = 4;

/// Cuts an AWS event stream into frames. Pure.
#[derive(Clone, Debug, Default)]
pub(crate) struct EventStream {
    /// The bytes of the frames that are not complete yet.
    pending: Vec<u8>,
    /// A frame did not parse; the framing cannot be trusted after that.
    failed: bool,
}

/// One frame of an AWS event stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    /// `:message-type`: `event`, `exception` or `error`.
    pub(crate) message_type: Option<String>,
    /// `:event-type`: the kind of an event.
    pub(crate) event_type: Option<String>,
    /// `:exception-type`: the kind of an exception.
    pub(crate) exception_type: Option<String>,
    /// `:error-code`: an error the service did not model.
    pub(crate) error_code: Option<String>,
    /// `:error-message`: what it says.
    pub(crate) error_message: Option<String>,
    /// The JSON of the event.
    pub(crate) payload: Vec<u8>,
}

impl EventStream {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Consumes one network chunk and returns the frames that are complete in it. Nothing follows a
    /// frame that does not parse.
    pub(crate) fn feed(mut self, chunk: &[u8]) -> (Self, Vec<Result<Frame, Error>>) {
        self.pending.extend_from_slice(chunk);
        let mut out = Vec::new();
        while !self.failed && !self.pending.is_empty() {
            match self.next_frame() {
                Ok(Some(frame)) => out.push(Ok(frame)),
                Ok(None) => break,
                Err(err) => {
                    self.failed = true;
                    out.push(Err(err));
                }
            }
        }
        (self, out)
    }

    /// The body ended. A frame that is not complete was cut by the connection.
    pub(crate) fn finish(&self) -> Result<(), Error> {
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(incomplete())
        }
    }

    /// The next frame, once all of its bytes arrived. A frame is waited for as its lengths say, so
    /// a wrong length never holds more than what was received.
    fn next_frame(&mut self) -> Result<Option<Frame>, Error> {
        let bytes = self.pending.as_slice();
        let Some(prelude) = bytes.first_chunk::<PRELUDE>() else {
            return Ok(None);
        };
        let total = u32_at(prelude, 0) as usize;
        let headers = u32_at(prelude, 4) as usize;
        if crc32(&prelude[..8]) != u32_at(prelude, 8) {
            return Err(malformed("checksum in the prelude"));
        }
        if total < PRELUDE + TRAILER || headers > total - PRELUDE - TRAILER {
            return Err(malformed("lengths"));
        }
        let Some((frame, _)) = bytes.split_at_checked(total) else {
            return Ok(None);
        };
        let Some((body, checksum)) = frame.split_at_checked(frame.len() - TRAILER) else {
            return Err(malformed("lengths"));
        };
        if crc32(body) != u32_at(checksum, 0) {
            return Err(malformed("checksum"));
        }
        let headers_end = PRELUDE + headers;
        let frame = Frame::parse(&body[PRELUDE..headers_end], &body[headers_end..])?;
        self.pending.drain(..total);
        Ok(Some(frame))
    }
}

impl Frame {
    /// Reads the headers of a frame. Only string values are kept: the ones this module reads are.
    fn parse(mut headers: &[u8], payload: &[u8]) -> Result<Self, Error> {
        let mut frame = Self {
            message_type: None,
            event_type: None,
            exception_type: None,
            error_code: None,
            error_message: None,
            payload: payload.to_vec(),
        };
        // The service pads nothing, but the framing lets a frame end its headers on a zero.
        while !headers.is_empty() && headers.iter().any(|&byte| byte != 0) {
            let (name, value, rest) = header(headers)?;
            headers = rest;
            match name {
                ":message-type" => frame.message_type = value,
                ":event-type" => frame.event_type = value,
                ":exception-type" => frame.exception_type = value,
                ":error-code" => frame.error_code = value,
                ":error-message" => frame.error_message = value,
                _ => {}
            }
        }
        Ok(frame)
    }

    /// What a frame that reports a failure says: the message of its payload, else the one in its
    /// headers.
    fn failure_message(&self) -> String {
        serde_json::from_slice::<Json>(&self.payload)
            .ok()
            .map(|data| message_in(&data).to_owned())
            .or_else(|| self.error_message.clone())
            .unwrap_or_default()
    }
}

/// One header: its name, its value when it is a string, and the bytes after it.
fn header(bytes: &[u8]) -> Result<(&str, Option<String>, &[u8]), Error> {
    let Some((&name_len, rest)) = bytes.split_first() else {
        return Err(malformed("headers"));
    };
    let name_len = usize::from(name_len);
    let Some((name, rest)) = rest.split_at_checked(name_len) else {
        return Err(malformed("headers"));
    };
    let name = std::str::from_utf8(name).map_err(|_| malformed("headers"))?;
    let Some((&kind, rest)) = rest.split_first() else {
        return Err(malformed("headers"));
    };
    // 0 and 1 are the booleans, 2 to 5 fixed-width numbers, 8 a timestamp, 9 a uuid; 6 and 7
    // carry their length as two bytes before the bytes themselves.
    let width = match kind {
        0 | 1 => 0,
        2 => 1,
        3 => 2,
        4 => 4,
        5 | 8 => 8,
        9 => 16,
        6 | 7 => {
            let Some((len, rest)) = rest.split_first_chunk::<2>() else {
                return Err(malformed("headers"));
            };
            let len = usize::from(u16::from_be_bytes(*len));
            let Some((value, rest)) = rest.split_at_checked(len) else {
                return Err(malformed("headers"));
            };
            let value = (kind == 7).then(|| String::from_utf8_lossy(value).into_owned());
            return Ok((name, value, rest));
        }
        _ => return Err(malformed("headers")),
    };
    let Some((_, rest)) = rest.split_at_checked(width) else {
        return Err(malformed("headers"));
    };
    Ok((name, None, rest))
}

/// CRC-32 as the event stream checks its frames (the reflected IEEE polynomial).
const fn checksum_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0;
    let mut byte = 0u32;
    while index < 256 {
        let mut value = byte;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 0 {
                value >> 1
            } else {
                0xEDB8_8320 ^ (value >> 1)
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
        byte += 1;
    }
    table
}

static CHECKSUM_TABLE: [u32; 256] = checksum_table();

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc = CHECKSUM_TABLE[((crc ^ u32::from(byte)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// The big-endian number of four bytes, from where they start.
fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap_or_default())
}

fn malformed(what: &str) -> Error {
    Error::new(
        ErrorKind::Decode,
        format!("event stream frame has bad {what}"),
    )
    .with_provider(PROVIDER)
}

// ---- Base64, for encrypted reasoning ----

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Decodes base64. `None` for a character that is not of the alphabet; padding carries no bits.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for byte in text.bytes() {
        if byte == b'=' {
            continue;
        }
        let value = u32::try_from(BASE64.iter().position(|&sign| sign == byte)?).ok()?;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buffer >> bits) & 0xFF).ok()?);
        }
        // Only the bits no whole byte took yet are kept.
        buffer &= (1 << bits) - 1;
    }
    Some(out)
}

/// Encodes bytes as base64, padded to a multiple of four characters.
fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let mut buffer = 0u32;
        for (at, &byte) in group.iter().enumerate() {
            buffer |= u32::from(byte) << (16 - 8 * at);
        }
        for sign in 0..4 {
            // Three bytes make four characters; what a short group lacks is padded.
            if sign <= group.len() {
                out.push(char::from(
                    BASE64[((buffer >> (18 - 6 * sign)) & 0x3F) as usize],
                ));
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ---- The events ----

/// How far the end of a reply has come.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ending {
    /// `messageStop` did not come.
    Open,
    /// `messageStop` came. The metadata may still be on its way, or may have come first.
    Stopped,
    /// `Stop` was emitted, or a failure ended the reply; nothing follows.
    Done,
}

/// What the block at one wire index holds.
#[derive(Clone, Debug)]
enum Block {
    Text,
    Thinking,
    /// `start.toolUse`: the client runs the tool.
    ToolUse,
    /// A block this version does not know, kept whole so that it can be sent back unchanged.
    Unknown {
        kind: String,
        raw: Json,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct ConverseMapper {
    started: bool,
    /// How far the end of the reply has come.
    ending: Ending,
    /// The stop reason, once `messageStop` came.
    stop: Option<StopReason>,
    /// `metadata` came: the usage of the reply.
    metadata: bool,
    blocks: BTreeMap<u32, Block>,
    /// Blocks that received `contentBlockStop`; a late delta or a repeated stop changes nothing.
    stopped: BTreeSet<u32>,
    /// The reasoning of a block: its text, and a signature that arrives in pieces and is complete
    /// only at the end of the block.
    reasoning: BTreeMap<u32, Reasoning>,
    /// The pieces of an encrypted block, each encoded on its own.
    encrypted: BTreeMap<u32, Vec<String>>,
}

impl ConverseMapper {
    pub(crate) fn new() -> Self {
        Self {
            started: false,
            ending: Ending::Open,
            stop: None,
            metadata: false,
            blocks: BTreeMap::new(),
            stopped: BTreeSet::new(),
            reasoning: BTreeMap::new(),
            encrypted: BTreeMap::new(),
        }
    }

    /// Maps one frame. A failure ends the response; nothing after it is translated.
    pub(crate) fn map(mut self, frame: &Frame) -> (Self, Result<Vec<StreamEvent>, Error>) {
        if self.ending == Ending::Done {
            return (self, Ok(Vec::new()));
        }
        let mut out = Vec::new();
        let result = match frame.message_type.as_deref() {
            Some("exception" | "error") => {
                self.ending = Ending::Done;
                return (
                    self,
                    Err(exception(
                        frame
                            .exception_type
                            .as_deref()
                            .or(frame.error_code.as_deref()),
                        &frame.failure_message(),
                    )),
                );
            }
            // A frame that does not say which kind of message it holds is read by what it carries.
            Some("event") | None => {
                self.event(frame.event_type.as_deref(), &frame.payload, &mut out)
            }
            other => {
                out.push(StreamEvent::Unknown(unknown(
                    other.unwrap_or("message"),
                    &raw_of(&frame.payload),
                )));
                Ok(())
            }
        };
        (self, result.map(|()| out))
    }

    fn event(
        &mut self,
        kind: Option<&str>,
        payload: &[u8],
        out: &mut Vec<StreamEvent>,
    ) -> Result<(), Error> {
        let data: Json = serde_json::from_slice(payload).map_err(|e| {
            Error::new(ErrorKind::Decode, format!("invalid stream event: {e}"))
                .with_provider(PROVIDER)
        })?;
        if !self.started {
            self.started = true;
            out.push(StreamEvent::Start {
                meta: Meta::default().with_provider(PROVIDER),
            });
        }
        match kind {
            Some("messageStart") => Ok(()),
            Some("contentBlockStart") => self.block_start(&data, out),
            Some("contentBlockDelta") => self.delta(&data, out),
            Some("contentBlockStop") => self.block_stop(&data, out),
            Some("messageStop") => {
                self.message_stop(&data, out);
                Ok(())
            }
            Some("metadata") => {
                self.metadata(&data, out);
                Ok(())
            }
            // A failure the service reports as an event, named after its exception.
            Some(kind) if kind.ends_with("Exception") => {
                self.ending = Ending::Done;
                Err(exception(Some(kind), message_in(&data)))
            }
            Some(kind) => {
                out.push(StreamEvent::Unknown(unknown(kind, &data)));
                Ok(())
            }
            None => {
                out.push(StreamEvent::Unknown(unknown("event", &data)));
                Ok(())
            }
        }
    }

    fn block_start(&mut self, data: &Json, out: &mut Vec<StreamEvent>) -> Result<(), Error> {
        let index = index_of(data)?;
        self.stopped.remove(&index);
        self.reasoning.remove(&index);
        self.encrypted.remove(&index);
        let start = &data["start"];
        match start.get("toolUse").filter(|tool| tool.is_object()) {
            // A call for the client carries no type. Some gateways omit the id; a deterministic one
            // keeps results matchable.
            Some(tool) if tool.get("type").is_none_or(Json::is_null) => {
                let id = tool["toolUseId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map_or_else(|| format!("tooluse_{index}"), str::to_owned);
                out.push(StreamEvent::ToolCallStart {
                    index,
                    id: ToolCallId::new(id),
                    name: tool["name"].as_str().unwrap_or_default().to_owned(),
                    executor: Executor::Client,
                });
                self.blocks.insert(index, Block::ToolUse);
            }
            // A tool the provider runs, or a block of another kind: kept whole.
            Some(_) => {
                self.blocks.insert(index, unknown_block(start));
            }
            // No start, or an empty one: the deltas say what the block holds.
            None => {
                self.blocks.entry(index).or_insert(Block::Text);
            }
        }
        Ok(())
    }

    fn delta(&mut self, data: &Json, out: &mut Vec<StreamEvent>) -> Result<(), Error> {
        let index = index_of(data)?;
        if self.stopped.contains(&index) {
            return Ok(());
        }
        let delta = &data["delta"];
        // The wire sends empty fragments; they carry nothing.
        if let Json::String(text) = &delta["text"] {
            if !text.is_empty() {
                self.blocks.entry(index).or_insert(Block::Text);
                out.push(StreamEvent::TextDelta {
                    index,
                    text: text.clone(),
                });
            }
            return Ok(());
        }
        if let Json::String(json) = &delta["toolUse"]["input"] {
            if !json.is_empty() {
                // Arguments that arrive before the call was announced still belong to a call.
                if !matches!(self.blocks.get(&index), Some(Block::ToolUse)) {
                    self.blocks.insert(index, Block::ToolUse);
                    out.push(StreamEvent::ToolCallStart {
                        index,
                        id: ToolCallId::new(format!("tooluse_{index}")),
                        name: String::new(),
                        executor: Executor::Client,
                    });
                }
                out.push(StreamEvent::ToolCallDelta {
                    index,
                    json: json.clone(),
                });
            }
            return Ok(());
        }
        let reasoning = &delta["reasoningContent"];
        if let Json::String(text) = &reasoning["text"] {
            if !text.is_empty() {
                self.thinking(index).text.push_str(text);
                out.push(StreamEvent::ReasoningDelta {
                    index,
                    text: text.clone(),
                });
            }
            return Ok(());
        }
        if let Json::String(signature) = &reasoning["signature"] {
            if !signature.is_empty() {
                self.thinking(index)
                    .signature
                    .get_or_insert_with(String::new)
                    .push_str(signature);
            }
            return Ok(());
        }
        if let Json::String(piece) = &reasoning["redactedContent"] {
            if !piece.is_empty() {
                self.open_thinking(index);
                self.encrypted.entry(index).or_default().push(piece.clone());
            }
            return Ok(());
        }
        // A delta this version does not know is kept, not dropped: a consumer may understand it.
        out.push(StreamEvent::Unknown(unknown(
            first_key(delta).unwrap_or("delta"),
            data,
        )));
        Ok(())
    }

    /// The reasoning of the block at `index`. A block that announced nothing — no start, or
    /// `start: {}` — is a reasoning block once reasoning arrives for it.
    fn thinking(&mut self, index: u32) -> &mut Reasoning {
        self.open_thinking(index);
        self.reasoning.entry(index).or_default()
    }

    fn open_thinking(&mut self, index: u32) {
        if matches!(self.blocks.get(&index), None | Some(Block::Text)) {
            self.blocks.insert(index, Block::Thinking);
        }
    }

    fn block_stop(&mut self, data: &Json, out: &mut Vec<StreamEvent>) -> Result<(), Error> {
        let index = index_of(data)?;
        if !self.stopped.insert(index) {
            return Ok(());
        }
        match self.blocks.get(&index) {
            Some(Block::Thinking) => {
                if let Some(pieces) = self
                    .encrypted
                    .remove(&index)
                    .filter(|pieces| !pieces.is_empty())
                {
                    // The pieces were encoded one by one; one string is what goes back.
                    let bytes: Vec<u8> = pieces
                        .iter()
                        .filter_map(|piece| base64_decode(piece))
                        .flatten()
                        .collect();
                    out.push(StreamEvent::BlockDone {
                        index,
                        content: Content::Reasoning(Reasoning {
                            text: String::new(),
                            signature: None,
                            encrypted: Some(base64_encode(&bytes)),
                        }),
                    });
                } else if let Some(reasoning) = self.reasoning.remove(&index).filter(|reasoning| {
                    reasoning
                        .signature
                        .as_deref()
                        .is_some_and(|signature| !signature.is_empty())
                }) {
                    // The signature arrives after the last delta; without it the reasoning cannot be replayed.
                    out.push(StreamEvent::BlockDone {
                        index,
                        content: Content::Reasoning(reasoning),
                    });
                }
            }
            Some(Block::ToolUse) => out.push(StreamEvent::ToolCallEnd { index }),
            Some(Block::Unknown { kind, raw }) => out.push(StreamEvent::BlockDone {
                index,
                content: Content::Unknown(unknown(kind, raw)),
            }),
            Some(Block::Text) | None => {}
        }
        Ok(())
    }

    fn message_stop(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        self.stop = data["stopReason"].as_str().map(stop_reason);
        if self.ending == Ending::Open {
            self.ending = Ending::Stopped;
        }
        self.end(out);
    }

    fn metadata(&mut self, data: &Json, out: &mut Vec<StreamEvent>) {
        self.metadata = true;
        if let Some(usage) = usage_in(&data["usage"]) {
            out.push(StreamEvent::Usage(usage));
        }
        self.end(out);
    }

    /// `Stop` comes once the stop reason and the metadata have both arrived, whichever is last:
    /// models send them in either order.
    fn end(&mut self, out: &mut Vec<StreamEvent>) {
        if self.ending == Ending::Stopped && self.metadata {
            self.ending = Ending::Done;
            out.push(StreamEvent::Stop {
                reason: self.stop.clone().unwrap_or(StopReason::EndTurn),
                state: None,
            });
        }
    }

    /// The body ended: the error that explains why the response is incomplete, if it is.
    pub(crate) fn finish(&self) -> Result<Vec<StreamEvent>, Error> {
        if self.ending == Ending::Done {
            Ok(Vec::new())
        } else {
            Err(incomplete())
        }
    }
}

/// The error for a body that ended before the response was complete.
fn incomplete() -> Error {
    Error::new(
        ErrorKind::Network,
        "the stream ended before the response finished",
    )
    .with_provider(PROVIDER)
}

/// The usage of a `metadata` event, in the spec's accounting. The prompt is reported without what
/// was read from or written to the cache, and Converse counts no reasoning tokens of its own. The
/// cache counts appear under two spellings, `cacheReadInputTokens` and the older
/// `cacheReadInputTokenCount`, in one and the same reply.
fn usage_in(usage: &Json) -> Option<Usage> {
    if !usage.is_object() {
        return None;
    }
    let count = |key: &str, older: &str| {
        usage[key]
            .as_u64()
            .or_else(|| usage[older].as_u64())
            .unwrap_or(0)
    };
    Some(
        Usage::new(count("inputTokens", ""), count("outputTokens", "")).with_cache(
            count("cacheReadInputTokens", "cacheReadInputTokenCount"),
            count("cacheWriteInputTokens", "cacheWriteInputTokenCount"),
        ),
    )
}

/// `model_context_window_exceeded` is the token limit by another name. The filter and a guardrail
/// stop the response the same way. Reasons this version does not know are kept as written.
fn stop_reason(reason: &str) -> StopReason {
    match reason {
        "end_turn" => StopReason::EndTurn,
        "tool_use" => StopReason::ToolUse,
        "max_tokens" | "model_context_window_exceeded" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "content_filtered" | "guardrail_intervened" => StopReason::ContentFilter,
        other => StopReason::Unknown(other.to_owned()),
    }
}

/// The message of a payload: `message`, or `Message` as some gateways write it.
fn message_in(data: &Json) -> &str {
    data["message"]
        .as_str()
        .or_else(|| data["Message"].as_str())
        .unwrap_or("unknown error")
}

fn unknown_block(start: &Json) -> Block {
    Block::Unknown {
        kind: first_key(start).unwrap_or("start").to_owned(),
        raw: start.clone(),
    }
}

fn unknown(kind: &str, raw: &Json) -> Unknown {
    Unknown::new(kind, raw.clone()).with_provider(PROVIDER)
}

fn raw_of(payload: &[u8]) -> Json {
    serde_json::from_slice(payload).unwrap_or(Json::Null)
}

fn first_key(value: &Json) -> Option<&str> {
    value
        .as_object()
        .and_then(|object| object.keys().next())
        .map(String::as_str)
}

fn index_of(data: &Json) -> Result<u32, Error> {
    data["contentBlockIndex"]
        .as_u64()
        .and_then(|index| u32::try_from(index).ok())
        .ok_or_else(|| {
            Error::new(ErrorKind::Decode, "stream event has no content block index")
                .with_provider(PROVIDER)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::protocols::bedrock::replay_tests::frame_of;
    use serde_json::json;

    #[test]
    fn checksums_match_the_ones_the_recordings_carry() {
        // The CRC-32 of the IEEE polynomial, as zlib computes it: "123456789" is its check value.
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn base64_round_trips_and_rejects_what_it_does_not_know() {
        for (text, bytes) in [
            ("", Vec::new()),
            ("QQ==", vec![0x41]),
            ("QUI=", vec![0x41, 0x42]),
            ("QUJD", vec![0x41, 0x42, 0x43]),
            ("/+8=", vec![0xFF, 0xEF]),
        ] {
            assert_eq!(
                base64_decode(text).as_deref(),
                Some(bytes.as_slice()),
                "{text}"
            );
            assert_eq!(base64_encode(&bytes), text, "{text:?}");
        }
        assert_eq!(base64_decode("A B"), None);
    }

    #[test]
    fn a_frame_is_cut_and_read() {
        let frame = frame_of(
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"text":"Hi"}}"#,
        );
        let stream = [frame.clone(), frame].concat();
        for at in 0..=stream.len() {
            let (decoder, frames) = EventStream::new().feed(&stream[..at]);
            let (decoder, mut rest) = decoder.feed(&stream[at..]);
            rest.extend(frames);
            assert!(decoder.finish().is_ok(), "cut at {at}");
            assert_eq!(rest.len(), 2, "cut at {at}");
            assert_eq!(
                rest[0].as_ref().unwrap().event_type.as_deref(),
                Some("contentBlockDelta")
            );
        }
    }

    #[test]
    fn a_frame_with_a_bad_checksum_ends_the_stream() {
        let mut frame = frame_of("messageStop", r#"{"stopReason":"end_turn"}"#);
        let last = frame.len() - 1;
        frame[last] ^= 0xFF;
        let (decoder, frames) = EventStream::new().feed(&frame);
        assert_eq!(frames[0].as_ref().unwrap_err().kind(), ErrorKind::Decode);
        // Nothing is read after a frame that did not parse.
        let (_, after) = decoder.feed(&frame_of("metadata", r#"{"usage":{}}"#));
        assert_eq!(after.len(), 0);
    }

    #[test]
    fn a_frame_cut_by_the_end_of_the_body_is_a_network_failure() {
        let frame = frame_of("messageStart", r#"{"role":"assistant"}"#);
        let (decoder, frames) = EventStream::new().feed(&frame[..frame.len() - 1]);
        assert_eq!(frames.len(), 0);
        assert_eq!(decoder.finish().unwrap_err().kind(), ErrorKind::Network);
    }

    #[test]
    fn lengths_that_cannot_be_right_are_refused_at_once() {
        // A prelude with a valid checksum but a total shorter than its own fixed parts.
        let mut prelude = [0u8; 12];
        prelude[..4].copy_from_slice(&8u32.to_be_bytes());
        prelude[4..8].copy_from_slice(&4u32.to_be_bytes());
        let checksum = crc32(&prelude[..8]);
        prelude[8..].copy_from_slice(&checksum.to_be_bytes());
        let (_, frames) = EventStream::new().feed(&prelude);
        assert_eq!(frames[0].as_ref().unwrap_err().kind(), ErrorKind::Decode);
    }
}
