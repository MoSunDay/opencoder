# 全量 Chat 弹窗移动端改造为 Bottom Sheet / 全屏抽屉

- **TODO**: `03-3` (`pt-01M9N4XMV82FTG1300TBPM2EBV`)
- **变更范围**:
  - `crates/web/spa/src/ui/responsiveSheet.jsx`: 新增纯函数薄封装组件（76 行），桌面端（≥768px）保持原生 antd `Modal` 零改动，窄屏（`NARROW_SCREEN_QUERY` ≤767px）自动切换为圆角 Bottom Sheet（`max-height: 85dvh` + 安全区留白）或全屏 `Drawer`（`height: var(--oc-vvh, 100dvh)`）。
  - `crates/web/spa/src/modelModal.jsx`: 接入 `ResponsiveSheet`，新增顶部模型名称快速搜索过滤框与移动端 ≥44px 单选行触屏热区。
  - `crates/web/spa/src/questionModal.jsx`: 接入 `ResponsiveSheet`，严守不可关闭契约（无 ✕、禁用 Esc 与蒙层点击关闭），选项按钮支持多行完整换行且 ≥44px 高，自定义回答栏贴底适配。
  - `crates/web/spa/src/subagentView.jsx`: 接入 `ResponsiveSheet variant="fullscreen"`，移动端全屏阅读 + 固定顶栏返回条 + 贴底 Steering 输入条。
  - `crates/web/spa/src/chat/ChatDialogs.jsx`、`crates/web/spa/src/chat/configEnvDrawer.jsx`、`crates/web/spa/src/chat/subtasksDrawer.jsx`: 全量统一为移动端 Bottom Sheet（启动配置、批注、`/config`/`/env`、`/subtasks`）。
  - `crates/web/spa/src/chat/ClearConfirmBar.jsx`、`crates/web/spa/src/chat/chatMobileChrome.css`: 优化清空倒计时条窄屏换行排版，「确认」与「取消」按钮扩展为等宽 ≥44px 大按钮。
  - `crates/web/spa/dist/static/app.{js,css}`: 重新构建 SPA 产物并通过防漂移校验。
- **定向验证**:
  - `npx vitest run src/modelModal.dom.test.jsx src/questionModal.dom.test.jsx src/chat/chatMobile.dom.test.jsx src/chat/subtasksDrawer.dom.test.jsx src/chat/configEnvDrawer.dom.test.jsx src/chat/sessionGates.clear.dom.test.jsx src/subagentFold.dom.test.jsx` → 7 files / 51 passed / 0 failed
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
