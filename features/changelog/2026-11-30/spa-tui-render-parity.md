# SPA：会话转录渲染对齐 TUI——Compaction 折叠块、Say 流式退役阶梯并隐藏 in-flight step、去掉 model / agent 切换标记

一句话：Web SPA 的会话转录（ChatPanel、执行详情、DAG agent 步骤回放）改按 TUI 的同一套生命周期渲染：
(1) `📝 Compaction (N lines)` 折叠块——快照重建折叠为 `[Compaction, tail, continued]`，直播 `compaction_delta`
展开为**单个**块、`compaction` 原位定稿并去掉快照孪生；(2) 运行中阶梯只渲染已落定 step（首个 in-flight step
期间零行，step 只在实时区流式），Say 的首个非空分片到达即退役整个阶梯与实时区，只留原始 Say；
(3) `model_switched` / `agent_switched` 不再往转录写 `model → X` / `agent → X` 标记，只封口流式 Say。
`reduce.js` 按职责拆出 `reduce/snapshot.js`（快照半边）、`steps/ladder.js`（纯阶梯生命周期门）与
`transcript/compaction.js`（块文本助手）；对外接口、API 与事件契约不变。
后续补齐的真实浏览器 e2e（见「e2e 实测」）暴露出 store 快照折叠从不触发的缺陷，已一并修复（仅 SPA，API / SSE 不变）。

## 背景与决策

- 用户要求「Web 对其 TUI 渲染」。TUI 参考实现：`crates/tui/src/chat_steps.rs::settled_steps`（运行中阶梯渲染
  `steps[..len-1]`，空则零行）、`chat_flatten.rs`（follower Say 开始流式即退役整个阶梯，封口后以 `N Steps: preview`
  回归）、`chat_live_turn.rs`（Say 开始即清空实时区）、`compaction_block.rs`（折叠头 / 展开头、流式块追加、
  定稿覆盖并保留 disclosure）、`chat.rs`（`ModelSwitch` / `AgentSwitch` 只跑 `finalize_assistant`，无转录标记）、
  `session_ui/replay.rs::compaction_summary_of`（`synthetic && role == User && text.strip_prefix("[Conversation summary so far]").strip_prefix('\n')`）。
- 决策（按预先写好的 brief 默认值）：
  - 阶梯退役 + 隐藏 in-flight step 做；快照折叠形状 `[Compaction, tail, continued]`（最后一个 summary 之前的历史被概括，
    之后保留；多个 summary 只保留最后一个）。
  - `agent → X` 与 `model → X` 两个标记都去掉（切换在选择时已经宣告，转录里不再重复）。
  - Compaction 块完整落地：折叠头 `📝 Compaction (N lines)`（正文不挂载）、展开头 `📝 Compaction` + 等宽正文；
    流式块默认展开，用户中途的开合状态在 `compaction` 定稿时保留；Ctrl/Cmd+L 重置为折叠。
  - `sayStreaming = pendingSay.trim().length > 0`：仅空白的首个分片**不**退役（测试钉住；见「有意差异」）。
  - 退役后零行的阶梯气泡由 `bubbleItems.js::itemsFromTurns(turns, sayStreaming)` 丢弃，除非该 run 还承载其它部件
    （如吸收进来的 subagent 块）；位置索引保留，邻近气泡 key 不变。
  - 直播路径从不设置 `sayActive`（Say 走 `pendingSay`），因此 `N Steps: preview` 头行形态只出现在手工构造的 fixture；
    flush 之后头行是普通 `N Steps`，Say 正文在其下。
  - 执行详情（fleet）与 DAG agent 步骤回放同样改走直播流 `transcript.jsx::LiveTranscriptFlow`，否则 in-flight step
    在这些面上不可见。
  - `reduce.js` 迭代已接近 800 行上限：按职责拆成三个纯函数模块，`reduce.js` 继续 re-export 快照符号，`useTranscriptStream.js` /
    `chat/stream/completion.js` 的导入路径不变。

