Commit: b46a0b2f1

# web 模块

axum HTTP + SSE 会话管理与内嵌 React SPA。细节以代码为准；历史只在条目末尾留 changelog 链接。

## 索引

- `src/lib.rs` — `AppState` 装配与 `serve` 入口（Operator `config_home`、drain 栈）
- `src/api.rs`、`src/api_*.rs` — 各域 HTTP API（prompt/events/agents/dag/todo/team/…）；
  `map_broadcast_result` / `lag_payload` 为 SSE 广播 lag 帧的共享 wire 契约（`error` + 数值 `lag` 标记）
- 会话写端点（交互对齐 TUI）：
  - [api_model.rs](../../../crates/web/src/api_model.rs) `post_model`（`POST /api/sessions/:id/model`）：
    idle 立即生效 `{ok,model}`（`persist_default` 仅 idle 放行，保存失败回滚 session meta；codex 两路径 409）；
    running 经 `handle.model_switch_queue` 入队 `{ok,model,queued:true}`，由 runner 在每轮请求边界吸收，
    `handle/drain.rs` 仅 Shared pick 回写 `handle.overrides.model`（Act/Plan 落各自元数据槽）；pick 的模式按
    drain 实际 agent（`handle.active_agent`，回退 store meta）推导，不用残留的 `overrides.agent`
  - [api_subagents.rs](../../../crates/web/src/api_subagents.rs) `post_subagent_cancel`
    （`POST …/subagents/:task_id/cancel`）：仅 live token 触发才 200；404 未知 / 外域，409 非 Running / stale
  - [api_bg_shells.rs](../../../crates/web/src/api_bg_shells.rs) — 会话级 `/api/sessions/:id/bg`（合并持久化与内存运行态、不暴露宿主机 `output_path`）、`/bg/:bg_id/output`（强 `(session_id, bg_id)` 归属校验 + `line_window` 分页）与 `POST /bg/:bg_id/cancel`（对齐 `post_subagent_cancel` 404/409 语义、Viewer 403 / Editor 200、保留旧 `/api/bg` 向后兼容，经 Control fallback relay 透传）
  - [api_inputs.rs](../../../crates/web/src/api_inputs.rs) `post_steer_now`（`POST /api/sessions/:id/steer`）：
    running 软取消父轮 + 硬取消 live 子代理；idle 空 prompt drain；否则 noop 零 token；node 会话 409
    （见 [changelog](../../../features/changelog/2026-12-04/web-queue-steer-now-and-panel-parity.md)、
    [changelog](../../../features/changelog/2026-12-04/web-running-model-pick-queued.md)、
    [changelog](../../../features/changelog/2026-12-04/web-subagent-single-cancel-double-click.md)）
  - [api_images.rs](../../../crates/web/src/api_images.rs) 会话图片附件校验：`POST /api/sessions`、
    `/prompt`、`/subagents/:task_id/steer` 的 `images` 只接受 `data:image/(png|jpeg|jpg|webp|gif);base64` 与
    `http(s)` URL（单图解码后 ≤4 MiB、≤6 张、URL ≤4096 字符），base64 + 魔数校验在写入会话行 / pending
    input 之前完成，其余（本地路径、`file://`、`javascript:`、SVG、超限）400 且不留空会话；三条路由
    `DefaultBodyLimit` 36 MiB（nginx 样例同步 36m）。`create` 的 `prompt`/`images` 随创建经 `post_prompt`
    受理（Codex 不透传 `model`）
    （见 [changelog](../../../features/changelog/2026-12-07/web-image-attach.md)）
- [api_ops.rs](../../../crates/web/src/api_ops.rs) `patch_config`（`PATCH /api/config?scope=repo|global|env`）：默认 `repo`
  = core `Auto`（只写 repo 作用域，不再落全局）；`global` = `Global`、`env` = `EnvAware`（repo 选中的 Env，否则 repo）；
  非法 scope 400；patch 携带 repo-only 键 `project.env` 而 scope 为 `global`、或 `env` 命中活动 Env 时 400；保存后仍向
  所有 live handle 发 `ReloadConfig`，`GET /api/config` 不变（见
  [changelog](../../../features/changelog/2026-12-07/repo-scoped-config-and-env.md)）
