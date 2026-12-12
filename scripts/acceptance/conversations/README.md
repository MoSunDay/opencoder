# 远端会话验收

`browser.js` 验证真实 Web 的 Agent 与 Operator 会话：节点选择、身份核对、只读工具调用、续聊和重开；`transcript.js` 验证会话转录渲染对齐 TUI（阶梯 / 模型切换 / Compaction，见下文）；`gates.js` 验证会话门控对齐 TUI（见下文）；`attachments.js` 验证图片附件链路（见下文）；`mobile.js` 验证会话页的触屏外壳（见下文）。

```sh
node scripts/acceptance/conversations/browser.js \
  --base http://127.0.0.1:18081 \
  --token-file /private/server.token \
  --node NODE --agent AGENT \
  --output /absolute/new-acceptance-directory
```

执行节点需已就绪并具备所选身份的模型配置。脚本通过页面提交请求，核对持久化工具结果、受理耗时、浏览器错误及 HTTP 响应。输出目录须不存在；`result.json` 与截图保存验收结果。

## 会话门控 e2e（`gates.js`）

同一套真实浏览器 × 真实 server/agent × 脚本化回环 LLM 的骨架，逐项核对聊天台的 TUI 门控对齐：运行中被持住的回合里裸 `/plan` 切换被拒（忙提示、草稿保留、零受理 POST）、空闲 act 会话拒绝清空上下文（仅 plan 空闲可武装）、plan 空闲武装 5 秒倒计时（Esc 回撤原样退还草稿）→ 重新武装等到到期自动点火（POST 携带裸命令、横幅退场、工具栏芯片收敛回 act）。

```sh
PLATFORM_BIN_DIR=<含 opencoder-server 与 opencoder-agent 的目录> \
CHROME_PATH=/usr/bin/google-chrome \
node scripts/acceptance/conversations/gates.js --output /absolute/new-directory
```

- 构建要求与 `transcript.js` 相同（`--build-info` × `dist/` 摘要核对、闸门目录为输出目录的 0o755 同级）。
- 输出目录须不存在；`result.json`（构建信息、每场景结论、受理 POST 记录、LLM 请求）与逐步证据 `.txt/.png` 保存在其中。
- 由 `scripts/acceptance/ui/scope.js` 的 `chat-gates` 用例统一调度（同一 chat 页，紧跟 `chat-transcript`）。

## 图片附件 e2e（`attachments.js`）

同一套真实浏览器 × 真实 server/agent × 脚本化回环 LLM 的骨架，逐项核对聊天台的附图链路：📎 选择器把一张
PNG 读成 data URI 缩略图（`.oc-chat-attachment`，纯本地不发请求）；空 composer + 一张图片按 Enter 提交
（Sender 拒绝空文本，由输入包装器自行派发）——创建 POST 携带 `prompt: ''` 与
`images[0]`（`data:image/png;base64,` 开头），转录以 `img.oc-chat-image` 回放该用户轮次并等到脚本化回复；
同一会话第二轮「文本 + 图片」经 `/api/sessions/:id/prompt` 受理，条带只在受理成功后清空。

```sh
PLATFORM_BIN_DIR=<含 opencoder-server 与 opencoder-agent 的目录> \
CHROME_PATH=/usr/bin/google-chrome \
node scripts/acceptance/conversations/attachments.js --output /absolute/new-directory
```

- 构建要求与 `transcript.js` 相同（`--build-info` × `dist/` 摘要核对）。
- 输出目录须不存在；`result.json`（构建信息、每场景结论、受理 POST 记录、LLM 请求）与逐步证据
  `attachments-*.txt/.png` 保存在其中。
- 由 `scripts/acceptance/ui/scope.js` 的 `chat-attachments` 用例统一调度（同一 chat 页，紧跟 `chat-gates`）。

## 移动端真机模拟全链路 e2e（`mobile.js` + `mobile/*`）

同一套真实浏览器 × 真实 server/agent × 脚本化回环 LLM（`llmScript.js`）的骨架，开启触屏模拟（`isMobile` + `hasTouch` → `(pointer: coarse)`），按模块拆分在 `mobile/viewportMatrix.js`、`mobile/composerFlows.js`、`mobile/interactiveFlows.js`：
- **多机型视口矩阵**：覆盖 `375×667`（iPhone SE）、`390×844`（iPhone 14）、`412×915`（Android 主流）、`390×460`（软键盘弹起模拟）、`844×390`（横屏）、`768×900` / `1280×800`（桌面零回归）及 `767px` 边缘切回；核对沉浸式单行顶栏高度 ≤52px、隐藏平台顶栏、0 横向溢出与触屏热区 ≥40–44px。
- **提需求与快捷交互闭环**：唯一在线节点自动绑定、左侧 Drawer（`min(86vw, 340px)` × `100dvh`、零内边距、「切换页面」折叠区）、`Enter` 换行不误发与刷新草稿恢复、点击发送与「新建对话」/抽屉重开、触屏快捷动作条与 Bottom Sheet（`/config`、`$mobile-demo`、`@plan`↔`@act`、`ModelModal` 搜索切换）、以及 >4 MiB 大图客户端自动压缩上传与 `ImageLightbox` 全屏预览。
- **队列 / 提问 / 子代理 / 弱网恢复**：队列新增/上移重排/删除/立即吸收、`QuestionModal` 不可误关 Bottom Sheet（≥44px 选项 + Esc 拒关）、`SubagentViewModal` 全屏下钻与 Steering、以及模拟断网/切后台远端完工后切回前台自动补齐快照与流式收敛。

```sh
PLATFORM_BIN_DIR=<含 opencoder-server 与 opencoder-agent 的目录> \
CHROME_PATH=/usr/bin/google-chrome \
node scripts/acceptance/conversations/mobile.js --output /absolute/new-directory
```

- 构建要求与 `transcript.js` 相同（`--build-info` × `dist/` 摘要核对）。
- 输出目录须不存在；`result.json`（构建信息、分视口实测数据与每场景结论、LLM 请求）与分视口/分场景截图 `mobile-*.png/.txt` 保存在其中。
- 由 `scripts/acceptance/ui/scope.js` 的 `chat-mobile` 用例统一调度并在 `scope.test.js` 校验子模块与视口矩阵登记完整。
