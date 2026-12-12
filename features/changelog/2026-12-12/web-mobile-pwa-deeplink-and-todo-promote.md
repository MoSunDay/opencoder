# 移动端「一键提需求」快捷入口：PWA 全屏清单、URL 深链直达与沉淀项目 TODO

- **TODO**: `04-4` (`pt-01M9N4XN2BBGN72EED11PSP39X`)
- **变更范围**:
  - `crates/web/spa/public/static/manifest.webmanifest`、`crates/web/spa/dist/static/manifest.webmanifest`、`crates/web/spa/index.html`、`crates/web/spa/dist/index.html`、`crates/web/src/html.rs`: 新增标准 PWA 清单（`display: standalone`、`start_url: /?page=chat&new=1`、`theme_color: #1677ff`）与移动端全屏 meta/图标，并在 `html.rs` 静态白名单内嵌返回 `200 OK`（`application/manifest+json`）。
  - `crates/web/spa/src/chat/chatDeepLink.js`、`crates/web/spa/src/fleet/navigation/links.js`、`crates/web/spa/src/main.jsx`、`crates/web/spa/src/chat/nodeMemory.js`、`crates/web/spa/src/chat.jsx`: 支持安全查询参数深链 `?page=chat&node=<node_id>&mode=operator|agent&new=1`（白名单校验、不与 `execution`/`project`/`brain_run` 深链冲突、自动定位节点与新会话态，切换其他页时自动清理参数）。
  - `crates/web/spa/src/chat/promoteTodoSheet.jsx`、`crates/web/spa/src/commandMenu.js`、`crates/web/spa/src/chat/useSessionCommands.js`、`crates/web/spa/src/chat/chatToolbar.jsx`、`crates/web/spa/src/chat/chatTopControls.jsx`、`crates/web/spa/src/chat/mobileComposerActions.jsx`、`crates/web/spa/src/chat/chatComposerArea.jsx`、`crates/web/spa/src/chat/ChatDialogs.jsx`: 新增「沉淀为项目 TODO」抽屉（`/todo` 命令、移动端快捷芯片与工具栏入口），支持选择目标项目/子项调用 `POST /api/project/todos` 建卡、自动回填草稿/最近消息内容并支持一键复制直达深链。
  - `crates/web/spa/dist/static/app.{js,css}`: 重新构建 SPA 产物并通过防漂移校验。
- **定向验证**:
  - `npx vitest run src/commandMenu.test.js src/appNavigation.dom.test.jsx src/chat/promoteTodoSheet.dom.test.jsx src/chat/nodeSelection.dom.test.jsx src/chat/mobileComposerActions.dom.test.jsx` → 5 files / 61 passed / 0 failed
  - `cargo test -p opencoder-web --lib html` → 7 passed / 0 failed
  - `cargo clippy -p opencoder-web --all-targets -- -D warnings` → 0 warnings
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