## 变更

| 区域 | 内容 |
|------|------|
| `crates/web/spa/src/steps/ladder.js`（新，69 行） | 纯函数生命周期门：`turnHasSay`（仅非空 text 部分算 Say，图片标记不算）、`ladderTurnRunning`（有 Say → `sayActive`；否则 `progressActive`，旧 fixture 回退到「有未完成调用」）、`settledSteps(turn, sayStreaming)`（非 running → `null` 渲染全部；`sayStreaming` → `[]`；否则 `steps.slice(0, -1)`；接受 `kind` 为 `steps` 或 `assistant_turn`）、`ladderHidden`；对 null / 畸形 turn 全定义 |
| `crates/web/spa/src/reduce/snapshot.js`（新，410 行） | 从 `reduce.js` 迁出快照半边：`emptyStream`、`blockToTurns`、`turnsFromMessages`、`snapshotTurns`、`findOpenTool`、`fmtValue`、`num`、`usageFromMessages`、`ensurePendingEcho`、`resyncState`。新增 `COMPACTION_SUMMARY_PREFIX`、`compactionSummaryOf`（与 `replay.rs::compaction_summary_of` 同契约）；`turnsFromMessages` 把 summary 渲染为**一个** `{kind:'compaction', text, streaming:false}` turn 并丢掉被概括的头部（多个 summary 取最后一个）；`snapshotTurns` 返回 `{ turns, compactedPrompt }`，`compactedPrompt` = 最后一个 summary 在最后一个 user echo 之后；`resyncState` / `ensurePendingEcho` 在 compacting 重建时丢弃 `pendingEcho`，clear-context 重建保留 |
| `crates/web/spa/src/reduce.js`（552 行） | `compaction_delta` → 先 `flushPendingSay`，再追加到末尾的 `streaming:true` 块或新开展开块（绝不每块一行 sys）；`compaction` → 覆盖末尾流式块（`streaming:false`，disclosure 不动），否则若已有同文本的已定稿块（快照先落地的孪生，位置不限）则不再追加，否则追加折叠块；`agent_switched` / `model_switched` → 仅 `flushPendingSay` + `flushPendingThink`，不追加任何 turn。re-export `reduce/snapshot.js` 的全部公共符号 |
| `crates/web/spa/src/stepsBlock.jsx`（462 行） | `sayStreamingOf(pendingSay)`、`SayStreamingContext`；`StepsContent` 在 running 时只渲染 `settledSteps`（空数组 → `return null`），否则渲染全部；`findRunningStepsTurn` 在 `settledSteps(turn, false) === null` 时返回 null；`TurnLiveRegion({ turns, sayStreaming })` |
| `crates/web/spa/src/bubbleItems.js` | `itemsFromTurns(turns, sayStreaming = false)`：丢弃 `ladderHidden` 的独立 `steps` 项，以及 `say.length === 0` 且阶梯隐藏的 `assistantTurn` 项；其它部件仍在则气泡保留 |
| `crates/web/spa/src/transcript.jsx`（408 行） | `CompactionContent`（antd Collapse，`data-compaction-block` / `data-compaction-body`，默认折叠）、`BUBBLE_ROLES.compaction`、`TranscriptView` 新增 `sayStreaming`、`LiveTranscriptFlow({ turns, pendingSay, usage, status, error, emptyText })` = `TranscriptView` + `StreamingSay` + `TurnLiveRegion` |
| `crates/web/spa/src/transcript/compaction.js`（新） | `compactionLineCount`（镜像 Rust `str::lines()`：末尾换行不多算一行，CRLF 算一个换行）、`compactionHeader(text, open)` |
| `crates/web/spa/src/chat.jsx` | 内联 `sayStreaming = pendingSay.trim().length > 0`，传给 `TranscriptView` / `StreamingSay` / `TurnLiveRegion` |
| `crates/web/spa/src/chat/useTranscriptStream.js`、`chat/stream/completion.js` | 快照重建改用 `snapshotTurns` 的 `{ turns, compactedPrompt }`，`ensurePendingEcho(..., { dropEcho: compactedPrompt })` |
| `crates/web/spa/src/subagentBlock.jsx` | 子会话 compaction 行复用 `compactionHeader`（单行闭合头）；回放弹窗收到子会话 `transcript_reset` 时从子会话 store 快照重建（`GET /api/sessions/:child`） |
| `crates/web/spa/src/fleet/detail.jsx`、`dag/step/agentTranscript.jsx` | 执行回放改用 `LiveTranscriptFlow`，传 `live?.pendingSay` |
| `crates/web/spa/src/reduce/snapshot.js`、`reduce.js`、`chat.jsx`、`chat/useTranscriptStream.js`、`chat/stream/completion.js`、`subagentBlock.jsx` | **e2e 修复**（见「e2e 实测」）：`foldedMessages(messages, meta)` 把 store 快照折叠成 TUI resume 后持有的 `[summary message, tail]`（`meta.summary_seq > 0 && handoff_seq == null`；无 summary 文本则仅尾部、不渲染块；输入不变）；`snapshotTurns(messages, meta)` / `resyncState({ messages, meta, … })` 先经它折叠；`reduce.js` 新增导出 `foldedMessages`；`chat.jsx` 打开路径 `turnsFromMessages(foldedMessages(msgs, meta))`（`usageFromMessages` 仍按原始行统计），`reloadAfterDone` / `onResync` / `completionState` / 子会话回放重建一律传入 `meta`。API 与 SSE 不变 |
| `scripts/acceptance/conversations/transcript.js`（新，362 行）、`llmScript.js`（新，154 行）、`sse.js`（新，37 行）、`scripts/acceptance/ui/scope.js`、`scripts/acceptance/conversations/README.md` | 真实浏览器 e2e 用例 `chat-transcript`（页面 `chat`；ladder / switch / compaction 三场景）：逐步断言 `innerText` + 截图，记录每个 `GET /api/sessions/:id` 响应形状到 `result.json` 的 `snapshots`（成功与失败路径都记） |
| `crates/web/spa/dist/static/app.js` | 由「HEAD + 本次改动」的干净镜像重建（`app.css` / `index.html` 无变化，见「实测结果」）；e2e 修复后在主工作区再次重建（HEAD `615534996` + 本次改动，`scripts/check-spa-drift.sh` 无漂移，dist 摘要 `89395587…`） |

