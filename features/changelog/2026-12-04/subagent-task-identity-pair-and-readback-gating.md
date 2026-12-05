# fix(session/store/core): 子代理任务按身份对写入、回读指针门控、窗口与别名边界修正

一句话：子代理任务的落库 / 完成 / 取消 / 回读统一改为 `(parent_session_id, task_id)` 身份对
（另一会话复用同一 call id 不再被误写、也不可被探测）；`task_result` 的截断指针只在父工具集确实
放行该工具时附带（`command` agent 的 Allow 补齐 `task_result`，runner 以 `parent_readback` 门控）；
`task_result` 改为按键查行并拒绝 `limit < 1`；行窗口渲染在被跳过的超预算行恰为末行时仍给出
`[INCOMPLETE READ]` footer；别名去重退 call_id 尾段时改为正向尾段；跨会话回读测试改为真实隔离断言。

## 背景与决策

- **身份对（#12）**：`task_id` 是 provider 的 tool_call id，另一会话可能复用。此前
  `complete_subagent_task(task_id, …)` / `cancel_subagent_task(task_id)` 只按 id 写，`task_result`
  以「列出父会话全部任务再按 id 命中」读，二者身份口径不一致。现统一为身份对：
  - `Store` trait：`complete_subagent_task(&self, parent_session_id, task_id, result, ok)`、
    `cancel_subagent_task(&self, parent_session_id, task_id)`；新增带默认实现的
    `list_subagent_task_meta(parent)`（元数据列表，`result: None`）与
    `get_subagent_task_in_parent(parent, task_id)`；`get_subagent_task(task_id)` 保留为 id-first
    解析（`--session <task_id>` / 前端下钻，`ORDER BY seq DESC LIMIT 1` 多行时取最新）。
  - Turso 实现：`UPDATE … WHERE parent_session_id = ? AND task_id = ?`，缺失身份对报错而非静默 no-op；
    `SELECT … WHERE parent_session_id = ?1 AND task_id = ?2 LIMIT 1`；元数据列表 `SELECT … NULL` 不读结果列。
  - 调用方：`run_subagent_body` 四处写、`supervise`（`SuperviseCtx` 新增 `parent_id` 快照）、
    `force_cancel_subagent`（新增 `parent_id: &str`，后台 panic 路径的 `cleanup` 元组同步携带）、
    `resume.rs::ResumeRepairs::apply`（以被恢复会话 id 为父）、`resume_replay.rs`（以记录自带
    `parent_session_id`）。
- **回读门控（#11）**：`command` agent 的 `ToolFilter::Allow` 原为 `["bash","task"]`——能派发子代理却拿不到
  `task_result`，截断通知里的指针是死路。Allow 补齐 `task_result`；同时 runner 不再只看「是否落库」：
  `prepare_launch` 快照 `parent_readback = parent.agent.tools.allows("task_result")`，`run_subagent_body`
  仅在 `persisted && parent_readback` 时置 `TaskOutcome.persisted`（内联路径指针与后台 `bg_wait` 指针同源），
  否则退纯截断通知（结果行照常落库，回放 / UI 不受影响）。
- **`task_result` 查行与入参（#33）**：改为 `get_subagent_task_in_parent`（不再加载父会话全部结果文本）；
  `limit < 1` 为模型可见错误 `task_result: limit must be at least 1`（原先 0 给出空窗口，模型只会再问）；
  非整数仍退默认值（与 `read` 同款宽容）。`prepare_launch` 的别名去重改读 `list_subagent_task_meta`。
- **窗口末行跳过（#10）**：超预算行被跳过后 `actual_end == requested_end`，`token_capped` 为 false 且无
  footer——调用方把丢了行的窗口当完整读。现 `token_capped = actual_end < requested_end || skipped`
  （`WindowMeta` 字段 `first_line_oversized` 更名 `skipped`，仅本文件使用），末行情形 footer 改为
  「it was the last line, nothing follows to re-read」，限窗末行仍给出下一 offset。
- **别名尾段（#25）**：编号后缀耗尽后的 call_id 尾段原为反向字符；改为末 `TAIL_CHARS = 6` 个字符的正向
  尾段（`{base}-CDEFGH`，短 id 退整个 id）。
- **测试（#18）**：原「跨会话」用例只断言了本会话自己的副本（表面测试）。重写为
  `task_result_scopes_readback_to_parent_session`：同 id 两父各读各的；仅存在于他会话的已完成 / 运行中任务
  对本会话一律「no such task」（不泄露存在性与状态）；他会话经自身可读。

## 行为与实现

- `crates/store/src/store/contract/part_1.rs`：签名与文档（移除「task_id 由 `new_id()` 全局唯一」的失效前提）。
- `crates/store/src/turso_store/conversation/subagent_tasks.rs`：`complete` / `cancel` / `list` / `list_meta` /
  `get_in_parent` / `get_by_task_id` + 共享 `row_to_record`；`impl_methods/part_2.rs` 同步。
- `crates/core/src/agent/mod.rs`：`command` Allow `["bash","task","task_result"]`。
- `crates/session/src/runner/subagent.rs`：`SubagentLaunch.parent_readback`、身份对写入、指针门控；
  新测试文件 `subagent_launch_tests.rs`（`prepare_launch` 别名去重与门控快照）。
