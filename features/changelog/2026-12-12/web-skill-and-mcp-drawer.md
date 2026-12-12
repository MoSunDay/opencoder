# Web Agent `/skill` 与 `/mcp` 会话级目录抽屉与快捷启停

- **TODO**: `02-3` (`pt-01M9N4XMKGRJ9V8SV0C7XNEJNZ`)
- **变更范围**:
  - `crates/web/spa/src/chat/extensionsModel.js`: 纯函数模型，提供 Skill 目录规范化、MCP Server（`stdio` / `sse`）配置提取、实时搜索过滤、`$skill ` 引用拼接与 `PATCH /api/config` 最小补丁构造。
  - `crates/web/spa/src/chat/extensionsDrawer.jsx`: 会话级响应式抽屉（桌面右侧 Drawer、移动端 ≤767px 底部 Bottom Sheet `78dvh`），支持搜索过滤、作用域切换（`repo`/`global`/`env`）、Skill 一键插入与默认注入切换、MCP Server 启停并触发 `ReloadConfig`、只读角色（`viewer`）自动降级浏览、节点切换自动刷新及陈旧请求丢弃、真实错误展示与重试。
  - `crates/web/spa/src/commandMenu.js`、`crates/web/spa/src/chat/useSessionCommands.js`、`crates/web/spa/src/chat/ChatDialogs.jsx`、`crates/web/spa/src/chat.jsx`: 注册 `/skill`（`skillmenu`）与 `/mcp`（`mcp`）命令及本地抽屉拦截映射 `LOCAL_DRAWER_COMMANDS`，接入抽屉挂载与 `$skill ` 插入聚焦。
  - `crates/web/spa/dist/static/app.{js,css}`: 重新构建 SPA 产物并通过防漂移校验。
- **定向验证**:
  - `npx vitest run src/commandMenu.test.js src/chat/extensionsModel.test.js src/chat/extensionsDrawer.dom.test.jsx src/chat/configEnvDrawer.dom.test.jsx src/chat/subtasksDrawer.dom.test.jsx` → 5 files / 38 passed / 0 failed
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
