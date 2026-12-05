[feature] Web 子代理行级 `✕ cancel`：端点 + 双击确认 + 乐观置灰（对齐 TUI）

一句话：web 控制台 running 态 subagent 块新增 `✕ cancel` 按钮，行为与 TUI 双击确认完全同构——
首击武装（` ✕ again? `，1.5s 窗口）、窗内再击才取消；取消走新端点
`POST /api/sessions/:id/subagents/:task_id/cancel`，成功即乐观置灰（不等子代理事件回流）。

## 背景与决策

- TUI 已于 2026-12-02 落地双击确认（[tui-subagent-cancel-double-click-confirm.md](../2026-12-02/tui-subagent-cancel-double-click-confirm.md)）；
  web 端此前没有任何行级取消入口，用户只能等子代理自然结束。本步补齐 web 入口并复用同一
  交互契约（同一 1.5s 武装窗、同一"已结束/已取消"文案语义），两前端体验一致。
- 取消的权威判定在服务端：只有 **live 硬取消 token 真正触发**才返回 200——404（未知/非本会话）、
  409（记录非 Running）、409 stale（running 记录但 handle 上已无 live token，如 drain 已重启）。
  web 端不猜状态，失败一律恢复按钮并提示「subagent 已结束或已取消」。

## 行为与实现

- 新端点 `crates/web/src/api_subagents.rs::post_subagent_cancel`：查 store 记录校验归属与
  `SubagentStatus::Running`，再从 `handle.child_cancels` 取 live token；`token.cancel()` 成功才
  `{ok:true}`。hard cancel 与 steer-now 的"只打断父轮"严格分域（子代理是硬取消，父轮是软取消）。
- 新 `spa/src/subagentCancel.js`：`CANCEL_ARM_MS`（=1500，与 TUI 同值）+ 纯函数
  `nextCancelClick(arm, callId, now)`（Arm/Fire/ReArm 状态机）与 `armTimeLeft(arm, now)`
  （武装窗到期清 UI 态，避免「again?」永久残留；时钟数学保持纯函数可测）。
- `spa/src/subagentBlock.jsx`：running 且有 sessionId 的块渲染 `[✕ cancel]`/`[✕ again?]`/
  `cancelling…`（`SubagentCancelLink` 仅在 running 态挂载，状态翻转即消失）；POST 成功乐观置灰，
  失败恢复链接。`transcript.jsx` 经 `SubagentCancelContext.Provider` 下发 sessionId。

## 测试映射

| 行为 | 测试 | 文件 |
|---|---|---|
| live token 触发 → 200 {ok:true} | `cancel_running_subagent_with_live_token_fires_and_returns_ok` | `crates/web/tests/subagent_cancel_api.rs` |
| 未知 / 非本会话 task_id → 404 | `cancel_unknown_or_foreign_task_is_404` | 同上 |
| 记录非 Running → 409 | `cancel_non_running_task_is_409` | 同上 |
| running 记录但无 live token（stale）→ 409 | `cancel_stale_running_row_without_live_token_is_409` | 同上 |
| 1.5s 武装窗状态机（首击 Arm/窗内 Fire/超期 ReArm/外域 id/纯度） | `subagentCancel.test.js` 7 例 | `crates/web/spa/src/subagentCancel.test.js` |
| running 块出现取消按钮、两击置灰、失败恢复 | `subagentBlock.dom.test.jsx`（19 例，含新增 4 例） | `crates/web/spa/src/subagentBlock.dom.test.jsx` |

## 验证

- `cargo test -p opencoder-web --test subagent_cancel_api` → 4 passed。
- `npx vitest run src/subagentCancel.test.js src/subagentBlock.dom.test.jsx` → 全绿。

## Related Docs

- [2026-12-02 tui-subagent-cancel-double-click-confirm.md](../2026-12-02/tui-subagent-cancel-double-click-confirm.md)（TUI 同构契约）
- [agents/frontend/web/index.md](../../../agents/frontend/web/index.md)
