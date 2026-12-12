# 移动端会话页沉浸式单行顶栏（≤52px）重构

- **TODO**: `03-1` (`pt-01M9N4XMREF2Y8MS73B61SZA5Z`)
- **变更范围**:
  - `crates/web/spa/src/shell/shellNavContext.jsx`、`crates/web/spa/src/main.jsx`: 在窄屏（`NARROW_SCREEN_QUERY` ≤767px）且 `shownPage === 'chat'` 时启用沉浸式会话外壳（`fleet-root--chat-immersive`），隐藏平台 `.fleet-header` 与二级 `.fleet-mobile-nav`（分类 Tab + 页面 Select），并通过 `ShellNavContext` 与 `MobileDrawerPlatformNav` 将平台全部页面导航、连接状态、用户身份与退出入口完整收纳至会话左侧抽屉顶部的「切换页面」折叠区；桌面端（≥768px）保持 DOM 与样式零变化。
  - `crates/web/spa/src/chat/chatMobileNav.jsx`、`crates/web/spa/src/chat/chatTopControls.jsx`、`crates/web/spa/src/chat/chatMobileChrome.css`、`crates/web/spa/src/chat.jsx`: 窄屏会话顶部收敛为单行沉浸式顶栏（`height: 48px`/`max-height: 52px`，零横向溢出）：左「☰ 会话 N」、中「当前节点 · 当前模式/模型」可点击胶囊（点开底部快捷设置 Bottom Sheet 收纳 `ChatToolbar` 与 `SessionStatusBar`）、右「＋ 新建」；实时跨 768/767px 宽度切换自动收起抽屉并无缝互换外壳。
  - `crates/web/spa/dist/static/app.{js,css}`: 重新构建 SPA 产物并通过防漂移校验。
- **定向验证**:
  - `npx vitest run src/shell/headerContract.dom.test.jsx src/shell/immersiveChat.dom.test.jsx src/chat/chatMobile.dom.test.jsx src/chat/sessionStatusBar.dom.test.jsx src/chat/nodeSelection.dom.test.jsx src/sidebar.dom.test.jsx src/appNavigation.dom.test.jsx` → 7 files / 79 passed / 0 failed
  - `npm run build && bash scripts/check-spa-drift.sh` → `spa dist: no drift`
