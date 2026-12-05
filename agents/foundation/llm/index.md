Commit: 0abfe0c77

# llm 模块

OpenAI 兼容流式模型客户端。细节以代码为准。
接缝：`Arc<dyn ChatStream>`，session/tui/web 经此消费模型。

## 索引
- [src/client.rs](../../../crates/llm/src/client.rs) — OpenAI 兼容流式请求（`ChatClient`）；
  [src/client/](../../../crates/llm/src/client) 流路内部件：`transport.rs`（`connect_with_retry` 预流式
  重试）、`chat_stream.rs` / `responses_stream.rs`（中流重试循环）、`chat_events.rs`、`usage.rs`
- [src/request.rs](../../../crates/llm/src/request.rs)（`ChatRequest`、`RequestPurpose`）、
  [src/event.rs](../../../crates/llm/src/event.rs)（`Usage`、`LlmEvent`）、
  [src/tool_call.rs](../../../crates/llm/src/tool_call.rs)（`PartialTool`、`CompletedToolCall`、`ToolAccumulator`）、
  [src/message.rs](../../../crates/llm/src/message.rs)（`lower_messages`）、
  [src/schema.rs](../../../crates/llm/src/schema.rs)（`sanitize_tool_schema`）、
  [src/http_date.rs](../../../crates/llm/src/http_date.rs)（`Retry-After` HTTP-date 解析）
- [src/stream.rs](../../../crates/llm/src/stream.rs) — `ChatStream` trait
- [src/sse.rs](../../../crates/llm/src/sse.rs) — SSE 解码器：pending 缓冲 64MiB 硬上限（无终止符字节流超限即 `SseOverflow` 终止流，chat 与 responses 两条流路均生效），防上游灌爆内存
- [src/mock.rs](../../../crates/llm/src/mock.rs) — `MockChatClient`（测试）
- [src/tokens.rs](../../../crates/llm/src/tokens.rs) — token 估算
- [src/responses/](../../../crates/llm/src/responses/mod.rs) — Responses 协议请求与解码
- [src/retry.rs](../../../crates/llm/src/retry.rs) — 流式重试策略（纯函数）：pre-stream 15 次预算（0.5 s 起指数退避，第 11 次起单次等待封顶 5 min），中流 3 次；`Retry-After` ≤300 s 并与退避取 max
- [src/sanitize.rs](../../../crates/llm/src/sanitize.rs) — 请求体工具配对兜底（crate 私有纯函数）
- [src/embed.rs](../../../crates/llm/src/embed.rs) — `/embeddings` 与 `ChatStream::embed`
