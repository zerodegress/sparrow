//! Google Gemini (generateContent) codec.

use serde_json::{Map, Value, json};

use crate::accumulate::{BlockTracker, OpenKind};
use crate::util::*;
use crate::*;

const KNOWN: &[&str] = &["model", "contents", "systemInstruction", "system_instruction", "tools", "toolConfig", "generationConfig"];

fn decode_parts(parts: &[Value], out: &mut Vec<Part>, call_seq: &mut usize, pending_calls: &mut Vec<(String, String)>) {
    for p in parts {
        let sig = str_of(p, "thoughtSignature");
        if let Some(fc) = p.get("functionCall") {
            let name = str_of(fc, "name").unwrap_or_default();
            let id = str_of(fc, "id").unwrap_or_else(|| {
                *call_seq += 1;
                format!("call_{name}_{}", *call_seq)
            });
            pending_calls.push((name.clone(), id.clone()));
            out.push(Part::ToolCall { id, name, arguments: args_to_string(fc.get("args").unwrap_or(&Value::Null)), signature: sig });
        } else if let Some(fr) = p.get("functionResponse") {
            let name = str_of(fr, "name").unwrap_or_default();
            let id = str_of(fr, "id")
                .or_else(|| {
                    let pos = pending_calls.iter().position(|(n, _)| *n == name)?;
                    Some(pending_calls.remove(pos).1)
                })
                .unwrap_or_else(|| format!("call_{name}"));
            let resp = fr.get("response").cloned().unwrap_or(Value::Null);
            let content = match resp.get("output").or_else(|| resp.get("content")) {
                Some(Value::String(s)) => s.clone(),
                _ => resp.to_string(),
            };
            out.push(Part::ToolResult { call_id: id, content, is_error: resp.get("error").is_some() });
        } else if let Some(d) = p.get("inlineData") {
            out.push(Part::Image {
                source: ImageSource::Base64 { media_type: str_of(d, "mimeType").unwrap_or_default(), data: str_of(d, "data").unwrap_or_default() },
                cache_control: None,
            });
        } else if let Some(d) = p.get("fileData") {
            out.push(Part::Image { source: ImageSource::Url { url: str_of(d, "fileUri").unwrap_or_default() }, cache_control: None });
        } else if let Some(t) = p.get("text").and_then(Value::as_str) {
            if p.get("thought").and_then(Value::as_bool) == Some(true) {
                out.push(Part::Thinking { text: t.into(), signature: sig });
            } else {
                out.push(Part::Text { text: t.into(), cache_control: None, signature: sig });
            }
        } else if let Some(s) = sig {
            out.push(Part::Text { text: String::new(), cache_control: None, signature: Some(s) });
        }
    }
}

