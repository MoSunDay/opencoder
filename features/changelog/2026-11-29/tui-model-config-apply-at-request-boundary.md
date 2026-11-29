# TUI：运行中 `/model n`、`/config` Save、`/model` 落盘保存在 LLM 请求边界生效，标题即时提交

一句话：任务运行中的三类保存——`/model` session-only 选择（`/model n`）、`/config` Act/Plan 生成参数
Save、`/model` 落盘保存（默认模型 / Provider 表单）——都进入同一个会话级 `ModelSwitchQueue`，runner 在
**当前这次 LLM 请求完成后、下一次请求前**应用；UI 在入队时**立即**提交显示（左上角标题 = 下一次请求实际
使用的模型 / 思考深度），runner 回执只做对账（成功移除簿记项，失败还原快照）。`/config` Save 原先
"无 ack `ReloadConfig` 排队到轮次结束"改为请求边界生效，`ReloadConfig` 退居轮次结束时的对账（同步 MCP）。
承接 [2026-11-28 tui-model-switch-at-llm-boundary.md](../2026-11-28/tui-model-switch-at-llm-boundary.md)
与 [tui-config-aligns-with-model.md](../2026-11-28/tui-config-aligns-with-model.md)。

## 背景与决策

- 上一版把运行中 `/model` pick 交给 runner 在 LLM 边界应用，但 UI 显示仍等 runner 的
  `ModelOverrideApplied` 回执才提交：下一次请求已经用新模型，标题却晚一轮才跟上。运行中 `/config` Save
  则只写盘 + 投递无 ack `ReloadConfig` 给 worker，要等整个 turn 结束才生效，一个 turn 内多轮 LLM 请求
  全部沿用旧生成参数。
- 决策：
  - session 侧把 `ModelSwitchQueue` 泛化为 `VecDeque<RoundBoundary>`：`ModelPick { mode, model }`（原
    语义不变）与 `ConfigReload { config, client }`（`queue_config_reload`，client 由前端用与 worker 相同
    的 `build_session_client` 从重载后的 config 预建）。`drain_model_switches` → `drain_round_boundaries`，
    `RoundBoundary::{model_pick, is_config_reload}`；`pending_model_switches` 计数含两类。
  - runner `apply_queued_model_switches` 拆为 `apply_model_pick`（不变）与 `apply_config_reload`：后者
    走与 worker 轮次边界 `reload_config` 相同的规则——Shared 基值（`config.model`）变化先
    `set_shared_model`，Store 失败只发 `ConfigReloadApplied { error: Some }`、运行时保持旧配置；否则
    `apply_config_reload(config, client)`，有效模型有变化手发 `ModelSwitch`（`apply_config_reload` 会重置
    `take_model_switch` 去重台账），再发 `ConfigReloadApplied { error: None }`。**不在请求边界同步 MCP**
    （工具即将执行），由轮次边界的 `ReloadConfig` 对账完成。
  - 新事件 `SessionEvent::ConfigReloadApplied { error: Option<String> }`：kind
    `"config_reload_applied"`、`EventKind::Step`、`is_ephemeral_frame`（持久化门不落盘）；`error` 带
    `#[serde(default)]`。TUI 只在 `error` 为 `Some` 时追加失败标记。
  - TUI `/model n` 运行中（`queue_session_switch`）：入队即 `commit_display`（`model_overrides` /
    `shared_model` / `chat.model`），把提交前的显示快照连同 pick 记入 `ChatView.pending_model_picks`
    （`DisplaySnapshot` / `PendingModelPick`，仅显示簿记、不持久化）；runner 回执经
    `commit_model_override` → `commit_session_switch` 对账：Ok 只移除对应 pending 项；Err 还原该项快照并把
    其后仍排队的 pick 按提交顺序重新应用到显示（runner 对失败项不中断后续项）；无匹配 pending 的回执按
    空闲路径直接提交。
  - TUI `/config` Save 与 `/model` 落盘 Save 运行中（`handle_model_outcome` 的 `Save` arm）：写盘 →
    `Config::load` → `build_session_client` → `queue_config_reload` → `try_send(ReloadConfig { Full,
    ack: None })`（对账；投递失败只追加 warn 标记）→ `commit_saved_config`（外层 config/client/chat 立即
    提交）→ 标记。`config_form` 运行中 Save 的预检豁免删除（统一由 running 分支处理）。
  - 运行中门控 `worker_outcome_label` 只拦 `ReloadEnv`（`/env`）；session-only 的 Provider 增删（List 删除
    确认选 `n`、Provider 表单 `n`）仍由 `queue_session_switch` 对含 `providers` 的 patch 拒绝（它们需要
    worker ack 的 `ApplySession`，没有免 ack 路径）。
