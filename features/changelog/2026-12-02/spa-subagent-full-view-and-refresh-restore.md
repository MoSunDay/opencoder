# SPA subagent `[→ view]` 完整子会话视图 + 刷新/空闲恢复 🤖 块

一句话：SPA 转录里 subagent 块的 `[→ view]` 从只读回放弹窗升级为完整子会话视图（宽幅
`SubagentViewModal`，复用 `LiveTranscriptFlow`，优先增量事件、断点回放兜底）；同时补齐恢复链路——
done 重载、断线 resync 之外，空闲会话打开转录（`openDialog`）也并行读取
`GET /api/sessions/:id/subagents` 记录，刷新后 🤖 块不再等下一次 done/resync 才出现。

## 背景与决策

- 用户决策：`[→ view]` 原先只是父转录视角的回放（折叠的步骤行），看不到子会话的真实转录。
  要求弹窗展示完整子会话转录，与主转录同一渲染契约（`LiveTranscriptFlow`）。
- 恢复缺口：`openDialog` 构建初始 turns 时只走 `turnsFromMessages(foldedMessages(...))`，未携带
  subagent 记录——空闲会话（无 `initializing`/`draining` 后续流）刷新后 🤖 块塌缩成扁平 `task` 行，
  要等下一次 done/resync 才恢复。修复读数与 done/resync 同源（`subagentTasksOf`），保持单一事实源。

## 行为与实现

- 新 `crates/web/spa/src/subagentView.jsx`（138 行）：`SubagentViewModal`，宽
  `min(96vw, 1100px)`，标题 `← back · 🤖 name · status`；转录主体优先用父转录 turn 携带的
  `events`（零请求），否则回放 `GET /api/sessions/:child/events?after=0`；收到
  `transcript_reset` 时以快照重建（与主转录 resync 同语义）。
- `subagentBlock.jsx` 精简（230→173 行）：视图/回放外壳上移 `subagentView.jsx`，块内只留折叠头与
  `[→ view]` 入口（阻止冒泡，不触发行点击）。
- `reduce/snapshot.js`（410→503 行）：`mapSubagentStatus`（store 状态 → turn 状态）；
  `turnsFromMessages(messages, subagents?)` / `snapshotTurns(..., subagents)` / `resyncState({...subagents})`
  把 subagent 记录并入折叠——`task` tool_use 行与记录按 id 配对成 `subagent` turn（含
  `childSessionId`、status、summary），无记录时保持旧扁平行为。
- `chat/useTranscriptStream.js`（182→209 行）：`subagentTasksOf`（导出）——
  `GET /api/sessions/:id/subagents` 并行读取、永不 reject（失败/为空 → undefined，退回旧行为）；
  done 重载与 resync 各自并行取记录。
- `chat.jsx` `openDialog`：与 session 详情并行 `subagentTasksOf(sid)`，把记录交给
  `turnsFromMessages`——空闲会话刷新即恢复 🤖 块；读取失败不影响打开转录。

## 测试映射

| 行为 | 测试 | 文件 |
|---|---|---|
| 空闲会话（无流）侧栏打开转录即恢复 🤖 块 + 摘要 + child id | `an idle dialog opened from the sidebar restores the subagent block from the records (no stream needed)` | `crates/web/spa/src/chat.dom.test.jsx` |
| done 重载并行读记录、恢复块 | `reloadAfterDone restores the 🤖 block ...` | `crates/web/spa/src/chat/subagentRestore.dom.test.jsx` |
| resync 快照重建保留块 | `onResync ...` 例 | 同上 |
| 记录读取失败静默退回扁平行（无 notice） | subagents 抛错例 | 同上 |
| 块折叠/展开/`[→ view]` 入口 | 既有折叠例（回归） | `crates/web/spa/src/subagentFold.dom.test.jsx`、`subagentBlock.dom.test.jsx` |
| turns/状态映射纯函数 | `reduce.test.js` 各例（回归） | `crates/web/spa/src/reduce.test.js` |

回归证据：`npx vitest run src/chat.dom.test.jsx src/chat/subagentRestore.dom.test.jsx
src/subagentBlock.dom.test.jsx src/subagentFold.dom.test.jsx src/reduce*.test.js
src/conversationItems.test.js src/chat/chatActions.dom.test.jsx` → 89+14 passed / 0 failed；
`npx vite build` 通过。

- 测试范围：SPA 定向（chat/subagent/reduce 链路）；未运行全站 UI 验收。
- 新文件 `subagentView.jsx` 138 行（<400）；`chat.jsx` 780 行（<800）。

## Related Docs

- [2026-11-27 subagent-section-above-say.md](../2026-11-27/subagent-section-above-say.md)（块吸附气泡，入口契约保留）
- [2026-11-30 spa-tui-render-parity.md](../2026-11-30/spa-tui-render-parity.md)（转录渲染对齐，`LiveTranscriptFlow` 共用）
- [agents/frontend/web/index.md](../../../agents/frontend/web/index.md)（subagent 视图契约已同步）
