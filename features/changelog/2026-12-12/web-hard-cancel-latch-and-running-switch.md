# Web Agent 硬取消锁存提示与运行中安全切会话（TODO 01-4）

一句话：对齐 TUI 硬取消锁存体验，在用户 `/interrupt` 后且队列仍有待发输入时展示明确锁存提示（支持点击「立即吸收」或发送新消息恢复），并改造 `openDialog` 消除运行中点击其他会话的静默无响应——改为仅安全断开前端 SSE、保留远端后台执行与侧栏/抽屉运行态徽标，切回后自动续流。纯前端改动，不涉及后端 API 变更。

## 行为与实现

- `crates/web/spa/src/chat/runLifecycle.js`：纯函数 + React hook 模块，维护硬取消锁存集合（`latchedIds`）与切出保留的后台运行会话集合（`backgroundIds`），提供 `addSessionId` / `removeSessionId` / `collectRunningDialogIds`。
- `crates/web/spa/src/chat/useChatCatalogs.js`：从 `chat.jsx` 抽离节点技能与注册 Agent 目录拉取 hook，保持 `chat.jsx` 精简（≤800 行）。
- `crates/web/spa/src/chat/useSessionCommands.js`：`interrupt` 成功调用 `POST /api/sessions/:id/interrupt` 后触发 `onInterrupted(dialogSel)` 置锁存并刷新队列。
- `crates/web/spa/src/queuePanel.jsx` & `chat/queuePanel.css`：当 `interruptLatched && rows.length > 0` 时自动展开面板并展示「已硬取消，已暂停自动续跑」警示条及内联「立即吸收」按钮；点击「立即吸收」成功（非 `noop`）后通过 `onSteerSubmitted` 解除锁存。
- `crates/web/spa/src/chatSidebar.jsx`、`chat/chatMobileNav.jsx`、`chat/chatStatus.css`：在桌面侧栏与移动端抽屉会话项上为运行中/后台运行会话渲染脉冲点与「运行中」标签（并在移动端触发按钮显示运行态指示点），且允许运行中直接点击「新建对话」。
- `crates/web/spa/src/chat.jsx`：`openDialog` 与 `startNewDialog` 在 `busy` 态下不再静默返回，改为标记原会话后台运行、安全中止本地 SSE（不发 `/interrupt`）并提示用户可随时切回续流；显式提交新消息或「立即吸收」清除硬取消锁存。
- `crates/web/spa/dist/`：重建 SPA 产物并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 锁存与后台运行集合纯函数合并 | `adds and removes session ids immutably`、`unions server draining flags, background detached sessions, and active busy session` | `crates/web/spa/src/chat/runLifecycle.test.js` |
| QueuePanel 硬取消锁存提示展示、内联立即吸收解除与空队列隐藏 | `renders hard-cancel latch banner when interruptLatched with pending rows and notifies onSteerSubmitted` | `crates/web/spa/src/queuePanel.dom.test.jsx` |
| 桌面运行中安全切会话不取消远端/保留徽标/切回续流，及 `/interrupt` 锁存全链路 | `switches away from a running session without calling /interrupt, shows running badge, and resumes streaming on switch-back`、`shows hard-cancel latch banner after /interrupt with pending inputs and clears it after 立即吸收` | `crates/web/spa/src/chat/chatActions.dom.test.jsx` |
| 移动端抽屉运行中切会话、保留运行徽标与切回自动续流 | `mobile: switching sessions in the drawer while running detaches SSE without interrupting remote execution and resumes on return` | `crates/web/spa/src/chat/chatMobile.dom.test.jsx` |
| 定向 Vitest 回归 | `npx vitest run src/chat/runLifecycle.test.js src/queuePanel.dom.test.jsx src/chat/chatActions.dom.test.jsx src/chat/chatMobile.dom.test.jsx src/sidebar.dom.test.jsx src/conversationItems.test.js` → 6 files / 53 passed / 0 failed | `crates/web/spa/src/` |
| SPA dist 防漂移 | `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |

- 定向回归：6 个 Vitest 测试文件 53 passed / 0 failed。
- Clippy：不适用（未修改 Rust 代码）。
- 测试范围：本次修改的硬取消锁存、运行中会话切换、侧栏徽标与队列面板链路；未运行全量测试。
