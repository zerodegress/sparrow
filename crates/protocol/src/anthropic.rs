//! Anthropic Messages API codec.

use serde_json::{Map, Value, json};

use crate::accumulate::Accumulator;
use crate::util::*;
use crate::*;

const KNOWN: &[&str] = &[
    "model", "system", "messages", "tools", "tool_choice", "max_tokens", "temperature", "top_p",
    "stop_sequences", "thinking", "stream",
];

pub fn decode_request(v: Value) -> Result<CanonicalRequest> {
    let m = obj(&v)?;
    let mut req = CanonicalRequest {
        model: str_of(&v, "model").unwrap_or_default(),
        max_tokens: v.get("max_tokens").and_then(Value::as_u64),
        temperature: v.get("temperature").and_then(Value::as_f64),
        top_p: v.get("top_p").and_then(Value::as_f64),
        stop: stop_list(v.get("stop_sequences")),
        stream: v.get("stream").and_then(Value::as_bool).unwrap_or(false),
        extra: extras(m, KNOWN),
        ..Default::default()
    };
    match v.get("system") {
        Some(Value::String(s)) => req.system.push(Part::text(s.clone())),
        Some(Value::Array(blocks)) => {
            for b in blocks {
                req.system.extend(decode_block(b));
            }
        }
        _ => {}
    }
    for msg in v.get("messages").and_then(Value::as_array).into_iter().flatten() {
        let role = if msg.get("role").and_then(Value::as_str) == Some("assistant") { Role::Assistant } else { Role::User };
        let content = match msg.get("content") {
            Some(Value::String(s)) => vec![Part::text(s.clone())],
            Some(Value::Array(blocks)) => blocks.iter().filter_map(decode_block).collect(),
            _ => vec![],
        };
        req.messages.push(Message { role, content });
    }
    for t in v.get("tools").and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = str_of(t, "name") else { continue };
        req.tools.push(Tool {
            name,
            description: str_of(t, "description"),
            parameters: t.get("input_schema").cloned().unwrap_or_else(|| json!({"type":"object"})),
            cache_control: t.get("cache_control").cloned(),
        });
    }
    req.tool_choice = v.get("tool_choice").and_then(|tc| match tc.get("type").and_then(Value::as_str) {
        Some("auto") => Some(ToolChoice::Auto),
        Some("any") => Some(ToolChoice::Required),
        Some("none") => Some(ToolChoice::None),
        Some("tool") => str_of(tc, "name").map(|name| ToolChoice::Tool { name }),
        _ => None,
    });
    if let Some(th) = v.get("thinking") {
        match th.get("type").and_then(Value::as_str) {
            Some("enabled") => {
                req.reasoning = Some(Reasoning { effort: None, budget_tokens: th.get("budget_tokens").and_then(Value::as_u64) })
            }
            Some("adaptive") => req.reasoning = Some(Reasoning::default()),
            _ => {}
        }
    }
    if let Some(effort) = v.pointer("/output_config/effort").and_then(Value::as_str) {
        req.reasoning.get_or_insert_with(Reasoning::default).effort = Some(effort.to_string());
    }
    Ok(req)
}

fn decode_block(b: &Value) -> Option<Part> {
    let cc = b.get("cache_control").cloned();
    Some(match b.get("type").and_then(Value::as_str)? {
        "text" => Part::Text { text: str_of(b, "text").unwrap_or_default(), cache_control: cc, signature: None },
        "image" => {
            let src = b.get("source")?;
            let source = match src.get("type").and_then(Value::as_str) {
                Some("url") => ImageSource::Url { url: str_of(src, "url")? },
                _ => ImageSource::Base64 { media_type: str_of(src, "media_type").unwrap_or_default(), data: str_of(src, "data")? },
            };
            Part::Image { source, cache_control: cc }
        }
        "thinking" => Part::Thinking { text: str_of(b, "thinking").unwrap_or_default(), signature: str_of(b, "signature") },
        "redacted_thinking" => Part::RedactedThinking { data: str_of(b, "data").unwrap_or_default() },
        "tool_use" => Part::ToolCall {
            id: str_of(b, "id").unwrap_or_default(),
            name: str_of(b, "name").unwrap_or_default(),
            arguments: args_to_string(b.get("input").unwrap_or(&Value::Null)),
            signature: None,
        },
        "tool_result" => Part::ToolResult {
            call_id: str_of(b, "tool_use_id").unwrap_or_default(),
            content: flatten_text(b.get("content").unwrap_or(&Value::Null)),
            is_error: b.get("is_error").and_then(Value::as_bool).unwrap_or(false),
        },
        _ => return None,
    })
}

