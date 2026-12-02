# TUI：运行中键入 `/act_clear_context` 重新放行 steer / 排队（边界生效）

一句话：收窄 [2026-11-29 tui-clear-context-plan-idle-gate](../2026-11-29/tui-clear-context-plan-idle-gate.md)
的运行中拒绝范围——父任务运行中键入 `/act_clear_context`（`/clear_context` 别名、复合尾文同效）
Enter 转 **steer**、Tab 入 **queue**，原始文本由 runner 在下一消费点应用折叠（提交与生效分离，
与复合模式命令 `/plan <内容>` 同族语义）；裸 `/act` / `/plan` 运行中拒绝、plan 下 Shift+Tab
运行中拒绝（busy flash「任务运行中不可切换状态」）不变——折叠本身仍不会打断在途轮。

## 背景与决策

- 用户决策：2026-11-29 门禁把「运行中」从直接武装一路收紧到键入文本也拒绝（Tab 排队臂与
  subagent 聚焦一并拒绝），误伤了「运行中入队」这条合法路径——虽然任务进行中不能切换状态
  （裸切换、Shift+Tab、弹窗直接武装保持拒绝），但 `/act_clear_context` 必须能进 queue 或 steer。
- runner 语义不变：steer 在 `run_loop` 的下一个轮边界（`apply_steer_batch` →
  `split_control_prefix`）应用，queue 在空闲边界由 drain 消费；折叠不打断在途 LLM 调用，
  plan 会话折叠后收敛 act（有计划保留执行指令，无计划保留末条回复作中性种子）。
- 直接武装 / 触发路径的门禁不变（`clear_confirm::gate`）：`/` 弹窗、空闲 Enter / Tab 提交、
  plan 下 Shift+Tab 武装、武装后触发复检——运行中拒绝武装、非 plan 提示切 plan、倒计时确认
  只属于这条路径。运行中键入的文本由 runner 在边界直接应用，不经过倒计时确认与非 plan 拒绝，
  与 Web API / CLI / runner 的既有跨面行为一致（runner / Web API / CLI 不受限，见 2026-11-29
  changelog 的 Impact Surface）。
- subagent 聚焦（父空闲或运行中）的 Enter / Tab 对清空文本仍在键层拒绝：steer / 队列会到达
  子代理 runner，把命令应用到**子会话**——这不是「运行中」门禁，是子会话归属问题，维持不变。

## 行为与实现

- `crates/tui/src/key_handler.rs`：
  - Enter 臂：拒绝条件收窄为 `running && 裸切换` ‖ `subagent_focused && 清空文本` ‖
    `running && subagent_focused && 模式控制命令`；清空文本在父运行中不再拒绝，照常返回
    `Steer(text)`（输入行清空）。
  - Tab 臂：拒绝条件收窄为 `running && 裸切换`；清空文本在父运行中或 subagent drain 窗口
    （`subagents_running > 0`）照常返回 `Queue(text)`（drain 窗口父空闲，属于排队臂）。
  - `KeyAction::ModeSwitchBlocked` 文档同步：清空文本仅剩 subagent 聚焦与运行中子代理两处来源。
- 文案：`keymap_menu/help.rs` 的 `/` 行、`command.rs` COMMANDS 描述、`worker.rs` `gate_switch`
  注释、`app.rs` Steer 臂注释（「清空文本不会到达此臂」已不成立）。
- 探针 `scripts/acceptance/tui_clear_gate.py`：check-4 重写为「弹窗路径保持拒绝 + composer
  paste 路径 steer 边界生效」，新增 check-5「Tab 排队 → 空闲边界折叠」；新增 `wait_idle`
  观测器（折叠后的续轮回 "Say-done"，不再依赖 SLOW 文案判结束）；面板行判定改为带冒号前缀
  （渲染为 `↳ steer: /act_clear_context` / `[queued]: /act_clear_context`，`norm()` 只去空白）、
  steer 行改用 `wait_until`（乐观行可能被权威镜像重建短暂擦除：store 写与在途轮 flusher
  争 db_lock）。
