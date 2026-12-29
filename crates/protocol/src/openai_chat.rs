//! OpenAI Chat Completions codec.

use serde_json::{Map, Value, json};

use crate::accumulate::{BlockTracker, OpenKind};
use crate::util::*;
use crate::*;

const KNOWN: &[&str] = &[
    "model", "messages", "tools", "tool_choice", "max_tokens", "max_completion_tokens", "temperature",
    "top_p", "stop", "reasoning_effort", "stream", "stream_options",
];

fn decode_content(v: Option<&Value>) -> Vec<Part> {
    match v {
        Some(Value::String(s)) if !s.is_empty() => vec![Part::text(s.clone())],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| match i.get("type").and_then(Value::as_str) {
                Some("text") | Some("input_text") => Some(Part::Text {
                    text: str_of(i, "text").unwrap_or_default(),
                    cache_control: i.get("cache_control").cloned(),
                    signature: None,
                }),
                Some("image_url") => {
                    let url = i.pointer("/image_url/url").and_then(Value::as_str).or_else(|| i.get("image_url").and_then(Value::as_str))?;
                    Some(Part::Image { source: image_from_url(url), cache_control: None })
                }
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

pub fn decode_request(v: Value) -> Result<CanonicalRequest> {
    let m = obj(&v)?;
    let mut req = CanonicalRequest {
        model: str_of(&v, "model").unwrap_or_default(),
        max_tokens: v.get("max_completion_tokens").or_else(|| v.get("max_tokens")).and_then(Value::as_u64),
        temperature: v.get("temperature").and_then(Value::as_f64),
        top_p: v.get("top_p").and_then(Value::as_f64),
        stop: stop_list(v.get("stop")),
        stream: v.get("stream").and_then(Value::as_bool).unwrap_or(false),
        reasoning: str_of(&v, "reasoning_effort").map(|e| Reasoning { effort: Some(e), budget_tokens: None }),
        extra: extras(m, KNOWN),
        ..Default::default()
    };
    for msg in v.get("messages").and_then(Value::as_array).into_iter().flatten() {
        match msg.get("role").and_then(Value::as_str).unwrap_or("user") {
            "system" | "developer" => req.system.extend(decode_content(msg.get("content"))),
            "assistant" => {
                let mut content = Vec::new();
                if let Some(r) = msg.get("reasoning_content").or_else(|| msg.get("reasoning")).and_then(Value::as_str)
                    && !r.is_empty() {
                        content.push(Part::Thinking { text: r.to_string(), signature: None });
                    }
                content.extend(decode_content(msg.get("content")));
                for tc in msg.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    content.push(Part::ToolCall {
                        id: str_of(tc, "id").unwrap_or_default(),
                        name: tc.pointer("/function/name").and_then(Value::as_str).unwrap_or_default().to_string(),
                        arguments: tc.pointer("/function/arguments").map(args_to_string).unwrap_or_default(),
                        signature: None,
                    });
                }
                req.messages.push(Message { role: Role::Assistant, content });
            }
            "tool" => {
                let part = Part::ToolResult {
                    call_id: str_of(msg, "tool_call_id").unwrap_or_default(),
                    content: flatten_text(msg.get("content").unwrap_or(&Value::Null)),
                    is_error: false,
                };
                match req.messages.last_mut() {
                    Some(last) if last.role == Role::User && last.content.iter().all(|p| matches!(p, Part::ToolResult { .. })) => {
                        last.content.push(part)
                    }
                    _ => req.messages.push(Message { role: Role::User, content: vec![part] }),
                }
            }
            _ => req.messages.push(Message { role: Role::User, content: decode_content(msg.get("content")) }),
        }
    }
    for t in v.get("tools").and_then(Value::as_array).into_iter().flatten() {
        let f = &t["function"];
        let Some(name) = str_of(f, "name") else { continue };
        req.tools.push(Tool {
            name,
            description: str_of(f, "description"),
            parameters: f.get("parameters").cloned().unwrap_or_else(|| json!({"type":"object","properties":{}})),
            cache_control: None,
        });
    }
    req.tool_choice = match v.get("tool_choice") {
        Some(Value::String(s)) => match s.as_str() {
            "none" => Some(ToolChoice::None),
            "required" => Some(ToolChoice::Required),
            _ => Some(ToolChoice::Auto),
        },
        Some(o @ Value::Object(_)) => o.pointer("/function/name").and_then(Value::as_str).map(|n| ToolChoice::Tool { name: n.into() }),
        _ => None,
    };
    Ok(req)
}

fn encode_content(parts: &[&Part]) -> Value {
    let all_text = parts.iter().all(|p| matches!(p, Part::Text { cache_control: None, .. }));
    if all_text {
        return json!(
            parts.iter().filter_map(|p| if let Part::Text { text, .. } = p { Some(text.as_str()) } else { None }).collect::<String>()
        );
    }
    Value::Array(
        parts
            .iter()
            .filter_map(|p| match p {
                Part::Text { text, cache_control, .. } => {
                    let mut v = json!({"type":"text","text":text});
                    if let Some(cc) = cache_control {
                        v["cache_control"] = cc.clone();
                    }
                    Some(v)
                }
                Part::Image { source, .. } => Some(json!({"type":"image_url","image_url":{"url":image_to_url(source)}})),
                _ => None,
            })
            .collect(),
    )
}

pub fn encode_request(r: &CanonicalRequest) -> Value {
    let mut out = Map::new();
    out.insert("model".into(), json!(r.model));
    let mut msgs = Vec::new();
    if !r.system.is_empty() {
        let parts: Vec<&Part> = r.system.iter().collect();
        msgs.push(json!({"role":"system","content":encode_content(&parts)}));
    }
    for m in &r.messages {
        match m.role {
            Role::User => {
                for p in &m.content {
                    if let Part::ToolResult { call_id, content, .. } = p {
                        msgs.push(json!({"role":"tool","tool_call_id":call_id,"content":content}));
                    }
                }
                let rest: Vec<&Part> = m.content.iter().filter(|p| matches!(p, Part::Text { .. } | Part::Image { .. })).collect();
                if !rest.is_empty() {
                    msgs.push(json!({"role":"user","content":encode_content(&rest)}));
                }
            }
            Role::Assistant => {
                let texts: Vec<&Part> = m.content.iter().filter(|p| matches!(p, Part::Text { .. })).collect();
                let calls: Vec<Value> = m
                    .content
                    .iter()
                    .filter_map(|p| match p {
                        Part::ToolCall { id, name, arguments, .. } => {
                            Some(json!({"id":id,"type":"function","function":{"name":name,"arguments":arguments}}))
                        }
                        _ => None,
                    })
                    .collect();
                let mut msg = json!({"role":"assistant"});
                msg["content"] = if texts.is_empty() { Value::Null } else { encode_content(&texts) };
                if !calls.is_empty() {
                    msg["tool_calls"] = Value::Array(calls);
                }
                msgs.push(msg);
            }
        }
    }
    out.insert("messages".into(), Value::Array(msgs));
    if let Some(n) = r.max_tokens {
        out.insert("max_tokens".into(), json!(n));
    }
    if let Some(t) = r.temperature {
        out.insert("temperature".into(), json!(t));
    }
    if let Some(t) = r.top_p {
        out.insert("top_p".into(), json!(t));
    }
    if !r.stop.is_empty() {
        out.insert("stop".into(), json!(r.stop));
    }
    if let Some(reason) = &r.reasoning {
        out.insert("reasoning_effort".into(), json!(reason.effort_or_default()));
    }
    if !r.tools.is_empty() {
        out.insert(
            "tools".into(),
            Value::Array(
                r.tools
                    .iter()
                    .map(|t| {
                        let mut f = json!({"name":t.name,"parameters":t.parameters});
                        if let Some(d) = &t.description {
                            f["description"] = json!(d);
                        }
                        json!({"type":"function","function":f})
                    })
                    .collect(),
            ),
        );
    }
    if let Some(tc) = &r.tool_choice {
        out.insert(
            "tool_choice".into(),
            match tc {
                ToolChoice::Auto => json!("auto"),
                ToolChoice::None => json!("none"),
                ToolChoice::Required => json!("required"),
                ToolChoice::Tool { name } => json!({"type":"function","function":{"name":name}}),
            },
        );
    }
    if r.stream {
        out.insert("stream".into(), json!(true));
        out.insert("stream_options".into(), json!({"include_usage": true}));
    }
    Value::Object(out)
}

fn stop_from(s: Option<&str>) -> Option<StopReason> {
    Some(match s? {
        "length" => StopReason::MaxTokens,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "content_filter" => StopReason::ContentFilter,
        _ => StopReason::EndTurn,
    })
}

fn stop_to(s: StopReason) -> &'static str {
    match s {
        StopReason::EndTurn | StopReason::StopSequence => "stop",
        StopReason::MaxTokens => "length",
        StopReason::ToolUse => "tool_calls",
        StopReason::ContentFilter => "content_filter",
    }
}

fn usage_from(u: &Value) -> Usage {
    Usage {
        input_tokens: u64_of(u, "prompt_tokens"),
        output_tokens: u64_of(u, "completion_tokens"),
        cache_read_tokens: u.pointer("/prompt_tokens_details/cached_tokens").and_then(Value::as_u64).unwrap_or(0),
        cache_creation_tokens: 0,
        reasoning_tokens: u.pointer("/completion_tokens_details/reasoning_tokens").and_then(Value::as_u64).unwrap_or(0),
    }
}

fn usage_to(u: &Usage) -> Value {
    json!({
        "prompt_tokens": u.input_tokens,
        "completion_tokens": u.output_tokens,
        "total_tokens": u.input_tokens + u.output_tokens,
        "prompt_tokens_details": {"cached_tokens": u.cache_read_tokens},
        "completion_tokens_details": {"reasoning_tokens": u.reasoning_tokens},
    })
}

pub fn decode_response(v: Value) -> Result<CanonicalResponse> {
    obj(&v)?;
    let choice = v.pointer("/choices/0").cloned().unwrap_or(Value::Null);
    let msg = &choice["message"];
    let mut content = Vec::new();
    if let Some(r) = msg.get("reasoning_content").or_else(|| msg.get("reasoning")).and_then(Value::as_str)
        && !r.is_empty() {
            content.push(Part::Thinking { text: r.into(), signature: None });
        }
    content.extend(decode_content(msg.get("content")));
    for tc in msg.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
        content.push(Part::ToolCall {
            id: str_of(tc, "id").unwrap_or_default(),
            name: tc.pointer("/function/name").and_then(Value::as_str).unwrap_or_default().into(),
            arguments: tc.pointer("/function/arguments").map(args_to_string).unwrap_or_default(),
            signature: None,
        });
    }
    Ok(CanonicalResponse {
        id: str_of(&v, "id").unwrap_or_default(),
        model: str_of(&v, "model").unwrap_or_default(),
        content,
        stop_reason: stop_from(choice.get("finish_reason").and_then(Value::as_str)).unwrap_or_default(),
        usage: v.get("usage").map(usage_from).unwrap_or_default(),
    })
}

