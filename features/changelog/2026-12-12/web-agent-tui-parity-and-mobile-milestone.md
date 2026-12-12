# OpenCoder Web Agent · Server 模式 TUI 全能力对齐与移动端交互适配（里程碑归档）

## 目标与行为不变量
围绕项目 `pg-01M9N4XM6SH2BEJ4CPSVHCCC5R`（Initiative 01–06，共 22 个 TODO）完成 Web Chat 相对 TUI 的全能力对齐与移动端一等公民交互适配，坚守以下行为不变量：
1. **桌面端（≥768px）零视觉与交互回归**：所有移动端沉浸壳、快捷动作条、Enter 换行策略与 Bottom Sheet 严格受 `NARROW_SCREEN_QUERY` / `COARSE_POINTER_QUERY` 隔离，桌面保留内联侧栏、浮动命令菜单与 `Enter` 发送。
2. **RBAC 与工作区安全边界零降级**：`/api/config`、`/api/config/envs` 延续 Admin 写权限；新增 `/api/workspace/files` 与 `/api/workspace/file` 严格拒绝 `..`、绝对路径、`.git` 与符号链接越界，Control Server→Worker 中继对非 Admin 仅放行 GET/HEAD。
3. **运行态会话切换与强中断安全**：切换运行中会话仅分离 SSE 不触发 `/interrupt`（侧栏与移动端顶栏透出运行态红点）；硬中断触发锁存横幅，防误吸旧队列。
4. **移动端真机可用性**：沉浸单行顶栏 ≤52px、0 横向溢出、触屏热区 ≥40–44px、VisualViewport 软键盘联动防遮挡、大体积图片（>3.2 MiB）前端自适应压缩至 ≤3.5 MiB、锁屏/切后台/断网切回自动探活并秒级唤醒 `QuestionModal`。
5. **纯函数式与体量规范**：新增 85 个代码文件全部 ≤400 行（最大 383 行）、修改 58 个代码文件全部 ≤800 行（最大 779 行）、零 `class`、零硬编码敏感信息、SPA `dist/` 与源码零漂移。

## 改动范围与分项记录
- **Initiative 01（会话控制流对齐 TUI）**：
  - [新建对话与节点记忆](./web-chat-new-dialog-and-node-memory.md)（`4e7ccc395`）
  - [会话状态栏](./web-chat-session-status-bar.md)（`bf50d3f39`）
  - [队列面板管理加固](./web-queue-panel-management.md)（`2f26b1c85`）
  - [硬取消锁存与运行态无阻塞切换](./web-hard-cancel-latch-and-running-switch.md)（`f2135a4c8`）
