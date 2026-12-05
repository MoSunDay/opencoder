Commit: d0e87cbca

# web 模块

axum HTTP + SSE 会话管理与内嵌 React SPA。

## 索引

- `src/lib.rs` — `AppState` 装配与 `serve` 入口（Operator `config_home`、drain 栈）
- `src/api.rs`、`src/api_*.rs` — 各域 HTTP API
  （prompt/events/agents/dag/todo/team/…）；`map_broadcast_result`/`lag_payload`
  为 SSE 广播 lag 帧的共享 wire 契约（`error` + 数值 `lag` 标记）
- 会话写端点（web 交互对齐 TUI，见
  [changelog](../../../features/changelog/2026-12-04/web-queue-steer-now-and-panel-parity.md)）：
  `api_model.rs::post_model`（`POST /api/sessions/:id/model`——idle 立即生效 `{ok,model}`；
  running 经 `handle.model_switch_queue` 入队 `{ok,model,queued:true}`，drain 每轮请求边界吸收；
  `persist_default` 仅 idle 放行，codex 两路径 409）、
  `api_subagents.rs::post_subagent_cancel`（`POST …/subagents/:task_id/cancel`——仅 live
  token 触发才 200；404 未知/外域，409 非 Running / stale 无 token）、
  `api_inputs.rs::post_steer_now`（`POST /api/sessions/:id/steer`——TUI steer_dispatch 同表：
  running 软取消父轮、硬取消 live 子代理；idle 空 prompt drain；noop 零 token；node 会话 409）
- [sse_dag.rs](../../../crates/web/src/sse_dag.rs) — DAG 运行事件流（回放+直播、
  Last-Event-ID 续传、exact-seq 去重）；直播 `Lagged` 合成带 `lag` 标记的
  `error` 帧（id 复用回放头作重连游标），不再静默丢弃
- [api_transcript.rs](../../../crates/web/src/api_transcript.rs) — 会话完整展示消息块
  按序号与字节偏移读取
- `src/api_agents.rs`、`src/api_agent_resources.rs` — agent 目录/卡片与资源文件 API
- `src/api_dag_binaries*.rs`、`src/api_dag_workspace_nfs.rs` — 二进制版本池与
  只读 NFS 导出
- `src/api_project*.rs` — 项目、子项、TODO、Tag 共享处理器（Control 复用）
- [api_project_people.rs](../../../crates/web/src/api_project_people.rs) — 用户名目录
- [handle.rs](../../../crates/web/src/handle.rs)、`src/handle/`) — `SessionHandle` 与
  drain 生命周期
- [handle_lifecycle.rs](../../../crates/web/src/handle_lifecycle.rs) — SSE 订阅清零后的
  handle 回收
- `src/auth_mw.rs` — Bearer → Identity；`src/html.rs` 编译期内嵌 `spa/dist`
- `spa/src/` — React SPA（vitest）；修改页面后须重建产物
- [check-spa-drift.sh](../../../scripts/check-spa-drift.sh) — SPA 产物漂移检查
- [access/useServerAuth.js](../../../crates/web/spa/src/access/useServerAuth.js) —
  公开鉴权状态读取
- `admin/` — 后台管理页（用户；节点面板在 `fleet/nodes.jsx`）
- [login.jsx](../../../crates/web/spa/src/login.jsx)、`main.jsx`) — 登录与身份确认挂载
- [chat.jsx](../../../crates/web/spa/src/chat.jsx)、`chat/`、
  [conversationInput.jsx](../../../crates/web/spa/src/chat/conversationInput.jsx) —
  会话页与共享输入组件
- [chat/useTranscriptStream.js](../../../crates/web/spa/src/chat/useTranscriptStream.js) —
  流结束后合并执行结果与会话快照