## 行为

1. **Compaction 块**：快照重建后 summary 在持久化位置渲染为折叠头 `📝 Compaction (N lines)`（正文不挂载），点击展开为
   `📝 Compaction` + 等宽正文，再点收回计数；Ctrl/Cmd+L 把已展开块重置为折叠。直播中 `compaction_delta` 打开**一个**
   展开块并持续追加，`compaction` 帧原位定稿（用户中途收起则保持收起）；快照已先行落地的同一 summary 不再堆叠孪生。
   折叠头位于被保留的尾部与继续输出之上。
2. **运行中阶梯**（Say 之前）：`N Steps` 行只计数已落定 step（`N-1`）；首个 in-flight step 期间既无 `N Steps` 行也无气泡，
   step 只在实时区 `> streaming` 流式；step 落定后以完整 `N Steps` 行回到阶梯。
3. **Say 流式**：首个非空 Say 分片到达时整个 running 阶梯 + 实时区退役，只剩原始 Say；下一次 tool call 或终态封口 sub-turn 后，
   以一条折叠 `N Steps` 行 + 其 Say 回归。
4. **切换**：`model_switched` / `agent_switched` 在转录中不留任何标记；流式 Say 照常落地。
5. **执行详情 / DAG agent 步骤回放**：与 ChatPanel 同一条直播流（流式 Say + 实时区 + 退役规则）。