- [sse_dag.rs](../../../crates/web/src/sse_dag.rs) — DAG 运行事件流（回放+直播、Last-Event-ID 续传、
  exact-seq 去重）；直播 `Lagged` 合成带 `lag` 标记的 `error` 帧（id 复用回放头作重连游标），不静默丢弃
- [api_transcript.rs](../../../crates/web/src/api_transcript.rs) — 会话完整展示消息块按序号与字节偏移读取
- `src/api_agents.rs`、`src/api_agent_resources.rs` — agent 目录/卡片与资源文件 API
- `src/api_dag_binaries*.rs`、`src/api_dag_workspace_nfs.rs` — 二进制版本池与只读 NFS 导出
- `src/api_project*.rs` — 项目、子项、TODO、Tag 共享处理器（Control 复用）；
  [api_project_people.rs](../../../crates/web/src/api_project_people.rs) 用户名目录
- [handle.rs](../../../crates/web/src/handle.rs)、`src/handle/` — `SessionHandle`（`model_switch_queue`、
  `active_agent`、drain 栈）与 drain 生命周期；
  [handle_lifecycle.rs](../../../crates/web/src/handle_lifecycle.rs) SSE 订阅清零后的 handle 回收
- [api_workspace.rs](../../../crates/web/src/api_workspace.rs) — 只读工作区索引/预览（`GET /api/workspace/files`、`GET /api/workspace/file`），拒绝 `..`/绝对路径/`.git`/符号链接越界；Control 中继对非 Admin 仅放行 GET/HEAD
- `src/auth_mw.rs` — Bearer → Identity；`src/html.rs` 编译期内嵌 `spa/dist` 与 PWA `static/manifest.webmanifest`
- `spa/src/` — React SPA（vitest）；修改页面后须重建产物；
  [check-spa-drift.sh](../../../scripts/check-spa-drift.sh) SPA 产物漂移检查
- [stepsBlock.jsx](../../../crates/web/spa/src/stepsBlock.jsx) — Step 阶梯三级展开：纯用户控制、默认折叠
  （L0–L3 全部非受控）；运行中（`ladderRunning`，Say 之前）阶梯只渲染已落定 step
  （`steps/ladder.js::settledSteps`；首个 in-flight step 期间零行，与 TUI `chat_steps.rs::settled_steps`
  同契约），最后一步由 `TurnLiveRegion` 流式渲染（头部 `> streaming` / `▸ streaming`，默认展开，点击头行
  或 Ctrl/Cmd+L 收起，每个新 turn 重新展开；主体仅 thinking + 与阶梯 L3 同款的 `ToolContent` 调用行，
  无 Step(k) 计数、无 Say 块）。面板在 transcript 滚动容器内、消息列表之下，与消息共用滚动条；流式 Say
  由 `StreamingSay`（`state.pendingSay` 原文）渲染在同一滚动流，flush 边界落地为消息，auto-stick 仅贴底
  跟随；`findRunningStepsTurn` 从最新 turn 往回找 running steps turn，settle 后实时区清空。Say 开始流式
  （`sayStreamingOf(pendingSay)`，首个非空分片）即退役整个 running 阶梯与实时区，封口后以 `N Steps` 行 +
  Say 回归（`bubbleItems.js::itemsFromTurns(turns, sayStreaming)` 丢弃零行阶梯气泡，subagent 块 key 用
  `subagentKey` 稳定 id；与 TUI `chat_live_turn.rs` / `chat_flatten.rs` 同契约）
- [steps/ladder.js](../../../crates/web/spa/src/steps/ladder.js) — 阶梯生命周期纯函数门（`turnHasSay` /
  `ladderTurnRunning` / `settledSteps` / `ladderHidden`），stepsBlock 渲染、bubbleItems 过滤与 node 测试共用
