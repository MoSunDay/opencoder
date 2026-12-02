# TUI：清空上下文折叠（`/act_clear_context` / plan 下 Shift+Tab）仅在 plan 模式空闲时可用

一句话：TUI 内 `/act_clear_context`（含 `/clear_context` 别名与复合尾文）以及 plan 模式下的 Shift+Tab，
现在只在**父任务未运行且 agent 为 `plan`** 时可武装 / 触发倒计时确认；其余情况一律拒绝——运行中复用共享
busy flash「⚠ 任务运行中不可切换状态」，act 等非 plan 模式空闲时提示「⚠ 清空上下文仅 plan 模式空闲时可用」。
拒绝只闪提示、不武装、不动草稿（可原地重试）；武装后在触发前再查一次门禁。原「运行中武装 → 到点在空闲边界
排队 / 手动确认打断当前轮立即执行」对该命令的行为移除。这是 TUI 侧门禁，runner / Web API / SPA / CLI 不变。

## 背景与决策

- 用户决策：清空上下文折叠会丢弃除最后回复外的全部转录，是全系统唯一不可逆的"丢上下文"操作，不应在任务
  运行中或非 plan 模式下从 TUI 发起；它只是"计划已就绪 → 保留计划交给 act 执行"的 plan 模式能力。
- 对本命令，这一决策**有意收回**此前两步放宽（仅限 `/act_clear_context`；`/act` / `/plan` 不受影响，仍是
  运行中拒绝 + busy flash）：
  - [2026-08-22 defer-mode-command-admission](../2026-08-22/defer-mode-command-admission.md)：运行中文本模式命令
    （含 `/act_clear_context`）由提交时拒绝改为边界生效——本命令改回提交时拒绝，不再排队。
  - [2026-08-29 clear-context-countdown-guard](../2026-08-29/clear-context-countdown-guard.md) 与
    [2026-09-02 clear-confirm-manual-fire-interrupts-and-release-guard](../2026-09-02/clear-confirm-manual-fire-interrupts-and-release-guard.md)：
    运行中可武装、到点在空闲边界排队执行、手动确认打断当前轮——运行中不再武装，排队臂删除，手动确认不再
    打断父任务（仍只打断 subagent drain 窗口，见下）。
  - [2026-09-01 act-shift-tab-mode-aware-switch](../2026-09-01/act-shift-tab-mode-aware-switch.md) 的模式感知
    保持不变（act 下 Shift+Tab 切回 plan，plan 下武装折叠），只是 plan 下多了运行中门禁。
- 跨面不一致是本步已知且有意的范围：runner、Web API、SPA、CLI 仍可在任意状态应用该命令（见 Impact Surface）。

## 行为与实现

- 门禁定义（`crates/tui/src/clear_confirm.rs`）：`gate(running, agent) -> ClearGate`——
  `!running && agent == "plan"` → `Arm`；`running` → `RefuseRunning`（优先于模式判断）；`agent != "plan"` →
  `RefuseMode`。`running` 只看父任务自身 turn（与 `worker::gate_switch` 同一读法：subagent drain 不算忙）。
  - `refusal_flash`：`RefuseRunning` 复用 `app_helpers::mode_switch_busy_flash`（「⚠ 任务运行中不可切换状态」）；
    `RefuseMode` 用固定 `CLEAR_MODE_FLASH`（「⚠ 清空上下文仅 plan 模式空闲时可用」）。
  - `is_clear_context(text)`：两种拼写 + 复合尾文（`head_rest`），作为 key handler 的"消费前"判定。
  - `arm_or_refuse(cc, chat, flash, tick, running, text, restore_draft)`：文本路径的门禁 + 武装一步到位——
    非清空命令返回 `None`（调用方继续自身流程）；放行 → `engage` 武装倒计时（`Some(true)`）；拒绝 → 只写
    flash、不武装、不碰草稿（`Some(false)`）。
  - `fire_refusal(running, agent, tick)`：触发时复检（武装后 turn 被重新拉起 / 模式已切换）。
