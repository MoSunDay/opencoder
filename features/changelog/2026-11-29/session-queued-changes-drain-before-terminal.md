# Session：run loop 终态退出前应用排队变更——硬取消 / 出错不再把运行中 Save、pick 带到下一 turn

一句话：请求边界队列（运行中 `/model n` pick、`/config` Save 的 `ConfigReload`）原先只在 LLM 调用返回后应用，
而 `run_loop` 有多条不经过它的退出路径（取消、idle `Done`、各类 `Error`、`?` 传播），残留条目跨 turn 存活，下一 turn
首请求返回后被应用，把用户空闲时的最新修改静默回退。本次给 `run_loop` 建立**终态退出契约**：每条退出路径都在终态帧
（`Status("interrupted")` / `Done` / `Error`）之前应用队列中的条目，`?` 传播由 `run_loop_one_shot` 的 `Err` 分支收口。
承接 [tui-model-config-apply-at-request-boundary.md](tui-model-config-apply-at-request-boundary.md) 遗留说明中的 TODO。

## 背景与决策

- 复现：工具批次执行中 Save A（`queue_config_reload(A)` + 磁盘已写 + UI 已显示 A）→ Esc → 空闲态 Save B（worker
  `ReloadConfig{B}`，session = B）→ 新 turn 首请求用 B（正确），返回后请求边界 drain 应用残留的 A → config / client /
  Shared 模型回退到 A，UI 仍显示 B。pick 版本同理：残留 `ModelPick{X}` 覆盖用户空闲时的最新选择 Y。
- 根因：`apply_queued_model_switches` 只挂在「LLM 调用返回后」（Ok / Err / Codex `run_turn` 三处），而 `run_loop`
  自身有 8 个 `Done` 发射点 + 6 个 `Error` 发射点，`apply_steer_batch` 另有 3 个 `Done`、entry 另有 1 个 `Done`，加上
  若干 `?` 传播，都不经过它。其中只有 2 个（LLM 失败、LLM 返回后取消）恰好在既有 drain 之后；工具阶段取消 / 循环头
  取消 / steer 批次取消 / 各类 `Done`、`Error` 均会残留（LLM 流中取消发生在 drain 之后，不受影响）。
- 决策（方案 A，否决项见下）：
  - **应用而非丢弃**：用户 Save 已落盘、pick 已提交显示，取消 / 出错不撤销用户动作；「应用」是唯一与磁盘和 UI 自洽的
    语义。回执仍经 `ModelOverrideApplied` / `ConfigReloadApplied` / `ModelSwitch` 发出，TUI 现有折叠（含失败回滚
    `rollback_pick`）零改动即正确。
  - 回执永远先于终态 `Done` / `Error`：终态之后的帧会落在已关闭的流上（Web SSE 在 `Done` 后关流），因此 drain 放在
    每个发射点的终态帧之前，而不是 run loop 末尾。`run_loop` 自身发出的 `Status("interrupted")` 也在回执之后；
    LLM 流中取消（`llm_call`）与压缩中取消（`compaction`）的 `Status` 由深层 helper 先发，回执仍先于其后的终态帧
    （TUI 对该 `Status` 无专门折叠，无功能影响）。
  - 否决：B）TUI 在 `cancel_running_turn` 清空队列——丢弃语义需额外 UI 回滚，且与 runner drain 竞争，Web `/stop`
    不经过该函数；C）序号 / 代次戳让 runner 丢弃过期项——需改队列结构、两端配合；D）worker 轮次边界顺手丢弃——
    只在特定空闲操作后清理，不变量不闭合；E）run loop 末尾 / 下一 turn 开头补 drain——末尾在 `Done` 之后发事件，
    开头会把已被取代的旧项先应用一次、直接制造回退。
  - `?` 传播（steer 批次 / `drain_mode_step` / `idle_drain` / harness 内部 Err）在 session 侧不发任何终态，由 worker
    收口：在 `run_loop_one_shot` 对 `run_loop` 返回 `Err` 时补一次 drain（循环内 `Error` 点已先行 drain，此处为空操作），
    放在 `clear_on_run_end` 之前（它可能发 skill 清理失败的 `Error`）。

## 实现

- `crates/session/src/runner/mod.rs`：`run_loop` 顶部新增终态退出契约说明；每个终态发射点之前调用
  `apply_queued_model_switches`：循环头取消（`Status` 前）、drain-mode 连续空转上限与 Idle 的 `Done`、skip-LLM idle
  `Done`、Codex harness idle `Done`、manual-compact 门 `Error`、压缩失败 `Error`、助手消息持久化失败（`LlmRoundEnd`
  前）、迭代末 idle `Done`、doom-loop `Error`、工具批次硬取消（`LlmRoundEnd` 前）、工具失败守卫 `Error`。doom-loop
  守卫从工具闭包块内提到块外求值（闭包块持有 `on_event` 的 sink 借用，无法在其中 drain），事件顺序不变。
  LLM 调用失败与 LLM 返回后取消两处已由既有的「LLM 返回后」drain 覆盖，不重复调用。
- `crates/session/src/runner/steer.rs`：`apply_steer_batch` 的批次中硬取消（`Status` 前）、ClearContext 哨兵 `Done`、
  裸控制命令 `Done` 三处之前 drain。
- `crates/session/src/runner/entry/mod.rs`：裸控制命令的 `Done` 与控制命令应用失败的 `return Err`（两者都在 one-shot
  包装之外退出）之前 drain；drain 放在 `clear_on_run_end` 之前——skill 清理失败会先发 `Error`，与
  `run_loop_one_shot` 的顺序一致（收尾评审修正）。