- [reduce.js](../../../crates/web/spa/src/reduce.js)、
  [reduce/snapshot.js](../../../crates/web/spa/src/reduce/snapshot.js) — SSE 帧折叠（直播半边）与 store
  快照回放（快照半边：`turnsFromMessages`、`snapshotTurns`、`resyncState`、`compactionSummaryOf`；
  `reduce.js` re-export 全部快照符号）。快照输入 `foldedMessages(messages, meta)` 按会话行 `summary` /
  `summary_seq` 把原始消息行重建成 `[summary, tail]`（与 `crates/session/src/resume.rs` 对齐，
  `/api/sessions/:id` 不以消息行携带摘要）。`📝 Compaction` 块：快照折叠为 `[Compaction, tail, continued]`
  （多个 summary 取最后），直播 `compaction_delta` 为单个展开块、`compaction` 原位定稿去孪生；
  `model_switched` / `agent_switched` 不留转录标记（TUI `compaction_block.rs` / `chat.rs` 同契约）
- [bgModel.js](../../../crates/web/spa/src/chat/bgModel.js)、[bgDrawer.jsx](../../../crates/web/spa/src/chat/bgDrawer.jsx)、[bgShellBlock.jsx](../../../crates/web/spa/src/bgShellBlock.jsx)、[useChatDrawers.js](../../../crates/web/spa/src/chat/useChatDrawers.js) — Web SPA `/bg` 命令与响应式抽屉（桌面右侧 Drawer / 移动端 Bottom Sheet、分页日志/复制、双击确认取消、只读隐藏写按钮、错误重试）、SSE `bg_shell_start`/`bg_shell_end` 实时流与刷新/重连并行恢复、状态栏「后台 N」胶囊、`liveBgCount` 门控及 Compaction 摘要上方 `▸ bg shells (N)` 默认折叠（见 [changelog](../../../features/changelog/2026-12-18/bash-timeout-and-bg-shell-parity.md)）
- [transcript.jsx](../../../crates/web/spa/src/transcript.jsx)、
  [transcript/compaction.js](../../../crates/web/spa/src/transcript/compaction.js) — `TranscriptView`
  （`sayStreaming`）、`CompactionContent`（折叠头 `📝 Compaction (N lines)` / 展开头 `📝 Compaction`，正文
  展开前不挂载，Ctrl/Cmd+L 重置）与 `LiveTranscriptFlow`（TranscriptView + `StreamingSay` +
  `TurnLiveRegion`：ChatPanel、`fleet/detail.jsx` 执行详情、`dag/step/agentTranscript.jsx` 共用的直播流）。
  run 内夹在阶梯与其 Say 之间的 subagent 块吸收进同一气泡，`AssistantTurnContent` 把该段渲染在头行上方
  （不切入 Say；见
  [changelog](../../../features/changelog/2026-11-27/subagent-section-above-say.md)、
  [changelog](../../../features/changelog/2026-11-30/spa-tui-render-parity.md)）
- [subagentFold.js](../../../crates/web/spa/src/subagentFold.js)、
  [subagentBlock.jsx](../../../crates/web/spa/src/subagentBlock.jsx) — subagent 块的转录级统一披露（TUI
  `toggle_subagents` 同契约）：`TranscriptView` 持有唯一 `{ open, toggle }`（默认收起）经 `SubagentFoldContext`
  下发，点击任一头部即同时开 / 合全部 subagent 块（`[→ view]` 阻止冒泡，打开子会话完整视图弹窗）；done
  重建 / resync 按块 id 合并旧 live 块的 `events` / `usage`（`reduce.js::carrySubagentLive`）；`failed` 且
  result 为 `cancelled` 映射灰 `cancelled`；Ctrl/Cmd+L 与 `⤒ 收起` 走同一 `collapseAll`。running 块另有行级
  `✕ cancel`（`subagentCancel.js` 双击确认：首击武装 ` ✕ again? ` 1.5s，窗内再击才 POST
  `/subagents/:task_id/cancel`，成功乐观置灰、失败恢复链接；见
  [changelog](../../../features/changelog/2026-11-27/subagent-fold-toggle.md)、
  [changelog](../../../features/changelog/2026-12-04/web-subagent-single-cancel-double-click.md)）
