[feature] Web 会话页移动端适配（≤767px 抽屉式会话导航 + 触屏点击高度 + 工具条抽出）

一句话：SPA 会话页（`chat.jsx`）在 ≤767px 下把 264px 的内联会话列收进「会话 N」触发按钮 + 左侧
Drawer（同一份节点选择 / 会话列表），页面不再横向溢出，composer 完整落在视口内且位于转录之下，
工具条 / 触发 / 发送 / 排队按钮在粗指针下 ≥ 40 CSS px；Agent 模式的运行说明 Tag + 描述收进点击式
Tooltip；桌面（≥768px）的 DOM、样式与行为不变，宽度实时变化时两套外壳互换。

## 背景

- 会话页按桌面设计：内联侧栏固定 264px + composer 最小宽度，390px 下整页横向溢出；Sheet 页的
  `height: 100%` 没有扣除窄屏多出来的「分类 tab 行 + 页面 Select 行」（88px），composer 被推到
  首屏之下；按钮沿用 antd 24/32px，触屏难点。
- `chat.jsx` 735 行，继续内联响应式分支会逼近 800 行上限，先按职责抽出工具条再做外壳。

## 行为（不变量）

- M1 断点唯一来源：`ui/useMediaQuery.js::NARROW_SCREEN_QUERY`（`(max-width: 767px)`）与
  `app.css` 的 `@media (max-width: 767px)` 同源；`useMediaQuery` 以 `matchMedia` + `useSyncExternalStore`
  订阅 `change`，无 `matchMedia` 的环境（SSR / 旧引擎）退回 `false`（桌面）。
- M2 ≥768px：`chat/chatMobileNav.jsx::ChatSidebar` 原样输出 `DialogSidebar`（DOM、className、内联
  样式逐字同拆分前）；`chat/chatToolbar.jsx` 的 Tag + 描述 + 模型 / 启动配置按钮同拆分前。
- M3 ≤767px：内联侧栏不渲染；页首「会话 N」按钮（N = 当前节点会话数，装饰图标 `aria-hidden`，
  可访问名即可见文字）打开左侧 Drawer（`min(86vw, 340px)` × `100dvh`、body 零内边距、
  `destroyOnHidden`），内容仍是带 `.oc-chat-sidebar` 的同一份 `DialogSidebar`（`embedded` 布局：
  100% 宽、flex 列）；选中会话 → 关抽屉 + `onActiveChange(sid)`；宽度回到桌面时抽屉自动收起，
  再次变窄从关闭态开始。
- M4 Sheet 页在窄屏改为列向 flex：`.fleet-sheet` 取剩余高度（`flex: 1 1 auto; height: auto`），
  文档与 `.oc-chat-layout` 均无横向 / 纵向溢出，composer 底边 ≤ 视口高（含 `env(safe-area-inset-bottom)`）；
  `.fleet-root` 以 `100dvh` 兜底移动端地址栏；`.oc-chat-transcript { overscroll-behavior: contain }`
  阻断滚动链到页面（下拉刷新）。
- M5 `@media (pointer: coarse)`：`.oc-chat-toolbar .ant-btn` / 触发 / 排队 / 发送按钮 `min-height: 40px`，
  发送按钮 `min-width: 40px`（与 antd 图标圆钮的 `min-width: var(--ant-control-height)` 同特异度
  0,3,0，app.css 后加载故胜出）；`@` 菜单行 ≥ 40px。细指针桌面不受影响。
- M6 Agent 模式窄屏：运行说明 Tag + Agent 描述收进「运行说明」圆形按钮的 `trigger="click"` Tooltip
  （`aria-label="运行说明"`，内容为说明文字 + 换行 + 描述）；Operator 模式的 act/plan 切换与
  启动配置入口不变。

## 实现

- 新增 `crates/web/spa/src/ui/useMediaQuery.js`（`NARROW_SCREEN_QUERY` / `useMediaQuery`）。
- 新增 `crates/web/spa/src/chat/chatMobileNav.jsx`（`ChatSidebar` 外壳）、
  `crates/web/spa/src/chat/chatToolbar.jsx`（`ChatToolbar` / `CHAT_MODE_OPTIONS` / `RUN_MODE_TEXT`）。