- `crates/session/src/skill_lifecycle.rs`：`run_loop_one_shot` 的 `Err` 分支 drain（覆盖全部 `?` 传播；`reabsorb_tail`
  复用同一包装，自然覆盖）。
- `agents/runtime/session/index.md`、`agents/frontend/tui/index.md`、`repo-memory.md` 同步说明。
- TUI 仅新增折叠回归测试 `crates/tui/src/app_loop_tests/cancel_receipts_before_done.rs`（挂载于 `app_loop_tests/mod.rs`），
  折叠逻辑零改动。
- Ontology（规则 09）：`platform.rs` 登记文案「在下一次 LLM 请求前生效」在新行为下仍准确，纯内部修复、不改文案；
  隔离等价检查 `cargo test -p opencoder-control --test ontology_catalog` 通过。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 工具执行中 Save + pick → Esc：回执先于 `Status("interrupted")` < `Done`（末帧），队列 0，运行时 / 会话行（Act 覆盖 + Shared 基值）与入队一致 | `tool_exec_hard_cancel_applies_queued_pick_and_reload_before_done` | `crates/session/tests/model_switch_cancel_drain.rs` |
| 循环头取消：预入队 + 预触发 cancel，`ModelSwitch` → `ModelOverrideApplied` → `Status` → `Done`，队列 0 | `loop_head_hard_cancel_drains_before_done` | 同上 |
| steer 批次中取消：回执先于终态帧，第二项仍 unpromote（既有恢复不变） | `steer_batch_hard_cancel_applies_queued_changes_before_terminal_frames` | `crates/session/src/runner/exit_drain_tests.rs` |
| drain-mode Idle `Done`：回执先于 `Done`，队列 0 | `drain_mode_idle_done_applies_queued_changes_before_done` | 同上 |
| 工具失败守卫 `Error`：回执先于 `Error`，失败退出不带走条目 | `tool_failure_guard_error_applies_queued_pick_before_error` | 同上 |
| TUI 折叠（纯保险，折叠逻辑未改）：真实 `cancel_running_turn` 后折叠 `ConfigReloadApplied` → `ModelOverrideApplied` → `LlmRoundEnd` → `Status(interrupted)` → `Done` → `TurnDone`，运行态结束、pending pick 清除、显示保留、无失败标记、不向 worker 发命令 | `cancel_receipts_fold_before_done_and_leave_the_display_committed` | `crates/tui/src/app_loop_tests/cancel_receipts_before_done.rs` |

红绿核验：临时去掉循环头与工具批次两处取消路径的 drain，`model_switch_cancel_drain.rs` 两例均失败；恢复后通过。

## 实际验证（2026-11-29）

- `cargo test -p opencoder-session --test model_switch_cancel_drain` → 2 passed / 0 failed
- `cargo test -p opencoder-session --test model_switch_mid_turn --test interrupt_emits_done --test hard_cancel_midstream --test hard_abort --test drain_mode` → 15 passed / 0 failed
- `cargo test -p opencoder-session --lib -- exit_drain_tests model_switch runner::drain_tests steer skill_lifecycle` → 39 passed / 0 failed
- 直接经过改动发射点的集成用例：`--test tool_failure_guard --test doom_clear_on_cancel --test bare_steer_short_circuit --test compaction_error_propagation --test compact_none_over_budget --test reabsorb_checks_queues --test harness_codex --test compaction_resets_tool_guard --test hard_abort_mixed_batch --test cancel_reset --test queue_claim_error_event --test config_reload` → 28 passed / 0 failed
- `cargo test -p opencoder-control --test ontology_catalog` → 11 passed / 0 failed
- `cargo test -p opencoder-tui --lib -- cancel_receipts_before_done model_midturn_switch config_busy_gate config_midturn_save cancel_keep_pending stale_turn_done` → 26 passed / 0 failed
- `cargo clippy -p opencoder-session --all-targets -- -D warnings` → 零诊断；`cargo fmt -p opencoder-session --check` → 通过
- `cargo clippy -p opencoder-tui --all-targets -- -D warnings` → 零诊断；`cargo fmt -p opencoder-tui --check` → 通过
- 收尾修正（entry 两处 drain 前移到 `clear_on_run_end` 之前、契约文案收窄为「先于终态 `Done` / `Error`」）后复跑：
  `cargo test -p opencoder-session --lib -- exit_drain_tests skill_lifecycle` → 14 passed / 0 failed；
  `--test bare_steer_short_circuit --test control_cmd --test skill_early_exit_clear --test skill_tail_cleared_after_run_end
  --test skill_one_shot --test clear_context_skill_compound --test clear_context_regression` → 25 passed / 0 failed；
  `cargo clippy -p opencoder-session --all-targets -- -D warnings` → 零诊断；`cargo fmt -p opencoder-session --check` → 通过。
  entry 顺序修正未配新测试（需 skill 已武装 + store 三次失败 + 队列非空的组合），由既有 entry / skill 用例核验无回归。
- `runner/mod.rs` 732 行（≤ 800）；新增文件均 ≤ 400 行
- 测试范围：本次修改及其直接影响链路；未运行全量测试。TUI 折叠层未改动（回执仍走既有对账），仅加保险测试。

## 遗留说明

- 锁中毒丢条目（`ModelSwitchQueue` 的 Mutex 中毒时 `drain_round_boundaries` 返回空）维持既有行为。
- `drain_round_boundaries` 仍取全部条目；MCP 仍等轮次边界对账；Web `/model` 在 drain 运行中仍 409；远端会话 `/model`
  仍被拒绝——均维持既有遗留。
- TUI 侧「取消后回执先于 Done」的折叠回归已作为纯保险纳入（折叠逻辑未改）；TUI clippy / fmt 在并行会话的 TUI 改动
  提交（`f00489ac2`）之后于共享树通过。