- [subagentView.jsx](../../../crates/web/spa/src/subagentView.jsx) — subagent 子会话完整视图（`SubagentViewModal`，
  标题 `← back · 🤖 name · status`）：主体复用 `LiveTranscriptFlow`，优先父转录 turn 携带的 `events`，否则
  回放 `GET /api/sessions/:child/events?after=0`，`transcript_reset` 以快照重建。恢复链路单一事实源
  `chat/useTranscriptStream.js::subagentTasksOf`（`GET /api/sessions/:id/subagents` 并行读取、失败退回扁平
  行）：done 重载、断线 resync 与空闲会话 `openDialog` 三条路径都并入 `turnsFromMessages`，刷新后 🤖 块
  即恢复。块名与弹窗标题显示存储别名（`reduce/snapshot.js::subagentTurnOf` 读
  `record.name || record.kind || 'subagent'`，`/subagents` 的 `task_json` 携带 `name`；见
  [changelog](../../../features/changelog/2026-12-02/spa-subagent-full-view-and-refresh-restore.md)、
  [changelog](../../../features/changelog/2026-12-03/subagent-result-readback-and-random-name.md)）；running 子代理底部提供实时 Steering 栏（`POST /api/sessions/:id/subagents/:task_id/steer`），窄屏以全屏 Drawer 承载；[chat/subtasksDrawer.jsx](../../../crates/web/spa/src/chat/subtasksDrawer.jsx) 承载 `/subtasks` 列表
- [queuePanel.jsx](../../../crates/web/spa/src/queuePanel.jsx) — 队列面板（pending 行支持编辑回填、↑/↓ 重排、移除与 `›`「立即吸收」`POST /api/sessions/:id/steer`，并发操作防重、错误自纠重拉与硬取消锁存横幅；0→N 自动展开）
- [modelModal.jsx](../../../crates/web/spa/src/modelModal.jsx) — 模型选择弹窗（idle `{ok,model}` →
  「模型已切换」；running `{queued:true}` → 「模型将在下一次请求生效」；拒绝 → 错误 toast 且弹窗不关）
- [chat/useTranscriptStream.js](../../../crates/web/spa/src/chat/useTranscriptStream.js) — 转录流 hook：
  流结束后合并执行结果与会话快照；`onFrame` 分发 `appliedNotice` / `agent_switched` / `queue_consumed`；监听 `visibilitychange`（切前台）与 `online`/`offline`，并发探活 `/api/sessions/:id` 与 `/seq` 决定 `sse.js::resume` 或 `reloadAfterDone` 收敛并同步唤醒 `QuestionModal` 轮询；[chat/useRunAttention.js](../../../crates/web/spa/src/chat/useRunAttention.js) 提供标题提醒与显式授权 Web Notification
- [chat/inputAttempt.js](../../../crates/web/spa/src/chat/inputAttempt.js) — 人工输入 ID 的生成与重试规则
- [access/useServerAuth.js](../../../crates/web/spa/src/access/useServerAuth.js) — 公开鉴权状态读取
- `admin/` — 后台管理页（用户；节点面板在 `fleet/nodes.jsx`）；
  [login.jsx](../../../crates/web/spa/src/login.jsx)、`main.jsx` — 登录与身份确认挂载
