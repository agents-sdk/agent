//! Reasoning written inline in text as `<think>…</think>`, split out into reasoning blocks. Pure.
//!
//! Open models served behind OpenAI-compatible endpoints (`DeepSeek`, `Qwen` on `vLLM` or `SGLang`) often
//! stream their reasoning as ordinary text between tags. This turns a normalized event stream with
//! such text into one where the tagged part is `ReasoningDelta` / `Reasoning` blocks and the rest
//! stays text. Blocks are renumbered so that the output follows the spec's ordering rules again.
//!
//! Hides from users: tags split across deltas (a delta ending in `<thi` is held back until the next
//! one decides), whitespace right after a tag (dropped: the line breaks models put there are layout,
//! not content), and the block numbering.
//!
//! The input must be normalized (deltas of a block contiguous and closed by `BlockDone`), which
//! every `Model` stream and protocol decoder output is. A text block's annotations are dropped: the
//! split text no longer lines up with them.

use std::collections::BTreeMap;

use crate::provider::{Content, Reasoning, StreamEvent};

/// The splitter's state for one response.
#[derive(Clone, Debug)]
pub(crate) struct ThinkSplit {
    open: String,
    close: String,
    /// Whether the response starts inside a reasoning section (its template wrote the opening tag).
    inside: bool,
    /// Output index of each passed-through input block.
    indices: BTreeMap<u32, u32>,
    next: u32,
    /// The text block being split, by input index.
    text: Option<TextBlock>,
    /// The output block being written.
    out: Option<Out>,
    /// Drop whitespace before the next written text: a tag was just passed.
    trim: bool,
}

#[derive(Clone, Debug)]
struct TextBlock {
    index: u32,
    /// Text that may be the start of a tag, held until the next delta decides.
    pending: String,
    /// Whether a delta arrived (a block may come whole in its `BlockDone`).
    streamed: bool,
}

/// An output block being written.
#[derive(Clone, Debug)]
struct Out {
    index: u32,
    reasoning: bool,
    text: String,
}

impl ThinkSplit {
    /// A splitter for `<tag>…</tag>`. With `starts_inside`, the response begins in reasoning: the
    /// opening tag was part of the prompt.
    pub(crate) fn new(tag: &str, starts_inside: bool) -> Self {
        Self {
            open: format!("<{tag}>"),
            close: format!("</{tag}>"),
            inside: starts_inside,
            indices: BTreeMap::new(),
            next: 0,
            text: None,
            out: None,
            trim: starts_inside,
        }
    }

    /// The output for one input event.
    pub(crate) fn apply(&mut self, event: StreamEvent) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        match event {
            StreamEvent::TextDelta { index, text } => {
                self.begin(index);
                if let Some(block) = &mut self.text {
                    block.streamed = true;
                }
                self.feed(&text, &mut out);
            }
            StreamEvent::BlockDone {
                index,
                content: Content::Text(text),
            } if self.text.is_none() || self.text_index() == Some(index) => {
                self.begin(index);
                let streamed = self.text.as_ref().is_some_and(|b| b.streamed);
                if !streamed {
                    self.feed(&text.text, &mut out);
                }
                self.end_text(&mut out);
            }
            StreamEvent::ReasoningDelta { index, text } => out.push(StreamEvent::ReasoningDelta {
                index: self.map(index),
                text,
            }),
            StreamEvent::ToolCallStart {
                index,
                id,
                name,
                executor,
            } => out.push(StreamEvent::ToolCallStart {
                index: self.map(index),
                id,
                name,
                executor,
            }),
            StreamEvent::ToolCallDelta { index, json } => out.push(StreamEvent::ToolCallDelta {
                index: self.map(index),
                json,
            }),
            StreamEvent::ToolCallEnd { index } => out.push(StreamEvent::ToolCallEnd {
                index: self.map(index),
            }),
            StreamEvent::BlockDone { index, content } => out.push(StreamEvent::BlockDone {
                index: self.map(index),
                content,
            }),
            other => out.push(other),
        }
        out
    }

    fn text_index(&self) -> Option<u32> {
        self.text.as_ref().map(|b| b.index)
    }

    /// Starts splitting input text block `index`, if it is not the one being split.
    fn begin(&mut self, index: u32) {
        if self.text_index() != Some(index) {
            self.text = Some(TextBlock {
                index,
                pending: String::new(),
                streamed: false,
            });
        }
    }

    fn map(&mut self, index: u32) -> u32 {
        if let Some(out) = self.indices.get(&index) {
            return *out;
        }
        let out = self.fresh();
        self.indices.insert(index, out);
        out
    }

    fn fresh(&mut self) -> u32 {
        let index = self.next;
        self.next += 1;
        index
    }

    /// Splits `text` at tags, writing what is decided and holding back a possible partial tag.
    fn feed(&mut self, text: &str, out: &mut Vec<StreamEvent>) {
        let Some(block) = &mut self.text else {
            return;
        };
        let mut rest = std::mem::take(&mut block.pending) + text;
        loop {
            let tag = if self.inside {
                self.close.clone()
            } else {
                self.open.clone()
            };
            if tag.len() <= 2 {
                // An empty tag name matches nothing: pass the text through.
                self.write(rest, out);
                return;
            }
            if let Some(at) = rest.find(tag.as_str()) {
                let after = rest.split_off(at + tag.len());
                rest.truncate(at);
                self.write(std::mem::replace(&mut rest, after), out);
                self.close_out(out);
                self.inside = !self.inside;
                self.trim = true;
            } else {
                let keep = partial_suffix(&rest, &tag);
                let held = rest.split_off(rest.len() - keep);
                self.write(rest, out);
                if let Some(block) = &mut self.text {
                    block.pending = held;
                }
                return;
            }
        }
    }

    /// The input text block ended: what was held back is text after all, and the open output
    /// block closes.
    fn end_text(&mut self, out: &mut Vec<StreamEvent>) {
        if let Some(block) = self.text.take() {
            self.write(block.pending, out);
        }
        self.close_out(out);
    }
}