pub fn decode_request(v: Value) -> Result<CanonicalRequest> {
    let m = obj(&v)?;
    let gc = v.get("generationConfig").cloned().unwrap_or(Value::Null);
    let mut req = CanonicalRequest {
        model: str_of(&v, "model").unwrap_or_default(),
        max_tokens: gc.get("maxOutputTokens").and_then(Value::as_u64),
        temperature: gc.get("temperature").and_then(Value::as_f64),
        top_p: gc.get("topP").and_then(Value::as_f64),
        stop: stop_list(gc.get("stopSequences")),
        extra: extras(m, KNOWN),
        ..Default::default()
    };
    if let Some(tc) = gc.get("thinkingConfig") {
        let budget = tc.get("thinkingBudget").and_then(Value::as_i64);
        if budget != Some(0) {
            req.reasoning = Some(Reasoning {
                effort: str_of(tc, "thinkingLevel").map(|s| s.to_lowercase()),
                budget_tokens: budget.filter(|b| *b > 0).map(|b| b as u64),
            });
        }
    }
    let mut seq = 0;
    let mut pending = Vec::new();
    if let Some(si) = v.get("systemInstruction").or_else(|| v.get("system_instruction")) {
        let parts = si.get("parts").and_then(Value::as_array).cloned().unwrap_or_default();
        decode_parts(&parts, &mut req.system, &mut seq, &mut pending);
    }
    for c in v.get("contents").and_then(Value::as_array).into_iter().flatten() {
        let role = if c.get("role").and_then(Value::as_str) == Some("model") { Role::Assistant } else { Role::User };
        let mut content = Vec::new();
        let parts = c.get("parts").and_then(Value::as_array).cloned().unwrap_or_default();
        decode_parts(&parts, &mut content, &mut seq, &mut pending);
        req.messages.push(Message { role, content });
    }
    for t in v.get("tools").and_then(Value::as_array).into_iter().flatten() {
        for f in t.get("functionDeclarations").or_else(|| t.get("function_declarations")).and_then(Value::as_array).into_iter().flatten() {
            let Some(name) = str_of(f, "name") else { continue };
            req.tools.push(Tool {
                name,
                description: str_of(f, "description"),
                parameters: f
                    .get("parametersJsonSchema")
                    .or_else(|| f.get("parameters"))
                    .cloned()
                    .unwrap_or_else(|| json!({"type":"object","properties":{}})),
                cache_control: None,
            });
        }
    }
    if let Some(fcc) = v.pointer("/toolConfig/functionCallingConfig") {
        req.tool_choice = match fcc.get("mode").and_then(Value::as_str) {
            Some("NONE") => Some(ToolChoice::None),
            Some("ANY") => match fcc.pointer("/allowedFunctionNames/0").and_then(Value::as_str) {
                Some(n) if fcc["allowedFunctionNames"].as_array().map(Vec::len) == Some(1) => Some(ToolChoice::Tool { name: n.into() }),
                _ => Some(ToolChoice::Required),
            },
            Some(_) => Some(ToolChoice::Auto),
            None => None,
        };
    }
    Ok(req)
}

