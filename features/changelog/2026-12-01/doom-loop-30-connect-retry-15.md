# feat(session,llm): doom-loop 阈值 20→30，pre-stream 请求重试 10→15（上限不变）

一句话：放宽两条「重复熔断」默认值——session doom-loop 守卫（报错文案
`doom-loop: same tool repeated 20x` → `30x`）与 LLM 客户端 pre-stream 请求重试预算
（`MAX_ATTEMPTS` 10 → 15）；所有上限不变：单次等待仍封顶 `BACKOFF_MAX_MS`（5 min）、
`Retry-After` 仍封顶 300 s、退避基数仍 500 ms、中流重试仍 3 次。

## 背景

1. **doom-loop 守卫**（`runner/event.rs::DOOM_THRESHOLD`）：连续同名同参 tool 调用达到
   阈值即终止 turn，防止模型空转。合法长任务（轮询、分批处理）在同签名调用上仍可能
   超过 20 次，20 的余量不足。
2. **pre-stream 重试预算**（`llm/src/retry.rs::MAX_ATTEMPTS`）：连接 / HTTP 状态码的
   请求级重试共 10 次；限流窗口较长的端点上 10 次在首个 5 min 封顶等待出现前就耗尽
   （其中实际发生的 9 次退避合计约 4.3 min），提升到 15 次让第 11-14 次退避各落
   5 min 封顶（总等待约 28.5 min），覆盖约 28 min 的限流窗口。

## 变更

| 常量 | 文件 | 旧值 | 新值 |
|---|---|---|---|
| `DOOM_THRESHOLD` | `crates/session/src/runner/event.rs` | `20` | `30` |
| `MAX_ATTEMPTS` | `crates/llm/src/retry.rs` | `10` | `15` |

- 守卫逻辑与退避曲线零结构变化：doom-loop 仍在达阈值 turn 执行工具前熔断；退避仍
  0.5 s 起逐次倍增，第 11-15 次的计算值（≥512 s）被既有 `BACKOFF_MAX_MS` 封顶为 5 min。
- 不变的上限：`BACKOFF_MAX_MS = 300_000`、`RETRY_AFTER_MAX_SECS = 300`、
  `BASE_BACKOFF_MS = 500`、`MAX_STREAM_ATTEMPTS = 3`。
- `runner/mod.rs` 的报错文案使用 `{DOOM_THRESHOLD}` 插值，无需改动即输出 `30x`。
- `doom_clear_on_cancel.rs` 差分测试的 `K_PRE`/`M_POST` 随阈值调整为 `20/20`
  （保持 `K_PRE < 30`、`M_POST < 30`、`K_PRE + M_POST > 30`，无修复路径仍会在
  cancel 后第 10 个 turn 误触）。
- 文档同步：README ×2 数值随改，并顺手修正两处既有措辞偏差（「打破连续空 turn」
  →「熔断连续相同的工具调用」，与守卫的 `name:input` 同签名语义一致）；
  `scripts/smoke_nodes.sh` 与 `tests/nodes_smoke_proc.rs` 的陈旧注释同步
  （`MAX_ATTEMPTS = 10, ~4.3 min` → `15, ~28.5 min`，注明该预算已远超脚本轮询窗口、
  需注入 LLM 桩），脚本行为不变（smoke 注入桩，注释改动不影响其运行路径）。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 连续 30 次同签名调用熔断，报错 `doom-loop: same tool repeated 30x`，不产出 `Done` | `doom_loop_trips_on_30_identical_tool_calls` | `crates/session/tests/doom_loop_guard.rs`（新增，integration） |
| 29 次（阈值内）不熔断并正常 `Done` | `below_threshold_identical_tool_calls_do_not_trip` | `crates/session/tests/doom_loop_guard.rs`（integration） |
| cancel 清空 doom 签名，阈值 30 下无修复路径仍会误触（差分有效性） | `turn_cancel_clears_doom_signatures` | `crates/session/tests/doom_clear_on_cancel.rs`（integration） |
| tool-failure 守卫（独立阈值 20）不受本次改动影响 | `threshold_stops_after_max_consecutive_failures` 等 4 例 | `crates/session/tests/tool_failure_guard.rs`（integration） |
| 退避 1-10 次倍增、11-15 次封顶，`MAX_ATTEMPTS = 15` 钉死 | `backoff_millis_doubles_each_attempt` | `crates/llm/src/retry.rs`（unit） |
| 单次等待 ≤5 min 上限不变（含预算内封顶区间） | `backoff_is_capped_at_five_minutes` | `crates/llm/src/retry.rs`（unit） |
| pre-stream 重试（`Retry-After` 生效 / 消费者断开即停） | `retry_after_header_delays_retry_then_completes`、`consumer_drop_stops_connect_loop` | `crates/llm/tests/connect_retry.rs`（integration） |

新守卫测试显式钉死阈值 `30`（本地常量）：`DOOM_THRESHOLD` 是 `pub(super)`，integration
测试不可达，该文件即为配置值的可执行记录。

## 验证

- `cargo test -p opencoder-session --test doom_loop_guard` → 2 passed / 0 failed。
- `cargo test -p opencoder-session --test doom_clear_on_cancel` → 1 passed / 0 failed。
- `cargo test -p opencoder-session --test tool_failure_guard` → 4 passed / 0 failed。
- `cargo test -p opencoder-llm --lib retry` → 15 passed / 0 failed。
- `cargo test -p opencoder-llm --test connect_retry` → 2 passed / 0 failed。
- `cargo clippy -p opencoder-session --all-targets -- -D warnings`、
  `cargo clippy -p opencoder-llm --all-targets -- -D warnings` → 均零警告。
- 测试范围：两处常量及其直接影响链路（doom 守卫、cancel 清空、tool-failure 守卫隔离、
  retry 策略与连接重试）；未运行全量测试。文档改动（README ×2、`agents/foundation/llm`、
  `repo-memory.md`）仅核对数值与链接。