- 不改：空闲路径（`ApplySession` / 带 ack 的 `ReloadConfig`）、`/env` 门控、worker `reload_config` 实现、
  远端会话 `/model` 拒绝、Web 接口、Brain / Project 模块。

## 标记文案

- `/model n` 运行中：`[/model] {Act|Plan} switched (session only) → {model} (the next request uses it; the in-flight request finishes on the previous model)`（入队即显示，替代原 `queued → … (applies when the current LLM round ends)`）
- 回执失败：`[/model] session-only change failed: {error}; runtime unchanged`（显示还原到 pick 之前的模型）
- session-only Provider 增删运行中：`[/model] busy — Provider changes apply when idle; model selection is unchanged`
- `/config` / `/model` 落盘 Save 运行中：`[/config] saved → {path} (the next request uses it; the in-flight request finishes on the previous config)`
- 对账投递失败：`[/config] turn-boundary reconcile not queued ({error}); MCP servers sync on the next idle reload`（保存仍生效；tokio `TrySendError::Full` 文案为 `no available capacity`）
- runner 拒绝：`[/config] request-boundary reload failed: {error}; the runtime keeps the previous config until the turn-boundary reload retries`
- `/env` 运行中：`[/env] busy — change not applied, retry when idle`

## 实现

- `crates/session/src/model_switch.rs`：`RoundBoundary`、`queue_config_reload`、`drain_round_boundaries`、
  `apply_model_pick` / `apply_config_reload`；`crates/session/src/lib.rs` 再导出与字段文档。
- `crates/session/src/runner/event.rs`：`ConfigReloadApplied` 变体（sse / from_sse / coarse_kind /
  ephemeral）；`crates/session/src/runner/mod.rs`：三处钩子注释；`crates/local/src/display.rs`：穷举 arm。
- `crates/tui/src/model_session_switch.rs`：`DisplaySnapshot`、`PendingModelPick`、`queue_session_switch`
  4 参（新增 `config`）、`commit_display`、`commit_session_switch`、`rollback_pick`。
- `crates/tui/src/chat_types.rs`：`ChatView.pending_model_picks`；`crates/tui/src/chat.rs`：
  `ConfigReloadApplied` 失败标记。
- `crates/tui/src/app_loop_model.rs`：running 门控（`worker_outcome_label`）、`Save` running 路径、
  `SaveSessionOnly` 即时提交注释；`crates/tui/src/worker.rs`：`ReloadConfig.ack` / `ConfigMenuGate` 注释。
- `crates/core/src/ontology/platform.rs`：`platform:tui` 描述同步；`crates/control/tests/ontology_catalog.rs`
  断言同步。
- 测试文件改名（内容按新契约重写）：`crates/tui/src/app_loop_tests/model_deferred_switch_tests.rs` →
  `model_midturn_switch_tests.rs`（`app_loop_tests/mod.rs` 模块名同步）；`display_title_tests.rs` 新增
  标题即时用例。