与 TUI 的有意差异：

- 无 `> subagents` 头行（SPA 的 subagent 块自带转录级披露，见 11-27 `subagent-fold-toggle.md`）。
- `[tok cost]` 仅 TUI 有（SPA 以 `UsageFooter` 呈现）。
- 仅空白的首个 Say 分片不退役阶梯（TUI 在首个 delta 即开 Say 块）；非空分片到达后行为一致。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 快照 summary 识别（`replay.rs::compaction_summary_of`） | `unwraps only a synthetic user message whose text starts with the prefix + newline` | `crates/web/spa/src/reduce/compaction.test.js` |
| 直播折叠：`compaction_delta` 单个流式块 / Say 先落地 / 定稿块不再追加 / 原位覆盖保留 disclosure / 无流式块追加折叠块 / 去重复放孪生 / 折叠旧式顶层 think | `streams every chunk into ONE streaming block, never a sys row per chunk` / `the streaming Say lands first: the sealed sub-turn precedes the block (finalize_assistant)` / `a finalized block is never appended to: a new delta opens a fresh streaming block` / `` `compaction` overwrites the streaming block in place (disclosure stays the user's) `` / `` `compaction` without a streamed block appends a collapsed block (missing summary → "compacted") `` / `dedups the replay twin wherever it sits — continued output may land after it` / `` `compaction` folds a legacy top-level think run and lands the streaming Say first `` | `crates/web/spa/src/reduce/compaction.test.js` |
| 快照折叠：单个块 + 丢头部 / `[Compaction, tail, continued]` / 多 summary 取最后 / 无 summary 不变 / `compactedPrompt` / compacting 丢 echo、clear-context 保留 / resync 不重推不记忆 | `renders the summary as ONE compaction block at its persisted position and drops the summarized head` / `keeps the retained tail after the summary: [Compaction, tail, continued run]` / `several summaries keep only the latest one (everything before it is summarized)` / `an empty history / no summary leaves the walk unchanged` / `compactedPrompt: true when the last summary comes AFTER the last user echo` / `the compacting rebuild drops the remembered echo; a clear-context reset keeps it` / `resyncState: the echo is neither re-pushed nor remembered on a compacting rebuild` | `crates/web/spa/src/reduce/compaction.test.js` |
| **e2e 暴露的缺陷修复**——store 快照折叠：`foldedMessages(messages, meta)`（`resume.rs` 对齐）/ `snapshotTurns(messages, meta)` / `resyncState({ messages, meta, … })` | `rebuilds [summary message, tail] from the session row and drops the summarized head` / `keeps the rows untouched without a usable boundary (no meta / summary_seq <= 0 / handoff)` / `without summary text the head still drops and no block renders (resume loads only the tail)` / `resyncState folds the same way and never mutates the snapshot rows` | `crates/web/spa/src/reduce/compaction.test.js` |
| 真实浏览器 e2e：阶梯 / 模型切换 / Compaction 三场景（见「e2e 实测」） | `chat-transcript`（`ladder` / `switch` / `compaction`） | `scripts/acceptance/conversations/transcript.js` |
| agent / model 切换不留标记、不碰 compaction 块 | `add no transcript marker and never touch a compaction block` | `crates/web/spa/src/reduce/compaction.test.js` |
| 切换帧：Say 落地、无标记 turn | `agent_switched and model_switched add no transcript marker` | `crates/web/spa/src/reduce.test.js` |
| 直播 `compaction_delta` 单展开块 | `compaction_delta streams ONE expanded compaction block (never a sys row)` | `crates/web/spa/src/reduce.test.js` |
| 阶梯门：`turnHasSay` / `ladderTurnRunning` / `settledSteps`（`steps[..len-1]`、首个 in-flight 零行、Say 流式退役）/ `ladderHidden` | `counts only non-blank text parts; image markers never close a turn` / `before the Say: the progressActive flag, falling back to the open-call test` / `after the Say: sayActive owns the running hint, progressActive is ignored` / `is total on null / malformed turns` / `null (render every row) when the ladder is not running or already has its Say` / `running: the settled prefix steps[..len-1] — the in-flight last step stays out` / `the first in-flight step renders ZERO rows (the live region is the only surface)` / `a Say streaming below the list retires the whole running ladder` | `crates/web/spa/src/steps/ladder.test.js` |
| 气泡过滤：首个 in-flight step 无气泡 / Say 流式退役全部 running 阶梯 / 其它部件保留气泡 / 位置 key 稳定 | `the first in-flight step renders zero rows: no assistantTurn bubble at all` / `a Say streaming below the list retires EVERY running ladder (sayStreaming)` / `keeps the bubble when another part still renders (a subagent block absorbed in the run)` / `other turns keep their place around a dropped ladder (keys stay stable)` | `crates/web/spa/src/bubbleItems.test.js` |
| 实时区：in-flight step 在实时区不在气泡 / 默认展开 / 点击收起 / Ctrl+L / settle 清空 / 流式 Say 在列表下方 / **Say 流式退役阶梯与实时区** / 阶梯 L1–L3 展开 | `running turn streams the last step in the live region below the list, not in a bubble` / `the streaming header is expanded by default and leads the running step body` / `clicking the streaming header collapses to ▸ streaming and hides the mounted body` / `Ctrl+L collapses the live region and streaming rerenders keep it collapsed` / `settle clears the region and the next running turn starts expanded` / `streaming Say rides the transcript flow BELOW the list — never inside the live region` / `a streaming Say RETIRES the running ladder and the region — only the Say block stays in the flow` / `StepsContent three-level drill-down` 11 项 | `crates/web/spa/src/stepsBlock.dom.test.jsx` |
| ChatPanel 真实事件流：首个 in-flight step 无阶梯行 / N-1 计数 / Say 清空阶梯 + 实时区 + 气泡 / 下一次调用封口回归 / done 封口 / **仅空白首分片不退役** / 吸收的 subagent 块保住气泡 | `in-flight step (settled_steps)` 3 项 / `the Say's first chunk clears the `N Steps` row, the live region and the bubble — only the raw Say stays` / `the Say lands at the next tool call: the sealed sub-turn returns as ONE folded row + its Say; the fresh ladder's in-flight step takes the region` / `terminal done seals the sub-turn: the full `N Steps` row returns with its Say, no region, no streaming block` / `a whitespace-only first chunk does not retire anything (sayStreaming needs non-blank text)` / `an absorbed subagent block keeps its bubble while the ladder retires` | `crates/web/spa/src/ladderRetire.dom.test.jsx` |
| Compaction 块头文本（Rust `str::lines()` 语义 / 两种头形态） | `counts lines without a trailing-newline phantom` / `CRLF pairs are one break; non-strings count as empty` / `` collapsed: `📝 Compaction (N lines)`; expanded: `📝 Compaction` `` | `crates/web/spa/src/transcript/compaction.test.js` |
| Compaction 块 DOM：默认折叠不挂正文 / 点击展开再收回 / 持久化位置 / Ctrl+L 重置 / 流式展开且定稿保持 / 流式中收起存活 | `renders `📝 Compaction (N lines)` with NO body mounted until opened` / `click expands to `📝 Compaction` + the mono body; clicking again collapses with the count back` / `sits at its persisted position: folded head above the continued run` / `Ctrl/Cmd+L (collapse all) resets an opened block to the collapsed header` / `opens EXPANDED while streaming and the finalize rerender keeps it open with the complete text` / `a user collapse during streaming survives the finalize (disclosure is the user's)` | `crates/web/spa/src/compactionBlock.dom.test.jsx` |
| ChatPanel compacting `transcript_reset` 重建：折叠头置顶、echo 不重推、重放 `compaction` 不堆孪生 / 直播 `compaction_delta` → `compaction` | `the summary heads the rebuilt transcript as a collapsed block and the remembered echo is NOT re-pushed; a replaying `compaction` frame stacks no twin` / `live compaction_delta frames open ONE expanded block that the `compaction` frame finalizes in place` | `crates/web/spa/src/compactionBlock.dom.test.jsx` |
| 子会话 compaction 单行闭合头 / 弹窗 `transcript_reset` 从子会话快照重建 | `a child compaction block is ONE closed header line (TUI subagent compact density)` / `a child transcript_reset rebuilds the replay from the child store snapshot (compaction folded)` | `crates/web/spa/src/subagentBlock.dom.test.jsx` |
| DAG agent 步骤：in-flight step 在实时区，`done` 封口后可下钻 | `folds agent child-session frames into a TUI say/tool transcript` | `crates/web/spa/src/dag/step/step.dom.test.jsx` |
| 执行详情共享 Say/Step 阶梯（改走 `LiveTranscriptFlow` 后回归） | `execution detail shares the TUI Say/Step ladder` 3 项 | `crates/web/spa/src/fleet/detail/transcript.dom.test.jsx`、`liveTranscript.dom.test.jsx` 4 项 |

- 定向回归（最终 sanity，本轮）：`npx vitest run src/dag/step src/fleet/detail src/ladderRetire.dom.test.jsx
  src/compactionBlock.dom.test.jsx src/steps src/reduce` → 19 files / 216 passed / 0 failed。
- 定向回归（直接影响链路：导入 `transcript` / `bubbleItems` / `stepsBlock` / `chat` / `reduce` / `subagentBlock` /
  `fleet/detail` / `dag/step/agentTranscript` 的全部测试文件）：
  `npx vitest run src/agentsConfig.dom.test.jsx src/bubbleItems.test.js src/chat.dom.test.jsx src/chat
  src/compactionBlock.dom.test.jsx src/dag/graph.dom.test.jsx src/dag/step src/fleet/detail
  src/harness/transcript.dom.test.jsx src/ladderRetire.dom.test.jsx src/reduce.order.test.js src/reduce.parity.test.js
  src/reduce.responses.test.js src/reduce.test.js src/reduce src/saypairs.e2e.test.js src/sidebar.dom.test.jsx
  src/steps src/stepsBlock.dom.test.jsx src/subagentBlock.dom.test.jsx src/subagentFold.dom.test.jsx`
  → 36 files / 341 passed / 0 failed。
- 开发中期曾跑过一次全量 `npx vitest run`（217 files / 1597 passed，当时唯一失败为 DAG 步骤用例、已修复）；
  其后仅 `dag/step`、`fleet/detail`、`agentTranscript` 有改动，均已包含在上面的定向集中重验，未再重跑全量。
- Rust：未修改 Rust 源码，Clippy 不适用。
- 产物：主工作区 `scripts/build-spa.sh` 成功且 `scripts/check-spa-drift.sh` 无漂移，但主工作区含并行会话**未提交**的
  `ontology/pages/graph/useGraphObservation.ts` 改动（会进 bundle），因此提交的 `dist/` 改由「HEAD + 本次改动」的
  干净镜像重建（与 `check-spa-drift.sh` 相同的镜像方式，仅把该文件重置为 HEAD）：`app.js` 4,674,570 B、
  `app.css` 76,892 B、`index.html` 1,043 B；二次重建逐字节相同（可复现），且与 HEAD 的 `app.js` 不同
  （本次改动已进 bundle）。主工作区再跑 `check-spa-drift.sh` 报告的漂移仅来自该并行改动，由其提交时重建
  `dist/` 解决；上述定向测试均在主工作区运行，该并行改动不在这些测试文件的导入图内。
- 测试范围：本次修改及其直接影响的链路；未运行全站 UI 验收。
- e2e 修复后的定向回归：`npx vitest run src/reduce src/chat/stream src/chat/useTranscriptStream src/subagentBlock src/chat`
  → 15 files / 147 passed / 0 failed（修复触及 `snapshot.js` 的全部调用方）；Rust 未改。

## e2e 实测（真实浏览器 × 真实 server + agent）

- 入口：`scripts/acceptance/conversations/transcript.js`（Playwright 驱动系统 Chrome；模型由 `llmScript.js` 的脚本化回环 LLM 扮演，
  用命名闸门把模型卡在流中以核对中间态），在 `scripts/acceptance/ui/scope.js` 登记为 `chat-transcript`（页面 `chat`）。
  单独运行：`CHROME_PATH=/usr/bin/google-chrome PLATFORM_BIN_DIR=<含 opencoder-server / opencoder-agent 的目录>
  node scripts/acceptance/conversations/transcript.js --output <不存在的绝对路径>`（server `--port 0`，不触碰本机其它实例）。
  二进制须按 `scripts/platform/release/build.sh` 的口径从当前检出构建，`--build-info` 的 `spa_sha256` 须等于当前 `dist/` 摘要。
- 被测构建：`0.1.1 (615534996-dirty)`，`git_commit 615534996`，`spa_sha256 89395587…`（dirty = 二进制内嵌了本次尚未提交的 SPA 修复）。
- 结果：`{"result":"PASS","scenarios":["ladder","switch","compaction"]}`，两次独立运行一致（证据目录 `/tmp/oc-transcript-e2e-21`、`-22`，
  各含 `result.json` 与逐步 `.txt/.html/.png`）：
  - ladder：`ladder-1-first-step-in-flight`——首个 in-flight step 期间无 `N Steps` 行、无气泡，只有实时区 `> streaming` + `🔧 bash running`；
    `ladder-2-one-settled`——`1 Steps running`（只计已落定）+ 实时区 `💭 Thinking e2e-think-step-2` + 第二个 bash；
    `ladder-3-say-retires-ladder`——Say 首分片到达后阶梯与实时区全部退役，只剩 `e2e-say-part-1 xxxx…`；
    `ladder-4-sealed`——封口为 `2 Steps` + 完整 Say；`ladder-5-drilldown`——可下钻 `Step(1)` / `Step(2)`。
    线上计数：`tool_start 2 / tool_end 2 / reasoning_delta 1 / text_delta 203 / done 1`。
  - switch：运行中经模型选择器切换 → `POST /api/sessions/:id/model` 返回 `409 {"error":"model switch refused while drain running"}`，
    页面提示「切换模型失败」，转录无任何标记（`switch-1-refused-while-running`）；空闲切换成功（`模型已切换: alt/alt-model`），
    下一轮 `model_switched: 1`，转录直接续写、无 `model → alt-model` 行（`switch-2-sealed`）。
  - compaction：同一 turn 第 2 轮前触发（第 1 轮 `prompt_tokens: 100000` > 预算 80000）；线上计数
    `compaction_delta 3 / transcript_reset 1 / compaction 1 / status 2 / done 1`；`compaction-2-streaming` 为单个展开块，
    `compaction-3-folded` = `▸ 📝 Compaction (3 lines)` + `e2e-after-compaction` + `done`（被概括的头部不再出现），
    `compaction-4-expanded` 展开可见完整 summary 正文。
- 实测到的运行时事实（与断言一致，供后续用例复用）：
  - `GET /api/sessions/:id` 返回**原始** `messages` 行（被概括的头部仍在，无 `seq` 字段、无合成 summary 消息）+ `meta.summary` /
    `meta.summary_seq`；`summary_seq` 是被概括头部在 `messages` 里的 OFFSET（`load_messages_after` = `ORDER BY seq ASC … OFFSET ?`）。
    compaction 场景记录到的快照：`summary_seq 3` + 4 行（user / assistant / tool / assistant）。
  - 节点 bash 工具以非特权 uid 运行：闸门目录须是输出目录的 0o755 同级目录（`<root>-gates`，用例 `finally` 清理）；
    antd 6 的 CJK 按钮可访问名带空格（`模 型` / `确 定`）；EventSink 按 512 B / 8 KB 批量下发 delta，mock 在 `ladder:say`
    闸门前先发 200 个 `x` 才能保证 Say 可见；SSE 轮询批量投递，`transcript_reset` + `compaction` 可能与 `done` 同批到达——
    reset 重建与 done 后重建的折叠结果相同；compaction 只在同一 turn 的下一轮之前触发（跨 turn 不触发）。
- **e2e 暴露并修复的缺陷**：此前快照折叠只认 TUI 内存形态的合成 summary 消息（`compaction_message`，TUI resume 时由
  `crates/session/src/resume.rs` 重建），而 web server 的 `messages_response`（`crates/web/src/api.rs`）返回原始行 + `meta`，
  于是真实环境下 ChatPanel 的快照重建**从不**折叠——刷新 / reset / done 后被概括的头部重新出现（失败证据
  `/tmp/oc-transcript-e2e-19`、`-20` 的 `snapshots` 记录）。修复仅改 SPA：`reduce/snapshot.js::foldedMessages(messages, meta)`
  镜像 `resume.rs`（`summary_seq > 0 && handoff_seq == null` → `[summary message, …messages.slice(summary_seq)]`；
  无 summary 文本 → 仅尾部、不渲染块），`snapshotTurns` / `resyncState` 先经它折叠，所有 store 快照重建调用点传入 `meta`；
  `fleet/detail.jsx`、`todo/review/conversation/model.js` 等其它 `turnsFromMessages` 消费方未改。
- 已知环境问题（非本次引入）：`scripts/acceptance/ui/scope.js::verifyCoverage(ALL_PAGES)` 在 HEAD `615534996` 即抛
  `UI coverage mismatch: missing=ontologyFreshness`（`nav.js` 自 `4ac4659dd` 起含该页面，ontology 用例的 `pages` 未登记），
  整体 `ui/main.js` 在 HEAD 上因此无法起跑；本用例按 `ui/main.js` 的同一方式单独运行（同一 `PLATFORM_BIN_DIR`、同一
  `build_info` 校验），未改动该无关登记。

## Impact Surface 披露

- 无 Ontology 变更：未新增 / 修改公共能力、CLI、API 或依赖；SSE 事件与 `/api/sessions/:id` 快照读取不变
  （响应仍为原始 `messages` 行 + `meta`；SPA 现在额外消费既有字段 `meta.summary` / `meta.summary_seq`）。
- `reduce.js` 的公共导出保持不变（快照符号经 re-export 继续可用）；e2e 修复新增导出 `foldedMessages`，
  `snapshotTurns` / `resyncState` 增加可选 `meta` 参数（缺省时行为同前，向后兼容）。
- 新增验收用例 `chat-transcript`（`scripts/acceptance/ui/scope.js`），非 native、不需要 rootfs。
- `dist/` 为提交产物：线上生效需以本提交重建 server 二进制（SPA 由 `crates/web/src/html.rs` 编译期内嵌）。

## Related Docs

- [2026-11-09 tui-ladder-retires-on-say-stream.md](../2026-11-09/tui-ladder-retires-on-say-stream.md)（TUI 侧契约）
- [2026-11-27 subagent-compaction-fold.md](../2026-11-27/subagent-compaction-fold.md)
- [2026-11-27 tui-model-switch-marker-and-busy-gate.md](../2026-11-27/tui-model-switch-marker-and-busy-gate.md)
- [2026-11-27 subagent-section-above-say.md](../2026-11-27/subagent-section-above-say.md)
- [2026-11-27 subagent-fold-toggle.md](../2026-11-27/subagent-fold-toggle.md)
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
