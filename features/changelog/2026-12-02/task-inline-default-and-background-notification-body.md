# feat(session): `task` 默认前台内联（仅显式 `background: true` 分离）+ 后台完成通知正文只含结果文本

一句话：两处 harness 行为变更。(1) 后台子代理完成时注入父转录的合成 user 消息，模型可见正文
**仅为子代理结果文本**（经 `truncate_result` 按 `subagent_result_max_chars` 截断），不再包裹
`[background subagent finished]` / task_id / subagent_type / prompt 预览 / status / result 样板；
UI 展示头 `background subagent <id 前 8 位> finished`、`synthetic = true` 与
`Status("background subagent xxx finished")` 不变。(2) `task` 的 `background` 默认 false：调用
前台内联，由 harness 控制——批内并发执行，run 等本批全部 subagent 返回后才继续；只有显式
`background: true` 才分离；移除「批量 → 自动后台」路由（此前未设 `background` 且批内多于一个调用
即分离）。schema 描述与 core BASE_PROMPT 同步改写。

## 背景与决策

- 通知正文带提醒样板会让模型把结果当成 harness 指令而非普通 tool result，且每条结果都在转录里
  重复模板；改为与内联 `task` 的 tool result 同一文本，模型按普通结果处理。
- 路由交由 harness 统一控制：模型只在一个场景需要分离（长调查），此时显式传 `background: true`；
  批量调用不再隐式改变执行语义，避免「同一条调用因批次大小不同而有时内联有时分离」。
- `BackgroundDone` 的 `kind` / `prompt` 字段在通知改写后无消费者，随之删除。
- 未设 / `false` / `null` / 非 bool 一律视为内联；`background_requested(input)` 为纯函数。

## 行为与实现

- `crates/session/src/runner/bg_wait.rs` `notification()`：body = `truncate_result(&done.output.content,
  result_max_chars)`；删除 `PROMPT_PREVIEW_CHARS` 与样板拼接；`inject()` 的 `Status` 不变。
- `crates/session/src/runner/bg.rs`：`BackgroundDone { call_id, output }`。
- `crates/session/src/runner/execute.rs`：`background_requested(input: &Value) -> bool`（`unwrap_or(false)`）；
  `execute_call` / `execute_call_with_timeout` 去掉 `batch_len` 参数。
- `crates/session/src/runner/mod.rs`：批量 `FuturesUnordered` 调用不再计算 / 传递 `batch_len`。
- `crates/session/src/tools/task.rs`：`description_for` 前缀与 `background` 参数描述改为
  「默认 false 内联、true 分离」。
- `crates/core/src/agent/mod.rs` BASE_PROMPT：task 行改为内联默认 + 显式 opt-in 说明。
- `crates/session/src/runner/test_fixtures.rs`：`make_session` 标记 `mark_session_created()`
  （行已由 fixture 建好；并发落地的「全新会话免落库」逻辑据此才写，3 个既有 drain 用例恢复通过）。
- 测试装置：`tests/common/background.rs` 以 `synthetic && display 头` 识别通知
  （`is_notification_header`）；`tests/common/burst.rs` `notification_counts` 同口径；
  新增 `tests/common/serial_run.rs`（`session_for` / `run` / `assert_clean_finish`）供
  `serial_delivery.rs`（显式后台的逐轮投递）与 `task_inline_default.rs`（内联默认）共用，
  原 `serial_delivery.rs` 拆分后两文件均低于 400 行上限。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 通知正文 = 结果文本（成功 / 失败 verbatim、无样板；header / synthetic / id 唯一保留） | `notification_is_a_synthetic_user_message_with_header_and_result_body` / `notification_carries_a_failed_result_verbatim_without_boilerplate` | `crates/session/src/runner/bg_notification_tests.rs` |
