[feature] Web 聊天台会话门控对齐 TUI + 排队入口（排队按钮 / Tab）+ 会话页模块拆分

一句话：SPA 会话页（`chat.jsx`）补齐 TUI 的四类会话门控——运行中裸模式切换拒绝（父回合在途
或 live 子代理，草稿保留、零受理 POST）、运行中 Enter 直走 steer、忙时 `/compact` 拒绝、
清空上下文 5s 武装确认（Esc 回撤原样退草稿、窗口内 Enter 合并提前点火、到期点火携带裸命令
且不合并草稿）——并新增队列入口（「排队」按钮 + Tab 热键）；`chat.jsx` 按职责拆成
`chat/` 五个模块。受理侧 `POST …/steer`（排队晋升端点）纳入 admission 门禁。

## 背景

- TUI 侧契约已齐（`crates/tui/src/key_handler.rs` 运行中仅拦裸切换、`clear_confirm.rs` +
  `app_loop_confirm.rs` 武装窗口、`worker.rs::gate_switch(busy, subagents_running)` 与
  `/compact` 忙拒）；web 侧此前只对齐了队列面板与 steer-now 端点，门控缺失：忙时裸 `/plan`
  会被直接受理翻模式、清空上下文无武装确认、忙时 Enter 因 antd-x Sender `triggerSend`
  内建 `!loading` 守卫被静默吞掉（连 steer 都发不出）。
- `chat.jsx` 已超 900 行，门控逻辑再并入会无法维护，按职责先拆分再接线。

## 行为（不变量）

- G1 运行中（父回合在途 **或** 存在 live 子代理）裸模式切换（toolbar Segmented/Select、
  `@` 菜单、`/agent <name>` pick）一律拒绝：共享忙提示、受控值不翻、不产生任何 POST；
  Tab 与「排队」按钮仍可入队，执行由 runner 后台停驻门推迟。
- G2 运行中 Enter（无 shift/ctrl/alt/meta、非输入法合成）= steer 提交：composer 文本原样
  POST `delivery:'steer'`；复合命令 `/plan <task>` 同为 steer，不翻模式。
- G3 忙时 `/compact` 拒绝：不 POST、不重置流。
- G4 清空上下文（`/act_clear_context` 与旧写法 `/clear_context`）：仅 plan 空闲可武装——
  武装吞掉 composer 草稿、倒计时横幅（`aria-label="clear-confirm"`）；Esc 回撤原样退还
  草稿、无 POST；窗口内 Enter/确认把 composer 文本合并进命令（`mergeTyped`）提前点火；
  到期点火只携带裸命令（TUI `confirm_tick` 契约，typed 草稿留在 composer）；点火路径重查
  门禁，被拒不合并——恢复命令文本；act 空闲一律模式拒绝（「清空上下文仅 plan 模式空闲时
  可用」）；busy 文本 steer 原样透传（从不武装、从不拒绝）。
- G5 无会话（创建车道）不设门控：pick 仍本地暂存，Enter 走创建。
- Q1 排队入口：composer「排队」按钮 + Tab 热键 → `POST …/inputs` `delivery:'queue'`，
  队列折叠面板重读行、composer 清空。

## 实现

- 拆分（`crates/web/spa/src/`）：`chat/sessionGates.js` 纯函数门控（对位
  `control_cmd.rs`/`key_handler.rs`/`clear_confirm.rs`/`worker.rs`，无 React 无 fetch）；
  `chat/useClearConfirm.js` 武装窗口 hook（吞草稿/回退/提前点火/到期点火，点火统一走
  调用方 `onFire` 重查门禁）；`chat/ClearConfirmBar.jsx` 倒计时横幅；
  `chat/useSessionCommands.js` 命令车道（删除/fork/批注/compact/打断/`@` 菜单 + 直接切换
  门控）；`chat/ChatDialogs.jsx` 弹窗层。`chat.jsx` 只留 `ChatPanel` 装配。
- `composerKeyDown`（`conversationInput.jsx`）：busy + 非空草稿的 Enter 显式
  `preventDefault` 并 `send(input,'steer')`（绕开 triggerSend 的 `!loading` 守卫）。