- 入口（三处共用同一门禁）：
  1. `/` 弹窗选 `/act_clear_context` → `dispatch_slash_action` 的 `ClearContext` 臂
     （`crates/tui/src/app_loop_actions.rs`）：空闲 plan 武装；否则 flash，不武装。
  2. Enter / Tab 键入 `/act_clear_context`（两种拼写、复合尾文；`crates/tui/src/key_handler.rs` +
     `crates/tui/src/app_submit.rs`）：运行中在文本被消费**之前**返回 `ModeSwitchBlocked`（共享 busy flash），
     输入框草稿原样保留；空闲时照常 `Submit`，由 `app_submit.rs` 调 `arm_or_refuse`——act 模式得到
     plan 模式 flash，文本进历史（↑ 可召回）。
     - 评审补口（同日）：Tab 处于排队臂的任何状态（父运行中 **或** subagent 仍在 drain）都拒绝清空文本——
       队列项会在 runner 下一消费点被 `split_control_prefix` 直接应用，越过 plan-only 门禁与倒计时确认；
       bare `/act` / `/plan` 的排队语义不变。subagent 聚焦时的 Enter（父空闲或运行中）同样拒绝清空文本——
       steer 会到达子代理的 runner 并应用到**子会话**；聚焦时普通文本仍 steer。drain 窗口（父空闲、无聚焦）
       的 Enter 仍是 `Submit`，plan 武装 / act 模式 flash 交由 `arm_or_refuse` 判定。
     - 删除 `app.rs` `Steer` 臂中已不可达的 `maybe_arm` 分支（注释仍描述旧的"运行中武装 → 空闲边界排队"）
       与再无调用方的 `clear_confirm::maybe_arm`（含其单测）。
  3. Shift+Tab（`key_handler.rs::shift_tab_action`）：非 plan agent（act 或自定义 agent）→
     `SwitchAgent("plan")`（保留上下文的普通切换，仍受 `gate_switch` 运行中拒绝）；plan + 运行中 →
     `ModeSwitchBlocked`；plan + 空闲 → `ArmClearConfirm { rest, draft }` 武装。subagent / sidecar 聚焦时
     和弦仍为 inert（既有）。
- 触发路径（`fire_clear_confirm` / `fire_clear_confirm_now`，`app_loop_actions.rs`）：开头 `fire_refusal` 复检，
  被拒 → flash 且不执行、不武装残留；放行 → 启动控制命令 turn（与 `dispatch_mode_switch` Run 臂同构）。
  运行中排队臂删除；`fire_clear_confirm_now` 只在 subagent drain 窗口（父空闲、`subagents_running > 0`）
  打断 drain，不再打断运行中的父 turn。
- 文案同步：`keymap_menu/help.rs` HELP 的 Shift+Tab 块与 `/` 行、`command.rs` 的 COMMANDS 描述、
  `worker.rs` `gate_switch` 注释（只覆盖 `/act` / `/plan`，清空折叠走 `clear_confirm::gate`）。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 门禁矩阵：空闲 plan 放行；运行中（plan / act）拒绝且优先于模式判断；非 plan 拒绝 | `gate_matrix` | `crates/tui/src/clear_confirm_tests/gate.rs` |
