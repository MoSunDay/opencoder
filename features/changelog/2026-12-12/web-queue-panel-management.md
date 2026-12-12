# Web Agent QueuePanel 队列条目编辑、删除、排序与并发容错加固（TODO 01-3）

一句话：加固 `QueuePanel` 待处理输入面板的编辑回填、删除与上下排序交互——为每类变更操作增加并发去重与局部 `loading` 反馈，失败时展示实际错误并强制重同步服务端列表（绝不静默丢条目），隔离所有行级/立即吸收按钮的点击冒泡，并在粗指针设备上保障 ≥40px 点击高度。纯前端改动，对接既有 `/api/sessions/:id/inputs` 端点。

## 行为与实现

- `crates/web/spa/src/queuePanel.jsx`：
  - 新增纯函数 `swapQueueRows`（不可变交换工具）；
  - 为 `remove`（`DELETE /inputs/:seq`）、`reorder`（`POST /inputs/reorder`）、`editRow`（删除成功后通过 `onEditRow` 回填至输入框并聚焦）及 `steerNow`（`POST /steer`）接入按操作键去重的 `inFlightRef` 与局部按钮 `loading` / `disabled` 保护；
  - 变更失败时不再静默吞错：统一通过 `onNotice` 与面板内 `Alert` 展示真实错误信息，并在 `finally` 中调用 `GET /api/sessions/:id/inputs` 重同步服务端真值；
  - 为 `refresh` 接入请求代号与卸载保护，避免旧会话响应覆盖新会话；
  - 所有操作按钮及外层 `.oc-queue-row-actions` / `.oc-queue-steer-wrap` 容器均阻断事件冒泡（含按钮禁用态点击），防止误触折叠头。
- `crates/web/spa/src/chat/queuePanel.css`：抽离面板样式并在 `@media (pointer: coarse)` 下强制 `.oc-queue-steer-btn`、`.oc-queue-action-btn`、`.oc-queue-toggle-btn` 满足 `min-height: 40px; min-width: 40px`，拉开顶部与行内操作间距。
- `crates/web/spa/src/chat.jsx`：为 `<QueuePanel>` 接入 `onEditRow`，将待处理输入安全回填至输入框（若已有草稿则换行追加，不丢失原草稿）并聚焦。
- `crates/web/spa/dist/`：重建 SPA 产物并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 队列交换纯函数、删除/重排失败报错与服务端重同步、并发点击去重、编辑回填与 `stopPropagation` 隔离 | `swaps two rows immutably via swapQueueRows and ignores missing/identical seqs`、`surfaces actual error and resyncs from GET /inputs when delete fails (never silently drops)`、`surfaces actual error and resyncs server order when reorder fails`、`deduplicates concurrent clicks while delete or reorder is in flight`、`recalls prompt into composer via 编辑 only after DELETE succeeds and leaves composer untouched on error`、`isolates row and steer clicks via stopPropagation and attaches coarse-pointer action classes` | `crates/web/spa/src/queuePanel.dom.test.jsx` |
| 定向 Vitest 回归 | `npx vitest run src/queuePanel.dom.test.jsx src/chat/sessionGates.switch.dom.test.jsx src/chat/sessionStatusBar.dom.test.jsx` → 3 files / 26 passed / 0 failed | `crates/web/spa/src/` |
| SPA dist 防漂移 | `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |

- 定向回归：3 个 Vitest 测试文件 26 passed / 0 failed。
- Clippy：不适用（未修改 Rust 代码）。
- 测试范围：本次修改的 QueuePanel 及直接关联的会话队列/状态条测试；未运行全量测试。