- `fireClearCommand` 由 `useCallback([onNotice])` 改为普通函数：旧写法捕获首帧
  `dispatchSubmit`（`dialogSel` 为 null），武装点火被路由进创建车道而非 `/prompt`；hook 内
  以 per-render ref 持 `onFire` 保证点火拿到当帧闭包。
- `commandMenu.js`：`/act_clear_context` 与 `/clear_context` 描述更新（门控语义），命令
  kind 不变。
- `crates/control/src/admission.rs`：`session_http_requires_admission` 的 matches! 增补
  `"steer"`——排队晋升端点的载荷会变成 drain 上的新执行输入，与 `prompt` 同门；子代理
  `subagents/:id/steer` 原有匹配不变。

## 测试映射

| 功能 | 测试 | 文件 |
|------|------|------|
| 门控纯函数（切头解析/合并/武装/到期/横幅/切门/忙拒/steer 判定）22 例 | `sessionGates.test.js` | `spa/src/chat/sessionGates.test.js` |
| act 空闲清空拒绝 / plan 武装 + Esc 回撤 / 窗口内 Enter 合并 / 到期裸命令点火（fake timers）+ 草稿留存 / 点火重查门禁恢复命令 / busy 清空 steer / busy 裸 `/plan` 拒 / 忙 `/compact` 菜单行拒 | `sessionGates.clear.dom.test.jsx` 8 例 | `spa/src/chat/sessionGates.clear.dom.test.jsx` |
| 忙 toolbar 拒 / 忙复合 `/plan <task>`=steer / live 子代理拒切 + Tab 可排队 / 排队按钮 POST + 面板重读 / Tab 入队清 composer | `sessionGates.switch.dom.test.jsx` 5 例 | `spa/src/chat/sessionGates.switch.dom.test.jsx` |
| busy Enter=steer（重定向原 `!loading` 吞 Enter 用例，仍只一次创建 POST）；pendingEcho 重置用例改普通 prompt（清空文本会撞新门） | `chat.dom.test.jsx` 14 例 | `spa/src/chat/chat.dom.test.jsx` |
| steer 受理门禁 | `admission.rs` 内联测试（新增 `tail:"steer"` 断言，9 passed） | `crates/control/src/admission.rs` |
| 命令菜单描述 | `commandMenu.test.js` 19 例 | `spa/src/commandMenu.test.js` |

## 实测记录

- `npx vitest run src/chat/sessionGates.clear.dom.test.jsx src/chat/sessionGates.switch.dom.test.jsx src/chat/sessionGates.test.js` → 3 files / 35 passed。
- `npx vitest run src/chat.dom.test.jsx` → 14 passed；回归 11 文件（sessionGates、chatActions、
  chatMode、agentPick、queuePanel、modelNotice、chatClearAll、nodeSelection、initialization、
  subagentRestore、commandMenu）→ 101 passed。
- `cargo test -p opencoder-control --lib admission` → 9 passed；`cargo clippy -p
  opencoder-control --lib` 零警告。`cargo fmt -p opencoder-control --check` 的漂移均为
  `crates/web/src` 既有，`admission.rs` 本身无漂移。
- `scripts/build-spa.sh` + `scripts/check-spa-drift.sh` → `spa dist: no drift`。
- e2e `PLATFORM_BIN_DIR=<当前 dist 摘要钉入的二进制> CHROME_PATH=… node
  scripts/acceptance/conversations/gates.js` → PASS：busySwitch（被持住回合裸 `/plan` 拒绝，
  受理 POST 0）、idleClearMode（act 空闲清空拒绝，POST 0）、armedFold（武装→Esc 回撤→
  到期自动点火，折叠 POST 恰一条且为裸命令）。已注册 `scripts/acceptance/ui/scope.js` 的
  `chat-gates` 用例（`chat-transcript` 之后）；输出目录含 `result.json`（每场景结论、受理
  POST、LLM 请求）与逐步 `.txt/.png` 证据。
- 响应式 `spa_responsive.js --only Agent` 1920/1280/768/390 四档全 PASS
  （overflowing=0，含「Agent 配置」tab）。

## 边界（有意不变的部分）

- 无会话的创建车道不设门控（G5）；TUI 侧行为零改动；`/clear_context` 旧写法仅改描述与
  同门控接线，命令语义不变；antd-x Sender 默认 `triggerSend` 守卫保留——web 的 steer 语义
  由显式 `send(input,'steer')` 承担。