| 运行中拒绝复用共享 busy flash；模式拒绝为 ⚠ plan 模式空闲文案 | `refusal_flash_running_reuses_shared_busy_flash` | `crates/tui/src/clear_confirm_tests/gate.rs` |
| `is_clear_context` 覆盖两种拼写与复合尾文，排除 `/act` `/plan` 与伪前缀 | `is_clear_context_covers_both_spellings_and_compound` | `crates/tui/src/clear_confirm_tests/gate.rs` |
| `arm_or_refuse` 运行中 / act 模式拒绝：只闪、不武装、无 marker；空闲 plan 武装 | `arm_or_refuse_refuses_without_arming` | `crates/tui/src/clear_confirm_tests/gate.rs` |
| `arm_or_refuse` 对非清空文本返回 None、不武装不闪 | `arm_or_refuse_ignores_non_clear_text` | `crates/tui/src/clear_confirm_tests/gate.rs` |
| 触发时复检与门禁一致：空闲 plan 放行，运行中 / 非 plan 拒绝 | `fire_refusal_matches_gate` | `crates/tui/src/clear_confirm_tests/gate.rs` |
| 触发路径拒绝时命令文本入 history（↑ 可召回）、返回 flash；放行不动 history | `refuse_fire_keeps_text_in_history_and_returns_flash` | `crates/tui/src/clear_confirm_tests/gate.rs` |
| Shift+Tab：plan + 运行中（两种拼写）→ `ModeSwitchBlocked`，草稿保留 | `backtab_in_plan_mode_while_running_is_blocked` | `crates/tui/src/key_handler_running_mode_tests/shift_tab.rs` |
| 运行中 Enter 键入清空命令（两种拼写、复合）→ `ModeSwitchBlocked`，文本留在输入框 | `running_enter_clear_context_blocked` | `crates/tui/src/key_handler_running_mode_tests.rs` |
| 运行中 Tab 键入清空命令 → `ModeSwitchBlocked`，不排队 | `running_tab_clear_context_blocked` | `crates/tui/src/key_handler_running_mode_tests.rs` |
| 空闲 act 模式 Enter 清空命令照常 `Submit`（模式拒绝由下游 `arm_or_refuse` 表达） | `idle_act_enter_clear_context_submits_for_gate_refusal` | `crates/tui/src/key_handler_running_mode_tests.rs` |
| 空闲 plan 模式 Tab 清空命令 → `Submit`（不排队，进入武装路径） | `idle_plan_tab_clear_context_submits` | `crates/tui/src/key_handler_running_mode_tests.rs` |
| drain 窗口（父空闲、subagent 仍活）Tab 清空命令 → `ModeSwitchBlocked`、不排队（act / plan 均然）；bare `/plan` 仍排队 | `drain_window_tab_clear_context_blocked_in_every_agent` | `crates/tui/src/key_handler_running_mode_tests/drain_window.rs` |
| drain 窗口 Enter 清空命令仍为 `Submit`（act / plan）——plan-only 判定留给 `arm_or_refuse` | `drain_window_enter_clear_context_still_submits_in_every_agent` | `crates/tui/src/key_handler_running_mode_tests/drain_window.rs` |
| subagent 聚焦时 Enter 清空命令（父空闲 / 运行中、act / plan）→ `ModeSwitchBlocked`、不再 `SubagentSteer`；普通文本仍 steer | `focused_subagent_enter_clear_context_blocked_idle_and_running` | `crates/tui/src/key_handler_running_mode_tests/drain_window.rs` |
| 运行中 Enter 复合模式命令仍为 steer（收窄：不再含清空命令） | `running_enter_compound_mode_command_becomes_steer`（收窄） | `crates/tui/src/key_handler_running_mode_tests.rs` |
| `/` 弹窗：运行中选清空命令 → busy flash、不武装、不发命令 | `slash_clear_context_while_running_refuses_with_busy_flash` | `crates/tui/src/app_loop_dispatch_cmd_tests/act_clear.rs` |
| 武装后 turn 被拉起（idle rekick）：到点触发复检拒绝，无排队 / 打断 marker | `expired_guard_refuses_when_running` | `crates/tui/src/app_loop_dispatch_cmd_tests/act_clear.rs` |
| 武装后 turn 被拉起：手动确认拒绝、不打断运行中的 turn | `manual_confirm_while_running_refuses_without_interrupt` | `crates/tui/src/app_loop_dispatch_cmd_tests/act_clear.rs` |
| `/` 弹窗：act 模式空闲选清空命令 → plan 模式 flash、不武装 | `slash_clear_context_in_act_mode_refuses_with_mode_flash` | `crates/tui/src/app_loop_dispatch_cmd_tests/act_clear.rs` |
| 武装期间切出 plan：触发复检拒绝（模式 flash、不执行、命令文本入 history） | `fire_recheck_refuses_when_mode_left_plan_while_armed` | `crates/tui/src/app_loop_dispatch_cmd_tests/act_clear.rs` |
| subagent drain 窗口（父空闲、plan）手动确认仍立即执行：只打断 drain | `manual_confirm_during_subagent_drain_fires_now`（改为 plan） | `crates/tui/src/app_loop_dispatch_cmd_tests/act_clear_busy.rs` |
| 帮助文案含门禁说明，且保留 Ctrl+T / act / plan / `/act_clear_context` 等关键项 | `help_matches_plan_world` | `crates/tui/src/keymap_menu/help.rs` |
| 命令目录：`/act_clear_context` / `/clear_context` 仍解析为 `ClearContext`（描述改动不触及断言） | `parse_control_commands`、`control_cmd_string_maps_correctly` | `crates/tui/src/command/catalog_tests.rs` |
| 真终端探针（pyte）：act 空闲模式 flash；plan 空闲武装 + Esc 回撤；plan 运行中 Shift+Tab busy flash 且草稿保留；plan 运行中 Enter busy flash 且命令保留 | check-1 … check-4 | `scripts/acceptance/tui_clear_gate.py` |

## 回归证据

实际执行的定向命令与结果（2026-11-29，工作树含本次全部改动）：