- `chat.jsx` 735 → 695 行：移除工具条与模式常量，转录 / 命令菜单 / 命令行补 className
  （`oc-chat-transcript` / `oc-chat-command-menu` / `oc-chat-command-row`）。
- `chatSidebar.jsx`：新增 `embedded` 布局（桌面默认样式不变）。
- `chat/conversationInput.jsx`：Sender 的发送 / 加载按钮经 `withSendClass` 打上 `oc-chat-send-btn`，
  排队按钮打上 `oc-chat-queue-btn`（供触屏尺寸规则命中）。
- `app.css`：`.fleet-root` 的 `100dvh`、`.oc-chat-transcript` 的 `overscroll-behavior`、≤767 块
  （抽屉样式、Sheet 列向 flex、`.oc-chat-sidebar-mobile`）与 `(pointer: coarse)` 块。
- 验收基建：`scripts/acceptance/harness/navigation.js::pageSurface` 在窄屏对 tab 列表取 `.first()`
  （此前 `waitFor` 命中多元素触发 strict mode 违例，`openPage` 在 <768px 从未可用）；新增
  `scripts/acceptance/conversations/mobile.js`，登记为 `ui/scope.js` 的 `chat-mobile` 用例，
  `scope.test.js` 增加脚本文件存在性断言。

## 测试映射

| 功能 | 测试 | 文件 |
|------|------|------|
| `useMediaQuery` 订阅 / 退回 / 不监听旧 API | `useMediaQuery.test.js` 7 例 | `spa/src/ui/useMediaQuery.test.js` |
| 窄屏触发按钮 + 无内联侧栏 / 抽屉装节点选择与会话列表 / 选中会话关抽屉并打开 / 关闭后聊天仍挂载 / 桌面逐字不变 / 实时换宽互换外壳 | `chatMobile.dom.test.jsx` 侧栏外壳 7 例 | `spa/src/chat/chatMobile.dom.test.jsx` |
| 桌面 Tag + 描述 / 窄屏收进点击 Tooltip（可访问名「运行说明」、内容两行）/ Operator 模式保留 act/plan + 启动配置 | `chatMobile.dom.test.jsx` 工具条 3 例 | `spa/src/chat/chatMobile.dom.test.jsx` |
| 验收用例登记与脚本存在 | `ui/scope.test.js` 5 例 | `scripts/acceptance/ui/scope.test.js` |
| 真机 390×844 触屏：无横向溢出 / composer 在视口内 / 触发与发送 ≥ 40px | `mobile.js` → `shell` | `scripts/acceptance/conversations/mobile.js` |
| 左抽屉尺寸 / 零内边距 / 同一份 `.oc-chat-sidebar` / 选节点加载历史 / 关闭即销毁 | `mobile.js` → `drawer` | 同上 |
| 模型 / 启动配置 / 排队 ≥ 40px | `mobile.js` → `toolbar` | 同上 |
| 抽屉关闭后端到端发送 + 转录出现回复 | `mobile.js` → `send` | 同上 |
| 「会话 1」→ 抽屉选中即关 + 快照重载 + 回复仍在 | `mobile.js` → `reopen` | 同上 |
| 768px 回到内联侧栏（无触发 / 无抽屉），767px 回到触屏外壳 | `mobile.js` → `desktop` | 同上 |
| 页面级横向溢出扫描（Agent / Agent 配置 × tab） | `spa_responsive.js --only Agent` 390/768/1280/1920 | `scripts/acceptance/spa_responsive.js` |

## 实测记录

- `npx vitest run src/chat/chatMobile.dom.test.jsx src/ui/useMediaQuery.test.js` → 2 files / 17 passed。
- 定向回归 22 文件（chat.dom、chatMode、chatActions、nodeSelection、agentPick、chatClearAll、
  sessionGates.switch/clear、initialization、subagentRestore、modelNotice.dom、conversationItems、
  commandMenu、modelModal、queuePanel、appNavigation、nav、sidebar、app、theme + 上述两文件）→
  22 files / 229 passed；第二批 8 文件（inputAttempt、sessionGates.test、stepsBlock、subagentBlock、
  compactionBlock、questionModal、subagentFold、modelNotice.test）→ 108 passed / 1 failed：
  `compactionBlock.dom.test.jsx`「the summary heads the rebuilt transcript…」在干净的 `HEAD` worktree
  上同样失败（`.ant-bubble-end` 为 null），与本次改动无关。