- `agents/frontend/tui/index.md`、`agents/runtime/session/index.md`、`repo-memory.md` 同步说明。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| `ConfigReload` 入队应用：新 config 生效、Shared 基值落盘、有效模型变化手发 `ModelSwitch` → `ConfigReloadApplied{None}` | `config_reload_applies_the_new_config_and_persists_the_shared_base` | `crates/session/src/model_switch_tests.rs` |
| 模型未变不发 `ModelSwitch`；Store 拒绝时运行时不变、只报 `ConfigReloadApplied{Some}`；pick 与 reload 按提交顺序 | `config_reload_without_a_model_change_reports_no_model_switch`、`config_reload_store_failure_keeps_the_runtime_and_reports`、`pick_and_reload_apply_in_submission_order` | `crates/session/src/model_switch_tests.rs` |
| 队列顺序 / drain / `mode_key` / 空队列 / pick 事件顺序（原 6 项保留） | `queue_keeps_submission_order_and_drains_once`、`mode_keys_roundtrip`、`no_pending_pick_emits_nothing`、`applied_pick_switches_the_effective_model_and_reports_its_mode`、`pick_for_the_other_mode_reports_without_a_model_switch` | `crates/session/src/model_switch_tests.rs` |
| 门控流：请求进行中入队的 reload 在该请求后、下一请求前生效（`requests[0/1]` 的 max_tokens） | `config_reload_queued_during_a_request_applies_before_the_next_one` | `crates/session/tests/model_switch_mid_turn.rs` |
| 门控流（pick）与 Store 拒绝（原 2 项保留） | `pick_queued_during_a_request_applies_after_it_and_before_the_next_one`、`store_failure_reports_the_pick_and_keeps_the_runtime_model` | `crates/session/tests/model_switch_mid_turn.rs` |
| 事件 wire：`ConfigReloadApplied` SSE roundtrip（27 kinds）、`is_ephemeral_frame` 覆盖 | `from_sse_roundtrips_all_variants`、`is_ephemeral_frame_gates_sidecar_content_and_model_pick_notifications` | `crates/session/src/runner/event/tests.rs` |
| `/model n` 入队即提交显示、回执 Ok 只对账；Plan pick 只动 Plan 槽；无 pending 的回执直接提交 | `queued_selection_commits_display_at_once_and_the_verdict_only_reconciles`、`plan_pick_only_moves_the_plan_slot`、`verdict_without_a_queued_pick_commits_in_the_fold` | `crates/tui/src/app_loop_tests/model_midturn_switch_tests.rs` |
| 回执 Err 还原快照；连续 pick 按提交顺序回滚；`commit_display` 与空闲路径终态一致 | `refused_pick_restores_the_pre_pick_display`、`chained_picks_roll_back_in_submission_order`、`commit_display_matches_the_idle_switch_end_state` | `crates/tui/src/app_loop_tests/model_midturn_switch_tests.rs` |
| 非 Act/Plan key 不提交；session-only `providers` patch 入队前拒绝；无模型选择的 patch 拒绝；多 pick 顺序与簿记 | `pick_outside_act_and_plan_is_reported_not_committed`、`provider_patch_while_running_is_refused_before_queueing`、`patch_without_act_or_plan_model_is_refused`、`queued_picks_keep_submission_order` | `crates/tui/src/app_loop_tests/model_midturn_switch_tests.rs` |
| `worker_outcome_label` 只拦 `ReloadEnv`；`/model n` 运行中即时入队 + 标题即时；`/model` Shared 落盘 Save 运行中写盘 + 入队 + 提交；`/env` 门控（原 2 项） | `worker_outcome_label_marks_only_worker_acked_outcomes`、`session_only_switch_while_running_is_queued_and_committed_at_once`、`shared_save_while_running_writes_disk_queues_and_commits`、`drain_pending_env_while_running_keeps_command_pending`、`env_pending_command_while_running_is_refused_before_execution` | `crates/tui/src/app_loop_tests/config_busy_gate_tests.rs` |
| `/config` Save 运行中：写盘、队列含 reload、无 ack 对账、外层提交、标记；通道满 / 关闭仍生效；空闲等 ack | `config_generation_save_while_running_writes_disk_queues_reload_and_commits`、`config_generation_save_while_running_with_full_channel_still_applies_at_the_next_request`、`config_generation_save_while_running_with_closed_channel_still_applies_at_the_next_request`、`config_generation_save_while_idle_waits_for_the_worker_ack` | `crates/tui/src/app_loop_tests/config_midturn_save_tests.rs` |
| 标题即时：运行中 `/model n` 后 `compute_display` 标题为新模型、`/config` Act Save 后为新思考深度（回执未到） | `compute_display_title_shows_midturn_model_pick_and_config_save_at_once` | `crates/tui/src/app_loop_tests/display_title_tests.rs` |
| TUI 侧 `ConfigReloadApplied` 回执：`error: None` 不加标记；`Some` 只追加 `request-boundary reload failed` 失败标记 | `config_reload_applied_only_marks_a_refusal` | `crates/tui/src/chat_tests/config_reload_marker.rs` |
| `/model`、`/config` 运行中派发仍打开菜单、不发 worker 命令、无 busy flash | `slash_action_model_and_config_running_open_menus_without_worker_command` | `crates/tui/src/app_loop_slash_action_tests.rs` |
| Ontology 目录描述与同步断言一致 | `platform_tui_entry_synchronizes_interactive_env_and_mode_model_configuration` | `crates/control/tests/ontology_catalog.rs` |

