use serde_json::{Value, json};
use sparrow_protocol::*;

const ALL: [Protocol; 4] = [Protocol::OpenaiChat, Protocol::OpenaiResponses, Protocol::Anthropic, Protocol::Gemini];

/// Replace generated / time-dependent values so snapshots are stable.
fn scrub(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, val) in m.iter_mut() {
                if matches!(k.as_str(), "id" | "item_id" | "created" | "created_at" | "responseId") && !val.is_null() {
                    let keep = val.as_str().map(|s| s.starts_with("call_") || s.starts_with("toolu_")).unwrap_or(false);
                    if !keep {
                        *val = json!("[scrubbed]");
                    }
                } else {
                    scrub(val);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(scrub),
        _ => {}
    }
}

fn frames_to_json(frames: &[SseFrame]) -> Value {
    Value::Array(
        frames
            .iter()
            .map(|f| {
                let mut data = serde_json::from_str::<Value>(&f.data).unwrap_or_else(|_| json!(f.data));
                scrub(&mut data);
                json!({"event": f.event, "data": data})
            })
            .collect(),
    )
}

fn anthropic_req() -> Value {
    json!({
        "model": "claude-sonnet-4-5",
        "max_tokens": 1024,
        "system": [{"type":"text","text":"You are terse.","cache_control":{"type":"ephemeral"}}],
        "thinking": {"type":"enabled","budget_tokens": 2048},
        "tools": [{"name":"get_weather","description":"Get weather","input_schema":{"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}}],
        "messages": [
            {"role":"user","content":"Weather in Paris?"},
            {"role":"assistant","content":[
                {"type":"thinking","thinking":"Need the tool.","signature":"sig-abc"},
                {"type":"tool_use","id":"toolu_1","name":"get_weather","input":{"city":"Paris"}}
            ]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"18C sunny"}]}
        ],
        "metadata": {"user_id":"u1"}
    })
}

fn chat_req() -> Value {
    json!({
        "model": "gpt-4.1",
        "messages": [
            {"role":"system","content":"Be helpful."},
            {"role":"user","content":[{"type":"text","text":"What's this?"},{"type":"image_url","image_url":{"url":"data:image/png;base64,AAAA"}}]},
            {"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{\"q\":\"x\"}"}}]},
            {"role":"tool","tool_call_id":"call_1","content":"result"}
        ],
        "tools":[{"type":"function","function":{"name":"lookup","parameters":{"type":"object","properties":{"q":{"type":"string"}},"$schema":"http://json-schema.org/draft-07/schema#"}}}],
        "tool_choice":"auto",
        "reasoning_effort":"high",
        "max_completion_tokens": 500,
        "stream": true
    })
}

