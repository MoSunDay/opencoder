# Web Agent 显式「新建对话」入口与智能默认节点绑定（TODO 01-1）

一句话：在 Agent 页桌面侧栏与移动端顶栏补齐显式「新建对话」入口，并接入执行节点本地记忆与唯一在线可执行节点自动绑定，同时在所选节点离线/不可用时保留输入草稿并引导一键切换节点。纯前端展示与交互改动，不涉及后端 API 变更。

## 行为与实现

- `crates/web/spa/src/chat/nodeMemory.js`：新增纯函数模块（`CHAT_NODE_STORAGE_KEY = 'oc_chat_node'`、`readStoredNodeId`、`writeStoredNodeId`、`resolveDefaultNodeId`、`describeNodeUnavailable`），支持兼容读取持久化节点 ID、在线可执行前提下自动恢复记忆节点、无记忆且唯一在线可执行节点时自动选中，以及生成保留草稿的不可用引导说明。
- `crates/web/spa/src/chatSidebar.jsx`：侧栏顶部节点选择器下方新增显式「新建对话」`EditButton`（`.oc-chat-new-btn`），支持传入 `onNewDialog` 与 `nodeSelectRef`。
- `crates/web/spa/src/chat/chatMobileNav.jsx`：≤767px 顶栏与左侧抽屉内均提供显式「新建对话」按钮，点击后关闭抽屉并复位草稿态；新增 `openDrawerSignal` 供离线警示「切换节点」直达抽屉。
- `crates/web/spa/src/chat.jsx` & `app.css`：接入节点选择记忆与唯一在线节点自动绑定、`startNewDialog`（保留当前节点/模式并复位默认 Agent 与焦点）、所选节点不可用时升级为 `warning` 警示 + 草稿保留说明 +「切换节点」按钮；移动端顶栏双按钮横向排列并纳入粗指针 `min-height: 40px` 触控目标。
- `crates/web/spa/dist/`：重建 SPA 产物并通过零漂移检查。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 节点记忆存储读写、容错、恢复、唯一节点自动绑定与不可用说明 | `writes and reads plain node ids and clears on empty input`、`accepts JSON-quoted legacy values and safely returns null on corrupt or throwing storage`、`restores remembered node only when online, ready and supporting the mode kind`、`auto-selects the sole online executable node when there is no remembered node`、`filters sole-node auto-selection by mode kind`、`describes offline, not-ready and incompatible states while noting draft retention` | `crates/web/spa/src/chat/nodeMemory.test.js` |
| 记忆持久化恢复、离线不误恢复、唯一在线自动绑定、掉线保草稿与「新建对话」复位 | `persists the chosen node in localStorage and auto-restores it on remount when online`、`does not auto-restore a remembered node when it is offline`、`auto-selects the sole online executable node when no remembered node exists`、`keeps the unsent draft and guides node switch when the selected node goes offline`、`resets an open historical dialog back to draft state via 新建对话 while preserving node and lane` | `crates/web/spa/src/chat/nodeSelection.dom.test.jsx` |
| 移动端唯一在线 1 步直达发送、顶栏/抽屉「新建对话」与掉线直开抽屉保草稿 | `mobile: auto-selects the sole online node for 1-step input and submit without opening the drawer`、`mobile: renders explicit 新建对话 in top bar and drawer to reset an active session`、`mobile: offline node alert opens the node drawer while preserving the unsent draft` | `crates/web/spa/src/chat/chatMobile.dom.test.jsx` |
| 桌面侧栏「新建对话」清除激活态并回到草稿态 | `resets active highlight to draft state when clicking sidebar 新建对话` | `crates/web/spa/src/sidebar.dom.test.jsx` |
| 定向 Vitest 回归 | `npx vitest run src/chat/ src/sidebar.dom.test.jsx src/appNavigation.dom.test.jsx` → 20 files / 164 passed / 0 failed | `crates/web/spa/src/` |
| SPA dist 防漂移 | `scripts/build-spa.sh` + `scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |

- 定向回归：20 个 Vitest 测试文件 164 passed / 0 failed。
- Clippy：不适用（未修改 Rust 代码）。
- 测试范围：本次修改的 Agent 会话侧栏、移动端顶栏/抽屉、节点自动绑定与导航测试链路；未运行全量测试。
