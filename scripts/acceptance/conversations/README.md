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

## 移动端外壳 e2e（`mobile.js`）

同一套真实浏览器 × 真实 server/agent × 脚本化回环 LLM 的骨架，视口 390×844 并开启触屏模拟（`isMobile` + `hasTouch`，与 `spa_responsive.js` 同参，`(pointer: coarse)` 生效）。逐项核对：页首只留「会话 N」触发按钮、无内联会话列表、文档与会话布局均无横向溢出、composer 完整落在视口内且位于转录之下、工具条按钮 / 触发按钮 / 发送按钮 ≥ 40 CSS px；触发按钮打开左侧 Drawer（`min(86vw, 340px)` × `100dvh`、body 零内边距）承载同一份 `.oc-chat-sidebar`（节点选择 + 会话列表），关闭后 DOM 移除；抽屉选节点 → 关闭 → 发送一条提示 → 转录出现脚本回复；触发按钮变为「会话 1」，在抽屉里选中该会话即关抽屉、快照重载且回复仍在；视口实时改为 768px 换回内联侧栏（无触发按钮、无抽屉），767px 回到触屏外壳。

```sh
PLATFORM_BIN_DIR=<含 opencoder-server 与 opencoder-agent 的目录> \
CHROME_PATH=/usr/bin/google-chrome \
node scripts/acceptance/conversations/mobile.js --output /absolute/new-directory
```

- 构建要求与 `transcript.js` 相同（`--build-info` × `dist/` 摘要核对）。
- 输出目录须不存在；`result.json`（构建信息、`shell` / `drawer` / `send` / `reopen` / `desktop` 每场景的实测尺寸与结论、LLM 请求）与逐步证据 `mobile-*.txt/.png` 保存在其中。
- 由 `scripts/acceptance/ui/scope.js` 的 `chat-mobile` 用例统一调度（同一 chat 页，紧跟 `chat-gates`）。

## 转录渲染 e2e（`transcript.js`）

真实浏览器 × 真实 `opencoder-server` + `opencoder-agent`，模型由脚本化回环 LLM（`llmScript.js`）扮演：脚本用命名闸门把模型卡在流中，逐个核对 TUI 对齐的中间态——阶梯（首个 in-flight step 零行 → `1 Step` → Say 退役阶梯与实时区 → 封口 `2 Steps` 可下钻）、运行中切换模型被拒（409 + 提示、无标记）与空闲切换后下一轮走新模型、Compaction（摘要流式为单个展开块 → 快照重建折叠为 `📝 Compaction (N lines)`、被概括的头部消失）。

```sh
PLATFORM_BIN_DIR=<含 opencoder-server 与 opencoder-agent 的目录> \
CHROME_PATH=/usr/bin/google-chrome \
node scripts/acceptance/conversations/transcript.js --output /absolute/new-directory
```

- 二进制须按 `scripts/platform/release/build.sh` 的方式从当前检出构建（注入 `OPENCODER_BUILD_COMMIT` 与 `OPENCODER_SPA_SHA256`）；脚本核对 `--build-info` 与当前 `dist/` 摘要。
- `CHROME_PATH` 仅在 Playwright 自带 Chromium 未安装时需要（`rules/05-ui-acceptance.md`）。
- 输出目录须不存在；`result.json`（构建信息、每场景事件计数、LLM 请求、页面重建所用的会话快照）与逐步证据 `.txt/.html/.png` 保存在其中；失败时附 `failure.*` 与 `failure-events.json`。
- 闸门目录是输出目录的 0o755 同级目录（节点 bash 工具以非特权 uid 运行，需可遍历）。
- 已登记为 `scripts/acceptance/ui/scope.js` 的 `chat-transcript` 用例，由 `ui/main.js` 统一调度。