/// The output side: writing deltas into blocks of the right kind.
impl ThinkSplit {
    fn write(&mut self, text: String, out: &mut Vec<StreamEvent>) {
        let text = if self.trim {
            let trimmed = text.trim_start();
            if trimmed.is_empty() {
                return;
            }
            self.trim = false;
            trimmed.to_owned()
        } else {
            text
        };
        if text.is_empty() {
            return;
        }
        let reasoning = self.inside;
        if self.out.as_ref().is_some_and(|o| o.reasoning != reasoning) {
            self.close_out(out);
        }
        let index = if let Some(open) = &self.out {
            open.index
        } else {
            let index = self.fresh();
            self.out = Some(Out {
                index,
                reasoning,
                text: String::new(),
            });
            index
        };
        if let Some(open) = &mut self.out {
            open.text.push_str(&text);
        }
        out.push(if reasoning {
            StreamEvent::ReasoningDelta { index, text }
        } else {
            StreamEvent::TextDelta { index, text }
        });
    }

    fn close_out(&mut self, out: &mut Vec<StreamEvent>) {
        if let Some(done) = self.out.take() {
            let content = if done.reasoning {
                Content::Reasoning(Reasoning::new(done.text))
            } else {
                Content::text(done.text)
            };
            out.push(StreamEvent::BlockDone {
                index: done.index,
                content,
            });
        }
    }
}

