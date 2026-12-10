# 修复 Web Project 页面多次刷新与轮询闪烁异常

一句话：修复 Project 工作台与壳层初始化链路中的重复请求、首屏空态闪现、无变更轮询整树重渲染及空评论 5 秒周期闪烁，重建 SPA 产物并部署到本机服务实例。

## 根因与修复

- `crates/web/spa/src/project/useOverview.js`：`loading` 初始值由 `false` 改为 `true`，消除首次挂载时「空表（还没有项目）→ 清空/遮罩 → 真数据」三次视觉跳变；按序列化快照比对跳过无变更的 8s 静默轮询状态写入（避免每 8 秒全树重渲染）；后台轮询增加在途去重（`skipIfBusy`），并在 `finally` 中按 `request === serial.current` 收口 `loading`。
- `crates/web/spa/src/project/comments/useComments.js`：`loading` 初始态与 `path` 切换归位，并以 `loaded` 标记替代 `!records.current.length` 判定，修复 0 评论 TODO 每 5 秒周期性隐藏「暂无评论」并闪烁 `<Spin>` 的异常；仅在快照变化时更新 `rows`；增加 `visibilitychange` 后台挂起与回前台补拉。
- `crates/web/spa/src/project/people/fields.jsx`：将 `PeopleSelect` 改为引用计数共享的 `/api/project/people` 读通道，打开项目/子项/TODO 表单时「负责人」「关注人」合并为单次请求，卸载归零时中止在途请求并清空状态。
- `crates/web/spa/src/project/summary/history.jsx`：恢复历史版本后仅在 `refresh()` 未触发新拉取且版本号时间戳尚未同步时补发重拉，消除单次恢复触发两次 `/summary-versions`（首次被中止）的问题。
- `crates/web/spa/src/project/execute/todoExecution.jsx`：执行指派记录轮询仅在 `active && mode === 'records' && !source` 且页面可见时运行，进入详情/派发态或切后台即暂停；数据未变化时保持状态引用稳定；从评论「查看执行来源」直达详情时不再冗余拉取能力库与指派列表。
- `crates/web/spa/src/main.jsx`：`/api/me` 探测依赖移除 `authEnabled`（保留 `[base, token, canConnect, identityRevision]`），修复带令牌刷新页面时 `/api/auth/status` 返回 `enabled: true` 导致 `/api/me` 重复请求两次的问题。
- `crates/web/spa/dist/static/app.js`：重建 SPA 产物并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 总览首屏 loading、无变更轮询稳定与在途去重 | `starts in loading state and keeps overview identity stable across unchanged polls`、`skips overlapping background polls while in flight but allows explicit refresh to supersede initial load` | `crates/web/spa/src/project/useOverview.test.js` |
| 0 评论无 5s 闪烁、无变更引用稳定与后台挂起 | `does not flash loading during background polls for empty comments and keeps rows stable when unchanged`、`suspends comment polling while document is hidden and catches up on returning to foreground` | `crates/web/spa/src/project/comments/panel.dom.test.jsx` |
| 负责人/关注人并发 `/api/project/people` 合并单请求 | `deduplicates concurrent /api/project/people fetches across owner and follower selectors` | `crates/web/spa/src/project/people/fields.dom.test.jsx` |
| 现状历史恢复仅单次重载 | `reloads summary history only once after restore when refresh updates summary_updated_at` | `crates/web/spa/src/project/summary/history.dom.test.jsx` |
| 执行记录轮询后台与派发态挂起 | `pauses execution polling while launching or while document is hidden` | `crates/web/spa/src/project/tests/todoDrawer.dom.test.jsx` |
| 带令牌挂载 `/api/me` 仅探测一次 | `probes /api/me only once on authenticated mount after /api/auth/status resolves` | `crates/web/spa/src/app.dom.test.jsx` |
| 定向 Vitest 回归 | `npx vitest run src/project/useOverview.test.js src/project/comments/panel.dom.test.jsx src/project/people/fields.dom.test.jsx src/project/summary/history.dom.test.jsx src/project/tests/todoDrawer.dom.test.jsx src/project/tests/todoTabs.dom.test.jsx src/project/project.dom.test.jsx src/app.dom.test.jsx` → 8 files 59 passed | `crates/web/spa/src/` |
| SPA dist 零漂移 | `npm run build` + `scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |
| 内嵌 SPA 资产单测 | `cargo test -p opencoder-web html::` → 5 passed / 0 failed | `crates/web/src/html.rs` |
| Project 工作台四屏宽浏览器验收 | `CHROME_PATH=/usr/bin/google-chrome PROJECT_UI_ARTIFACTS=/tmp/opencoder-project-refresh-ui node scripts/acceptance/project_workbench_ui.js` → `PASS`（1920/1280/768/390，`page_errors: []`） | `scripts/acceptance/project_workbench_ui.js` |

- 构建产物指纹：`index.html` `6b144618fdffa7bc…`、`app.js` `905a78bde61c1f72…`、`app.css` `a7298c575329ae5c…`。
- 测试范围：本次改动涉及的 Project 模块、壳层 `/api/me` 探测、SPA 漂移校验与 Project 工作台浏览器验收；未运行全量测试。