- **Initiative 02（TUI 缺失能力与只读工作区补齐）**：
  - [/config 与 /env 抽屉及服务端中继](./web-config-and-env-panel.md)（`ebef1cc8f`）
  - [运行中子代理实时 Steering 与 /subtasks 抽屉](./web-subagent-steering-and-subtasks.md)（`6ac56b23e`）
  - [/skill 与 /mcp 扩展管理抽屉](./web-skill-and-mcp-drawer.md)（`23d875ae2`）
  - [只读工作区 API、#file 补全与 /review 计划审阅](./web-workspace-files-and-plan-review.md)（`9e1a5cef2`）
- **Initiative 03（移动端沉浸式单行顶栏、软键盘视口与响应式 Sheet）**：
  - [移动端沉浸式单行顶栏](./web-mobile-immersive-chat-header.md)（`cfc7d0c49`）
  - [VisualViewport 软键盘联动](./web-mobile-visual-viewport-keyboard.md)（`2b0c5ce46`）
  - [响应式 Sheet 统一适配](./web-mobile-responsive-sheets.md)（`004acd4eb`）
- **Initiative 04（移动端提需求闭环）**：
  - [移动端 Composer、Enter 换行与草稿持久化](./web-mobile-composer-and-draft-storage.md)（`e94c6f68c`）
  - [移动端触屏快捷动作条与 Bottom Sheet 选择器](./web-mobile-quick-actions-and-command-sheet.md)（`f625ae384`）
  - [客户端图片自适应压缩与全屏 Lightbox 预览](./web-mobile-image-compress-and-lightbox.md)（`4a8d52f3c`）
  - [PWA Manifest、深链参数与沉淀为项目 TODO](./web-mobile-pwa-deeplink-and-todo-promote.md)（`072853deb`）
- **Initiative 05（移动端转录阅读、智能吸底与弱网切后台恢复）**：
  - [移动端排版、代码块/表格横滚与局域网安全复制](./web-mobile-transcript-typography-and-copy.md)（`1d39ce654`）
  - [智能吸底滚动与回到底部/新消息 FAB](./web-mobile-auto-stick-scroll-and-fab.md)（`10b8f427f`）
  - [SSE 切后台/锁屏/弱网自动重连与任务提醒](./web-mobile-sse-resume-and-attention.md)（`3282737dd`）
- **Initiative 06（多机型 Playwright 验收、回归审计与交付收口）**：
  - [Playwright 多机型真机模拟验收矩阵](./web-mobile-playwright-acceptance-matrix.md)（`1bc3e3413`）
  - [全量定向单测、Clippy 零警告与规范审计](./web-tui-parity-regression-and-audit.md)（`b46a0b2f1`）

## 测试覆盖

| 功能 | 测试名 / 套件 | 文件 |
|------|---------------|------|
| 节点记忆、唯一在线节点自动绑定与新建对话 | `nodeMemory`、`nodeSelection`、`chatMobile` | `crates/web/spa/src/chat/{nodeMemory.test.js,nodeSelection.dom.test.jsx,chatMobile.dom.test.jsx}` |
| 会话状态栏、上下文健康与待生效模型提示 | `sessionStatus`、`modelNotice` | `crates/web/spa/src/chat/{sessionStatus.test.js,modelNotice.dom.test.jsx}` |
| 队列重排/删/编辑回填、硬取消锁存与运行中切换 | `QueuePanel`、`running switch guard` | `crates/web/spa/src/{queuePanel.dom.test.jsx,chat/chatActions.dom.test.jsx}` |
| `/config`、`/env`、`/skill`、`/mcp`、`/subtasks` 与子代理 Steering | `configEnvDrawer`、`extensionsDrawer`、`subtasksDrawer`、`subagentRestore` | `crates/web/spa/src/chat/{configEnvDrawer,extensionsDrawer,subtasksDrawer,subagentRestore}.dom.test.jsx` |
| 只读工作区越界防护、`#file` 与 `/review` 审阅 | `web_api_workspace`、`planReviewDrawer`、`commandMenu` | `crates/web/tests/web_api_workspace.rs`、`crates/web/spa/src/{chat/planReviewDrawer.dom.test.jsx,commandMenu.test.js}` |
| 移动端沉浸顶栏、VisualViewport 软键盘与响应式 Sheet | `immersiveChat`、`useVisualViewport`、`questionModal` | `crates/web/spa/src/{shell/immersiveChat.dom.test.jsx,ui/useVisualViewport.test.js,questionModal.dom.test.jsx}` |
| 移动端 Enter 换行、草稿持久化、快捷 Bottom Sheet | `composerMobile`、`mobileComposerActions` | `crates/web/spa/src/chat/{composerMobile,mobileComposerActions}.dom.test.jsx` |
| 大图自适应压缩、Lightbox、PWA Manifest 与转 TODO | `imageCompress`、`attachmentsFlow`、`promoteTodoSheet`、`html::tests` | `crates/web/spa/src/chat/{imageCompress.test.js,attachmentsFlow.dom.test.jsx,promoteTodoSheet.dom.test.jsx}`、`crates/web/src/html.rs` |
| 移动端排版复制、智能吸底 FAB 与 SSE 切后台/断网恢复 | `transcriptMobile`、`clipboard`、`useAutoStickScroll`、`sse.resume`、`useTranscriptStream.resume` | `crates/web/spa/src/{transcript/transcriptMobile.dom.test.jsx,ui/clipboard.test.js,chat/useAutoStickScroll.test.jsx,sse.resume.test.js,chat/useTranscriptStream.resume.test.jsx}` |
| 主题 CSS 变量零悬空契约 | `CSS palette > leaves no var(--oc-*) reference dangling` | `crates/web/spa/src/theme.test.js` |
| 服务端中继、RBAC 与会话/子代理/队列/图片后端契约 | `opencoder-web --lib` + 19 集成套件、`opencoder-control --lib` + `sessions_relay` | `crates/web/tests/*.rs`、`crates/control/tests/e2e/sessions_relay.rs` |
| 多机型真实 Chromium 全链路验收（7 视口 × 10 场景） | `chat-mobile` + `ui/scope.test.js` | `scripts/acceptance/conversations/{mobile.js,mobile/*.js}`、`scripts/acceptance/ui/scope.test.js` |

- **前端定向回归**：`cd crates/web/spa && npx vitest run src/theme.test.js src/chat/ src/shell/ src/transcript/ src/ui/ src/project/ src/sse*.test.js src/questionModal.dom.test.jsx src/queuePanel.dom.test.jsx src/subagent*.test.* src/stepsBlock.dom.test.jsx src/commandMenu.test.js src/sidebar.dom.test.jsx src/chat.dom.test.jsx src/app*.dom.test.jsx` → **106 files / 742 passed / 0 failed**。
- **Rust Clippy**：`cargo clippy -p opencoder-web -p opencoder-control -p opencoder-worker --all-targets -- -D warnings` → **0 warnings / 0 errors**。
- **Rust 定向回归**：`opencoder-web --lib`（55 passed）+ 19 集成套件（96 passed）+ `opencoder-control --lib`（198 passed）+ `sessions_relay` e2e（12 passed）→ **361 passed / 0 failed**。
- **真实浏览器多机型验收**：`PLATFORM_BIN_DIR=/root/opencoder/target/debug CHROME_PATH=/usr/bin/google-chrome node scripts/acceptance/conversations/mobile.js` → **PASS（10/10 场景，0 浏览器错误，0 API 失败）**；`node --test scripts/acceptance/ui/scope.test.js` → **5 passed / 0 failed**。
- **SPA 产物防漂移**：`scripts/check-spa-drift.sh` → `spa dist: no drift`（退出码 0）。
