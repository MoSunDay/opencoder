# 移动端 Composer 输入交互重构：回车换行防误发、自动增高与本地草稿防丢

- **TODO**: `04-1` (`pt-01M9N4XMYFQBW1BMTQ48AJKM46`)
- **变更范围**:
  - `crates/web/spa/src/ui/useMediaQuery.js`: 导出统一粗指针媒体查询常量 `COARSE_POINTER_QUERY`（`(pointer: coarse)`）。
  - `crates/web/spa/src/chat/useDraftStorage.js`: 新增纯函数草稿持久化模块（145 行），按 `(nodeSel, modeKind, dialogSel || 'new')` 隔离读写 `localStorage`，支持节流写入、`visibilitychange` / `pagehide` / 切换会话 / 卸载立即落盘、重开自动恢复、节点离线切节点时保留未发送草稿以及发送成功后自动清理；提供按可见视口 ~38% 计算最大行数的纯函数 `computeMobileMaxRows`。
  - `crates/web/spa/src/chat/conversationInput.jsx`、`crates/web/spa/src/chat/chatMobileChrome.css`、`crates/web/spa/src/chat.jsx`: 移动端（窄屏或粗指针）默认回车换行不误发（切换移动端 placeholder 文案），桌面细指针保持 `Enter` 发送 / `Shift+Enter` 换行不变；输入框平滑自动增高并限制上限为可见视口 ~38% 内部滚动；发送/排队/附件按钮满足 ≥44×44 CSS px 触屏尺寸并具备防重复连击提交锁。
  - `crates/web/spa/dist/static/app.{js,css}`: 重新构建 SPA 产物并通过防漂移校验。
- **定向验证**:
  - `npx vitest run src/chat/composerMobile.dom.test.jsx src/chat/chatMobile.dom.test.jsx src/chat/attachments.dom.test.jsx src/chat/attachmentsFlow.dom.test.jsx src/chat/nodeSelection.dom.test.jsx src/chat/chatActions.dom.test.jsx` → 6 files / 49 passed / 0 failed
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