| 通知正文按 `subagent_result_max_chars` 截断（0 = 直通，空结果 → 空正文） | `notification_caps_the_result_at_the_char_limit` | 同上 |
| 投递注入的消息正文即结果文本 | `bg_delivery_tests` 各例（`assert_eq!(text, "call-1 result")`） | `crates/session/src/runner/bg_delivery_tests.rs` |
| 路由真值表：未设 / false / null / 非 bool / 其他键 → 内联，仅显式 true 分离 | `background_requested_is_false_unless_explicitly_true` | `crates/session/src/runner/execute_tests.rs` |
| 分发的默认内联（未设 / false / 非 bool 三例） | `unset_task_call_stays_inline` / `explicit_background_false_stays_inline` / `non_bool_background_counts_as_unset_and_stays_inline` | 同上 |
| 三个 `task` 同批内联并发、整批等待、hub 无 pending | `batched_task_calls_run_inline_and_the_batch_is_awaited` | 同上 |
| 显式 true 分离并计入 pending | `explicit_background_true_detaches_the_call` | 同上 |
| run 级：未设 / 显式 false 的两 `task` 批次内联（无 ack、无通知、无等待、两终帧；共享 harness `tests/common/serial_run.rs`） | `batched_task_calls_stay_inline_by_default` / `batched_task_calls_with_explicit_false_stay_inline` | `crates/session/tests/task_inline_default.rs` |
| run 级：显式 `background: true` 的结果仍逐轮串行投递（回归，本次拆出独立文件） | `results_reporting_together_at_the_wait_are_answered_one_per_round` / `a_burst_landing_during_a_blocking_tool_call_is_delivered_one_per_round` | `crates/session/tests/serial_delivery.rs` |
| run 级：两 `task` 同批内联扇出（SubagentStart/End ×2，结果回收） | `concurrent_subagent_dispatch_in_one_turn` / `multi_subagent_no_deadlock` | `crates/session/tests/subagent.rs` |
| 混合批次（`task` + bash）硬取消仍良构（内联路径） | `hard_cancel_mixed_batch_records_non_task_result_then_continue_is_wellformed` | `crates/session/tests/hard_abort_mixed_batch.rs` |
| 端到端：通知消息 body == 子代理结果全文 | `background_subagent_delivery.rs` 用例 | `crates/session/tests/background_subagent_delivery.rs` |
| 端到端：取消路径注入的 notes 即 `cancelled` / `turn interrupted` / 子结果 | `background_subagent_cancel.rs` 三例 | `crates/session/tests/background_subagent_cancel.rs` |
| act 提示词写明内联默认 + 显式 opt-in，且不再含自动分离措辞 | `act_prompt_documents_the_inline_default_and_background_opt_in` | `crates/core/src/agent/tests/mod.rs` |

- 定向回归：`cargo test -p opencoder-session --lib` → 540 passed / 0 failed；
  `cargo test -p opencoder-session --no-fail-fast --test background_subagent_delivery --test
  background_subagent_cancel --test subagent --test hard_abort_mixed_batch --test hard_abort_subagent
  --test tools_contract --test subagent_toggle --test task_plan_build_strip --test drain_mode --test
  serial_delivery` → 1 / 3 / 9 / 2 / 2 / 18 / 4 / 4 / 7 / 4 passed，0 failed；
  `cargo test -p opencoder-core --lib` → 338 passed / 0 failed。
- Clippy：`cargo clippy -p opencoder-session -p opencoder-core --all-targets` → 零警告。
- 格式：本次改动的 hunk 经 rustfmt 核对无差异；`cargo fmt --all -- --check` 当前仍对并发改动
  （非本次范围）的若干文件报告 import 排序差异，未在本次范围内重排。
- 测试范围：session runner 后台投递 / `task` 路由 / 相关集成用例 + core 提示词；未运行全量测试。

## Related Docs

- [2026-12-01 background-subagent-delivery.md](../2026-12-01/background-subagent-delivery.md)（通道保序 / 空闲等待 / 出口取消；其「通知含样板」与「批量自动分离」描述已被本条取代）
- [2026-12-02 background-serial-one-per-round-and-result-truncation.md](background-serial-one-per-round-and-result-truncation.md)（逐轮投递 + 结果截断；路由仲裁结论与本条一致）
- [agents/runtime/session/index.md](../../../agents/runtime/session/index.md)
