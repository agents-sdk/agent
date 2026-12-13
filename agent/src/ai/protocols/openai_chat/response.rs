//! Chat Completions stream chunks → `StreamEvent`s. Pure.
//!
//! The mapper only translates. It does not close blocks or emit `BlockDone`; the normalizer does.

use std::collections::BTreeMap;

use super::Quirks;
use super::error::error_object;
use crate::ai::sse::SseEvent;
use crate::provider::{
    Error, ErrorKind, Executor, Json, Meta, StopReason, StreamEvent, ToolCallId, Usage,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Reasoning,
}

#[derive(Clone, Debug)]
pub(crate) struct ResponseMapper {
    provider: String,
    reasoning_field: Option<String>,
    started: bool,
    done: bool,
    next_index: u32,
    /// The text or reasoning block receiving deltas, if the last delta was text or reasoning.
    current: Option<(Kind, u32)>,
    /// OpenAI's tool-call index → our block index.
    tools: BTreeMap<u64, u32>,
    finish: Option<StopReason>,
}

impl ResponseMapper {
    pub(crate) fn new(quirks: &Quirks) -> Self {
        Self {
            provider: quirks.provider.clone(),
            reasoning_field: quirks.reasoning_field.clone(),
            started: false,
            done: false,
            next_index: 0,
            current: None,
            tools: BTreeMap::new(),
            finish: None,
        }
    }

    /// Maps one SSE event. An error chunk becomes `Err`; the stream should stop there.
    pub(crate) fn map(mut self, sse: &SseEvent) -> (Self, Result<Vec<StreamEvent>, Error>) {
        if self.done {
            return (self, Ok(Vec::new()));
        }
        if sse.data.trim() == "[DONE]" {
            self.done = true;
            let stop = self.stop();
            return (self, Ok(stop));
        }
        let chunk: Json = match serde_json::from_str(&sse.data) {
            Ok(chunk) => chunk,
            Err(e) => {
                let err = Error::new(ErrorKind::Decode, format!("invalid stream chunk: {e}"))
                    .with_provider(self.provider.clone());
                return (self, Err(err));
            }
        };
        if let Some(err) = chunk.get("error").filter(|e| e.is_object()) {
            let err = error_object(err, &self.provider);
            return (self, Err(err));
        }
        let mut out = Vec::new();
        let choice = chunk["choices"].get(0);
        let has_usage = chunk["usage"].is_object();
        // A frame with neither a choice nor usage says nothing of the reply: Azure opens a stream
        // with one that holds the prompt's filter results and an empty id and model. The stream
        // starts with the first frame that has either, so `Start` carries what the API states.
        if !self.started && (choice.is_some() || has_usage) {
            self.started = true;
            let mut meta = Meta::default().with_provider(self.provider.clone());
            if let Some(model) = chunk["model"].as_str().filter(|model| !model.is_empty()) {
                meta = meta.with_model(model);
            }
            if let Some(id) = chunk["id"].as_str().filter(|id| !id.is_empty()) {
                meta = meta.with_response_id(id);
            }
            out.push(StreamEvent::Start { meta });
        }
        if let Some(choice) = choice {
            self.delta(&choice["delta"], &mut out);
            if let Some(reason) = choice["finish_reason"].as_str() {
                self.finish = Some(stop_reason(reason));
            }
        }
        if has_usage {
            out.push(StreamEvent::Usage(usage(&chunk["usage"])));
        }
        (self, Ok(out))
    }

    /// The body ended. Without `[DONE]` the response is complete only if a finish reason arrived;
    /// otherwise the connection was cut and the caller gets the partial content with this error.
    pub(crate) fn finish(mut self) -> Result<Vec<StreamEvent>, Error> {
        if self.done {
            return Ok(Vec::new());
        }
        if self.finish.is_some() {
            self.done = true;
            return Ok(self.stop());
        }
        Err(Error::new(
            ErrorKind::Network,
            "the stream ended before the response finished",
        )
        .with_provider(self.provider))
    }

    fn stop(&mut self) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        // A reply that said nothing is still one, and it names its provider.
        if !self.started {
            self.started = true;
            out.push(StreamEvent::Start {
                meta: Meta::default().with_provider(self.provider.clone()),
            });
        }
        out.push(StreamEvent::Stop {
            reason: self.finish.clone().unwrap_or(StopReason::EndTurn),
            state: None,
        });
        out
    }

    fn delta(&mut self, delta: &Json, out: &mut Vec<StreamEvent>) {
        if let Some(field) = &self.reasoning_field {
            if let Some(text) = delta[field.as_str()].as_str().filter(|t| !t.is_empty()) {
                let index = self.block(Kind::Reasoning);
                out.push(StreamEvent::ReasoningDelta {
                    index,
                    text: text.to_owned(),
                });
            }
        }
        if let Some(text) = delta["content"].as_str().filter(|t| !t.is_empty()) {
            let index = self.block(Kind::Text);
            out.push(StreamEvent::TextDelta {
                index,
                text: text.to_owned(),
            });
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            for call in calls {
                self.tool_call(call, out);
            }
        }
    }

    /// The block index for a text or reasoning delta: the current block if it is the same kind,
    /// otherwise a new one.
    fn block(&mut self, kind: Kind) -> u32 {
        match self.current {
            Some((k, index)) if k == kind => index,
            _ => {
                let index = self.take_index();
                self.current = Some((kind, index));
                index
            }
        }
    }

    fn take_index(&mut self) -> u32 {
        let index = self.next_index;
        self.next_index += 1;
        index
    }

    fn tool_call(&mut self, call: &Json, out: &mut Vec<StreamEvent>) {
        let wire_index = call["index"].as_u64().unwrap_or(0);
        let index = if let Some(&index) = self.tools.get(&wire_index) {
            index
        } else {
            let index = self.take_index();
            self.tools.insert(wire_index, index);
            self.current = None;
            // Some endpoints omit the ID; a deterministic one keeps results matchable.
            let id = call["id"].as_str().map_or_else(
                || ToolCallId::new(format!("call_{wire_index}")),
                ToolCallId::new,
            );
            out.push(StreamEvent::ToolCallStart {
                index,
                id,
                name: call["function"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                executor: Executor::Client,
            });
            index
        };
        if let Some(json) = call["function"]["arguments"]
            .as_str()
            .filter(|a| !a.is_empty())
        {
            out.push(StreamEvent::ToolCallDelta {
                index,
                json: json.to_owned(),
            });
        }
    }
}