fn encode_part(p: &Part) -> Option<Value> {
    let with_cc = |mut v: Value, cc: &Option<Value>| {
        if let (Some(cc), Some(o)) = (cc, v.as_object_mut()) {
            o.insert("cache_control".into(), cc.clone());
        }
        v
    };
    Some(match p {
        Part::Text { text, cache_control, .. } => {
            if text.is_empty() {
                return None;
            }
            with_cc(json!({"type":"text","text":text}), cache_control)
        }
        Part::Image { source, cache_control } => {
            let src = match source {
                ImageSource::Base64 { media_type, data } => json!({"type":"base64","media_type":media_type,"data":data}),
                ImageSource::Url { url } => json!({"type":"url","url":url}),
            };
            with_cc(json!({"type":"image","source":src}), cache_control)
        }
        // Anthropic rejects thinking blocks without a valid signature.
        Part::Thinking { text, signature: Some(sig) } if !sig.is_empty() => {
            json!({"type":"thinking","thinking":text,"signature":sig})
        }
        Part::Thinking { .. } => return None,
        Part::RedactedThinking { data } => json!({"type":"redacted_thinking","data":data}),
        Part::ToolCall { id, name, arguments, .. } => {
            json!({"type":"tool_use","id":id,"name":name,"input":parse_args(arguments)})
        }
        Part::ToolResult { call_id, content, is_error } => {
            let mut v = json!({"type":"tool_result","tool_use_id":call_id,"content":content});
            if *is_error {
                v["is_error"] = json!(true);
            }
            v
        }
    })
}

pub fn encode_request(r: &CanonicalRequest) -> Value {
    let mut out = Map::new();
    out.insert("model".into(), json!(r.model));
    if !r.system.is_empty() {
        out.insert("system".into(), Value::Array(r.system.iter().filter_map(encode_part).collect()));
    }
    let mut msgs: Vec<Value> = Vec::new();
    for m in &r.messages {
        let role = if m.role == Role::Assistant { "assistant" } else { "user" };
        let content: Vec<Value> = m.content.iter().filter_map(encode_part).collect();
        if content.is_empty() {
            continue;
        }
        // merge consecutive same-role messages (Anthropic requires alternation)
        if let Some(last) = msgs.last_mut()
            && last["role"] == role
                && let Some(arr) = last["content"].as_array_mut() {
                    arr.extend(content);
                    continue;
                }
        msgs.push(json!({"role":role,"content":content}));
    }
    out.insert("messages".into(), Value::Array(msgs));
    let mut max_tokens = r.max_tokens.unwrap_or(8192);
    if let Some(reason) = &r.reasoning {
        let budget = reason.budget_or_default().max(1024);
        if max_tokens <= budget {
            max_tokens = budget + 4096;
        }
        out.insert("thinking".into(), json!({"type":"enabled","budget_tokens":budget}));
    }
    out.insert("max_tokens".into(), json!(max_tokens));
    if r.reasoning.is_none() {
        if let Some(t) = r.temperature {
            out.insert("temperature".into(), json!(t));
        }
        if let Some(t) = r.top_p {
            out.insert("top_p".into(), json!(t));
        }
    }
    if !r.stop.is_empty() {
        out.insert("stop_sequences".into(), json!(r.stop));
    }
    if !r.tools.is_empty() {
        let tools: Vec<Value> = r
            .tools
            .iter()
            .map(|t| {
                let mut v = json!({"name":t.name,"input_schema":t.parameters});
                if let Some(d) = &t.description {
                    v["description"] = json!(d);
                }
                if let Some(cc) = &t.cache_control {
                    v["cache_control"] = cc.clone();
                }
                v
            })
            .collect();
        out.insert("tools".into(), Value::Array(tools));
    }
    if let Some(tc) = &r.tool_choice {
        let v = match tc {
            ToolChoice::Auto => json!({"type":"auto"}),
            ToolChoice::None => json!({"type":"none"}),
            ToolChoice::Required => json!({"type":"any"}),
            ToolChoice::Tool { name } => json!({"type":"tool","name":name}),
        };
        out.insert("tool_choice".into(), v);
    }
    if r.stream {
        out.insert("stream".into(), json!(true));
    }
    Value::Object(out)
}

fn stop_from(s: Option<&str>) -> StopReason {
    match s {
        Some("max_tokens") => StopReason::MaxTokens,
        Some("tool_use") => StopReason::ToolUse,
        Some("stop_sequence") => StopReason::StopSequence,
        Some("refusal") => StopReason::ContentFilter,
        _ => StopReason::EndTurn,
    }
}