pub fn encode_response(r: &CanonicalResponse) -> Value {
    let text: String = r.content.iter().filter_map(|p| if let Part::Text { text, .. } = p { Some(text.as_str()) } else { None }).collect();
    let reasoning: String =
        r.content.iter().filter_map(|p| if let Part::Thinking { text, .. } = p { Some(text.as_str()) } else { None }).collect();
    let calls: Vec<Value> = r
        .content
        .iter()
        .filter_map(|p| match p {
            Part::ToolCall { id, name, arguments, .. } => Some(json!({"id":id,"type":"function","function":{"name":name,"arguments":arguments}})),
            _ => None,
        })
        .collect();
    let mut msg = json!({"role":"assistant","content": if text.is_empty() && !calls.is_empty() { Value::Null } else { json!(text) }});
    if !reasoning.is_empty() {
        msg["reasoning_content"] = json!(reasoning);
    }
    if !calls.is_empty() {
        msg["tool_calls"] = Value::Array(calls);
    }
    json!({
        "id": r.id,
        "object": "chat.completion",
        "created": now_secs(),
        "model": r.model,
        "choices": [{"index":0,"message":msg,"finish_reason":stop_to(r.stop_reason)}],
        "usage": usage_to(&r.usage),
    })
}

#[derive(Default)]
pub struct Decoder {
    started: bool,
    blocks: BlockTracker,
    /// openai tool index -> our block index
    tools: Vec<(u64, usize)>,
    finish: Option<StopReason>,
    usage: Usage,
    done: bool,
}