- `crates/session/src/runner/supervise.rs` / `execute.rs` / `resume.rs` / `resume_replay.rs`：调用点跟随签名。
- `crates/session/src/tools/task_result.rs` / `line_window.rs`、`runner/subagent_name.rs`：见上。
- 测试替身：session / store / todos / tui / web 共 26 个 `Store` 双（24 个转发器 + 2 个 `unimplemented!` 双）
  做了一行式机械改动以匹配新签名（无行为变化）。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 跨父同 task_id 的完成 / 取消互不干扰 | `cross_parent_same_task_id_is_isolated_on_complete_and_cancel` | `crates/store/src/turso_store/conversation/subagent_tasks.rs` |
| 缺失身份对报错且不写入 | `complete_and_cancel_on_a_missing_pair_error_and_write_nothing` | 同上 |
| 元数据列表不携带 result | `list_meta_never_carries_the_result_column` | 同上 |
| id-first 查询多行取最新 | `get_by_task_id_prefers_the_most_recent_row` | 同上 |
| 既有别名 / 终态保护 / 超时覆盖 / 唯一索引用例跟随新签名 | `create_get_roundtrips_the_alias` / `complete_does_not_overwrite_completed_terminal_state` / `complete_allows_cancelled_to_completed_resume_path` / `cancel_can_override_terminal_for_timeout_recovery` / `duplicate_task_id_in_one_parent_is_rejected` / `legacy_rows_keep_the_alias_null` | 同上 |
| 可派发 agent 必带回读工具、不可派发者不带 | `task_capable_agents_also_allow_the_result_readback` | `crates/core/src/agent/tests/mod.rs` |
| 超预算末行仍标记未读完 / 限窗末行给出续读 offset | `oversized_last_line_still_signals_incomplete_read` / `oversized_last_line_of_a_limited_window_names_the_resume_offset` | `crates/session/src/tools/line_window.rs` |
| 回读按父会话隔离（同 id 两父、他会话任务不可见） | `task_result_scopes_readback_to_parent_session` | `crates/session/src/tools/task_result_tests.rs` |
| 未知 id / `limit < 1` 报错 / 分页 / 运行中拒轮询等 | `unknown_task_id_reads_as_missing` / `limit_below_one_is_a_model_visible_error` / `pages_with_read_window_semantics` / `running_task_refuses_polling` | 同上 |
| 后缀耗尽退正向 call_id 尾段 | `exhausted_suffixes_fall_back_to_a_forward_call_id_tail` | `crates/session/src/runner/subagent_name.rs` |
| 启动别名按父会话已存别名去重 / 无 store 无名 / 门控快照随 Allow 列表 | `launch_alias_dedupes_against_the_parents_stored_tasks` / `launch_without_a_store_is_unnamed` / `parent_readback_follows_the_parents_tool_allow_list` | `crates/session/src/runner/subagent_launch_tests.rs` |
| 强制取消按身份对落库并清登记 | `force_cancel_marks_task_and_prunes_registries` | `crates/session/src/runner/execute_tests.rs` |
| 恢复时取消 / 回放完成按身份对写入 | `resume_replay` / `resume_reconcile` / `resume_cancelled_pending` / `resume_deferred_repairs` / `resume_deferred_first_turn` 集成测试目标 | `crates/session/tests/` |
| v42 → v43 迁移与唯一索引（回归） | `store_migrations` 测试目标 | `crates/store/tests/store_migrations/` |
| tui / web 调用点跟随签名 | `subagent_replay` / `queue_admit_offloop`、`subagent_list_api` / `store_error_surfacing` / `bugfix_contracts`、todos `drive_degrade` / `interrupt_retry` | `crates/tui/tests/`、`crates/web/tests/`、`crates/todos/tests/` |

- 定向回归：`cargo test -p opencoder-session --lib -- line_window task_result subagent_name launch_tests`
  → 24 passed；`--lib -- force_cancel` → 1 passed；`--lib -- bash_guard registry latent llm_call tools::tests`
  → 94 passed；`cargo test -p opencoder-store --lib -- subagent_tasks` → 10 passed；
  `cargo test -p opencoder-store --test store_migrations` → 16 passed；
  `cargo test -p opencoder-core --lib -- agent::` → 42 passed；session 集成测试
  `resume_replay` / `resume_reconcile` / `resume_cancelled_pending` / `resume_deferred_repairs` /
  `resume_deferred_first_turn` / `subagent_failure_truncation` → 8 / 6 / 2 / 3 / 3 / 1 passed；
  web `subagent_list_api` / `store_error_surfacing` / `bugfix_contracts` → 4 / 4 / 2 passed；
  todos `drive_degrade` / `interrupt_retry` → 1 / 2 passed；tui `subagent_replay` / `queue_admit_offloop`
  → 4 / 3 passed；均 0 failed。
- Clippy：`cargo clippy -p opencoder-session -p opencoder-store -p opencoder-core --all-targets -- -D warnings`
  → 零警告。rustfmt：本次触及文件 `rustfmt --check` 通过（未触及的并行改动文件与 HEAD 既有格式差异不在范围内）。
- 测试范围：本次修改及其直接影响的链路；未运行全量测试。
