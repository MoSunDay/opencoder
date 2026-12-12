# Web Agent Subagent 实时 Steering 与 `/subtasks` 汇总管理抽屉（TODO 02-2）

一句话：在 `SubagentViewModal` 底部为运行中的子代理接通文字+图片实时 Steering 输入（`POST /api/sessions/:id/subagents/:task_id/steer`），并在工具条与命令目录新增 `/subtasks` 子任务汇总管理抽屉，支持手动刷新、双击确认取消、下钻转向与一键将子任务摘要追加回主输入框。纯前端改动，直接对接既有服务端 `/subagents` 与 `/steer` 端点。

## 行为与实现

- `crates/web/spa/src/subagentView.jsx` & `subagentBlock.jsx`：
  - `SubagentContent` 从 `SubagentCancelContext` 透传 `sessionId` 与 `onNotice` 至 `SubagentViewModal`；
  - `SubagentViewModal` 在 `status === 'running' && sessionId && taskId && canEdit` 时渲染底部 Steering 输入栏（复用 `useChatAttachments` 与 `ConversationInput` 的 4 MiB 单图 / 6 张 / 36 MiB 校验与错误提示），失败时保留草稿与图片附件并展示真实服务端错误。
- `crates/web/spa/src/chat/subtasksModel.js`：纯函数模块，合并持久化 `GET /api/sessions/:id/subagents` 与实时 `stream.turns`（别名、角色、状态归一化、耗时、token 用量），并生成下钻 `turn` 与摘要追加文本。
- `crates/web/spa/src/chat/subtasksDrawer.jsx`：纯函数抽屉 `SubtasksDrawer`，展示全部子任务并支持手动刷新、双击确认取消（复用 `subagentCancel.js`）、下钻 `SubagentViewModal`、以及将已完成子任务摘要一键追加到主输入框；失败展示实际错误与重试按钮。
- `crates/web/spa/src/commandMenu.js`、`chat/useSessionCommands.js`、`chat/chatToolbar.jsx`、`chat/ChatDialogs.jsx`、`chat/useChatCatalogs.js`、`chat.jsx`：注册 `/subtasks` 命令与工具条「子任务 N」入口，抽离 `useDialogsList` 保持 `chat.jsx` 776 行（≤800）。
- `crates/web/spa/dist/`：重建 SPA 产物并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| `/subtasks` 命令目录注册 | `carries the fixed slash entries with their kinds` | `crates/web/spa/src/commandMenu.test.js` |
| 子任务合并、耗时与摘要格式化纯函数 | `normalizes storage statuses to UI statuses`、`merges persisted subagent records with live stream turns and calculates duration` | `crates/web/spa/src/chat/subtasksModel.test.js` |
| `SubagentViewModal` 文字+图片 Steering、错误保草稿、完成态/只读隐藏与 `SubtasksDrawer` 全链路 | `submits text + image steering for a running subagent and preserves draft on error`、`hides the steering bar for completed subagents and read-only viewers`、`lists subtasks, supports two-click cancel, drill-in steering modal, and summary append`、`shows actual load error with retry action when /subagents fails` | `crates/web/spa/src/chat/subtasksDrawer.dom.test.jsx` |
| 刷新页面恢复运行中子代理后下钻 Steering 可用 | `restored running subagent block opens SubagentViewModal with active steering after reload` | `crates/web/spa/src/chat/subagentRestore.dom.test.jsx` |
| 定向 Vitest 回归 | `npx vitest run src/commandMenu.test.js src/chat/subtasksModel.test.js src/chat/subtasksDrawer.dom.test.jsx src/chat/subagentRestore.dom.test.jsx src/subagentBlock.dom.test.jsx src/chat/chatActions.dom.test.jsx src/chat/chatMobile.dom.test.jsx` → 7 files / 70 passed / 0 failed | `crates/web/spa/src/` |
| SPA dist 防漂移 | `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |

- 定向回归：7 个 Vitest 测试文件 70 passed / 0 failed。
- Clippy：不适用（未修改 Rust 代码）。
- 测试范围：本次修改的子代理下钻 Steering、`/subtasks` 抽屉、刷新恢复与工具条链路；未运行全量测试。