## 实际验证（2026-11-29，最终代码）

- `cargo test -p opencoder-session --lib -- model_switch runner::event` → 22 passed / 0 failed（9 + 13）
- `cargo test -p opencoder-session --test model_switch_mid_turn` → 3 passed / 0 failed
- `cargo test -p opencoder-control --test ontology_catalog` → 11 passed / 0 failed
- `cargo test -p opencoder-tui --lib --no-run` 后直接运行测试二进制：
  - `config_busy_gate config_midturn_save model_midturn_switch display_title slash_action model_session_switch app::app_loop chat:: worker model_menu model_scope app_helpers app_tests` → 644 passed / 0 failed
  - `cargo check -p opencoder-local`（非 test）→ 通过
- Clippy：`cargo clippy -p opencoder-session -p opencoder-tui -p opencoder-local -p opencoder-core --tests -- -D warnings` → 零警告；提交门 `cargo clippy -p opencoder-session -p opencoder-tui -p opencoder-local -p opencoder-core -p opencoder-control --all-targets -- -D warnings` → 零诊断
- `cargo build --workspace` → Finished（dev，5m53s）
- Ontology（规则 09）：`--test ontology_catalog` 即隔离环境下的等价 `sync check`；生产 `sync run` 未执行（按授权另行进行）
- `cargo fmt -p opencoder-tui -p opencoder-session -p opencoder-local -p opencoder-core -p opencoder-control --check` → 通过
- 收尾补记（提交 `2aeb340b5` 之后）：新增 `config_reload_applied_only_marks_a_refusal`；共享工作树上 `chat::` + 新用例 → 270 passed / 0 failed。同树 `cargo clippy -p opencoder-tui --all-targets` 唯一报错位于并行会话未提交的 `key_handler.rs`（`shift_tab_action` 参数过多），与本次无关、未处理；因此在独立 worktree（HEAD + 本次两个测试文件、独立 target）重跑 `cargo clippy -p opencoder-tui --tests -- -D warnings` → 零诊断，`cargo test -p opencoder-tui --lib -- config_reload_applied` → 1 passed / 0 failed。
- 测试范围：本次修改及其直接影响链路；未运行全量测试。

## 遗留说明

- Web `POST /sessions/:id/model` 在 drain 运行中仍 409；远端会话 `/model` 仍被拒绝，未改。
- **队列残留条目（TODO）**：三处 drain 都在 LLM 调用返回后；硬取消分支在 `break` 前已发出终态 `Done`，循环后补 drain 的事件会落在已关闭的流之后，因此不能简单在 run loop 末尾加第 4 处 drain。场景：最后一步工具执行期间 Save / pick → 取消 turn → 空闲态再做另一处修改（Save B / `ApplySession` Y）→ 下一 turn 首请求返回后残留的 A 被应用，整份 config / 模型回退到 A 而 UI 显示 B/Y（pick 版本自 2026-11-28 已存在，本次扩展到 config）。候选修法：在取消分支 `Done` 之前 drain，或由 worker 轮次边界处理 `ReloadConfig` 时清掉队列中匹配的 `ConfigReload` 条目；需配 gated 取消测试。**已由 [session-queued-changes-drain-before-terminal.md](session-queued-changes-drain-before-terminal.md) 收口**（`run_loop` 终态退出契约：所有 Done / Error / 取消退出与 `?` 传播在终态帧前应用排队条目）。
- 请求边界 reload 不同步 MCP（工具即将执行），MCP 变化仍等轮次边界的对齐 `ReloadConfig` 或下一次空闲 reload。