/// Strip JSON-schema keywords Gemini's `parameters` field rejects.
fn sanitize_schema(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .filter(|(k, _)| !matches!(k.as_str(), "$schema" | "$id" | "additionalProperties" | "$comment" | "examples"))
                .map(|(k, v)| (k.clone(), sanitize_schema(v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(sanitize_schema).collect()),
        other => other.clone(),
    }
}

fn encode_parts(parts: &[Part], names: &[(String, String)]) -> Vec<Value> {
    parts
        .iter()
        .filter_map(|p| {
            Some(match p {
                Part::Text { text, signature, .. } => {
                    let mut v = json!({"text":text});
                    if let Some(s) = signature {
                        v["thoughtSignature"] = json!(s);
                    }
                    v
                }
                Part::Image { source: ImageSource::Base64 { media_type, data }, .. } => {
                    json!({"inlineData":{"mimeType":media_type,"data":data}})
                }
                Part::Image { source: ImageSource::Url { url }, .. } => json!({"fileData":{"fileUri":url}}),
                // Thoughts are not replayed to Gemini (and foreign signatures would be rejected).
                Part::Thinking { .. } | Part::RedactedThinking { .. } => return None,
                Part::ToolCall { name, arguments, signature, .. } => {
                    let mut v = json!({"functionCall":{"name":name,"args":parse_args(arguments)}});
                    if let Some(s) = signature {
                        v["thoughtSignature"] = json!(s);
                    }
                    v
                }
                Part::ToolResult { call_id, content, is_error } => {
                    let name = names.iter().find(|(id, _)| id == call_id).map(|(_, n)| n.clone()).unwrap_or_else(|| call_id.clone());
                    let key = if *is_error { "error" } else { "output" };
                    json!({"functionResponse":{"name":name,"response":{key: content}}})
                }
            })
        })
        .collect()
}

pub fn encode_request(r: &CanonicalRequest) -> Value {
    let names: Vec<(String, String)> = r
        .messages
        .iter()
        .flat_map(|m| m.content.iter())
        .filter_map(|p| if let Part::ToolCall { id, name, .. } = p { Some((id.clone(), name.clone())) } else { None })
        .collect();
    let mut out = Map::new();
    if !r.system.is_empty() {
        out.insert("systemInstruction".into(), json!({"parts": encode_parts(&r.system, &names)}));
    }
    let mut contents: Vec<Value> = Vec::new();
    for m in &r.messages {
        let role = if m.role == Role::Assistant { "model" } else { "user" };
        let parts = encode_parts(&m.content, &names);
        if parts.is_empty() {
            continue;
        }
        if let Some(last) = contents.last_mut()
            && last["role"] == role
                && let Some(a) = last["parts"].as_array_mut() {
                    a.extend(parts);
                    continue;
                }
        contents.push(json!({"role":role,"parts":parts}));
    }
    out.insert("contents".into(), Value::Array(contents));
    let mut gc = Map::new();
    if let Some(n) = r.max_tokens {
        gc.insert("maxOutputTokens".into(), json!(n));
    }
    if let Some(t) = r.temperature {
        gc.insert("temperature".into(), json!(t));
    }
    if let Some(t) = r.top_p {
        gc.insert("topP".into(), json!(t));
    }
    if !r.stop.is_empty() {
        gc.insert("stopSequences".into(), json!(r.stop));
    }
    if let Some(reason) = &r.reasoning {
        gc.insert("thinkingConfig".into(), json!({"includeThoughts": true, "thinkingBudget": reason.budget_or_default()}));
    }
    if !gc.is_empty() {
        out.insert("generationConfig".into(), Value::Object(gc));
    }
    if !r.tools.is_empty() {
        let decls: Vec<Value> = r
            .tools
            .iter()
            .map(|t| {
                let mut v = json!({"name":t.name,"parameters":sanitize_schema(&t.parameters)});
                if let Some(d) = &t.description {
                    v["description"] = json!(d);
                }
                v
            })
            .collect();
        out.insert("tools".into(), json!([{"functionDeclarations": decls}]));
    }
    if let Some(tc) = &r.tool_choice {
        let fcc = match tc {
            ToolChoice::Auto => json!({"mode":"AUTO"}),
            ToolChoice::None => json!({"mode":"NONE"}),
            ToolChoice::Required => json!({"mode":"ANY"}),
            ToolChoice::Tool { name } => json!({"mode":"ANY","allowedFunctionNames":[name]}),
        };
        out.insert("toolConfig".into(), json!({"functionCallingConfig": fcc}));
    }
    Value::Object(out)
}

fn stop_from(s: &str) -> StopReason {
    match s {
        "MAX_TOKENS" => StopReason::MaxTokens,
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" => StopReason::ContentFilter,
        _ => StopReason::EndTurn,
    }
}

fn stop_to(s: StopReason) -> &'static str {
    match s {
        StopReason::MaxTokens => "MAX_TOKENS",
        StopReason::ContentFilter => "SAFETY",
        _ => "STOP",
    }
}

fn usage_from(u: &Value) -> Usage {
    let thoughts = u64_of(u, "thoughtsTokenCount");
    Usage {
        input_tokens: u64_of(u, "promptTokenCount"),
        output_tokens: u64_of(u, "candidatesTokenCount") + thoughts,
        cache_read_tokens: u64_of(u, "cachedContentTokenCount"),
        cache_creation_tokens: 0,
        reasoning_tokens: thoughts,
    }
}

fn usage_to(u: &Usage) -> Value {
    json!({
        "promptTokenCount": u.input_tokens,
        "candidatesTokenCount": u.output_tokens.saturating_sub(u.reasoning_tokens),
        "thoughtsTokenCount": u.reasoning_tokens,
        "cachedContentTokenCount": u.cache_read_tokens,
        "totalTokenCount": u.input_tokens + u.output_tokens,
    })
}