fn responses_req() -> Value {
    json!({
        "model": "gpt-5",
        "instructions": "Be brief.",
        "input": [
            {"role":"user","content":[{"type":"input_text","text":"hi"}]},
            {"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"thinking..."}],"encrypted_content":"enc-xyz"},
            {"type":"function_call","call_id":"call_9","name":"shell","arguments":"{\"cmd\":\"ls\"}"},
            {"type":"function_call_output","call_id":"call_9","output":"a.txt"}
        ],
        "tools":[{"type":"function","name":"shell","parameters":{"type":"object","properties":{"cmd":{"type":"string"}}}}],
        "reasoning": {"effort":"low"},
        "max_output_tokens": 256
    })
}

fn gemini_req() -> Value {
    json!({
        "systemInstruction": {"parts":[{"text":"Answer in French."}]},
        "contents": [
            {"role":"user","parts":[{"text":"Weather?"}]},
            {"role":"model","parts":[{"functionCall":{"name":"get_weather","args":{"city":"Lyon"}},"thoughtSignature":"gsig-1"}]},
            {"role":"user","parts":[{"functionResponse":{"name":"get_weather","response":{"output":"rain"}}}]}
        ],
        "tools":[{"functionDeclarations":[{"name":"get_weather","parameters":{"type":"object","properties":{"city":{"type":"string"}}}}]}],
        "generationConfig": {"maxOutputTokens": 300, "thinkingConfig": {"thinkingBudget": 1024, "includeThoughts": true}}
    })
}

#[test]
fn request_conversion_matrix() {
    let inputs = [
        (Protocol::Anthropic, anthropic_req()),
        (Protocol::OpenaiChat, chat_req()),
        (Protocol::OpenaiResponses, responses_req()),
        (Protocol::Gemini, gemini_req()),
    ];
    for (src, body) in inputs {
        let ir = decode_request(src, body).expect("decode");
        insta::assert_json_snapshot!(format!("req_{}_ir", src.as_str()), ir);
        for dst in ALL {
            let out = encode_request(dst, &ir);
            insta::assert_json_snapshot!(format!("req_{}_to_{}", src.as_str(), dst.as_str()), out);
        }
    }
}

#[test]
fn request_roundtrip_same_protocol_preserves_ir() {
    let inputs = [
        (Protocol::Anthropic, anthropic_req()),
        (Protocol::OpenaiChat, chat_req()),
        (Protocol::OpenaiResponses, responses_req()),
        (Protocol::Gemini, gemini_req()),
    ];
    for (p, body) in inputs {
        let mut ir = decode_request(p, body).expect("decode");
        ir.extra.clear();
        let mut again = decode_request(p, encode_request(p, &ir)).expect("decode2");
        again.extra.clear();
        // stream options / defaults may be filled in; compare messages + tools
        assert_eq!(ir.messages, again.messages, "{p:?}");
        assert_eq!(ir.tools.len(), again.tools.len(), "{p:?}");
    }
}

fn sse(events: &[(&str, Value)]) -> Vec<SseEvent> {
    events
        .iter()
        .map(|(e, d)| SseEvent { event: if e.is_empty() { None } else { Some(e.to_string()) }, data: d.to_string() })
        .collect()
}

fn anthropic_stream() -> Vec<SseEvent> {
    sse(&[
        ("message_start", json!({"type":"message_start","message":{"id":"msg_1","model":"claude-x","usage":{"input_tokens":10,"cache_read_input_tokens":5,"output_tokens":1}}})),
        ("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}})),
        ("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Let me think"}})),
        ("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"SIG=="}})),
        ("content_block_stop", json!({"type":"content_block_stop","index":0})),
        ("content_block_start", json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}})),
        ("content_block_delta", json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Calling."}})),
        ("content_block_stop", json!({"type":"content_block_stop","index":1})),
        ("content_block_start", json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_9","name":"get_weather","input":{}}})),
        ("content_block_delta", json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}})),
        ("content_block_delta", json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"Paris\"}"}})),
        ("content_block_stop", json!({"type":"content_block_stop","index":2})),
        ("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":42}})),
        ("message_stop", json!({"type":"message_stop"})),
    ])
}