- [stepsBlock.jsx](../../../crates/web/spa/src/stepsBlock.jsx) — Step 阶梯
  三级展开：纯用户控制、默认折叠（L0–L3 全部非受控）；运行中
  （`ladderRunning`，Say 之前）阶梯本身只渲染已落定 step
  （`steps/ladder.js::settledSteps` → `steps[..len-1]`；首个 in-flight step 期间零行、
  气泡也不出现——TUI `chat_steps.rs::settled_steps`），最后一步由 **`TurnLiveRegion`** 流式
  渲染（头部 `> streaming` 展开 / `▸ streaming` 收起，dim warn；
  默认展开，点击头行或 Ctrl/Cmd+L 收起，每个新 turn 重新展开；折叠仅
  用 `display: none` 隐藏主体，保留嵌套 `ToolContent` 的开合状态。主体
  仅 thinking + 与阶梯 L3 同款的 `ToolContent` 调用行，无 Step(k) 计数、
  无 Say 块）——面板在
  transcript 滚动容器**内**、消息列表之下，与消息共用滚动条；流式
  Say 由 `StreamingSay`（`state.pendingSay` 原文、无标记）渲染在同一
  滚动流的列表与面板之间，flush 边界落地为消息（text_delta 只累积
  不动 turns）；auto-stick 仅在贴近底部时跟随（手动上滚优先）；
  `findRunningStepsTurn` 从最新 turn 往回找 running steps turn（最新已
  settle 即无），settle 后实时区清空；与 TUI `chat_live_turn.rs` 同契约；Say 开始流式
  （`sayStreamingOf(pendingSay)`，首个**非空**分片）即退役整个 running 阶梯与实时区、
  只留原始 Say（TUI `chat_flatten.rs`）：`bubbleItems.js::itemsFromTurns(turns, sayStreaming)`
  丢弃零行的阶梯气泡（run 内仍有其它部件如吸收的 subagent 块时保留；subagent 块 key 用
  `bubbleItems.js::subagentKey` 的 `'subagent:'+id` 稳定 id，done 重建 / resync 后弹窗不串位），
  封口后以 `N Steps` 行 + Say 回归；夹在
  阶梯与其 Say 之间的 subagent 块对配对透明：`bubbleItems.js::itemsFromTurns`
  把 run 内 `subagent` 部分与 `sys` 同样吸收进同一气泡（保持块序），
  `transcript.jsx::AssistantTurnContent` 把该段渲染在头行**上方**（不切入 Say：
  头行与正文连续，见
  [changelog](../../../features/changelog/2026-11-27/subagent-section-above-say.md)）
- [steps/ladder.js](../../../crates/web/spa/src/steps/ladder.js) — 阶梯生命周期的
  纯函数门（`turnHasSay` / `ladderTurnRunning` / `settledSteps` / `ladderHidden`），
  stepsBlock 渲染、bubbleItems 过滤与 node 测试共用；对 null / 畸形 turn 全定义
- [reduce.js](../../../crates/web/spa/src/reduce.js)、
  [reduce/snapshot.js](../../../crates/web/spa/src/reduce/snapshot.js) — SSE 帧折叠
  （直播半边）与 store 快照回放（快照半边：`turnsFromMessages`、`snapshotTurns`、
  `resyncState`、`compactionSummaryOf`；`reduce.js` re-export 全部快照符号）。
  `📝 Compaction` 块：快照折叠为 `[Compaction, tail, continued]`（多个 summary 取最后，
  compacting 重建丢 `pendingEcho`），直播 `compaction_delta` 为单个展开块、`compaction`
  原位定稿保留 disclosure 并去掉快照孪生；`model_switched` / `agent_switched` 不留转录
  标记（TUI `compaction_block.rs` / `chat.rs` 同契约）
- [transcript.jsx](../../../crates/web/spa/src/transcript.jsx)、
  [transcript/compaction.js](../../../crates/web/spa/src/transcript/compaction.js) —
  `TranscriptView`（`sayStreaming`）、`CompactionContent`（折叠头 `📝 Compaction (N lines)` /
  展开头 `📝 Compaction`，正文展开前不挂载，Ctrl/Cmd+L 重置）与 `LiveTranscriptFlow`
  （TranscriptView + `StreamingSay` + `TurnLiveRegion`：ChatPanel、`fleet/detail.jsx` 执行
  详情、`dag/step/agentTranscript.jsx` 共用的直播流）；见
  [changelog](../../../features/changelog/2026-11-30/spa-tui-render-parity.md)
