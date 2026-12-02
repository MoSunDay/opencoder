# Subagent 行 `✕ cancel` 双击确认 + 乐观取消

一句话：running 态 subagent 行的 `✕ cancel` 按钮由「单击立即硬取消」改为「首次点击进入武装态
（按钮换 ` ✕ again? `，1.5s 窗口），窗口内再次点击才硬取消；取消即乐观置灰（不等子代理事件回流）」。
误触不再直接杀掉子代理；已结束的子代理在两个阶段都给出 "subagent already finished" flash。

## 背景与决策

- 用户决策：单击硬取消误触率过高（按钮紧贴正文右缘，点「进入子视图」时容易偏移命中）；
  采用双击确认，武装窗口 1.5s（`SUBAGENT_CANCEL_ARM_MS`，15 个动画 tick）；确认后走乐观取消，
  UI 先行标记、`SubagentEnd{cancelled}` 事件回流为幂等确认。
- 乐观取消的落点：`chat_helpers::mark_subagent_cancelled(id)` 直接把该子代理行标记 done/cancelled
  并递减 live 计数（按钮即刻消失）；随后到达的真实 `SubagentEnd{cancelled}` 只做幂等收尾。
- 事件去重：`chat.rs mark_subagent_done` 改为返回 bool（仅 running→done 翻转时为 true），
  `SubagentEnd` 的 live 计数递减只在翻转时执行一次——乐观标记 + 事件回流不会双递减。

## 行为与实现

- 新 `crates/tui/src/subagent_cancel.rs`：`SUBAGENT_CANCEL_ARM_MS`＝1500、`CancelArm{call_id, armed_at}`
  存于 `ChatView.cancel_arm`；`handle_cancel_click` 返回 `CancelClick::{Arm, Fire}`——首次点击
  Arm（记动画 tick 时间戳），窗口内同 call_id 再点击 Fire，超期重新 Arm。
- `render_hits.rs`：`SubagentCancelBtn` 增加 `armed` 位；armed 态按钮标签换
  `SUBAGENT_CANCEL_BTN_LABEL_ARMED`＝` ✕ again? `（同为 10 格，不改变命中列布局），`render.rs`
  按 armed 换标签。
- `app_mouse.rs`：点击未命中任何按钮/行时补 `tracing::debug!` 诊断（行号 + 命中判定结果），
  命中取消按钮返回 `MouseOutcome::CancelSubagentArmed`（Arm 分支）或原 `CancelSubagent`（Fire）。
- `app_loop_actions.rs`：Arm 分支 flash "click ✕ again to cancel this subagent" 并启动
  `MODE_FLASH_TICKS` 窗口（`frame.rs` 常量改 `pub(crate)` 供武装窗共用）；Fire 分支乐观
  `mark_subagent_cancelled` + flash "✕ subagent cancelled"；按钮目标已结束时两分支都 flash
  "subagent already finished"，不取消、不动状态。
- 武装态过期由动画 tick 驱动：`ChatView.cancel_arm` 超过窗口自动失效，无需显式清理。

## 测试映射

| 行为 | 测试 | 文件 |
|---|---|---|
| 1.5s 武装窗：首击 Arm、窗内再击 Fire、超期重 Arm | `subagent_cancel.rs` 各例 | `crates/tui/src/app_helpers_tests/mouse_tests/subagent_cancel.rs` |
| armed 标签 ` ✕ again? ` 命中记录（10 格、右对齐） | armed 标签/命中例 | `crates/tui/src/render_tests/subagent_cancel_armed.rs`、`render_tests/subagent_cancel_btn.rs` |
| 首击只 Arm 不取消（flash 提示、子代理仍 running） | mouse → outcome 例 | `crates/tui/src/app_loop_tests/subagent_cancel_mouse.rs` |
| Fire 乐观标记：行置 cancelled、live 计数递减、按钮消失 | `mark_subagent_cancelled` 例 | `crates/tui/src/chat_tests/subagent_cancel_mark.rs` |
| `SubagentEnd` 只在 running→done 翻转递减（乐观+回流不双递减） | `mark_subagent_done` bool 契约例 | `crates/tui/src/chat_tests/` |

回归证据：`cargo test -p opencoder-tui --lib` → 2034 passed / 0 failed（含上述全部）。

- 定向回归：同上（TUI lib 全量单 crate 覆盖本次触达面）。
- Clippy：`cargo clippy -p opencoder-tui --all-targets` → 零警告。
- 测试范围：TUI crate 定向；未运行全量 workspace 测试。
- 新文件 `subagent_cancel.rs` 115 行（<400）；`app.rs` 维持 ≤800（armed/flash 逻辑外移子模块）。

## Related Docs

- [2026-12-01 tui-subagent-row-cancel-button.md](../2026-12-01/tui-subagent-row-cancel-button.md)（单击硬取消，本步改双击确认）
- [agents/frontend/tui/index.md](../../../agents/frontend/tui/index.md)（cancel 按钮契约已同步）