fn chat_stream() -> Vec<SseEvent> {
    let c = |delta: Value, fin: Value| json!({"id":"chatcmpl-1","model":"gpt-x","choices":[{"index":0,"delta":delta,"finish_reason":fin}]});
    sse(&[
        ("", c(json!({"role":"assistant","reasoning_content":"hmm"}), Value::Null)),
        ("", c(json!({"content":"Hello"}), Value::Null)),
        ("", c(json!({"content":" world"}), Value::Null)),
        ("", c(json!({"tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"f","arguments":""}}]}), Value::Null)),
        ("", c(json!({"tool_calls":[{"index":0,"function":{"arguments":"{\"x\":1}"}}]}), Value::Null)),
        ("", c(json!({}), json!("tool_calls"))),
        ("", json!({"id":"chatcmpl-1","model":"gpt-x","choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3,"prompt_tokens_details":{"cached_tokens":2}}})),
    ])
    .into_iter()
    .chain([SseEvent { event: None, data: "[DONE]".into() }])
    .collect()
}

fn responses_stream() -> Vec<SseEvent> {
    sse(&[
        ("response.created", json!({"type":"response.created","response":{"id":"resp_1","model":"gpt-5"}})),
        ("response.output_item.added", json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"rs_1"}})),
        ("response.reasoning_summary_text.delta", json!({"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"plan"})),
        ("response.output_item.done", json!({"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","id":"rs_1","encrypted_content":"ENC"}})),
        ("response.output_item.added", json!({"type":"response.output_item.added","output_index":1,"item":{"type":"message","id":"msg_1"}})),
        ("response.output_text.delta", json!({"type":"response.output_text.delta","output_index":1,"delta":"Hi!"})),
        ("response.output_item.done", json!({"type":"response.output_item.done","output_index":1,"item":{"type":"message"}})),
        ("response.completed", json!({"type":"response.completed","response":{"id":"resp_1","model":"gpt-5","output":[],"usage":{"input_tokens":4,"output_tokens":6,"output_tokens_details":{"reasoning_tokens":2}}}})),
    ])
}

fn gemini_stream() -> Vec<SseEvent> {
    sse(&[
        ("", json!({"candidates":[{"content":{"role":"model","parts":[{"text":"thinking hard","thought":true}]}}],"modelVersion":"gemini-x","responseId":"r1"})),
        ("", json!({"candidates":[{"content":{"role":"model","parts":[{"text":"Sure."}]}}]})),
        ("", json!({"candidates":[{"content":{"role":"model","parts":[{"functionCall":{"name":"get_weather","args":{"city":"Rome"}},"thoughtSignature":"GSIG"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":12,"candidatesTokenCount":8,"thoughtsTokenCount":4}})),
    ])
}

fn decode_all(p: Protocol, evs: &[SseEvent]) -> Vec<StreamEvent> {
    let mut d = stream_decoder(p);
    let mut out = Vec::new();
    for e in evs {
        out.extend(d.feed(e).expect("feed"));
    }
    out.extend(d.finish());
    out
}

#[test]
fn stream_conversion_matrix() {
    let inputs = [
        (Protocol::Anthropic, anthropic_stream()),
        (Protocol::OpenaiChat, chat_stream()),
        (Protocol::OpenaiResponses, responses_stream()),
        (Protocol::Gemini, gemini_stream()),
    ];
    for (src, evs) in inputs {
        let events = decode_all(src, &evs);
        insta::assert_json_snapshot!(format!("stream_{}_events", src.as_str()), events);
        let mut acc = Accumulator::new();
        events.iter().for_each(|e| acc.push(e));
        let resp = acc.finish();
        for dst in ALL {
            let mut enc = stream_encoder(dst, "client-model");
            let mut frames = Vec::new();
            for e in &events {
                frames.extend(enc.encode(e));
            }
            frames.extend(enc.finish());
            insta::assert_json_snapshot!(format!("stream_{}_to_{}", src.as_str(), dst.as_str()), frames_to_json(&frames));
            // Encoded stream must decode back into the same content.
            let mut parser = SseParser::new();
            let bytes: Vec<u8> = frames.iter().flat_map(|f| f.to_bytes().to_vec()).collect();
            let mut parsed = parser.feed(&bytes);
            parsed.extend(parser.finish());
            let mut acc2 = Accumulator::new();
            decode_all(dst, &parsed).iter().for_each(|e| acc2.push(e));
            let back = acc2.finish();
            let texts = |r: &CanonicalResponse| {
                r.content.iter().filter_map(|p| if let Part::Text { text, .. } = p { Some(text.clone()) } else { None }).collect::<String>()
            };
            let calls = |r: &CanonicalResponse| {
                r.content
                    .iter()
                    .filter_map(|p| if let Part::ToolCall { name, arguments, .. } = p { Some((name.clone(), arguments.replace(' ', ""))) } else { None })
                    .collect::<Vec<_>>()
            };
            assert_eq!(texts(&resp), texts(&back), "{src:?} -> {dst:?}");
            assert_eq!(calls(&resp), calls(&back), "{src:?} -> {dst:?}");
            assert_eq!(resp.stop_reason, back.stop_reason, "{src:?} -> {dst:?}");
        }
    }
}

#[test]
fn response_conversion_matrix() {
    let resp = CanonicalResponse {
        id: "x".into(),
        model: "m".into(),
        content: vec![
            Part::Thinking { text: "why".into(), signature: Some("S".into()) },
            Part::text("answer"),
            Part::ToolCall { id: "call_1".into(), name: "t".into(), arguments: "{\"a\":1}".into(), signature: None },
        ],
        stop_reason: StopReason::ToolUse,
        usage: Usage { input_tokens: 100, output_tokens: 20, cache_read_tokens: 40, cache_creation_tokens: 10, reasoning_tokens: 5 },
    };
    for p in ALL {
        let mut v = encode_response(p, &resp);
        let back = decode_response(p, v.clone()).expect("decode");
        assert_eq!(back.stop_reason, StopReason::ToolUse, "{p:?}");
        assert_eq!(back.usage.input_tokens, 100, "{p:?}");
        scrub(&mut v);
        insta::assert_json_snapshot!(format!("resp_{}", p.as_str()), v);
    }
}
