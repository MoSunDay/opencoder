# TUI 硬取消后 queue + steer 保留行绝不自动提交

一句话：双击 Esc / `/stop` 类硬取消（`cancel_running_turn`，含子代理排水窗中断）之后，TUI 的
三条「自动 drain」路径全部失效——取消回合的 `Done` 清武装、卡在 Done/TurnDone 之间的 stale
`TurnDone` 清武装、锁存期内的 idle `Done` 只重同步镜像绝不武装、idle 时完成的 stranded admit
不再 re-kick。保留行只等**显式**提交（composer Enter 或 queue 面板 `>` submit-now），或随会话
切换/RemoteSnapshot/reset 重建整体换视图时自然消失。运行时（session/web）侧此前已合规，本次
全部缺口在 TUI。

## 背景

- 契约：硬取消 = 用户明确叫停；「任务自然结束」才允许自动 drain 保留行。取消前已武装的
  `drain_pending` 与取消后 idle 边界的 re-sync/re-kick 都可能越过用户意图把行悄悄提交
  （“cancel did nothing”回归的 TUI 变体）。
- 事件顺序已核实为严格有序（worker 单任务：`Done(old) < TurnDone(old) < Done(new) < TurnDone(new)`），
  因此 stale `TurnDone` 清武装不会误伤新代武装；双 Shift+Tab 接续回合（`cancelled=false`）的
  「武装保留」语义原样保留。

## 行为与实现

- `chat_types.rs`：`ChatView.interrupt_latched: bool`（Default=false）。选 ChatView 承载锁存：
  其生命周期（`switch_session` / RemoteSnapshot / reset 重建整体替换 `*chat`）正是锁存应有的
  重置点，且 `chat` 已穿透取消/Done/TurnDone/submit/steer 全链路，无需线程化新参数。
  不变量：**latched ⇒ 循环内 `drain_pending==false`**。
- `app_loop_actions.rs::cancel_running_turn`：置 `chat.interrupt_latched = true` 并更新文档
  （任何硬取消都不自动提交；`app_loop_confirm.rs` 的子代理排水中断复用同一函数，统一规则）。
- `app_loop.rs` 三处清武装/禁武装：
  - `Done` 的 `cancelled` 分支追加 `*drain_pending = false`（取消回合的 Done 带走自己的武装）；
  - stale `TurnDone` 分支在 `*cancelled` 时连带清 `cancelled` + `drain_pending`（Esc 卡在
    Done/TurnDone 之间的残留武装到不了下一代）；非取消型换代（双 Shift+Tab）不清，行为不变；
  - idle `Done` 自然分支：镜像照常从 store 重同步（面板仍显示保留行），但
    `interrupt_latched` 时绝不武装、直接 idle。
- `idle_rekick.rs::on_admit_done`：新增 `interrupt_latched: bool` 守卫参数——锁存时即使
  当前代 admit 在 idle 完成也不 re-kick；`apply_done` 照常执行，临时行正常落账（temp→real
  seq）并保持可见。`app.rs` 调用点单行追加 `chat.interrupt_latched`（行数不变，仍 ≤800）。
- 显式动作清锁存：
  - `app_submit.rs`：skill-only 与 normal 两条 idle 提交路径的启动尾段抽成
    `begin_submitted_turn(...)`（`start_turn` + 清 pending images + running/follow/
    begin_turn/body_refresh + 统一清 `cancelled` 与 `interrupt_latched`）；顺带修掉 skill-only
    路径原本不清 `cancelled` 的既有不一致。
  - `app_loop_actions.rs::steer_submit_after_mouse` 的 `StartTurn` 分支清锁存：`>` submit-now
    是显式提交，恢复常规 drain 语义。

## 测试映射

| 行为 | 测试 | 文件 |
|---|---|---|
| 取消回合的 `Done` 清武装、不发命令、行仍可见 | `cancelled_done_clears_drain_arm` | `crates/tui/src/app_loop_tests/hard_cancel_no_auto_drain.rs` |
| Esc 卡在 Done/TurnDone 之间：stale `TurnDone` 清武装+cancelled、agent 芯片不动 | `stale_turn_done_after_cancel_clears_drain_arm` | 同上 |
| 锁存时 idle `Done` 重同步双镜像但绝不武装，匹配 `TurnDone` 不重启 | `latched_done_resyncs_mirrors_but_never_arms` | 同上 |
| 显式 Enter 提交清锁存+cancelled 并正常启动回合 | `explicit_submit_clears_interrupt_latch` | `crates/tui/src/app_loop_tests/hard_cancel_explicit_submit.rs` |
| 锁存时 idle admit 不 re-kick、行落账保留 | `latched_admit_done_does_not_rekick` | `crates/tui/src/idle_rekick.rs`（对照例 `idle_admit_with_pending_row_restarts_drain` 不变） |
| `cancel_running_turn` 置锁存 | 扩展断言于 `cancel_running_turn_keeps_pending_rows_in_store_and_mirrors` | `crates/tui/src/app_loop_tests/cancel_keep_pending.rs` |
| `>` submit-now 清锁存并启动 | `local_idle_steer_click_after_interrupt_clears_latch` | `crates/tui/src/app_loop_tests/steer_remote_interrupt_tests.rs` |
| stale `TurnDone` 注释修正（该用例建模双 Shift+Tab 接续回合，`cancelled=false`） | `stale_turn_done_is_dropped_entirely` 仅改注释 | `crates/tui/src/app_loop_tests/stale_turn_done_tests.rs` |

## 定向回归记录

- `cargo test -p opencoder-tui --lib -- hard_cancel` → 4 passed / 0 failed。
- `cargo test -p opencoder-tui --lib -- idle_rekick stale_turn_done cancel_keep_pending
  cancel_receipts_before_done compact_done_rekick steer_remote_interrupt
  explicit_submit_clears_interrupt_latch` → 22 passed / 0 failed（含全部对照用例）。
- `cargo clippy -p opencoder-tui --all-targets -- -D warnings` → 零告警。
- `cargo fmt --check -p opencoder-tui`：58 处 diff 与改动前基线一致（仓库既有，未新增）；
  新增文件 `rustfmt --check` 逐文件清洁。
- 行数预算：`app.rs` 800（不变）、`app_loop.rs` 788、`app_loop_actions.rs` 646、
  `idle_rekick.rs` 486、`app_submit.rs` 362、`chat_types.rs` 499、新文件
  `hard_cancel_no_auto_drain.rs` 355 / `hard_cancel_explicit_submit.rs` 126，均在
  新文件 ≤400 / 迭代 ≤800 限内。
- 测试范围：TUI crate 定向（本次改动及其直接影响链路）；未运行全量 workspace 测试。
- 不涉及 Ontology（无公共能力/CLI/依赖变更）。

## Related Docs

- `features/changelog/2026-12-02/tui-subagent-cancel-double-click-confirm.md`（取消按钮双击确认，
  复用同一 `cancel_running_turn`）
- `rules/06-brain-scheduling-contract.md`（调度/取消边界契约，TUI 侧对齐）