fn stop_to(s: StopReason) -> &'static str {
    match s {
        StopReason::EndTurn => "end_turn",
        StopReason::MaxTokens => "max_tokens",
        StopReason::ToolUse => "tool_use",
        StopReason::StopSequence => "stop_sequence",
        StopReason::ContentFilter => "refusal",
    }
}

fn usage_from(u: &Value) -> Usage {
    let cr = u64_of(u, "cache_read_input_tokens");
    let cc = u64_of(u, "cache_creation_input_tokens");
    Usage {
        input_tokens: u64_of(u, "input_tokens") + cr + cc,
        output_tokens: u64_of(u, "output_tokens"),
        cache_read_tokens: cr,
        cache_creation_tokens: cc,
        reasoning_tokens: 0,
    }
}

fn usage_to(u: &Usage) -> Value {
    json!({
        "input_tokens": u.input_tokens.saturating_sub(u.cache_read_tokens + u.cache_creation_tokens),
        "cache_creation_input_tokens": u.cache_creation_tokens,
        "cache_read_input_tokens": u.cache_read_tokens,
        "output_tokens": u.output_tokens,
    })
}

pub fn decode_response(v: Value) -> Result<CanonicalResponse> {
    obj(&v)?;
    Ok(CanonicalResponse {
        id: str_of(&v, "id").unwrap_or_default(),
        model: str_of(&v, "model").unwrap_or_default(),
        content: v.get("content").and_then(Value::as_array).into_iter().flatten().filter_map(decode_block).collect(),
        stop_reason: stop_from(v.get("stop_reason").and_then(Value::as_str)),
        usage: v.get("usage").map(usage_from).unwrap_or_default(),
    })
}

pub fn encode_response(r: &CanonicalResponse) -> Value {
    json!({
        "id": r.id,
        "type": "message",
        "role": "assistant",
        "model": r.model,
        "content": r.content.iter().filter_map(|p| match p {
            Part::Thinking { text, signature } => Some(json!({"type":"thinking","thinking":text,"signature":signature.clone().unwrap_or_default()})),
            other => encode_part(other),
        }).collect::<Vec<_>>(),
        "stop_reason": stop_to(r.stop_reason),
        "stop_sequence": null,
        "usage": usage_to(&r.usage),
    })
}

#[derive(Default)]
pub struct Decoder {
    usage: Usage,
    stop: Option<StopReason>,
    done: bool,
}

impl StreamDecoder for Decoder {
    fn feed(&mut self, ev: &SseEvent) -> Result<Vec<StreamEvent>> {
        let v: Value = serde_json::from_str(&ev.data)?;
        let ty = v.get("type").and_then(Value::as_str).unwrap_or_default();
        let index = v.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        let mut out = Vec::new();
        match ty {
            "message_start" => {
                let m = &v["message"];
                self.usage = usage_from(&m["usage"]);
                out.push(StreamEvent::Start { id: str_of(m, "id").unwrap_or_default(), model: str_of(m, "model").unwrap_or_default() });
            }
            "content_block_start" => {
                let b = &v["content_block"];
                let block = match b.get("type").and_then(Value::as_str) {
                    Some("thinking") => BlockKind::Thinking,
                    Some("redacted_thinking") => BlockKind::RedactedThinking { data: str_of(b, "data").unwrap_or_default() },
                    Some("tool_use") | Some("server_tool_use") => BlockKind::ToolCall {
                        id: str_of(b, "id").unwrap_or_default(),
                        name: str_of(b, "name").unwrap_or_default(),
                    },
                    _ => BlockKind::Text,
                };
                out.push(StreamEvent::BlockStart { index, block });
                if let Some(t) = b.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()) {
                    out.push(StreamEvent::Delta { index, delta: Delta::Text(t.to_string()) });
                }
            }
            "content_block_delta" => {
                let d = &v["delta"];
                let delta = match d.get("type").and_then(Value::as_str) {
                    Some("text_delta") => Delta::Text(str_of(d, "text").unwrap_or_default()),
                    Some("thinking_delta") => Delta::Thinking(str_of(d, "thinking").unwrap_or_default()),
                    Some("signature_delta") => Delta::Signature(str_of(d, "signature").unwrap_or_default()),
                    Some("input_json_delta") => Delta::ToolArgs(str_of(d, "partial_json").unwrap_or_default()),
                    _ => return Ok(out),
                };
                out.push(StreamEvent::Delta { index, delta });
            }
            "content_block_stop" => out.push(StreamEvent::BlockStop { index }),
            "message_delta" => {
                if let Some(u) = v.get("usage") {
                    let nu = usage_from(u);
                    self.usage.output_tokens = nu.output_tokens;
                    if nu.input_tokens > 0 {
                        self.usage.input_tokens = nu.input_tokens;
                        self.usage.cache_read_tokens = nu.cache_read_tokens;
                        self.usage.cache_creation_tokens = nu.cache_creation_tokens;
                    }
                }
                if let Some(s) = v.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    self.stop = Some(stop_from(Some(s)));
                }
            }
            "message_stop" => out.extend(self.finish()),
            "error" => out.push(StreamEvent::Error {
                message: v.pointer("/error/message").and_then(Value::as_str).unwrap_or("upstream error").to_string(),
            }),
            _ => {}
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            return vec![];
        }
        self.done = true;
        vec![StreamEvent::Usage { usage: self.usage }, StreamEvent::Stop { reason: self.stop.unwrap_or_default() }]
    }
}