- e2e 脚本 `grep`→`rg`（`test_install.sh` 三处探针、`e2e-qwen-vision.sh` 会话号提取）；
  两脚本前置 `command -v rg` 守卫——`test_install.sh` 缺 rg 时响亮 SKIP（保住「任意
  CI/dev shell 可跑」的承诺，C6/C7 的 rg 依赖显性化），`e2e-qwen-vision.sh` 缺 rg 直接
  fail（与其余前置守卫同风格）。
- 键层测试参数化：`press_running_command_on(command, code, focus, agent)`；运行中
  Enter/Tab 清空文本两个用例遍历 act / plan 双 agent（此前 helper 硬编码 act）。

## 测试覆盖（功能 → 测试名）

| 功能 | 测试 | 位置 |
|------|------|------|
| 运行中 Enter 清空文本（两种拼写、复合，act / plan 双 agent）→ `Steer`，输入行清空 | `running_enter_clear_context_steers_for_boundary_apply` | `crates/tui/src/key_handler_running_mode_tests.rs` |
| 运行中 Tab 清空文本（act / plan 双 agent）→ `Queue`，输入行清空 | `running_tab_clear_context_queues` | `crates/tui/src/key_handler_running_mode_tests.rs` |
| drain 窗口（父空闲、subagent 仍活）Tab 清空文本 → `Queue`（act / plan 均然）；bare `/plan` 仍排队 | `drain_window_tab_clear_context_queues_in_every_agent` | `crates/tui/src/key_handler_running_mode_tests/drain_window.rs` |
| 裸 `/act` `/plan` 运行中 Enter / Tab 仍 `ModeSwitchBlocked` | `running_enter_bare_mode_switch_blocked` / `running_tab_bare_mode_switch_blocked` | 同上文件 |
| subagent 聚焦 Enter / Tab 清空文本仍拒绝；普通文本仍 steer | `focused_subagent_enter_clear_context_blocked_idle_and_running` 等 | `key_handler_running_mode_tests/drain_window.rs` |
| 弹窗路径运行中仍 busy flash、武装 / 触发复检语义不变 | `slash_clear_context_while_running_refuses_with_busy_flash` / `expired_guard_refuses_when_running` / `manual_confirm_while_running_refuses_without_interrupt` | `crates/tui/src/app_loop_dispatch_cmd_tests/act_clear.rs` |
| Shift+Tab plan 运行中仍 `ModeSwitchBlocked` | `backtab_in_plan_mode_while_running_is_blocked` | `crates/tui/src/key_handler_running_mode_tests/shift_tab.rs` |
| 定向回归：`cargo test -p opencoder-tui --lib` 1992 passed（2026-12-01 收尾复跑）；`running_mode_tests::` 27 passed；clippy 零警告、fmt 全包无差异 | — | — |
| UI 验收：pyte 探针 `python3 scripts/acceptance/tui_clear_gate.py --bin target/debug/opencoder` → 5/5（2026-12-01 连续两轮） | check-1…check-5 | `scripts/acceptance/tui_clear_gate.py`；日志 `/tmp/probe_run2.log`、`/tmp/probe_run3.log` |
| e2e 安装契约复跑（rg 守卫加入后）：`bash scripts/e2e/test_install.sh` → 9 passed / 1 failed（C10 为环境既有 `python3` 缺 `_sqlite3`，与本变更无关） | C1…C9 | `scripts/e2e/test_install.sh` |

## Related Docs

- [2026-11-29 tui-clear-context-plan-idle-gate.md](../2026-11-29/tui-clear-context-plan-idle-gate.md)（本变更收窄其运行中拒绝范围）
- [2026-08-22 defer-mode-command-admission.md](../2026-08-22/defer-mode-command-admission.md)（运行中文本命令边界生效的同族语义）
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
