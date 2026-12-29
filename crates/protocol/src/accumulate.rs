//! Bridging between stream events and complete responses.

use crate::{BlockKind, CanonicalResponse, Delta, Part, StopReason, StreamEvent};

/// Folds a well-formed event stream into a [`CanonicalResponse`].
#[derive(Debug, Default, Clone)]
pub struct Accumulator {
    pub resp: CanonicalResponse,
    /// stream block index -> position in `resp.content`
    map: Vec<(usize, usize)>,
    pub stopped: bool,
    pub error: Option<String>,
}

impl Accumulator {
    pub fn new() -> Self {
        Self::default()
    }

    fn slot(&mut self, index: usize) -> Option<&mut Part> {
        let pos = self.map.iter().rev().find(|(i, _)| *i == index).map(|(_, p)| *p)?;
        self.resp.content.get_mut(pos)
    }

    pub fn push(&mut self, ev: &StreamEvent) {
        match ev {
            StreamEvent::Start { id, model } => {
                self.resp.id = id.clone();
                self.resp.model = model.clone();
            }
            StreamEvent::BlockStart { index, block } => {
                let part = match block {
                    BlockKind::Text => Part::text(""),
                    BlockKind::Thinking => Part::Thinking { text: String::new(), signature: None },
                    BlockKind::RedactedThinking { data } => Part::RedactedThinking { data: data.clone() },
                    BlockKind::ToolCall { id, name } => Part::ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        arguments: String::new(),
                        signature: None,
                    },
                };
                self.map.push((*index, self.resp.content.len()));
                self.resp.content.push(part);
            }
            StreamEvent::Delta { index, delta } => {
                let Some(part) = self.slot(*index) else { return };
                match (part, delta) {
                    (Part::Text { text, .. }, Delta::Text(d)) => text.push_str(d),
                    (Part::Text { signature, .. }, Delta::Signature(s))
                    | (Part::Thinking { signature, .. }, Delta::Signature(s))
                    | (Part::ToolCall { signature, .. }, Delta::Signature(s)) => {
                        signature.get_or_insert_with(String::new).push_str(s)
                    }
                    (Part::Thinking { text, .. }, Delta::Thinking(d)) => text.push_str(d),
                    (Part::ToolCall { arguments, .. }, Delta::ToolArgs(d)) => arguments.push_str(d),
                    _ => {}
                }
            }
            StreamEvent::BlockStop { .. } => {}
            StreamEvent::Usage { usage } => self.resp.usage = *usage,
            StreamEvent::Stop { reason } => {
                self.resp.stop_reason = *reason;
                self.stopped = true;
            }
            StreamEvent::Error { message } => self.error = Some(message.clone()),
        }
    }

    pub fn finish(self) -> CanonicalResponse {
        self.resp
    }
}

/// Expand a complete response into an equivalent event stream.
pub fn response_to_events(r: &CanonicalResponse) -> Vec<StreamEvent> {
    let mut out = vec![StreamEvent::Start { id: r.id.clone(), model: r.model.clone() }];
    for (index, part) in r.content.iter().enumerate() {
        let (block, deltas): (BlockKind, Vec<Delta>) = match part {
            Part::Text { text, signature, .. } => {
                let mut d = vec![Delta::Text(text.clone())];
                if let Some(s) = signature {
                    d.push(Delta::Signature(s.clone()));
                }
                (BlockKind::Text, d)
            }
            Part::Thinking { text, signature } => {
                let mut d = vec![Delta::Thinking(text.clone())];
                if let Some(s) = signature {
                    d.push(Delta::Signature(s.clone()));
                }
                (BlockKind::Thinking, d)
            }
            Part::RedactedThinking { data } => (BlockKind::RedactedThinking { data: data.clone() }, vec![]),
            Part::ToolCall { id, name, arguments, signature } => {
                let mut d = Vec::new();
                if let Some(s) = signature {
                    d.push(Delta::Signature(s.clone()));
                }
                d.push(Delta::ToolArgs(arguments.clone()));
                (BlockKind::ToolCall { id: id.clone(), name: name.clone() }, d)
            }
            Part::Image { .. } | Part::ToolResult { .. } => continue,
        };
        out.push(StreamEvent::BlockStart { index, block });
        for delta in deltas {
            out.push(StreamEvent::Delta { index, delta });
        }
        out.push(StreamEvent::BlockStop { index });
    }
    out.push(StreamEvent::Usage { usage: r.usage });
    out.push(StreamEvent::Stop { reason: r.stop_reason });
    out
}

/// Tracks block lifecycle for decoders that have no explicit block boundaries.
#[derive(Debug, Default)]
pub(crate) struct BlockTracker {
    pub next: usize,
    pub open: Option<(usize, OpenKind)>,
    pub any_tool: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum OpenKind {
    Text,
    Thinking,
    Tool(String),
}

impl BlockTracker {
    /// Ensure a block of `kind` is open; returns its index.
    pub fn ensure(&mut self, kind: OpenKind, block: impl FnOnce() -> BlockKind, out: &mut Vec<StreamEvent>) -> usize {
        if let Some((i, k)) = &self.open
            && *k == kind {
                return *i;
            }
        self.close(out);
        let i = self.next;
        self.next += 1;
        if matches!(kind, OpenKind::Tool(_)) {
            self.any_tool = true;
        }
        self.open = Some((i, kind));
        out.push(StreamEvent::BlockStart { index: i, block: block() });
        i
    }

    pub fn close(&mut self, out: &mut Vec<StreamEvent>) {
        if let Some((i, _)) = self.open.take() {
            out.push(StreamEvent::BlockStop { index: i });
        }
    }

    pub fn adjust(&self, r: StopReason) -> StopReason {
        if self.any_tool && r == StopReason::EndTurn { StopReason::ToolUse } else { r }
    }
}