pub fn decode_response(v: Value) -> Result<CanonicalResponse> {
    obj(&v)?;
    let cand = v.pointer("/candidates/0").cloned().unwrap_or(Value::Null);
    let mut content = Vec::new();
    let parts = cand.pointer("/content/parts").and_then(Value::as_array).cloned().unwrap_or_default();
    decode_parts(&parts, &mut content, &mut 0, &mut Vec::new());
    let mut stop_reason = stop_from(cand.get("finishReason").and_then(Value::as_str).unwrap_or("STOP"));
    if stop_reason == StopReason::EndTurn && content.iter().any(|p| matches!(p, Part::ToolCall { .. })) {
        stop_reason = StopReason::ToolUse;
    }
    Ok(CanonicalResponse {
        id: str_of(&v, "responseId").unwrap_or_default(),
        model: str_of(&v, "modelVersion").unwrap_or_default(),
        content,
        stop_reason,
        usage: v.get("usageMetadata").map(usage_from).unwrap_or_default(),
    })
}

pub fn encode_response(r: &CanonicalResponse) -> Value {
    json!({
        "candidates": [{"content":{"role":"model","parts":encode_parts(&r.content, &[])},"finishReason":stop_to(r.stop_reason),"index":0}],
        "usageMetadata": usage_to(&r.usage),
        "modelVersion": r.model,
        "responseId": r.id,
    })
}

#[derive(Default)]
pub struct Decoder {
    started: bool,
    blocks: BlockTracker,
    usage: Usage,
    stop: Option<StopReason>,
    seq: usize,
    done: bool,
}

impl StreamDecoder for Decoder {
    fn feed(&mut self, ev: &SseEvent) -> Result<Vec<StreamEvent>> {
        let v: Value = serde_json::from_str(&ev.data)?;
        let mut out = Vec::new();
        if let Some(err) = v.get("error") {
            out.push(StreamEvent::Error { message: str_of(err, "message").unwrap_or_else(|| err.to_string()) });
            return Ok(out);
        }
        if !self.started {
            self.started = true;
            out.push(StreamEvent::Start {
                id: str_of(&v, "responseId").unwrap_or_else(|| gen_id("gen-")),
                model: str_of(&v, "modelVersion").unwrap_or_default(),
            });
        }
        let parts = v.pointer("/candidates/0/content/parts").and_then(Value::as_array).cloned().unwrap_or_default();
        for p in &parts {
            let sig = str_of(p, "thoughtSignature");
            if let Some(fc) = p.get("functionCall") {
                let name = str_of(fc, "name").unwrap_or_default();
                self.seq += 1;
                let id = str_of(fc, "id").unwrap_or_else(|| format!("call_{name}_{}", self.seq));
                let key = id.clone();
                let i = self.blocks.ensure(OpenKind::Tool(key), || BlockKind::ToolCall { id, name }, &mut out);
                if let Some(s) = sig {
                    out.push(StreamEvent::Delta { index: i, delta: Delta::Signature(s) });
                }
                out.push(StreamEvent::Delta { index: i, delta: Delta::ToolArgs(args_to_string(fc.get("args").unwrap_or(&Value::Null))) });
                self.blocks.close(&mut out);
            } else if let Some(t) = p.get("text").and_then(Value::as_str) {
                let thought = p.get("thought").and_then(Value::as_bool) == Some(true);
                let i = if thought {
                    self.blocks.ensure(OpenKind::Thinking, || BlockKind::Thinking, &mut out)
                } else {
                    self.blocks.ensure(OpenKind::Text, || BlockKind::Text, &mut out)
                };
                if !t.is_empty() {
                    let d = if thought { Delta::Thinking(t.into()) } else { Delta::Text(t.into()) };
                    out.push(StreamEvent::Delta { index: i, delta: d });
                }
                if let Some(s) = sig {
                    out.push(StreamEvent::Delta { index: i, delta: Delta::Signature(s) });
                }
            } else if let Some(s) = sig {
                let i = self.blocks.ensure(OpenKind::Thinking, || BlockKind::Thinking, &mut out);
                out.push(StreamEvent::Delta { index: i, delta: Delta::Signature(s) });
            }
        }
        if let Some(u) = v.get("usageMetadata") {
            self.usage = usage_from(u);
        }
        if let Some(fr) = v.pointer("/candidates/0/finishReason").and_then(Value::as_str) {
            self.stop = Some(stop_from(fr));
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
            out.push(StreamEvent::Start { id: gen_id("gen-"), model: String::new() });
        }
        self.blocks.close(&mut out);
        out.push(StreamEvent::Usage { usage: self.usage });
        out.push(StreamEvent::Stop { reason: self.blocks.adjust(self.stop.unwrap_or_default()) });
        out
    }
}

