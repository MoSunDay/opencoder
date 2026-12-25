pub mod client;
pub mod embed;
pub mod event;
mod http_date;
pub mod message;
pub mod mock;
pub mod request;
pub mod responses;
pub mod retry;
mod sanitize;
pub mod schema;
pub mod sse;
pub mod stream;
pub mod tokens;
pub mod tool_call;

pub use client::{build_header_map, ChatClient};
pub use embed::{build_embed_body, parse_embeddings_response};
pub use event::{LlmEvent, Usage};
pub use message::{lower_messages, OpenAIMessage};
pub use mock::{MockChatClient, MOCK_EMBED_DIM};
pub use request::{ChatRequest, RequestPurpose};
pub use stream::ChatStream;
pub use tokens::{
    estimate, estimate_from_chars, estimate_messages, estimate_messages_for_display,
    estimate_transcript,
};
pub use tool_call::CompletedToolCall;

pub use opencoder_core::Message;
