# Web Agent TUI 对等会话状态条与排队选模瞬态提示（TODO 01-2）

一句话：在 Agent 页新增 TUI 对等常驻会话状态条与排队切换模型瞬态提示条，实时呈现当前模型简称、模式/Agent 徽标、上下文窗口用量与分档着色（>80% 提示 `/compact`）以及运行中秒级计时/冻结末轮耗时，并在窄屏自动折叠次要项防溢出。纯前端改动，不涉及后端 API 变更。

## 行为与实现

- `crates/web/spa/src/chat/sessionStatus.js`：纯函数模块，对齐 TUI `fmt::format_tokens_compact`、`fmt::format_run_duration`、`theme::context_meter`（<=40% ok / 41..80% warning / >80% error + `suggestCompact`）、`render_status::resolve_ctx_used`（无真实 usage 时渲染 `—`、不做本地估算）及 `pending_model_picks` FIFO 瞬态核销。
- `crates/web/spa/src/chat/useSessionStatus.js`：管理节点默认模型探测、会话 `meta.model` 同步、运行中秒级递增计时与空闲冻结末轮耗时、排队选模瞬态队列及其按 `model_override_applied` / `model_switched` 帧消退。
- `crates/web/spa/src/chat/sessionStatusBar.jsx` & `chatStatus.css`：纯展示组件 `SessionStatusBar` 与 `PendingModelNotice`；桌面展示完整 `ctx used/limit (pct%)` 与状态，窄屏自动折叠为单行「模型简称 + 模式 + ctx% / 运行态」；`>80%` 提供可点击 `建议 /compact` 快捷触发。
- `crates/web/spa/src/modelModal.jsx`、`chat/ChatDialogs.jsx`、`chat/useTranscriptStream.js`、`chat/CommandMenuPopover.jsx`、`chat/nodeMemory.js`、`chat.jsx`：透传 `onPicked` / `onModelEvent` / `onMetaLoaded`，并将命令菜单浮层与节点选择记忆 hook 拆出以保持 `chat.jsx` 精简（≤800 行）。
- `crates/web/spa/dist/`：重建 SPA 产物并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 模型简称、紧凑 token/耗时格式化、上下文健康度分档边界与排队选模核销 | `strips provider prefix and handles bare or empty inputs`、`formats token counts matching TUI fmt::format_tokens_compact`、`formats elapsed run durations matching TUI fmt::format_run_duration`、`returns idle placeholder when no usage has arrived yet`、`returns neutral compact tokens when context window is unknown`、`splits ok / warning / error thresholds at 40% and 80% with compact hint above 80%`、`enqueues immutably and reconciles applied, refused, switched, and unrelated frames` | `crates/web/spa/src/chat/sessionStatus.test.js` |
| 桌面空闲/高占用 `/compact`、窄屏折叠单行、瞬态排队选模与运行计时全链路 | `renders desktop idle state, context threshold coloring, and clickable /compact hint above 80%`、`collapses secondary details into a compact single-line bar on narrow screens`、`renders PendingModelNotice only when queued picks exist`、`ticks elapsed duration while running, displays transient queued model notice, and clears it on model_override_applied without polluting transcript` | `crates/web/spa/src/chat/sessionStatusBar.dom.test.jsx` |
| 定向 Vitest 回归 | `npx vitest run src/chat/ src/sidebar.dom.test.jsx` → 21 files / 155 passed / 0 failed | `crates/web/spa/src/` |
| SPA dist 防漂移 | `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |

- 定向回归：21 个 Vitest 测试文件 155 passed / 0 failed。
- Clippy：不适用（未修改 Rust 代码）。
- 测试范围：本次修改的会话状态条、模型切换弹窗、转录流回调与侧栏链路；未运行全量测试。
