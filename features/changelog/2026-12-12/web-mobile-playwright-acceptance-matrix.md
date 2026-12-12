# Web 移动端多机型真机模拟 Playwright 全链路验收套件（06-1）

## 变更摘要
- **模块化移动端全链路验收套件（零 class、单文件均 ≤230 行）**：
  - `scripts/acceptance/conversations/mobile.js`（215 行）：编排真实 `opencoder-server` + `opencoder-agent` + 脚本化回环 LLM + Chromium 触屏模拟（`isMobile` + `hasTouch`），自动种入 `fixture`/`alt` 双模型、`mobile-demo` 技能与工作区 `README.md`，产出分视口截图与 `result.json`。
  - `scripts/acceptance/conversations/mobile/viewportMatrix.js`（143 行）：覆盖 `375×667`（iPhone SE）、`390×844`（iPhone 14）、`412×915`（Android 主流）、`390×460`（软键盘视口）、`844×390`（手机横屏）、`768×900` / `1280×800`（桌面零回归）与 `767px` 边缘切回；断言沉浸式顶栏 ≤52px、隐藏平台头、0 横向溢出与触屏热区 ≥40–44px。
  - `scripts/acceptance/conversations/mobile/composerFlows.js`（227 行）：验证唯一在线节点自动绑定、左侧 Drawer（`min(86vw, 340px)` × `100dvh`、零内边距、「切换页面」）、移动端 `Enter` 换行不误发与刷新草稿恢复、发送与抽屉重开、触屏快捷 Bottom Sheet（`/config`、`$mobile-demo`、`@plan`↔`@act`、`ModelModal` 搜索切换），以及 >4 MiB 大图（4.1 MiB PNG）客户端自适应压缩至 287 KiB 上传与全屏 `ImageLightbox` 预览。
  - `scripts/acceptance/conversations/mobile/interactiveFlows.js`（165 行）：验证队列新增/上移重排/删除/立即吸收、`QuestionModal` 不可误关 Bottom Sheet（≥44px 选项 + Esc 拒关）、`SubagentViewModal` 展开实时子代理流与全屏 Steering，以及模拟断网/切后台远端完工后切回前台自动补齐快照与流式收敛。
- **脚本化回环 LLM 扩展 (`scripts/acceptance/conversations/llmScript.js`)**：新增 `hold`、`question`、`subagent`、`subagent-child` 确定性场景并兼容 `turn_cancel` 中止清理。
- **验收暴露并修复的真实布局问题**：
  - `crates/web/spa/src/app.css`：将 `.fleet-content--flush` 统一为 flex 列布局（`.fleet-sheet` 取 `flex: 1 1 0; min-height: 0`），修复上方存在 `.fleet-notice` 通知条时把底部输入区顶出视口的布局溢出。
  - `crates/web/spa/src/chat/chatMobileChrome.css`：新增手机横屏（`min-width: 768px` 且 `max-height: 500px`）紧凑适配，确保 `844×390` 下工具条单行横向可滚且输入框完整落在视口内。
- **门禁登记 (`scripts/acceptance/ui/scope.js`, `scripts/acceptance/ui/scope.test.js`, `scripts/acceptance/conversations/README.md`)**：登记 `chat-mobile` 子模块与 7 组视口矩阵并在 `scope.test.js` 自动校验完整性。

## 实跑验收证据
- `node --test scripts/acceptance/ui/scope.test.js`：5/5 passed。
- `PLATFORM_BIN_DIR=/root/opencoder/target/debug CHROME_PATH=/usr/bin/google-chrome node scripts/acceptance/conversations/mobile.js --output /tmp/opencoder-mobile-06-1-run`：**PASS**（29s，10/10 场景全绿，0 浏览器错误，0 API 失败，产出 18 张分视口/分场景截图与 `result.json`）。
- `scripts/check-spa-drift.sh`：`spa dist: no drift`。