- [chat.jsx](../../../crates/web/spa/src/chat.jsx)、`chat/`、
  [chat/conversationInput.jsx](../../../crates/web/spa/src/chat/conversationInput.jsx) — 会话页（`ChatPanel`）
  与共享输入组件；会话门控对齐 TUI：运行中裸模式切换拒绝（草稿保留、含 live 子代理）、运行中 Enter 直走
  steer、忙时 `/compact` 拒绝、清空上下文 5s 武装确认（Esc 回撤原样退草稿，到期点火携带裸命令），队列入口
  「排队」按钮 + Tab 热键。模块拆分：[chat/sessionGates.js](../../../crates/web/spa/src/chat/sessionGates.js)
  纯函数门控（`control_cmd.rs`/`key_handler.rs`/`clear_confirm.rs`/`worker.rs` 对位）、
  [chat/useClearConfirm.js](../../../crates/web/spa/src/chat/useClearConfirm.js) 武装窗口 hook、
  [chat/ClearConfirmBar.jsx](../../../crates/web/spa/src/chat/ClearConfirmBar.jsx) 倒计时横幅、
  [chat/useSessionCommands.js](../../../crates/web/spa/src/chat/useSessionCommands.js) 命令车道（直接切换门控、
  `@` 菜单、`/compact` 忙拒）、[chat/ChatDialogs.jsx](../../../crates/web/spa/src/chat/ChatDialogs.jsx) 弹窗层（见
  [changelog](../../../features/changelog/2026-12-06/web-session-gates-and-queue-parity.md)）。
  图片附件：📎 选择 / 粘贴文件 / 粘贴 data URI 或 http(s) 图片 URL / 拖拽 → 缩略图条（单张删除、校验错误），
  纯图片草稿 Enter 与发送按钮均可提交 `prompt:''` + `images`（Sender 空文本禁用按钮时克隆 `disabled:false`），
  成功才清空、失败保留；清除上下文与图片互斥；转录把图片块渲染为 `img.oc-chat-image`（`safeImageSrc` 只放行
  data:image 与 http(s)）。模块：[chat/attachments.js](../../../crates/web/spa/src/chat/attachments.js) 纯函数
  （校验 / 读取 / 载荷 / 错误文案）、[chat/useChatAttachments.js](../../../crates/web/spa/src/chat/useChatAttachments.js)
  状态 hook、[ui/imageSrc.js](../../../crates/web/spa/src/ui/imageSrc.js) 安全 src 与指纹
  （见 [changelog](../../../features/changelog/2026-12-07/web-image-attach.md)）
  TUI 扩展面板与移动端沉浸壳：新增 [chat/sessionStatusBar.jsx](../../../crates/web/spa/src/chat/sessionStatusBar.jsx)、[chat/configEnvDrawer.jsx](../../../crates/web/spa/src/chat/configEnvDrawer.jsx)（`/config`/`/env`）、[chat/extensionsDrawer.jsx](../../../crates/web/spa/src/chat/extensionsDrawer.jsx)（`/skill`/`/mcp`）、[chat/planReviewDrawer.jsx](../../../crates/web/spa/src/chat/planReviewDrawer.jsx)（`/review` + `#file`）、[chat/promoteTodoSheet.jsx](../../../crates/web/spa/src/chat/promoteTodoSheet.jsx)（`/todo` + `chat/chatDeepLink.js`）。窄屏（`NARROW_SCREEN_QUERY` ≤767px）由 [shell/shellNavContext.jsx](../../../crates/web/spa/src/shell/shellNavContext.jsx) 隐藏平台头并折叠进左侧 Drawer，[chat/chatMobileNav.jsx](../../../crates/web/spa/src/chat/chatMobileNav.jsx) 呈现 ≤52px 单行顶栏（会话抽屉 + 快捷设置胶囊 + 新建）；[ui/useVisualViewport.js](../../../crates/web/spa/src/ui/useVisualViewport.js) 联动软键盘视口（`--oc-vvh`/`--oc-vv-offset-top`），[ui/responsiveSheet.jsx](../../../crates/web/spa/src/ui/responsiveSheet.jsx) 统一移动端 Bottom Sheet/全屏抽屉，[chat/mobileComposerActions.jsx](../../../crates/web/spa/src/chat/mobileComposerActions.jsx) 提供触屏快捷动作条与底部命令选择器，[chat/useDraftStorage.js](../../../crates/web/spa/src/chat/useDraftStorage.js) 按节点/会话持久化草稿，[chat/imageCompress.js](../../../crates/web/spa/src/chat/imageCompress.js) + [ui/imageLightbox.jsx](../../../crates/web/spa/src/ui/imageLightbox.jsx) 实现 >3.2 MiB 大图自适应压缩与全屏缩放预览，[chat/transcriptStage.jsx](../../../crates/web/spa/src/chat/transcriptStage.jsx) + [chat/useAutoStickScroll.js](../../../crates/web/spa/src/chat/useAutoStickScroll.js) 提供智能吸底、悬浮回到底部/新消息 FAB 与轻量连接态条（见 [里程碑 changelog](../../../features/changelog/2026-12-12/web-agent-tui-parity-and-mobile-milestone.md)）
