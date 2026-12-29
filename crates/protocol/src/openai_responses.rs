//! OpenAI Responses API codec.

use serde_json::{Map, Value, json};

use crate::accumulate::Accumulator;
use crate::util::*;
use crate::*;

const KNOWN: &[&str] = &[
    "model", "input", "instructions", "tools", "tool_choice", "max_output_tokens", "temperature", "top_p",
    "reasoning", "stream", "include",
];

fn content_parts(v: Option<&Value>) -> Vec<Part> {
    match v {
        Some(Value::String(s)) => vec![Part::text(s.clone())],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| match i.get("type").and_then(Value::as_str) {
                Some("input_text") | Some("output_text") | Some("text") => Some(Part::text(str_of(i, "text").unwrap_or_default())),
                Some("input_image") => {
                    let url = i.get("image_url").and_then(|u| u.as_str().or_else(|| u.get("url").and_then(Value::as_str)))?;
                    Some(Part::Image { source: image_from_url(url), cache_control: None })
                }
                Some("refusal") => Some(Part::text(str_of(i, "refusal").unwrap_or_default())),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

fn push(req: &mut CanonicalRequest, role: Role, part: Part) {
    match req.messages.last_mut() {
        Some(last) if last.role == role => last.content.push(part),
        _ => req.messages.push(Message { role, content: vec![part] }),
    }
}

fn reasoning_part(item: &Value) -> Part {
    let text = item
        .get("summary")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|s| s.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n\n"))
        .unwrap_or_default();
    Part::Thinking { text, signature: str_of(item, "encrypted_content") }
}

pub fn decode_request(v: Value) -> Result<CanonicalRequest> {
    let m = obj(&v)?;
    let mut req = CanonicalRequest {
        model: str_of(&v, "model").unwrap_or_default(),
        max_tokens: v.get("max_output_tokens").and_then(Value::as_u64),
        temperature: v.get("temperature").and_then(Value::as_f64),
        top_p: v.get("top_p").and_then(Value::as_f64),
        stream: v.get("stream").and_then(Value::as_bool).unwrap_or(false),
        reasoning: v.get("reasoning").filter(|r| r.is_object()).map(|r| Reasoning { effort: str_of(r, "effort"), budget_tokens: None }),
        extra: extras(m, KNOWN),
        ..Default::default()
    };
    if let Some(i) = str_of(&v, "instructions") {
        req.system.push(Part::text(i));
    }
    match v.get("input") {
        Some(Value::String(s)) => req.messages.push(Message { role: Role::User, content: vec![Part::text(s.clone())] }),
        Some(Value::Array(items)) => {
            for item in items {
                let ty = item.get("type").and_then(Value::as_str).unwrap_or("message");
                match ty {
                    "message" => {
                        let parts = content_parts(item.get("content"));
                        match item.get("role").and_then(Value::as_str) {
                            Some("system") | Some("developer") => req.system.extend(parts),
                            Some("assistant") => parts.into_iter().for_each(|p| push(&mut req, Role::Assistant, p)),
                            _ => parts.into_iter().for_each(|p| push(&mut req, Role::User, p)),
                        }
                    }
                    "function_call" => push(
                        &mut req,
                        Role::Assistant,
                        Part::ToolCall {
                            id: str_of(item, "call_id").unwrap_or_default(),
                            name: str_of(item, "name").unwrap_or_default(),
                            arguments: str_of(item, "arguments").unwrap_or_default(),
                            signature: None,
                        },
                    ),
                    "function_call_output" => push(
                        &mut req,
                        Role::User,
                        Part::ToolResult {
                            call_id: str_of(item, "call_id").unwrap_or_default(),
                            content: flatten_text(item.get("output").unwrap_or(&Value::Null)),
                            is_error: false,
                        },
                    ),
                    "reasoning" => push(&mut req, Role::Assistant, reasoning_part(item)),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    for t in v.get("tools").and_then(Value::as_array).into_iter().flatten() {
        if t.get("type").and_then(Value::as_str) != Some("function") {
            continue;
        }
        let Some(name) = str_of(t, "name") else { continue };
        req.tools.push(Tool {
            name,
            description: str_of(t, "description"),
            parameters: t.get("parameters").cloned().unwrap_or_else(|| json!({"type":"object","properties":{}})),
            cache_control: None,
        });
    }
    req.tool_choice = match v.get("tool_choice") {
        Some(Value::String(s)) => match s.as_str() {
            "none" => Some(ToolChoice::None),
            "required" => Some(ToolChoice::Required),
            _ => Some(ToolChoice::Auto),
        },
        Some(o @ Value::Object(_)) => str_of(o, "name").map(|name| ToolChoice::Tool { name }),
        _ => None,
    };
    Ok(req)
}

pub fn encode_request(r: &CanonicalRequest) -> Value {
    let mut out = Map::new();
    out.insert("model".into(), json!(r.model));
    let instructions: String =
        r.system.iter().filter_map(|p| if let Part::Text { text, .. } = p { Some(text.as_str()) } else { None }).collect::<Vec<_>>().join("\n\n");
    if !instructions.is_empty() {
        out.insert("instructions".into(), json!(instructions));
    }
    let mut input = Vec::new();
    for m in &r.messages {
        let (role, text_ty) = match m.role {
            Role::User => ("user", "input_text"),
            Role::Assistant => ("assistant", "output_text"),
        };
        let mut pending: Vec<Value> = Vec::new();
        let flush = |pending: &mut Vec<Value>, input: &mut Vec<Value>| {
            if !pending.is_empty() {
                input.push(json!({"type":"message","role":role,"content":std::mem::take(pending)}));
            }
        };
        for p in &m.content {
            match p {
                Part::Text { text, .. } => pending.push(json!({"type":text_ty,"text":text})),
                Part::Image { source, .. } => pending.push(json!({"type":"input_image","image_url":image_to_url(source)})),
                Part::ToolCall { id, name, arguments, .. } => {
                    flush(&mut pending, &mut input);
                    input.push(json!({"type":"function_call","call_id":id,"name":name,"arguments":arguments}));
                }
                Part::ToolResult { call_id, content, .. } => {
                    flush(&mut pending, &mut input);
                    input.push(json!({"type":"function_call_output","call_id":call_id,"output":content}));
                }
                Part::Thinking { text, signature: Some(sig) } => {
                    flush(&mut pending, &mut input);
                    let summary: Vec<Value> =
                        if text.is_empty() { vec![] } else { vec![json!({"type":"summary_text","text":text})] };
                    input.push(json!({"type":"reasoning","summary":summary,"encrypted_content":sig}));
                }
                Part::Thinking { .. } | Part::RedactedThinking { .. } => {}
            }
        }
        flush(&mut pending, &mut input);
    }
    out.insert("input".into(), Value::Array(input));
    if let Some(n) = r.max_tokens {
        out.insert("max_output_tokens".into(), json!(n));
    }
    if let Some(t) = r.temperature {
        out.insert("temperature".into(), json!(t));
    }
    if let Some(t) = r.top_p {
        out.insert("top_p".into(), json!(t));
    }
    if let Some(reason) = &r.reasoning {
        out.insert("reasoning".into(), json!({"effort":reason.effort_or_default(),"summary":"auto"}));
        out.insert("include".into(), json!(["reasoning.encrypted_content"]));
    }
    if !r.tools.is_empty() {
        out.insert(
            "tools".into(),
            Value::Array(
                r.tools
                    .iter()
                    .map(|t| {
                        let mut v = json!({"type":"function","name":t.name,"parameters":t.parameters});
                        if let Some(d) = &t.description {
                            v["description"] = json!(d);
                        }
                        v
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
                ToolChoice::Tool { name } => json!({"type":"function","name":name}),
            },
        );
    }
    out.insert("store".into(), json!(false));
    if r.stream {
        out.insert("stream".into(), json!(true));
    }
    Value::Object(out)
}

fn usage_from(u: &Value) -> Usage {
    Usage {
        input_tokens: u64_of(u, "input_tokens"),
        output_tokens: u64_of(u, "output_tokens"),
        cache_read_tokens: u.pointer("/input_tokens_details/cached_tokens").and_then(Value::as_u64).unwrap_or(0),
        cache_creation_tokens: 0,
        reasoning_tokens: u.pointer("/output_tokens_details/reasoning_tokens").and_then(Value::as_u64).unwrap_or(0),
    }
}

fn usage_to(u: &Usage) -> Value {
    json!({
        "input_tokens": u.input_tokens,
        "input_tokens_details": {"cached_tokens": u.cache_read_tokens},
        "output_tokens": u.output_tokens,
        "output_tokens_details": {"reasoning_tokens": u.reasoning_tokens},
        "total_tokens": u.input_tokens + u.output_tokens,
    })
}

pub fn decode_response(v: Value) -> Result<CanonicalResponse> {
    obj(&v)?;
    let mut content = Vec::new();
    for item in v.get("output").and_then(Value::as_array).into_iter().flatten() {
        match item.get("type").and_then(Value::as_str) {
            Some("message") => content.extend(content_parts(item.get("content"))),
            Some("function_call") => content.push(Part::ToolCall {
                id: str_of(item, "call_id").unwrap_or_default(),
                name: str_of(item, "name").unwrap_or_default(),
                arguments: str_of(item, "arguments").unwrap_or_default(),
                signature: None,
            }),
            Some("reasoning") => content.push(reasoning_part(item)),
            _ => {}
        }
    }
    let has_tool = content.iter().any(|p| matches!(p, Part::ToolCall { .. }));
    let stop_reason = match v.pointer("/incomplete_details/reason").and_then(Value::as_str) {
        Some("max_output_tokens") => StopReason::MaxTokens,
        Some("content_filter") => StopReason::ContentFilter,
        _ if has_tool => StopReason::ToolUse,
        _ => StopReason::EndTurn,
    };
    Ok(CanonicalResponse {
        id: str_of(&v, "id").unwrap_or_default(),
        model: str_of(&v, "model").unwrap_or_default(),
        content,
        stop_reason,
        usage: v.get("usage").map(usage_from).unwrap_or_default(),
    })
}

fn item_for(p: &Part, item_id: &str) -> Option<Value> {
    Some(match p {
        Part::Text { text, .. } => json!({
            "type":"message","id":item_id,"status":"completed","role":"assistant",
            "content":[{"type":"output_text","text":text,"annotations":[]}]
        }),
        Part::ToolCall { id, name, arguments, .. } => json!({
            "type":"function_call","id":item_id,"status":"completed","call_id":id,"name":name,"arguments":arguments
        }),
        Part::Thinking { text, signature } => {
            let summary: Vec<Value> = if text.is_empty() { vec![] } else { vec![json!({"type":"summary_text","text":text})] };
            let mut v = json!({"type":"reasoning","id":item_id,"summary":summary});
            if let Some(s) = signature {
                v["encrypted_content"] = json!(s);
            }
            v
        }
        _ => return None,
    })
}

fn response_obj(r: &CanonicalResponse, status: &str) -> Value {
    let output: Vec<Value> =
        r.content.iter().enumerate().filter_map(|(i, p)| item_for(p, &format!("{}_{i}", item_prefix(p)))).collect();
    let mut v = json!({
        "id": r.id, "object": "response", "created_at": now_secs(), "status": status, "model": r.model,
        "output": output, "usage": usage_to(&r.usage),
    });
    match r.stop_reason {
        StopReason::MaxTokens => {
            v["status"] = json!("incomplete");
            v["incomplete_details"] = json!({"reason":"max_output_tokens"});
        }
        StopReason::ContentFilter => {
            v["status"] = json!("incomplete");
            v["incomplete_details"] = json!({"reason":"content_filter"});
        }
        _ => {}
    }
    v
}

fn item_prefix(p: &Part) -> &'static str {
    match p {
        Part::ToolCall { .. } => "fc",
        Part::Thinking { .. } => "rs",
        _ => "msg",
    }
}

pub fn encode_response(r: &CanonicalResponse) -> Value {
    response_obj(r, "completed")
}

#[derive(Default)]
pub struct Decoder {
    started: bool,
    next: usize,
    /// output_index -> (block index, kind)
    open: Vec<(u64, usize, &'static str)>,
    done: bool,
}

impl Decoder {
    fn block(&self, oi: u64) -> Option<usize> {
        self.open.iter().find(|(o, _, _)| *o == oi).map(|(_, b, _)| *b)
    }
}

impl StreamDecoder for Decoder {
    fn feed(&mut self, ev: &SseEvent) -> Result<Vec<StreamEvent>> {
        let v: Value = serde_json::from_str(&ev.data)?;
        let ty = v.get("type").and_then(Value::as_str).or(ev.event.as_deref()).unwrap_or_default().to_string();
        let oi = v.get("output_index").and_then(Value::as_u64).unwrap_or(0);
        let mut out = Vec::new();
        match ty.as_str() {
            "response.created" => {
                self.started = true;
                let r = &v["response"];
                out.push(StreamEvent::Start { id: str_of(r, "id").unwrap_or_default(), model: str_of(r, "model").unwrap_or_default() });
            }
            "response.output_item.added" => {
                let item = &v["item"];
                let (block, kind) = match item.get("type").and_then(Value::as_str) {
                    Some("message") => (BlockKind::Text, "text"),
                    Some("function_call") => (
                        BlockKind::ToolCall { id: str_of(item, "call_id").unwrap_or_default(), name: str_of(item, "name").unwrap_or_default() },
                        "tool",
                    ),
                    Some("reasoning") => (BlockKind::Thinking, "thinking"),
                    _ => return Ok(out),
                };
                let i = self.next;
                self.next += 1;
                self.open.push((oi, i, kind));
                out.push(StreamEvent::BlockStart { index: i, block });
            }
            "response.output_text.delta" | "response.refusal.delta" => {
                if let Some(i) = self.block(oi) {
                    out.push(StreamEvent::Delta { index: i, delta: Delta::Text(str_of(&v, "delta").unwrap_or_default()) });
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(i) = self.block(oi) {
                    out.push(StreamEvent::Delta { index: i, delta: Delta::Thinking(str_of(&v, "delta").unwrap_or_default()) });
                }
            }
            "response.reasoning_summary_part.added" => {
                // separate multiple summary parts
                if let (Some(i), Some(si)) = (self.block(oi), v.get("summary_index").and_then(Value::as_u64))
                    && si > 0 {
                        out.push(StreamEvent::Delta { index: i, delta: Delta::Thinking("\n\n".into()) });
                    }
            }
            "response.function_call_arguments.delta" => {
                if let Some(i) = self.block(oi) {
                    out.push(StreamEvent::Delta { index: i, delta: Delta::ToolArgs(str_of(&v, "delta").unwrap_or_default()) });
                }
            }
            "response.output_item.done" => {
                if let Some(pos) = self.open.iter().position(|(o, _, _)| *o == oi) {
                    let (_, i, kind) = self.open.remove(pos);
                    if kind == "thinking"
                        && let Some(sig) = v.pointer("/item/encrypted_content").and_then(Value::as_str) {
                            out.push(StreamEvent::Delta { index: i, delta: Delta::Signature(sig.into()) });
                        }
                    out.push(StreamEvent::BlockStop { index: i });
                }
            }
            "response.completed" | "response.incomplete" | "response.failed" => {
                let r = decode_response(v["response"].clone())?;
                if ty == "response.failed" {
                    let msg = v.pointer("/response/error/message").and_then(Value::as_str).unwrap_or("response failed");
                    out.push(StreamEvent::Error { message: msg.into() });
                }
                for (_, i, _) in self.open.drain(..) {
                    out.push(StreamEvent::BlockStop { index: i });
                }
                self.done = true;
                out.push(StreamEvent::Usage { usage: r.usage });
                out.push(StreamEvent::Stop { reason: r.stop_reason });
            }
            "error" => out.push(StreamEvent::Error {
                message: str_of(&v, "message").or_else(|| v.pointer("/error/message").and_then(Value::as_str).map(Into::into)).unwrap_or_default(),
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
        let mut out = Vec::new();
        if !self.started {
            out.push(StreamEvent::Start { id: gen_id("resp_"), model: String::new() });
        }
        for (_, i, _) in self.open.drain(..) {
            out.push(StreamEvent::BlockStop { index: i });
        }
        out.push(StreamEvent::Usage { usage: Usage::default() });
        out.push(StreamEvent::Stop { reason: StopReason::EndTurn });
        out
    }
}

pub struct Encoder {
    acc: Accumulator,
    model: String,
    seq: u64,
    started: bool,
    done: bool,
    /// block index -> (output_index, item_id)
    items: Vec<(usize, usize, String)>,
}

impl Encoder {
    pub fn new(model: &str) -> Self {
        Encoder { acc: Accumulator::new(), model: model.into(), seq: 0, started: false, done: false, items: Vec::new() }
    }

    fn frame(&mut self, ty: &str, mut v: Value) -> SseFrame {
        v["type"] = json!(ty);
        v["sequence_number"] = json!(self.seq);
        self.seq += 1;
        SseFrame::named(ty, json(&v))
    }

    fn start(&mut self, out: &mut Vec<SseFrame>) {
        if self.started {
            return;
        }
        self.started = true;
        if self.acc.resp.id.is_empty() {
            self.acc.resp.id = gen_id("resp_");
        }
        let r = json!({"id":self.acc.resp.id,"object":"response","created_at":now_secs(),"status":"in_progress","model":self.model,"output":[]});
        out.push(self.frame("response.created", json!({"response": r.clone()})));
        out.push(self.frame("response.in_progress", json!({"response": r})));
    }

    fn item(&self, index: usize) -> Option<(usize, String)> {
        self.items.iter().find(|(b, _, _)| *b == index).map(|(_, o, id)| (*o, id.clone()))
    }
}

impl StreamEncoder for Encoder {
    fn encode(&mut self, ev: &StreamEvent) -> Vec<SseFrame> {
        let mut out = Vec::new();
        if let StreamEvent::Start { id, .. } = ev {
            if !id.is_empty() && id.starts_with("resp") {
                self.acc.resp.id = id.clone();
            }
            self.start(&mut out);
            return out;
        }
        self.acc.push(ev);
        self.start(&mut out);
        match ev {
            StreamEvent::BlockStart { index, block } => {
                let oi = self.items.len();
                let (item_id, item) = match block {
                    BlockKind::Text => {
                        let id = gen_id("msg_");
                        (id.clone(), json!({"type":"message","id":id,"status":"in_progress","role":"assistant","content":[]}))
                    }
                    BlockKind::Thinking | BlockKind::RedactedThinking { .. } => {
                        let id = gen_id("rs_");
                        (id.clone(), json!({"type":"reasoning","id":id,"summary":[]}))
                    }
                    BlockKind::ToolCall { id: call_id, name } => {
                        let id = gen_id("fc_");
                        (id.clone(), json!({"type":"function_call","id":id,"status":"in_progress","call_id":call_id,"name":name,"arguments":""}))
                    }
                };
                self.items.push((*index, oi, item_id.clone()));
                out.push(self.frame("response.output_item.added", json!({"output_index":oi,"item":item})));
                match block {
                    BlockKind::Text => out.push(self.frame(
                        "response.content_part.added",
                        json!({"item_id":item_id,"output_index":oi,"content_index":0,"part":{"type":"output_text","text":"","annotations":[]}}),
                    )),
                    BlockKind::Thinking => out.push(self.frame(
                        "response.reasoning_summary_part.added",
                        json!({"item_id":item_id,"output_index":oi,"summary_index":0,"part":{"type":"summary_text","text":""}}),
                    )),
                    _ => {}
                }
            }
            StreamEvent::Delta { index, delta } => {
                let Some((oi, item_id)) = self.item(*index) else { return out };
                match delta {
                    Delta::Text(t) => out.push(self.frame(
                        "response.output_text.delta",
                        json!({"item_id":item_id,"output_index":oi,"content_index":0,"delta":t}),
                    )),
                    Delta::Thinking(t) => out.push(self.frame(
                        "response.reasoning_summary_text.delta",
                        json!({"item_id":item_id,"output_index":oi,"summary_index":0,"delta":t}),
                    )),
                    Delta::ToolArgs(a) => out.push(self.frame(
                        "response.function_call_arguments.delta",
                        json!({"item_id":item_id,"output_index":oi,"delta":a}),
                    )),
                    Delta::Signature(_) => {}
                }
            }
            StreamEvent::BlockStop { index } => {
                let Some((oi, item_id)) = self.item(*index) else { return out };
                let Some(part) = self.acc.resp.content.get(oi).cloned() else { return out };
                match &part {
                    Part::Text { text, .. } => {
                        out.push(self.frame(
                            "response.output_text.done",
                            json!({"item_id":item_id,"output_index":oi,"content_index":0,"text":text}),
                        ));
                        out.push(self.frame(
                            "response.content_part.done",
                            json!({"item_id":item_id,"output_index":oi,"content_index":0,"part":{"type":"output_text","text":text,"annotations":[]}}),
                        ));
                    }
                    Part::Thinking { text, .. } => {
                        out.push(self.frame(
                            "response.reasoning_summary_text.done",
                            json!({"item_id":item_id,"output_index":oi,"summary_index":0,"text":text}),
                        ));
                    }
                    Part::ToolCall { arguments, .. } => out.push(self.frame(
                        "response.function_call_arguments.done",
                        json!({"item_id":item_id,"output_index":oi,"arguments":arguments}),
                    )),
                    _ => {}
                }
                if let Some(item) = item_for(&part, &item_id) {
                    out.push(self.frame("response.output_item.done", json!({"output_index":oi,"item":item})));
                }
            }
            StreamEvent::Usage { .. } => {}
            StreamEvent::Stop { .. } => {
                self.done = true;
                let mut r = self.acc.resp.clone();
                r.model = self.model.clone();
                let mut obj = response_obj(&r, "completed");
                // keep item ids consistent with the streamed ones
                if let Some(arr) = obj["output"].as_array_mut() {
                    for (i, item) in arr.iter_mut().enumerate() {
                        if let Some((_, _, id)) = self.items.iter().find(|(_, o, _)| *o == i) {
                            item["id"] = json!(id);
                        }
                    }
                }
                let ty = if obj["status"] == "incomplete" { "response.incomplete" } else { "response.completed" };
                out.push(self.frame(ty, json!({"response": obj})));
            }
            StreamEvent::Error { message } => {
                out.push(self.frame("error", json!({"code":"upstream_error","message":message})));
            }
            StreamEvent::Start { .. } => {}
        }
        out
    }

    fn finish(&mut self) -> Vec<SseFrame> {
        if self.done {
            return vec![];
        }
        self.encode(&StreamEvent::Stop { reason: self.acc.resp.stop_reason })
    }
}
