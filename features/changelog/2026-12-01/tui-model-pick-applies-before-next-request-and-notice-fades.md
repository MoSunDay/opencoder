# TUI / Session：运行中 `/model` pick 在工具阶段入队不再晚一轮生效（第二个 drain 点）；"the next request uses it" 提示改为瞬态 UI、回执即消失

一句话：runner 的 `apply_queued_model_switches` 从一处 drain 点扩为**两处**——`run_one_llm_call` 返回处
（既有）与 `run_loop` 循环顶部、工具执行 / idle drain 之后、下一请求构建之前（新增）——工具阶段入队的
pick / `/config` 保存不再多等一整次请求，"下一次请求生效"的承诺在所有入队时刻都成立；TUI 把运行中
`/model` pick 与 `/config` Save 的 "the next request uses it" 提示从**永久转录标记**改为 `ChatView` 上的
**瞬态提示**（`pending_notice_lines` / `pending_config_notice`），渲染在转录底部、不进 copy、回执折叠即
消失。承接 [2026-11-29 tui-model-config-apply-at-request-boundary.md](../2026-11-29/tui-model-config-apply-at-request-boundary.md)
与 [session-queued-changes-drain-before-terminal.md](../2026-11-29/session-queued-changes-drain-before-terminal.md)。

## 背景与缺陷

- 缺陷 1（session）：2026-11-29 起运行中 `/model` pick / `/config` Save 由 runner 在
  `run_one_llm_call` 返回处应用，文档承诺"下一次请求生效"。但一个 turn 内最常见的入队时刻是**工具执行
  期间**（上一次请求已返回、下一次尚未开始）：此时入队的 pick 要等到下一次请求**返回后**才被应用，
  下一次请求仍跑在旧模型上，`ModelOverrideApplied` 回执也落在它之后——实际晚了一整轮。
- 缺陷 2（tui）：入队时写入的 `[/model] … (the next request uses it; …)` / `[/config] saved → … (the next
  request uses it; …)` 是转录块（`ChatBlock::Marker`），回执到达后也不会消失：一个长会话里会留下若干条
  早已失效的"下一次请求生效"提示，与"回执即对账完成"的语义矛盾，copy 模式也会把它们带走。
- 不变量不变：在途请求始终用它开始时显示的模型 / 生成参数；每个变更都先于使用它的请求的
  `LlmRoundStart` 上报；终态退出契约（所有 Done / Error / 取消退出在终态帧前应用排队条目）不变。

## session：第二个 drain 点（`crates/session/src/runner/mod.rs`）

- drain 点 ①（既有）：`run_one_llm_call` 返回处，覆盖**请求在途期间**入队的变更。
- drain 点 ②（新增）：`run_loop` 循环顶部、工具执行 / idle drain 之后，`harness::prepare` / 硬限制 /
  压缩门 / `sync_request_model` → `LlmRoundStart` 之前；此时无请求在途，工具阶段或 idle drain 期间入队的
  pick / reload 在下一次请求构建前落地：压缩簿记与 `sync_request_model` 同时看到新配置，回执落在
  `LlmRoundStart` 之前。队列为空时 no-op，故请求流式期间入队的 pick 仍只由 ① 上报一次。
- `crates/session/src/model_switch.rs`：模块文档、`RoundBoundary` 文档、`queue_config_reload` 文档改为
  描述两个 drain 点；`apply_model_pick` / `apply_config_reload` 的应用规则、事件
  （`ModelOverrideApplied` / `ConfigReloadApplied`，均 `is_ephemeral_frame`）与终态退出契约不变。

## tui：瞬态提示（`crates/tui/src/model_session_switch.rs` 等）

- `PendingModelPick` 新增 `notice: Line<'static>`：`queue_session_switch` 不再往 `blocks` 写标记，提示随
  pick 存放；`commit_session_switch` 不变——Ok 移除该 pending 项（提示随之消失），Err 移除该项
  （`rollback_pick` 还原快照）并追加失败标记 `[/model] session-only change failed: …`。
- `ChatView` 新增 `pending_config_notice: Option<Line<'static>>`（`chat_types.rs`；整视图重建从 `None`
  开始）。`app_loop_model.rs` 运行中 `/config` Save 改为设置该字段
  （`[/config] saved → {path} (the next request uses it; the in-flight request finishes on the previous config)`），
  不再写标记；对账投递失败的 warn 标记 `turn-boundary reconcile not queued` 不变；**空闲态 Save 仍写真实
  标记**。
- 新 `fold_config_reload_applied(chat, error)`：`ConfigReloadApplied` 回执（`chat.rs` 的 fold 委托它）
  一律清除 `pending_config_notice`，仅 Err 追加失败标记
  `[/config] request-boundary reload failed: …`（显示保持已保存状态，等待轮次边界 reload 重试）。