pub struct Encoder {
    acc: Accumulator,
    model: String,
    started: bool,
    finished: bool,
}

impl Encoder {
    pub fn new(model: &str) -> Self {
        Encoder { acc: Accumulator::new(), model: model.to_string(), started: false, finished: false }
    }

    fn start(&mut self, id: &str, out: &mut Vec<SseFrame>) {
        if self.started {
            return;
        }
        self.started = true;
        let id = if id.is_empty() { gen_id("msg_") } else { id.to_string() };
        let msg = json!({"type":"message_start","message":{
            "id": id, "type":"message","role":"assistant","model": self.model,"content":[],
            "stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":0,"output_tokens":0}}});
        out.push(SseFrame::named("message_start", json(&msg)));
    }
}

impl StreamEncoder for Encoder {
    fn encode(&mut self, ev: &StreamEvent) -> Vec<SseFrame> {
        self.acc.push(ev);
        let mut out = Vec::new();
        match ev {
            StreamEvent::Start { id, .. } => self.start(id, &mut out),
            StreamEvent::BlockStart { index, block } => {
                self.start("", &mut out);
                let cb = match block {
                    BlockKind::Text => json!({"type":"text","text":""}),
                    BlockKind::Thinking => json!({"type":"thinking","thinking":"","signature":""}),
                    BlockKind::RedactedThinking { data } => json!({"type":"redacted_thinking","data":data}),
                    BlockKind::ToolCall { id, name } => json!({"type":"tool_use","id":id,"name":name,"input":{}}),
                };
                out.push(SseFrame::named(
                    "content_block_start",
                    json(&json!({"type":"content_block_start","index":index,"content_block":cb})),
                ));
            }
            StreamEvent::Delta { index, delta } => {
                let is_text_block = matches!(
                    self.acc.resp.content.last(),
                    Some(Part::Text { .. }) | Some(Part::ToolCall { .. })
                );
                let d = match delta {
                    Delta::Text(t) => json!({"type":"text_delta","text":t}),
                    Delta::Thinking(t) => json!({"type":"thinking_delta","thinking":t}),
                    // signatures only exist on thinking blocks in Anthropic's protocol
                    Delta::Signature(_) if is_text_block => return out,
                    Delta::Signature(s) => json!({"type":"signature_delta","signature":s}),
                    Delta::ToolArgs(a) => json!({"type":"input_json_delta","partial_json":a}),
                };
                out.push(SseFrame::named(
                    "content_block_delta",
                    json(&json!({"type":"content_block_delta","index":index,"delta":d})),
                ));
            }
            StreamEvent::BlockStop { index } => out.push(SseFrame::named(
                "content_block_stop",
                json(&json!({"type":"content_block_stop","index":index})),
            )),
            StreamEvent::Usage { .. } => {}
            StreamEvent::Stop { reason } => {
                self.start("", &mut out);
                self.finished = true;
                let u = usage_to(&self.acc.resp.usage);
                out.push(SseFrame::named(
                    "message_delta",
                    json(&json!({"type":"message_delta","delta":{"stop_reason":stop_to(*reason),"stop_sequence":null},"usage":u})),
                ));
                out.push(SseFrame::named("message_stop", json(&json!({"type":"message_stop"}))));
            }
            StreamEvent::Error { message } => out.push(SseFrame::named(
                "error",
                json(&json!({"type":"error","error":{"type":"api_error","message":message}})),
            )),
        }
        out
    }

    fn finish(&mut self) -> Vec<SseFrame> {
        if self.finished {
            return vec![];
        }
        self.encode(&StreamEvent::Stop { reason: self.acc.resp.stop_reason })
    }
}
