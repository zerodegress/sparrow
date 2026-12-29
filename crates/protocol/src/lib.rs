//! Canonical IR and bidirectional (streaming) codecs for OpenAI Chat Completions,
//! OpenAI Responses, Anthropic Messages and Google Gemini.

pub mod accumulate;
pub mod anthropic;
pub mod gemini;
pub mod ir;
pub mod openai_chat;
pub mod openai_responses;
pub mod sse;
mod util;

pub use accumulate::{Accumulator, response_to_events};
pub use ir::*;
pub use sse::{SseEvent, SseFrame, SseParser};
pub use util::gen_id;

use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("invalid payload: {0}")]
    Invalid(String),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, ProtocolError>;

/// Stateful upstream SSE → canonical events.
pub trait StreamDecoder: Send {
    fn feed(&mut self, ev: &SseEvent) -> Result<Vec<StreamEvent>>;
    /// Called at end of stream; emits any pending terminal events (idempotent).
    fn finish(&mut self) -> Vec<StreamEvent>;
}

/// Stateful canonical events → downstream SSE frames.
pub trait StreamEncoder: Send {
    fn encode(&mut self, ev: &StreamEvent) -> Vec<SseFrame>;
    /// Called at end of stream; closes the protocol stream if not already (idempotent).
    fn finish(&mut self) -> Vec<SseFrame>;
}

pub fn decode_request(p: Protocol, v: Value) -> Result<CanonicalRequest> {
    match p {
        Protocol::OpenaiChat => openai_chat::decode_request(v),
        Protocol::OpenaiResponses => openai_responses::decode_request(v),
        Protocol::Anthropic => anthropic::decode_request(v),
        Protocol::Gemini => gemini::decode_request(v),
    }
}

pub fn encode_request(p: Protocol, r: &CanonicalRequest) -> Value {
    match p {
        Protocol::OpenaiChat => openai_chat::encode_request(r),
        Protocol::OpenaiResponses => openai_responses::encode_request(r),
        Protocol::Anthropic => anthropic::encode_request(r),
        Protocol::Gemini => gemini::encode_request(r),
    }
}

pub fn decode_response(p: Protocol, v: Value) -> Result<CanonicalResponse> {
    match p {
        Protocol::OpenaiChat => openai_chat::decode_response(v),
        Protocol::OpenaiResponses => openai_responses::decode_response(v),
        Protocol::Anthropic => anthropic::decode_response(v),
        Protocol::Gemini => gemini::decode_response(v),
    }
}

pub fn encode_response(p: Protocol, r: &CanonicalResponse) -> Value {
    match p {
        Protocol::OpenaiChat => openai_chat::encode_response(r),
        Protocol::OpenaiResponses => openai_responses::encode_response(r),
        Protocol::Anthropic => anthropic::encode_response(r),
        Protocol::Gemini => gemini::encode_response(r),
    }
}

pub fn stream_decoder(p: Protocol) -> Box<dyn StreamDecoder> {
    match p {
        Protocol::OpenaiChat => Box::<openai_chat::Decoder>::default(),
        Protocol::OpenaiResponses => Box::<openai_responses::Decoder>::default(),
        Protocol::Anthropic => Box::<anthropic::Decoder>::default(),
        Protocol::Gemini => Box::<gemini::Decoder>::default(),
    }
}

pub fn stream_encoder(p: Protocol, model: &str) -> Box<dyn StreamEncoder> {
    match p {
        Protocol::OpenaiChat => Box::new(openai_chat::Encoder::new(model)),
        Protocol::OpenaiResponses => Box::new(openai_responses::Encoder::new(model)),
        Protocol::Anthropic => Box::new(anthropic::Encoder::new(model)),
        Protocol::Gemini => Box::new(gemini::Encoder::new(model)),
    }
}

/// Build a protocol-native error body.
pub fn error_body(p: Protocol, status: u16, message: &str) -> Value {
    use serde_json::json;
    match p {
        Protocol::Anthropic => json!({"type":"error","error":{"type":"api_error","message":message}}),
        Protocol::Gemini => json!({"error":{"code":status,"message":message,"status":"UNAVAILABLE"}}),
        _ => json!({"error":{"message":message,"type":"gateway_error","code":status}}),
    }
}