- 新 `pending_notice_lines(&ChatView) -> Vec<Line<'static>>`：按提交顺序返回各 pending pick 的提示，
  末尾追加 config 提示。`chat_flatten.rs::flatten_opts` 只在 `include_live` 时把它们追加在输出末尾——
  实时渲染（`flatten_with`）可见、位于实时区之下；copy 模式（`flatten_for_copy`）不含；没有块支撑，
  `collect_headers`（按块索引）自然忽略。
- 空闲路径（空闲 `/model` 派发、空闲 `/config` Save）仍发永久标记，行为不变。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 工具执行期间入队的 pick 在下一次请求前生效：`requests[1].model == provider/after`、`requests[0]` 保持旧模型；事件序 `ToolEnd < ModelOverrideApplied < 第二个 LlmRoundStart`，`ModelSwitch` 紧邻其 pick；assistant 消息按请求记录 `[before, after]`；队列清空 | `pick_queued_during_tool_execution_applies_before_the_next_request`（**新增**，旧实现上失败） | `crates/session/tests/model_switch_tool_phase.rs` |
| 请求流式期间入队的 pick / reload 仍由 drain 点 ① 应用（既有行为不变） | `pick_queued_during_a_request_applies_after_it_and_before_the_next_one`、`store_failure_reports_the_pick_and_keeps_the_runtime_model`、`config_reload_queued_during_a_request_applies_before_the_next_one` | `crates/session/tests/model_switch_mid_turn.rs` |
| 终态退出契约（取消路径在终态帧前应用排队条目，回执先于终态 `Done`） | `tool_exec_hard_cancel_applies_queued_pick_and_reload_before_done`、`loop_head_hard_cancel_drains_before_done` | `crates/session/tests/model_switch_cancel_drain.rs` |
| 压缩 / 硬限制 / 模式切换共用 `active_model`，`LlmRoundStart` 前去重 | `compaction_and_model.rs`、`mode_model_requests.rs` 全部用例 | `crates/session/tests/compaction_and_model.rs`、`crates/session/tests/mode_model_requests.rs` |
| drain 循环、`apply_config_reload` 换 client / 模型 / 配置、轮次生命周期与中断 `Done` | `drain_mode.rs`、`config_reload.rs`、`llm_round_lifecycle.rs`、`interrupt_emits_done.rs` 全部用例 | `crates/session/tests/` 同名文件 |
| pick 入队即见提示、回执后淡出；链式 pick 逐条计数提示；拒绝保留失败标记 | `queued_selection_commits_display_at_once_and_the_verdict_only_reconciles`、`chained_picks_roll_back_in_submission_order`、`refused_pick_restores_the_pre_pick_display` | `crates/tui/src/app_loop_tests/model_midturn_switch_tests.rs` |
| 运行中 session-only pick / Shared 落盘 Save：提示出现在 `pending_notice_lines`、不在 `markers`；`pending_config_notice` 为 `Some` | `session_only_switch_while_running_is_queued_and_committed_at_once`、`shared_save_while_running_writes_disk_queues_and_commits` | `crates/tui/src/app_loop_tests/config_busy_gate_tests.rs` |
| 运行中 `/config` Save 写盘、入队 reload、即时提交并产生瞬态提示；对账投递失败仍只追加 `turn-boundary reconcile not queued` 标记 | `config_generation_save_while_running_writes_disk_queues_reload_and_commits`、`config_generation_save_while_running_with_full_channel_still_applies_at_the_next_request`、`config_generation_save_while_running_with_closed_channel_still_applies_at_the_next_request`、`config_generation_save_while_idle_waits_for_the_worker_ack` | `crates/tui/src/app_loop_tests/config_midturn_save_tests.rs` |
| `ConfigReloadApplied` 回执清除 config 提示，仅 Err 追加失败标记 | `config_reload_applied_only_marks_a_refusal` | `crates/tui/src/chat_tests/config_reload_marker.rs` |
| 提示渲染在转录底部（`flatten_with` 恰多出 pick + config 两行）、`flatten_for_copy` 不含、不产生 `Marker` 块；pick 回执与 applied reload 折叠后计数回落 | `pending_notices_render_below_the_transcript_and_never_enter_copy`（**新增**） | `crates/tui/src/app_loop_tests/model_midturn_switch_tests.rs` |

## 回归证据

- 新增 session 用例 `pick_queued_during_tool_execution_applies_before_the_next_request` 先在旧实现上运行
  确认失败（临时禁用 drain 点 ②：旧循环下 `requests[1].model` 仍为 `provider/before`、回执落在第二个
  `LlmRoundStart` 之后），恢复 drain 点后通过。
