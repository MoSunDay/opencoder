# 移动端触屏快捷动作条与命令/技能/Agent Bottom Sheet 选择器

- **TODO**: `04-2` (`pt-01M9N4XMZSCPDEXY9Z60GZ6JZX`)
- **变更范围**:
  - `crates/web/spa/src/chat/mobileComposerActions.jsx`: 新增纯函数组件（201 行），仅在移动端（≤767px）且具编辑权限时渲染：
    - 输入框上方紧凑横向滚动快捷芯片条（`act/plan` 一键切换、`/` 命令、`$` 技能、`@` Agent、`#` 工作区文件、`模型`、`排队`）；
    - 点击芯片或在输入框手打 `/`/`$`/`@`/`#` 时弹出底部 `ResponsiveSheet` 选择器，内置顶部模糊搜索框、分组切换与 ≥44px 触屏行高（`.oc-chat-command-row`），全程复用 `commandMenu.js` 匹配与 `useSessionCommands.js` busy 门禁（运行中切换仍以 `MODE_BUSY_FLASH` 拒绝）。
  - `crates/web/spa/src/chat/CommandMenuPopover.jsx`: 桌面端（≥768px）保持原有悬浮 `oc-chat-command-menu` 零回归，移动端交由 Bottom Sheet 选择器承接。
  - `crates/web/spa/src/chat/chatComposerArea.jsx`、`crates/web/spa/src/chat.jsx`、`crates/web/spa/src/chat/chatMobileChrome.css`: 抽离底部输入聚合容器并将 `chat.jsx` 精简至 775 行。
  - `crates/web/spa/dist/static/app.{js,css}`: 重新构建 SPA 产物并通过防漂移校验。
- **定向验证**:
  - `npx vitest run src/chat/mobileComposerActions.dom.test.jsx src/chat/chatMobile.dom.test.jsx src/chat/composerMobile.dom.test.jsx src/chat/configEnvDrawer.dom.test.jsx src/chat/agentPick.dom.test.jsx src/commandMenu.test.js` → 6 files / 54 passed / 0 failed
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