- `cargo test -p opencoder-tui --lib -- clear_confirm act_clear switch_gate key_handler keymap_menu transcript_reset_echo catalog slash_action dispatch_cmd confirm` → **204 passed / 0 failed**（评审补口后重跑：+3 `drain_window` 用例、−1 已删 `maybe_arm` 单测；含上表全部新增与翻转用例；`key_handler` 过滤覆盖 `key_handler_running_mode_tests`、`shift_tab` 与 `drain_window`）
- `cargo test -p opencoder-tui --test act_clear_context_fold` → **5 passed / 0 failed**（runner 侧折叠链路直驱 `UiCmd::Prompt`，不经 TUI 门禁，预期不受影响，已核实）
- `cargo clippy -p opencoder-tui --all-targets` → 零警告；`cargo fmt -p opencoder-tui -- --check` → 无差异
- `python3 scripts/acceptance/tui_clear_gate.py`（pyte 伪终端 + 本地 mock LLM，`target/debug/opencoder` 11:11 重建）→ **4/4 PASS**（明细见下文 Impact Surface）
- 文件行数：`app_loop_actions.rs` 799、`app.rs` 796（删除死分支后由 800 降）、`key_handler.rs` 778、`clear_confirm.rs` 698、`key_handler_running_mode_tests.rs` 362、`drain_window.rs` 131（新文件，≤400），均在行数上限内
- 测试范围：本次修改及其直接影响链路；未运行全量测试（[rules/02](../../../rules/02-regression-gate.md)）。

## Impact Surface 披露

- 仅 TUI 门禁。runner（`crates/session/src/control_cmd.rs`）、Web API（`crates/web/src/api.rs`）、SPA 与 CLI 仍
  在任意状态接受并应用 `/act_clear_context`；这一跨面不一致在本步是已知且有意的，若后续统一另立 changelog。
- 自定义（非 plan）agent 无法经 Shift+Tab 武装——和弦改为切到 plan（保留上下文）；需要折叠时先切到 plan、
  空闲后再发 `/act_clear_context`。
- subagent 聚焦时的 Enter 对清空文本改为拒绝（评审补口；此前会把文本 steer 给子代理，而子代理的 runner 会把它
  当控制命令应用到**子会话**）；聚焦时普通文本仍 steer。plan 模式在 drain 窗口要武装折叠：先退出聚焦（Esc），
  再 Enter 或 Shift+Tab。
- drain 窗口 Tab 清空文本同样拒绝（评审补口；此前会排队，由 runner 在消费点直接应用，绕过 plan-only 门禁与倒计时）。
- 无 Ontology 变更：未新增 / 修改公共能力、CLI、API 或依赖。
- UI 验收（[rules/05](../../../rules/05-ui-acceptance.md)）：pyte 真终端探针
  `python3 scripts/acceptance/tui_clear_gate.py`（`target/debug/opencoder` 10:33 构建、评审补口后 11:11 重建重跑、本地 mock
  `scripts/mock-llm-saypairs.js`、110×34 伪终端、隔离的临时 HOME）→ **4/4 PASS**（2026-11-29）：
  1. act 空闲：键入 `/act_clear_context` + Enter → `plan模式空闲时可用` flash，无倒计时；
  2. plan 空闲：草稿 + Shift+Tab（单次写入 `\x1b[Z`）→ 倒计时 `之后仅保留计划并执行`；Esc → `已取消（回撤）`，
     live chip 消失、草稿恢复；
  3. plan 运行中（慢速 mock 轮内）：Shift+Tab → `任务运行中不可切换状态` busy flash，草稿保留，无倒计时；
  4. plan 运行中：composer 内 `/act_clear_context` + Enter（bracketed paste）→ busy flash，命令文本轮前、轮后均保留。
     逐键键入变体（4b）在键入 `/` 时即被命令弹窗（`OpenCommand`）截获，composer 从未持有该文本：只断言弹窗路径门禁
     （busy flash、无倒计时），composer 状态仅记录——弹窗路径本无"保留草稿"语义，与
     `slash_clear_context_while_running_refuses_with_busy_flash` 一致。
  未做人工目视检查，以探针屏幕断言（空白不敏感匹配）为准。

## Related Docs

- [2026-08-22 defer-mode-command-admission.md](../2026-08-22/defer-mode-command-admission.md)
- [2026-12-01 tui-clear-context-running-queue-steer.md](../2026-12-01/tui-clear-context-running-queue-steer.md)（运行中键入文本的拒绝范围由其收窄：Enter→steer、Tab→queue）
- [2026-08-29 clear-context-countdown-guard.md](../2026-08-29/clear-context-countdown-guard.md)
- [2026-09-01 act-shift-tab-mode-aware-switch.md](../2026-09-01/act-shift-tab-mode-aware-switch.md)
- [2026-09-02 clear-confirm-manual-fire-interrupts-and-release-guard.md](../2026-09-02/clear-confirm-manual-fire-interrupts-and-release-guard.md)
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