/// The length of the longest end of `text` that is a proper start of `tag`: what may become the
/// tag once the next delta arrives.
fn partial_suffix(text: &str, tag: &str) -> usize {
    (1..tag.len())
        .rev()
        .find(|&n| {
            text.len() >= n
                && text.is_char_boundary(text.len() - n)
                && tag.starts_with(&text[text.len() - n..])
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

    use proptest::prelude::*;

    use super::*;
    use crate::ai::normalize::Normalizer;
    use crate::provider::order;
    use crate::provider::{Meta, StopReason, ToolCallId};

    /// A normalized response whose text arrives in `pieces`.
    fn response(pieces: &[&str]) -> Vec<StreamEvent> {
        let mut raw = vec![StreamEvent::Start {
            meta: Meta::default(),
        }];
        raw.extend(pieces.iter().map(|p| StreamEvent::TextDelta {
            index: 0,
            text: (*p).to_owned(),
        }));
        raw.push(StreamEvent::Stop {
            reason: StopReason::EndTurn,
            state: None,
        });
        normalize(raw)
    }

    fn normalize(raw: Vec<StreamEvent>) -> Vec<StreamEvent> {
        let mut normalizer = Normalizer::new();
        let mut out = Vec::new();
        for event in raw {
            let (next, events) = normalizer.apply(event);
            normalizer = next;
            out.extend(events);
        }
        out
    }

    fn split(events: Vec<StreamEvent>, starts_inside: bool) -> Vec<StreamEvent> {
        let mut splitter = ThinkSplit::new("think", starts_inside);
        let out: Vec<StreamEvent> = events.into_iter().flat_map(|e| splitter.apply(e)).collect();
        order::check(&out).unwrap_or_else(|v| panic!("{v:?}: {out:#?}"));
        out
    }

    /// The finished blocks, as `r:` (reasoning) or `t:` (text) and their content.
    fn blocks(events: &[StreamEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::BlockDone {
                    content: Content::Reasoning(r),
                    ..
                } => Some(format!("r:{}", r.text)),
                StreamEvent::BlockDone {
                    content: Content::Text(t),
                    ..
                } => Some(format!("t:{}", t.text)),
                StreamEvent::BlockDone { .. } => Some("other".to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn splitting_rules() {
        let table: &[(&[&str], bool, &[&str])] = &[
            (&["Hello"], false, &["t:Hello"]),
            (
                &["<think>plan</think>\n\nAnswer"],
                false,
                &["r:plan", "t:Answer"],
            ),
            // Tags split across deltas, even one character at a time.
            (
                &["<th", "ink>pl", "an</thi", "nk>Ans", "wer"],
                false,
                &["r:plan", "t:Answer"],
            ),
            (
                &["Before <think>x</think> after"],
                false,
                &["t:Before ", "r:x", "t:after"],
            ),
            // A template that wrote the opening tag: the response starts in reasoning.
            (&["\nplan</think>\n\nAnswer"], true, &["r:plan", "t:Answer"]),
            // Never closed: the rest is reasoning.
            (&["<think>still going"], false, &["r:still going"]),
            // Something that only looks like the start of a tag is text after all.
            (&["a <thin", "g> b"], false, &["t:a <thing> b"]),
            (&["ends with <thi"], false, &["t:ends with <thi"]),
            // Only whitespace after the reasoning: no empty text block.
            (&["<think>plan</think>\n"], false, &["r:plan"]),
            // Two sections.
            (
                &["<think>a</think>b<think>c</think>d"],
                false,
                &["r:a", "t:b", "r:c", "t:d"],
            ),
        ];
        for (pieces, inside, expected) in table {
            let out = split(response(pieces), *inside);
            assert_eq!(blocks(&out), *expected, "{pieces:?}");
        }
    }

    #[test]
    fn deltas_match_their_blocks_and_indices_are_renumbered() {
        let mut raw = vec![StreamEvent::Start {
            meta: Meta::default(),
        }];
        raw.push(StreamEvent::TextDelta {
            index: 0,
            text: "<think>why</think>Calling.".into(),
        });
        raw.push(StreamEvent::ToolCallStart {
            index: 1,
            id: ToolCallId::new("c1"),
            name: "look".into(),
            executor: crate::provider::Executor::Client,
        });
        raw.push(StreamEvent::ToolCallDelta {
            index: 1,
            json: "{}".into(),
        });
        raw.push(StreamEvent::Stop {
            reason: StopReason::ToolUse,
            state: None,
        });
        let out = split(normalize(raw), false);
        assert_eq!(blocks(&out), ["r:why", "t:Calling.", "other"]);
        assert!(
            out.iter()
                .any(|e| matches!(e, StreamEvent::ToolCallStart { index: 2, .. }))
        );
    }

    #[test]
    fn a_block_that_arrives_whole_is_split_too() {
        let raw = vec![
            StreamEvent::Start {
                meta: Meta::default(),
            },
            StreamEvent::BlockDone {
                index: 0,
                content: Content::text("<think>p</think>A"),
            },
            StreamEvent::Stop {
                reason: StopReason::EndTurn,
                state: None,
            },
        ];
        assert_eq!(blocks(&split(raw, false)), ["r:p", "t:A"]);
    }

    #[test]
    fn an_empty_tag_changes_nothing() {
        let mut splitter = ThinkSplit::new("", false);
        let out: Vec<StreamEvent> = response(&["<>x</>"])
            .into_iter()
            .flat_map(|e| splitter.apply(e))
            .collect();
        assert_eq!(blocks(&out), ["t:<>x</>"]);
    }

    proptest! {
        /// However the text is cut into deltas, the blocks are the same.
        #[test]
        fn chunking_does_not_matter(cuts in proptest::collection::vec(0usize..40, 0..8), inside in any::<bool>()) {
            let text = "pre <think> one\n</think>\n mid <think>two</think> end <thi";
            let whole = blocks(&split(response(&[text]), inside));
            let mut cuts: Vec<usize> = cuts.into_iter().map(|c| c.min(text.len())).collect();
            cuts.sort_unstable();
            cuts.dedup();
            let mut pieces = Vec::new();
            let mut from = 0;
            for cut in cuts {
                pieces.push(&text[from..cut]);
                from = cut;
            }
            pieces.push(&text[from..]);
            let pieces: Vec<&str> = pieces.into_iter().filter(|p| !p.is_empty()).collect();
            prop_assert_eq!(blocks(&split(response(&pieces), inside)), whole);
        }
    }
}
