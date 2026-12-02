# 后台子代理结果逐轮串行投递 + 结果截断（`subagent_result_max_chars`）

一句话：显式 `background: true` 的分离子代理其结果投递改为每轮至多一条——多个子代理同一空闲边界
同时就绪时，多余结果停靠 hub stash（`stash_done`/`pop_stashed`），父请求按轮逐条携带（一次注入后
`bg_hold_deliver` 跳过下一条请求前的预投递，下一轮再取下一条）；注入的 user 通知正文经
`truncate_result` 按 `subagent_result_max_chars`（默认 32_000 字符，0＝不截断）截断；前台内联
子代理的 tool result 同规则截断。既有的「单一有界通道保序、run 空闲等待全部投递、出口取消后台」
契约（2026-12-01 background-subagent-delivery）不变。

## 背景与决策

- 用户决策：多条结果同轮塞进一个父请求会挤占上下文并打乱模型注意力；改为每轮一条，
  每条独立过压缩评估，父模型按轮消化。
- 截断默认 32_000 字符、0＝关闭：通知正文只保留结果文本（本就不带样板 / task_id / prompt），
  超限保留前缀并追加一行 `[truncated: first N of M chars]`（字符边界安全，不劈多字节）。
- 路由语义仲裁（并发写入方冲突）：本变更最初包含「批内 `task` 未设 `background` 时自动后台」
  （`background_requested(input, batch_len)`，unset → `batch_len > 1` 即分离）。实现与定向测试
  （unset 批量 → 自动分离、`[0,0,1,2]` 逐轮节奏）均已验证；随后同一工作区内另一并发写入方于
  23:28–23:36 对 `execute.rs`/`runner/mod.rs`/`tools/task.rs`/BASE_PROMPT/`execute_tests.rs` 做
  了系统性回改，落定为**内联默认**（仅显式 `background: true` 分离，未设 / false / 非 bool 一律
  前台内联、run 等本批全部返回），并同步改写了 `serial_delivery.rs` 的对应用例与文档。
  最终以并发方语义为准（避免双写互踩）：自动批量分离不落地——23:51–23:56 的第三次恢复亦于
  23:56–00:06 被并发方再次回改（含 `task_inline_default.rs` 重写）；收敛时清掉路由测试里残留的
  旧 5 参调用后，树重新编译并通过定向测试。`task_inline_default.rs` 现以
  `batched_task_calls_stay_inline_by_default` / `batched_task_calls_with_explicit_false_stay_inline`
  钉住内联路由，`serial_delivery.rs` 以 `results_reporting_together_at_the_wait_are_answered_one_per_round`
  钉住显式后台的逐轮投递。2026-12-03 收尾裁决：内联默认即最终语义，自动批量分离不再采纳；
  后续如需改变路由默认，须以新的明确用户决策开启。
- 可选项未采纳：`runner/subagent.rs` 落库处把 `failed`→`cancelled` 的一行归并（brief 可选项）
  刻意不做——steer 语义里 `failed` 与 `cancelled` 对恢复/评估分支不同，合并有语义漂移风险。

## 行为与实现

- `runner/bg.rs`：`BackgroundHub` 增加 stash（`stash_done` / `pop_stashed`，FIFO、保持
  `pending_count` 语义）；`begin_run` 与 `cancel_pending` 清空 stash（新 run 不吃上一轮残留，
  取消不漏停泊结果）；新 `truncate_result(text, limit)`（字符边界、0 直通）。
- `runner/bg_wait.rs`：`deliver_pending` 每轮至多注入 1 条——先取 stash，通道里多余的
  `Incoming::Done` 停靠 stash（不 `mark_delivered`，注入后才标记）；注入一条后本轮返回。
  `notification(done, result_max_chars)` 正文经 `truncate_result`。
- `runner/mod.rs`：`bg_hold_deliver` 标志——`wait` 注入一条返回 `Proceed` 后，下一次请求构建前
  的预投递跳过一次（该结果本轮已投，避免同轮双条）；跳过消费后复位。
- `runner/subagent.rs`：前台内联路径的 tool result 输出同走 `truncate_result`（配置上限一致）。
- `core/config.rs` + `config/merge.rs`：新 `subagent_result_max_chars`（默认 32_000，0＝关闭，
  merge 支持 env/文件覆盖）；`tools/task.rs` 与 agent prompt 的参数文档同步（见 23:36 后
  workspace 现状：内联默认措辞）。

## 测试映射

| 行为 | 测试 | 文件 |
|---|---|---|
| 显式后台两子代理同窗就绪 → 父请求逐轮各带一条（round2 一条、round3 两条齐全） | `results_reporting_together_at_the_wait_are_answered_one_per_round` | `crates/session/tests/serial_delivery.rs` |
| 未设 / 显式 false 批量内联（并发方回改后的路由回归） | `batched_task_calls_stay_inline_by_default` / `batched_task_calls_with_explicit_false_stay_inline` | `crates/session/tests/task_inline_default.rs` |
| stash FIFO 停泊、pending 计数保持 | `stash_is_fifo_and_keeps_its_results_pending` | `crates/session/src/runner/bg_tests.rs` |
| 截断字符边界 + 提示尾行；0＝直通 | `truncate_result_caps_on_char_boundaries_with_a_notice` | 同上 |
| 通知正文截断到上限 | `notification_caps_the_result_at_the_char_limit` | `crates/session/src/runner/bg_notification_tests.rs` |
| 通知只含结果文本（成功/失败 verbatim、无样板） | `notification_is_a_synthetic_user_message_with_header_and_result_body` / `notification_carries_a_failed_result_verbatim_without_boilerplate` | 同上 |
| 通道满 Shed/Done 标记、合成终帧（既有，回归） | `bg_sink_tests` 各例 | `crates/session/src/runner/bg_sink_tests.rs` |
| 取消路径（后台等待中被取消仍良构） | `bg_wait_cancel_tests` 各例 | `crates/session/src/runner/bg_wait_cancel_tests.rs` |

回归证据：`cargo test -p opencoder-session --lib runner::bg` → 35 passed / 0 failed；
`cargo test -p opencoder-session --test serial_delivery --test background_subagent_delivery
--test background_subagent_cancel` → 4/1/3 passed, 0 failed；`cargo test -p opencoder-session
--test task_inline_default --test serial_delivery` → 2/2 passed, 0 failed（仲裁收敛后复跑）；
`cargo test -p opencoder-session --lib`（全 lib 并行）→ 540 passed / 0 failed（收敛后复跑）。

- Clippy：`cargo clippy -p opencoder-session -p opencoder-core --all-targets` → 零警告。
- 测试范围：session/core 定向 + lib 全量；未运行全量 workspace 测试。
- 新增测试文件均在 400 行限内。

## Related Docs

- [2026-12-01 background-subagent-delivery.md](../2026-12-01/background-subagent-delivery.md)（通道保序 / 空闲等待 / 出口取消，本步在其上加逐轮与截断）
- [agents/runtime/session/index.md](../../../agents/runtime/session/index.md)（bg_wait 契约已同步为逐轮 + 截断 + 内联默认路由）