fn stop_reason(reason: &str) -> StopReason {
    match reason {
        "stop" => StopReason::EndTurn,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "length" => StopReason::MaxTokens,
        "content_filter" => StopReason::ContentFilter,
        other => StopReason::Unknown(other.to_owned()),
    }
}

/// Chat Completions counts cached tokens inside `prompt_tokens` and reasoning tokens inside
/// `completion_tokens`; the spec counts cache reads separately and reasoning inside output.
fn usage(u: &Json) -> Usage {
    let prompt = u["prompt_tokens"].as_u64().unwrap_or(0);
    let cached = u["prompt_tokens_details"]["cached_tokens"]
        .as_u64()
        .or_else(|| u["prompt_cache_hit_tokens"].as_u64())
        .unwrap_or(0)
        .min(prompt);
    Usage::new(
        prompt - cached,
        u["completion_tokens"].as_u64().unwrap_or(0),
    )
    .with_cache(cached, 0)
    .with_reasoning(
        u["completion_tokens_details"]["reasoning_tokens"]
            .as_u64()
            .unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sse(data: &Json) -> SseEvent {
        SseEvent {
            event: None,
            data: data.to_string(),
        }
    }

    #[test]
    fn usage_accounting_moves_cache_out_of_input() {
        let u = usage(&json!({
            "prompt_tokens": 1000,
            "completion_tokens": 300,
            "prompt_tokens_details": { "cached_tokens": 800 },
            "completion_tokens_details": { "reasoning_tokens": 200 }
        }));
        assert_eq!(
            (u.input, u.cache_read, u.output, u.reasoning),
            (200, 800, 300, 200)
        );
        assert_eq!(u.total_input(), 1000);
    }

    #[test]
    fn error_chunk_is_classified() {
        let m = ResponseMapper::new(&Quirks::openai());
        let (_, result) = m.map(&sse(
            &json!({ "error": { "message": "Slow down.", "type": "rate_limit_error" } }),
        ));
        let err = result.unwrap_err();
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.to_string(), "slow down (provider: openai)");
    }

    #[test]
    fn cut_stream_without_finish_reason_is_a_network_error() {
        let m = ResponseMapper::new(&Quirks::openai());
        let (m, _) = m.map(&sse(
            &json!({ "id": "x", "choices": [{ "delta": { "content": "Hel" } }] }),
        ));
        assert_eq!(m.finish().unwrap_err().kind(), ErrorKind::Network);
    }

    #[test]
    fn missing_done_after_finish_reason_still_stops() {
        let m = ResponseMapper::new(&Quirks::openai());
        let (m, _) = m.map(&sse(
            &json!({ "choices": [{ "delta": {}, "finish_reason": "length" }] }),
        ));
        assert_eq!(
            m.finish().unwrap(),
            vec![StreamEvent::Stop {
                reason: StopReason::MaxTokens,
                state: None
            }]
        );
    }

    #[test]
    fn a_frame_without_a_choice_or_usage_does_not_start_the_stream() {
        // Azure's first frame: the prompt's filter results, and an empty id and model.
        let m = ResponseMapper::new(&Quirks::openai());
        let (m, first) = m.map(&sse(
            &json!({ "id": "", "model": "", "choices": [], "prompt_filter_results": [] }),
        ));
        assert_eq!(first.unwrap(), []);
        let (_, second) = m.map(&sse(
            &json!({ "id": "chatcmpl-1", "model": "gpt-5-nano", "choices": [{ "delta": { "content": "Hi" } }] }),
        ));
        let second = second.unwrap();
        let [StreamEvent::Start { meta }, delta] = &second[..] else {
            panic!("{second:?}")
        };
        assert_eq!(meta.provider.as_deref(), Some("openai"));
        assert_eq!(meta.model.as_deref(), Some("gpt-5-nano"));
        assert_eq!(meta.response_id.as_deref(), Some("chatcmpl-1"));
        assert!(
            matches!(delta, StreamEvent::TextDelta { text, .. } if text == "Hi"),
            "{delta:?}"
        );
    }

    #[test]
    fn a_stream_that_says_nothing_still_starts_and_names_its_provider() {
        let m = ResponseMapper::new(&Quirks::openai());
        let (m, first) = m.map(&sse(
            &json!({ "id": "", "model": "", "choices": [], "prompt_filter_results": [] }),
        ));
        assert_eq!(first.unwrap(), []);
        let (_, out) = m.map(&SseEvent {
            event: None,
            data: "[DONE]".to_owned(),
        });
        let out = out.unwrap();
        let [StreamEvent::Start { meta }, stop] = &out[..] else {
            panic!("{out:?}")
        };
        assert_eq!(meta.provider.as_deref(), Some("openai"));
        assert_eq!(meta.model, None);
        assert!(matches!(stop, StreamEvent::Stop { .. }), "{stop:?}");
    }
}