impl StreamDecoder for Decoder {
    fn feed(&mut self, ev: &SseEvent) -> Result<Vec<StreamEvent>> {
        let mut out = Vec::new();
        if ev.data.trim() == "[DONE]" {
            out.extend(self.finish());
            return Ok(out);
        }
        let v: Value = serde_json::from_str(&ev.data)?;
        if let Some(err) = v.get("error") {
            out.push(StreamEvent::Error { message: str_of(err, "message").unwrap_or_else(|| err.to_string()) });
            return Ok(out);
        }
        if !self.started {
            self.started = true;
            out.push(StreamEvent::Start { id: str_of(&v, "id").unwrap_or_default(), model: str_of(&v, "model").unwrap_or_default() });
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.usage = usage_from(u);
        }
        let Some(choice) = v.pointer("/choices/0") else { return Ok(out) };
        let d = &choice["delta"];
        if let Some(r) = d.get("reasoning_content").or_else(|| d.get("reasoning")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let i = self.blocks.ensure(OpenKind::Thinking, || BlockKind::Thinking, &mut out);
            out.push(StreamEvent::Delta { index: i, delta: Delta::Thinking(r.into()) });
        }
        if let Some(t) = d.get("content").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let i = self.blocks.ensure(OpenKind::Text, || BlockKind::Text, &mut out);
            out.push(StreamEvent::Delta { index: i, delta: Delta::Text(t.into()) });
        }
        for tc in d.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
            let oi = tc.get("index").and_then(Value::as_u64).unwrap_or(0);
            let key = format!("tool{oi}");
            let i = match self.tools.iter().find(|(k, _)| *k == oi) {
                Some((_, i)) if self.blocks.open.as_ref().map(|(bi, _)| bi) == Some(i) => *i,
                _ => {
                    let id = str_of(tc, "id").unwrap_or_else(|| gen_id("call_"));
                    let name = tc.pointer("/function/name").and_then(Value::as_str).unwrap_or_default().to_string();
                    let i = self.blocks.ensure(OpenKind::Tool(key), || BlockKind::ToolCall { id, name }, &mut out);
                    self.tools.push((oi, i));
                    i
                }
            };
            if let Some(a) = tc.pointer("/function/arguments").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                out.push(StreamEvent::Delta { index: i, delta: Delta::ToolArgs(a.into()) });
            }
        }
        if let Some(r) = stop_from(choice.get("finish_reason").and_then(Value::as_str)) {
            self.finish = Some(r);
            self.blocks.close(&mut out);
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            return vec![];
        }
        self.done = true;
        let mut out = Vec::new();
        if !self.started {
            out.push(StreamEvent::Start { id: gen_id("chatcmpl-"), model: String::new() });
        }
        self.blocks.close(&mut out);
        out.push(StreamEvent::Usage { usage: self.usage });
        out.push(StreamEvent::Stop { reason: self.blocks.adjust(self.finish.unwrap_or_default()) });
        out
    }
}

