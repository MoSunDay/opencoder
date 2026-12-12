# Web Agent 只读工作区文件引用（`#file`）与 Plan / 代码修改轻量审阅抽屉

- **TODO**: `02-4` (`pt-01M9N4XMMRZ1XBCKSNM54YMVW5`)
- **后端改动**:
  - `crates/web/src/api_workspace.rs`、`crates/web/src/lib.rs`: 新增只读接口 `GET /api/workspace/files`（跳过 `.git`/`target`/`node_modules` 等目录、过滤越界软链、支持 `?q=` 与 `?limit=`）与 `GET /api/workspace/file`（严格校验相对路径、拒绝 `..`/绝对路径/`.git`/二进制文件，逐级检查软链与规范化根前缀，100% 拒绝文件与目录软链逃逸并返回 403，大文件按 128 KiB UTF-8 边界安全截断）。
  - `crates/core/src/identity/permissions.rs`: `/api/workspace/*` 纳入非 Admin 角色严格只读白名单（仅允许 `GET`/`HEAD`，`POST`/`PUT`/`PATCH`/`DELETE` 一律 403）。
  - `crates/worker/src/operations/maintenance.rs`、`crates/control/src/api/compat/{mod,sessions}.rs`: 新增 `workspace_files` 与 `workspace_file` 维护中继动作及控制面路由（含前置路径越界 400 拦截）。
- **前端改动**:
  - `crates/web/spa/src/commandMenu.js`、`crates/web/spa/src/chat/useChatCatalogs.js`、`crates/web/spa/src/chat/useSessionCommands.js`: 扩展 `#` 工作区文件模糊补全（与 `@agent` 匹配完全隔离，选中后插入规范相对路径），新增 `/review` 命令。
  - `crates/web/spa/src/chat/planReviewModel.js`、`crates/web/spa/src/chat/planReviewDrawer.jsx`: 新增 Plan Markdown 渲染（复用 DOMPurify 清洗的 `Markdown` 组件）、工具修改路径聚合折叠、只读工作区源码预览（带错误重试与截断标识）及底部「确认计划并清空上下文执行」（复用 `clearGate` 武装 `/act_clear_context`）响应式抽屉。
  - `crates/web/spa/src/chat/chatToolbar.jsx`、`crates/web/spa/src/chat/ChatDialogs.jsx`、`crates/web/spa/src/chat.jsx`、`crates/web/spa/dist/static/app.{js,css}`: 挂载「审阅 / 审阅计划」入口并重新构建 SPA 产物。
- **定向验证**:
  - `cargo test -p opencoder-core permissions::tests::workspace_routes_are_read_only_for_non_admins` → 1 passed
  - `cargo test -p opencoder-web --test web_api_workspace` → 4 passed / 0 failed
  - `cargo test -p opencoder-control --test node_workspace_relay` → 3 passed / 0 failed
  - `cargo clippy -p opencoder-core -p opencoder-web -p opencoder-worker -p opencoder-control --all-targets -- -D warnings` → 0 warnings
  - `npx vitest run src/commandMenu.test.js src/chat/planReviewModel.test.js src/chat/planReviewDrawer.dom.test.jsx src/chat/extensionsDrawer.dom.test.jsx src/chat/chatMobile.dom.test.jsx` → 5 files / 48 passed / 0 failed
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