- [nav.js](../../../crates/web/spa/src/nav.js)、
  [shell/brandNav.jsx](../../../crates/web/spa/src/shell/brandNav.jsx)、
  [shell/categoryTabs.jsx](../../../crates/web/spa/src/shell/categoryTabs.jsx) — 平台导航分类；头部品牌菜单
  只列一级导航（tab），每个分类一项，选择后进入该分类首页；Sider 只保留当前分类 Menu，移动端为分类
  tabs + Select
- `project/` — 项目/子项/TODO/Tag 表格、表单、看板与评论；
  [project/navigation/links.js](../../../crates/web/spa/src/project/navigation/links.js) `project/initiative/todo`
  定位编解码；`project/summary/` 现状展示、历史与恢复；
  [project/todoDrawer.jsx](../../../crates/web/spa/src/project/todoDrawer.jsx)、`project/execute/` TODO 能力
  派发与关联
- `fleet/`、`schedule/` — 执行表、节点与定时任务页；
  [fleet/navigation/](../../../crates/web/spa/src/fleet/navigation/links.js) 执行深链定位与历史
- [ui/requests/query.js](../../../crates/web/spa/src/ui/requests/query.js) — 读取请求取消、迟到响应丢弃与
  错误状态；[ui/tableLoading.js](../../../crates/web/spa/src/ui/tableLoading.js)、
  [ui/usePoll.js](../../../crates/web/spa/src/ui/usePoll.js) 表格 loading 约定与可见性感知轮询
- `ui/runContent/` — 安全 Markdown、字段树与产物下载
- `agents/`、[agentDetail.jsx](../../../crates/web/spa/src/agentDetail.jsx) — Agent 资源编辑入口
- `dag/` — DAG 编辑器、运行页与动态步骤
- `brain/workbench/` — Brain 计划编辑与运行工作台；
  [brainPanel.jsx](../../../crates/web/spa/src/brainPanel.jsx) 能力目录管理
- [theme.js](../../../crates/web/spa/src/theme.js) — antd 主题配置
- `harness/` — Codex 默认配置与档案编辑
- [Ontology 前端](ontology.md) — 五页面前端（图谱、实体、类型、关系与数据保鲜，面板挂载见
  `spa/src/ontology/panels.tsx`）；接口与存储见 [ontology](../../ontology/index.md)
- 验收入口：[ui/main.js](../../../scripts/acceptance/ui/main.js)、
  [project/](../../../scripts/acceptance/project/README.md)、
  [brain/ui/](../../../scripts/acceptance/brain/ui/history.js)、
  [conversations](../../../scripts/acceptance/conversations/README.md)（会话 e2e：`browser.js` 身份 / 工具 /
  续聊；`transcript.js` 转录渲染对齐 TUI——阶梯、模型切换、Compaction；`gates.js` 会话门控对齐——忙时裸切换
  拒绝、空闲清空拒绝、武装 5s 自动折叠；`mobile.js` + `mobile/{viewportMatrix,composerFlows,interactiveFlows}.js` 多机型移动端全链路——覆盖 375×667 / 390×844 / 412×915 / 390×460（软键盘）/ 844×390（横屏）/ 768×900 / 1280×800 及 767 切回，验证顶栏 ≤52px、0 横向溢出、节点自动绑定、Enter 换行与草稿恢复、快捷 Bottom Sheet、>4 MiB 大图压缩与 Lightbox、队列/提问/子代理 Steering 与断网切后台收敛；`attachments.js` 附图链路——选择器缩略图、纯图片
  Enter 的创建载荷、既有会话 prompt+images、条带清空；真实浏览器 + 脚本化回环 LLM，页面范围 `ui/scope.js` 的
  `chat-transcript`、`chat-gates`、`chat-attachments` 与 `chat-mobile`）

## 相关

- [control](../../platform/control/index.md)、[brain](../../orchestration/brain/index.md) —
  Brain 校验/快照发布/执行在后端
- [动态 DAG 步骤](../../../crates/dag/src/dynamic.rs)
- [DAG 能力](../../../features/platform/dag/index.md)、
  [执行约定](../../../rules/04-dag-execution-contract.md)
- [UI 验收约定](../../../rules/05-ui-acceptance.md)