- [subagentFold.js](../../../crates/web/spa/src/subagentFold.js)、
  [subagentBlock.jsx](../../../crates/web/spa/src/subagentBlock.jsx) — subagent 块的
  转录级统一披露（TUI `toggle_subagents` 同契约）：`TranscriptView` 持有唯一的
  `{ open, toggle }`（默认收起）经 `SubagentFoldContext` 下发，每个 subagent 头部显示
  阶梯同款 `❯`/`▸`（`stepsBlock.jsx::disclosureIcon`），点击任一头部即同时开 / 合全部
  subagent 块（`[→ view]` 阻止冒泡，打开子会话完整视图弹窗；restored 头部摘要 120 字上限 + 省略号，展开无事件时保留摘要与 `[→ view]`）；done 重建 / resync 按块 id 合并旧 live 块的 `events`/`usage`（`reduce.js::carrySubagentLive`，展开不再空白）；`failed` 且 result 为 `cancelled` 映射灰 `cancelled`，刷新后不渲染红 error；`completionState` 透传 `subagents`，🤖 块重建不塌；Ctrl/Cmd+L 与 `⤒ 收起` 走同一
  `collapseAll`：bump epoch 重挂气泡并把 subagent 披露置为收起（见
  [changelog](../../../features/changelog/2026-11-27/subagent-fold-toggle.md)）
  running 块另有行级 `✕ cancel`（`subagentCancel.js` 双击确认状态机：首击武装 ` ✕ again? `
  1.5s、窗内再击才 POST `/subagents/:task_id/cancel`，成功乐观置灰、失败恢复链接，见
  [changelog](../../../features/changelog/2026-12-04/web-subagent-single-cancel-double-click.md)）
- [subagentView.jsx](../../../crates/web/spa/src/subagentView.jsx) — subagent
  子会话完整视图（`SubagentViewModal`，宽 `min(96vw, 1100px)`，标题
  `← back · 🤖 name · status`）：主体复用 `LiveTranscriptFlow`，优先父转录 turn
  携带的 `events`（零请求），否则回放 `GET /api/sessions/:child/events?after=0`，
  `transcript_reset` 以快照重建（与主转录 resync 同语义）。恢复链路单一事实源
  `chat/useTranscriptStream.js::subagentTasksOf`（`GET /api/sessions/:id/subagents`，
  并行读取、失败静默退回扁平行）：done 重载、断线 resync 与空闲会话 `openDialog`
  三条路径都把记录并入 `reduce/snapshot.js::turnsFromMessages`，刷新后 🤖 块
  （child id / status / summary）无需等下一次流事件（见
  [changelog](../../../features/changelog/2026-12-02/spa-subagent-full-view-and-refresh-restore.md)）。
  块名与弹窗标题显示存储别名（store v43 `name` 列）：`reduce/snapshot.js::subagentTurnOf`
  读 `record.name || record.kind || 'subagent'`（`/api/sessions/:id/subagents` 的
  `task_json` 携带 `name`），`subagentView.jsx` 标题读 `t.name`，见
  [changelog](../../../features/changelog/2026-12-03/subagent-result-readback-and-random-name.md)
- [queuePanel.jsx](../../../crates/web/spa/src/queuePanel.jsx) — 队列面板
  （pending 行 + `›`「立即吸收」接 `POST /api/sessions/:id/steer`，按 action 映射中文 toast 并
  刷新；`stopPropagation` 防头部折叠误触；0→N 自动展开）
- [modelModal.jsx](../../../crates/web/spa/src/modelModal.jsx) — 模型选择弹窗
  （idle `{ok,model}` → 「模型已切换」；running `{queued:true}` → 「模型将在下一次请求生效」；
  拒绝 → 错误 toast 且弹窗不关）