- 用例夹具：gated 自定义工具（`execute` 发出 `started` 后阻塞在 `gate`）+ `run_with_registry`；测试在
  `started` 触发后（工具正在执行）`queue_model_switch(.., Act, "provider/after")`，再放行 `gate`。
- 提交修正：`4028bce03` 对共享文件整文件暂存时，把另一并行改动流尚未入库的 `pub(crate) mod bg;`
  （`crates/session/src/runner/mod.rs:22`）一并带入提交，该提交单独检出无法编译；修复提交 `dfe22ea4e`
  仅改索引移除这一行，不触碰工作区中并行流的改动。

## 测试范围

- Session（定向）：`cargo test -p opencoder-session --test model_switch_tool_phase` → 1 passed；
  `--test model_switch_mid_turn` → 3 passed；`--test model_switch_cancel_drain` → 2 passed；
  `--test compaction_and_model` → 10 passed；`--test drain_mode` → 7 passed；`--test config_reload` → 4 passed；
  `--test mode_model_requests` → 5 passed；`--test llm_round_lifecycle` → 4 passed；
  `--test interrupt_emits_done` → 3 passed（均 0 failed）。
- TUI（定向）：`cargo test -p opencoder-tui --lib -- model_midturn_switch_tests config_busy_gate_tests
  config_midturn_save_tests display_title_tests chat::tests::config_reload_marker` 定向通过（用例与文件的对应见
  上表，不另计数字；`src/app_loop_tests/` 下的用例模块路径为 `app::app_loop::tests::<文件名>`，须按该路径过滤，
  直接用 `app_loop_tests` 作过滤串匹配不到任何用例）。
- 干净检出验证（`git worktree add --detach /tmp/opencoder-head-verify dfe22ea4e`，不与脏工作树共享
  target）：`cargo fmt --all -- --check` 通过；`cargo clippy --locked --workspace --all-targets --
  -D warnings` → 零警告；`cargo test -p opencoder-session` → 118 个测试二进制 922 passed / 0 failed；
  `cargo test -p opencoder-tui --lib -- app::app_loop::tests chat::tests model_session_switch::tests`
  → 410 passed / 0 failed。
- Clippy：同上干净检出命令 → 零警告，未用 `#[allow]` 绕过。
- 仅运行本次改动及其直接影响链路；未运行全量 SPA 测试与全站 UI 验收（干净检出额外覆盖见上）。TUI 真终端
  验收（pyte：`/model` 中途切换提示出现与回执淡出）所需的场景脚本与 mock LLM 尚在另一并行改动流中未入库，
  待其合入后补做并另行记录。

## 说明

- Ontology：`crates/core/src/ontology/platform.rs` 对 `platform:tui` 的既有描述"…都在当前 LLM 请求结束后、
  下一次请求前生效（进行中的请求沿用旧配置，UI 立即提交显示）"与两处 drain 点后的实际行为一致，
  无需变更。
- Web `POST /sessions/:id/model` 在 drain 运行中仍 409；远端会话 `/model` 仍被拒绝，未改。
- 请求边界 reload 仍不同步 MCP，由轮次边界的对账 `ReloadConfig` 完成（见 2026-11-29 记录）。
- 过程记录：并行改动流共用同一工作树时，共享文件必须逐 hunk 暂存（`git add -p` / `git apply --cached`），
  提交前逐文件核对 `git diff --cached`，推送前在干净 worktree 验证已提交树可独立编译；本次缺陷即源于
  对共享文件整文件 `git add`。

## Impact Surface

- TUI：运行中 `/model` pick / `/config` Save 后，提示只保留到 runner 回执到达（Ok 淡出，Err 变为失败
  标记）；copy 模式不再包含这些提示。空闲路径的标记不变。
- Session：工具阶段 / idle drain 期间入队的 pick 与 reload 提前到下一次请求前生效，`ModelOverrideApplied` /
  `ConfigReloadApplied` 回执相应提前；请求在途期间入队的变更行为不变。
- 未改公共 API / CLI / 依赖 / Ontology 目录。

## Related Docs

- [2026-11-29 tui-model-config-apply-at-request-boundary.md](../2026-11-29/tui-model-config-apply-at-request-boundary.md)（请求边界生效与即时提交显示的起点）
- [2026-11-29 session-queued-changes-drain-before-terminal.md](../2026-11-29/session-queued-changes-drain-before-terminal.md)（终态退出契约）
- [2026-11-28 tui-model-switch-at-llm-boundary.md](../2026-11-28/tui-model-switch-at-llm-boundary.md)（运行中 `/model` 进入会话队列）
- [agents/frontend/tui/index.md](../../../agents/frontend/tui/index.md)、[agents/runtime/session/index.md](../../../agents/runtime/session/index.md)
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