pub struct Encoder {
    model: String,
    id: String,
    /// buffered tool calls: block index -> (name, args, signature)
    tools: Vec<(usize, String, String, Option<String>)>,
    kinds: Vec<(usize, &'static str)>,
    usage: Usage,
    done: bool,
}

impl Encoder {
    pub fn new(model: &str) -> Self {
        Encoder { model: model.into(), id: gen_id("gen-"), tools: Vec::new(), kinds: Vec::new(), usage: Usage::default(), done: false }
    }

    fn chunk(&self, parts: Vec<Value>, finish: Option<&str>, usage: bool) -> SseFrame {
        let mut cand = json!({"content":{"role":"model","parts":parts},"index":0});
        if let Some(f) = finish {
            cand["finishReason"] = json!(f);
        }
        let mut v = json!({"candidates":[cand],"modelVersion":self.model,"responseId":self.id});
        if usage {
            v["usageMetadata"] = usage_to(&self.usage);
        }
        SseFrame::data(json(&v))
    }

    fn kind(&self, index: usize) -> &'static str {
        self.kinds.iter().find(|(i, _)| *i == index).map(|(_, k)| *k).unwrap_or("text")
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
            StreamEvent::BlockStart { index, block } => match block {
                BlockKind::ToolCall { name, .. } => {
                    self.kinds.push((*index, "tool"));
                    self.tools.push((*index, name.clone(), String::new(), None));
                }
                BlockKind::Thinking => self.kinds.push((*index, "thinking")),
                BlockKind::RedactedThinking { .. } => self.kinds.push((*index, "redacted")),
                BlockKind::Text => self.kinds.push((*index, "text")),
            },
            StreamEvent::Delta { index, delta } => {
                let kind = self.kind(*index);
                match (kind, delta) {
                    ("tool", Delta::ToolArgs(a)) => {
                        if let Some(t) = self.tools.iter_mut().find(|t| t.0 == *index) {
                            t.2.push_str(a);
                        }
                    }
                    ("tool", Delta::Signature(s)) => {
                        if let Some(t) = self.tools.iter_mut().find(|t| t.0 == *index) {
                            t.3 = Some(s.clone());
                        }
                    }
                    (_, Delta::Text(t)) => out.push(self.chunk(vec![json!({"text":t})], None, false)),
                    (_, Delta::Thinking(t)) => out.push(self.chunk(vec![json!({"text":t,"thought":true})], None, false)),
                    ("text", Delta::Signature(s)) => out.push(self.chunk(vec![json!({"text":"","thoughtSignature":s})], None, false)),
                    ("thinking", Delta::Signature(s)) => {
                        out.push(self.chunk(vec![json!({"text":"","thought":true,"thoughtSignature":s})], None, false))
                    }
                    _ => {}
                }
            }
            StreamEvent::BlockStop { index } => {
                if let Some(pos) = self.tools.iter().position(|t| t.0 == *index) {
                    let (_, name, args, sig) = self.tools.remove(pos);
                    let mut part = json!({"functionCall":{"name":name,"args":parse_args(&args)}});
                    if let Some(s) = sig {
                        part["thoughtSignature"] = json!(s);
                    }
                    out.push(self.chunk(vec![part], None, false));
                }
            }
            StreamEvent::Usage { usage } => self.usage = *usage,
            StreamEvent::Stop { reason } => {
                self.done = true;
                out.push(self.chunk(vec![json!({"text":""})], Some(stop_to(*reason)), true));
            }
            StreamEvent::Error { message } => {
                out.push(SseFrame::data(json(&json!({"error":{"code":500,"message":message,"status":"INTERNAL"}}))));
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