pub struct Encoder {
    id: String,
    model: String,
    created: u64,
    usage: Usage,
    tool_index: Vec<usize>,
    role_sent: bool,
    done: bool,
}

impl Encoder {
    pub fn new(model: &str) -> Self {
        Encoder {
            id: gen_id("chatcmpl-"),
            model: model.to_string(),
            created: now_secs(),
            usage: Usage::default(),
            tool_index: Vec::new(),
            role_sent: false,
            done: false,
        }
    }

    fn chunk(&mut self, mut delta: Value, finish: Option<&str>) -> SseFrame {
        if !self.role_sent {
            self.role_sent = true;
            delta["role"] = json!("assistant");
        }
        SseFrame::data(json(&json!({
            "id": self.id, "object": "chat.completion.chunk", "created": self.created, "model": self.model,
            "choices": [{"index":0,"delta":delta,"finish_reason":finish}],
        })))
    }
}

impl StreamEncoder for Encoder {
    fn encode(&mut self, ev: &StreamEvent) -> Vec<SseFrame> {
        let mut out = Vec::new();
        match ev {
            StreamEvent::Start { id, .. } => {
                if !id.is_empty() {
                    self.id = id.clone();
                }
            }
            StreamEvent::BlockStart { index, block: BlockKind::ToolCall { id, name } } => {
                let ti = self.tool_index.len();
                self.tool_index.push(*index);
                out.push(self.chunk(
                    json!({"tool_calls":[{"index":ti,"id":id,"type":"function","function":{"name":name,"arguments":""}}]}),
                    None,
                ));
            }
            StreamEvent::BlockStart { .. } | StreamEvent::BlockStop { .. } => {}
            StreamEvent::Delta { index, delta } => match delta {
                Delta::Text(t) => out.push(self.chunk(json!({"content":t}), None)),
                Delta::Thinking(t) => out.push(self.chunk(json!({"reasoning_content":t}), None)),
                Delta::Signature(_) => {}
                Delta::ToolArgs(a) => {
                    if let Some(ti) = self.tool_index.iter().position(|i| i == index) {
                        out.push(self.chunk(json!({"tool_calls":[{"index":ti,"function":{"arguments":a}}]}), None));
                    }
                }
            },
            StreamEvent::Usage { usage } => self.usage = *usage,
            StreamEvent::Stop { reason } => {
                out.push(self.chunk(json!({}), Some(stop_to(*reason))));
                out.push(SseFrame::data(json(&json!({
                    "id": self.id, "object": "chat.completion.chunk", "created": self.created, "model": self.model,
                    "choices": [], "usage": usage_to(&self.usage),
                }))));
                out.push(SseFrame::data("[DONE]"));
                self.done = true;
            }
            StreamEvent::Error { message } => {
                out.push(SseFrame::data(json(&json!({"error":{"message":message,"type":"upstream_error"}}))));
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<SseFrame> {
        if self.done {
            return vec![];
        }
        self.encode(&StreamEvent::Stop { reason: StopReason::EndTurn })
    }
}