- 补录（同日）：上述 `compactionBlock.dom.test.jsx` 失败用例已修复——改以普通 prompt 驱动受理轮
  （`/act_clear_context` 文本在真实 ChatPanel 上是门控提交，不直接发送），并把「回显未被重新推送」
  的断言收窄到转录气泡（侧栏会话标题合法携带首条 prompt，不是重推）；修复后
  `npx vitest run src/compactionBlock.dom.test.jsx` → 8 passed / 0 failed。
- `node --test scripts/acceptance/ui/scope.test.js` → 5 passed。
- `scripts/build-spa.sh` + `scripts/check-spa-drift.sh` → `spa dist: no drift`；debug 二进制以
  `OPENCODER_BUILD_COMMIT=<HEAD> OPENCODER_SPA_SHA256=<dist 摘要>` 重建（`--build-info` 核对一致）。
- e2e `PLATFORM_BIN_DIR=target/debug CHROME_PATH=… node scripts/acceptance/conversations/mobile.js`
  → PASS（390×844，`isMobile` + `hasTouch`，`(pointer: coarse)` 为真）：
  shell——`innerWidth/innerHeight` 390/844，`documentElement.scrollWidth` 390，`.oc-chat-layout`
  scrollWidth/clientWidth 336/336，composer 737→817（底边距视口底 27px），转录底 725 ≤ composer 顶 737，
  触发按钮 40 高，发送按钮 40×40；drawer——wrapper 335.39 × 844、左缘 0、body padding 0、节点选中后
  历史加载；toolbar——「模 型」40 高、「启动配置」40 高、「排队」40 高；send——POST 200，
  转录出现 `e2e-unscripted-answer`；reopen——触发文字「会话 1」，抽屉选中即关，GET 快照 200，
  回复仍在；desktop——768px：内联侧栏 1 行、无触发、composer 805→885 在视口内；767px：触发回来、
  无抽屉残留。
- e2e `gates.js` → PASS（busySwitch / idleClearMode / armedFold，1600×1000 桌面链路不受影响）。
- e2e `transcript.js`：ladder PASS；`switch` 场景 FAIL 为既有漂移——`modelModal.jsx` 自 2026-12-05
  （2e1a6c7e1）起运行中切换按 `queued:true` 受理（200），脚本仍断言 409；临时跳过该步后 compaction
  PASS（本次未改动该脚本）。
- 响应式 `spa_responsive.js --only Agent --port 0 --shots …` 390×844 / 768×1000 / 1280×800 / 1920×1080
  → 每档 5 measurements、overflowing=0、page_errors=[]、fixture_misses=[]。

| 视口 | doc scrollWidth / inner | pane scrollWidth / client | 会话页布局 |
|------|-------------------------|---------------------------|------------|
| 390×844 | 390 / 390 | 390 / 390 | 触发按钮 40 高在页首，转录 399.5 高，composer 737→817 |
| 767×900 | — | — | 仍是触屏外壳（触发按钮 40 高） |
| 768×1000 | 768 / 768 | 568 / 568 | 内联侧栏 264 宽，composer 在视口内 |
| 1280×800 | 1280 / 1280 | 1080 / 1080 | 内联侧栏 264 宽，composer 58 高 |
| 1920×1080 | 1920 / 1920 | 1720 / 1720 | 内联侧栏 264 宽，composer 58 高 |

## 边界（有意不变的部分）

- 桌面（≥768px + 细指针）的 DOM、样式与交互不变；触屏平板（≥768px 且粗指针）仅按钮点击高度
  增至 40px（`(pointer: coarse)` 按指针而非宽度生效）。
- iOS 软键盘弹出时的 `100dvh` 行为无法在 Chromium 验收中复现：composer 以视口底为锚，键盘收起后
  回到视口内；键盘遮挡期间需依赖系统滚动，不在本次验收范围。
- Drawer 内仍是桌面同一份 `DialogSidebar`（含删除全部会话按钮），未新增移动端专属操作。
- `transcript.js` 的 `switch` 场景断言（409）与现行 queued 契约的漂移不在本次范围内。