- [chat/modelNotice.js](../../../crates/web/spa/src/chat/modelNotice.js) — applied 帧 → toast
  纯函数（`ModelOverrideApplied` ok/err、`ConfigReloadApplied` err→提示、ok 静默），由
  `chat/useTranscriptStream.js` 的 `onFrame` 接线；`agent_switched` 帧经可选
  `onAgentSwitched` 外呼（`queue_consumed` 仍驱动面板刷新）
- [chat/inputAttempt.js](../../../crates/web/spa/src/chat/inputAttempt.js) — 人工输入 ID
  的生成与重试规则
- [nav.js](../../../crates/web/spa/src/nav.js)、
  [shell/brandNav.jsx](../../../crates/web/spa/src/shell/brandNav.jsx)、
  [shell/categoryTabs.jsx](../../../crates/web/spa/src/shell/categoryTabs.jsx) —
  平台导航分类；头部品牌菜单只列一级导航（tab），每个分类一项（图标 + 分类名，
  hover/click），选择后进入该分类首页；Sider 只保留当前分类 Menu，移动端为
  分类 tabs + Select
- `project/` — 项目/子项/TODO/Tag 表格、表单、看板与评论
- [project/navigation/links.js](../../../crates/web/spa/src/project/navigation/links.js)
  — `project/initiative/todo` 定位编解码
- `project/summary/` — 现状展示、历史与恢复
- [todoDrawer.jsx](../../../crates/web/spa/src/project/todoDrawer.jsx)、
  `project/execute/` — TODO 能力派发与关联
- `fleet/`、`schedule/` — 执行表、节点与定时任务页
- [fleet/navigation/](../../../crates/web/spa/src/fleet/navigation/links.js) — 执行深链
  定位与历史
- [ui/requests/query.js](../../../crates/web/spa/src/ui/requests/query.js) — 读取请求
  取消、迟到响应丢弃与错误状态
- [ui/tableLoading.js](../../../crates/web/spa/src/ui/tableLoading.js)、
  [ui/usePoll.js](../../../crates/web/spa/src/ui/usePoll.js) — 表格 loading 约定与
  可见性感知轮询
- `ui/runContent/` — 安全 Markdown、字段树与产物下载
- `agents/`、[agentDetail.jsx](../../../crates/web/spa/src/agentDetail.jsx) — Agent 资源
  编辑入口
- `dag/` — DAG 编辑器、运行页与动态步骤
- `brain/workbench/` — Brain 计划编辑与运行工作台
- [brainPanel.jsx](../../../crates/web/spa/src/brainPanel.jsx) — 能力目录管理
- [theme.js](../../../crates/web/spa/src/theme.js) — antd 主题配置
- `harness/` — Codex 默认配置与档案编辑
- [Ontology 前端](ontology.md) — 五页面前端（图谱、实体、类型、关系与
  数据保鲜，面板挂载见 `spa/src/ontology/panels.tsx`）；
  接口与存储见 [ontology](../../ontology/index.md)
- 验收入口：[ui/main.js](../../../scripts/acceptance/ui/main.js)、
  [project/](../../../scripts/acceptance/project/README.md)、
  [brain/ui/](../../../scripts/acceptance/brain/ui/history.js)、
  [conversations](../../../scripts/acceptance/conversations/README.md)（会话 e2e：`browser.js`
  身份 / 工具 / 续聊；`transcript.js` 转录渲染对齐 TUI——阶梯、模型切换、Compaction）

## 相关

- [control](../../platform/control/index.md)、[brain](../../orchestration/brain/index.md) —
  Brain 校验/快照发布/执行在后端
- [动态 DAG 步骤](../../../crates/dag/src/dynamic.rs)
- [DAG 能力](../../../features/platform/dag/index.md)、
  [执行约定](../../../rules/04-dag-execution-contract.md)
- [UI 验收约定](../../../rules/05-ui-acceptance.md)
