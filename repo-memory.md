Commit: 024175736

# OpenCoder 逻辑地图

Rust 原生编码代理 workspace：`opencoder`（本地 CLI/TUI）、`opencoder-cli`（远程管理）、`opencoder-server`（版本与只读资源服务）、`opencoder-agent`（节点入口）。另有测试用途二进制 `mcp_mock_server`（crates/session）。

仓库只保留通用基建实现和说明；具体任务及其上下文通过运行时接入，遵循 [仓库范围约定](rules/08-infrastructure-scope.md)。

抽象口子：`Arc<dyn Store>`、`Arc<dyn ChatStream>`。细节见各模块索引，代码是最终事实。

## 模块索引

**foundation**

- [agents/core](agents/foundation/core/index.md) — 共享类型与 Config；Shared/Act/Plan 模型/生成参数覆盖、本地 Env 文件分层与保存路由；进程级模型按 `--model` > `OPENCODER_MODEL` > Resume/Fork 会话选择 > per-mode config，显式覆盖保留生成参数与 context overlay，显式 `Some(home)`/frozen/operator 加载隔离、非 `NotFound` I/O 错误 fail closed。
- [agents/llm](agents/foundation/llm/index.md) — OpenAI 兼容流式客户端 + `ChatStream` + `MockChatClient` + token 估算；pre-stream 重试 15 次、单次等待 ≤5 min。
- [agents/store](agents/foundation/store/index.md) — `Store` trait 与 Turso（WAL）主后端；Store、Fleet、TsRegistry、Ontology 共用 crates/database 的内嵌 turso 引擎（池打开即挂周期 PASSIVE checkpoint），全部写路径经 `database::busy` 的 BEGIN IMMEDIATE 有界 Busy 重试取跨进程写锁；schema 就绪的暖打开经只读版本探针跳过写锁引导。
- [agents/event](agents/foundation/event/index.md) — `opencoder-event`：事件日志、监听器、广播总线、触发执行与全局暂停门；纯内存、零存储引擎依赖；通用基建，未接生产 dispatcher。

**runtime**

- [agents/session](agents/runtime/session/index.md) — 会话运行时：drain 循环、工具注册、subagent、plan 写拦截、压缩、resume、cancel；按 Shared/Act/Plan 解析模型、生成参数与上下文限制，完整会话选择随 resume/fork 及关联新任务保留，Shared 选择立即优先于 `modes.shared.model`，`take_model_switch` 按完整有效模型去重事件；请求边界队列有两个 drain 点——`run_one_llm_call` 返回后（请求在途入队）与 `run_loop` 循环顶部工具执行 / idle drain 之后、下一请求构建前（工具阶段入队的 pick 不再晚一轮生效），上报先于使用它的请求、在途请求沿用开始时的模型/参数（见 features/changelog/2026-12-01/tui-model-pick-applies-before-next-request-and-notice-fades.md）；请求边界队列有终态退出契约——`run_loop` 的所有 Done / Error / 取消退出与 `?` 传播（`run_loop_one_shot`）都在终态帧前应用排队条目、不跨 turn 残留（见 features/changelog/2026-11-29/session-queued-changes-drain-before-terminal.md）；显式模型对模式感知行写 `{}`、legacy 行保持 `NULL`，Env reload 持久化目标 Shared 并清空全部会话选择，Store 错误传播且补偿模型行/内存状态；`task` 工具 `background: true` 分离子代理——结果经单一有界通道保序逐条注入父转录、每条独立评估压缩、run 空闲等待全部投递后才 `Done`，`BackgroundGuard` 在 run 任何出口取消仍存活后台任务，resume 不跨进程补投（Running 子代理照旧记 Cancelled），父 steer 仍取消含后台在内的所有运行中子代理（见 features/changelog/2026-12-01/background-subagent-delivery.md）；空闲边界与 drain 预消费 pop 队列前先探测 pending steer——steer 优先于队列、每次提交至多吸收一条待处理输入，steer 由循环顶 claim_steers 单独成轮、队列行顺延到下一空闲边界（见 features/changelog/2026-12-02/steer-priority-one-pending-input-per-submission.md）；`background` 默认内联——未设/false/非 bool 一律前台、批内并发且 run 等全批返回，仅显式 `true` 分离（父继续干活，结果逐轮注入），后台完成通知的模型可见正文只含结果文本、不再带提醒样板（见 features/changelog/2026-12-02/task-inline-default-and-background-notification-body.md）；懒行仅回滚确认本次新建的行，append 外键失败时按内存重建已删除会话行并重试；`task_result` 回读工具——父转录只留截断头、全文落 `subagent_tasks`（DB 唯一事实源），截断通知携带 `task_id` + offset（`truncate_result(text, limit, pointer)` 幂等：末行已是 `[truncated: first ` 即原样返回，行中截断 offset 重读该行），`task_result` 以 `read` 同款窗口语义（`tools/line_window.rs` 共享渲染：行号 / tab / 5000 token 预算 / resume footer）按父会话过滤分页读出，subagent 关闭时与 `task` 一起隐藏、act/plan/command ToolFilter 与 bash_guard 准入集放行（sidecar 无 store、独立会话 id，读不到任务，不放行），回读按 `(parent_session_id, task_id)` 身份对查行、截断指针仅在父工具集放行 `task_result` 时附带、任务落库/完成/取消一律按同一身份对写入（见 features/changelog/2026-12-04/subagent-task-identity-pair-and-readback-gating.md）；子代理任务入库生成 call_id 的 FNV-1a 确定性 `<形容词>-<名词>` 别名（撞名 `-2`/`-3` 去重，`prepare_launch` 变 async 先定名，取消/超时/panic 投递头仍带名），通知头 `background subagent <别名> (<id 前 8 位>) finished`（见 features/changelog/2026-12-03/subagent-result-readback-and-random-name.md）。压缩仅转写：`compact_inner`/`after_compaction`/persist patch（summary/summary_seq/summary_images/clear_handoff）对 `config`/`model_overrides_json`/agent 零写入，自动压缩（`compact_step`）与 TUI/web Compact 同——「压缩后 Act 落基础模型」须归因边界向量：显式进程模型 resume/`task` 清槽落库、`/env` reload（`apply_env_reload` 清全槽+重写行基值）、legacy NULL 行 resume 跳过 `modes.act/plan` overlay（`effective_config_for` 的 `(Act|Plan, None) => config.clone()`）、压缩 Done 后边界 `ReloadConfig{Full}` reconcile（不清槽）；钉子测试见 features/changelog/2026-12-05/model-slot-pollution-forensics-and-legacy-pin.md。；后台停驻门：`background.has_pending()` 为真期间 `idle_drain` / `drain_mode_step` 与循环顶 `claim_steers_after_background` 一律不消费 queued/steer 输入（行留 pending，run 停驻至全部结果注入；drain 模式按纯函数 `needs_llm` 先作答刚注入的结果，见 features/changelog/2026-12-05/background-subagent-gates-queued-input-and-mode-switch.md）
- [agents/shellguard](agents/runtime/shellguard/index.md) — shell 安全分类器：rable AST 判定、释放集仅 `/tmp`+`/dev/null`、fail-closed。

**frontend**

- [agents/local](agents/frontend/local/index.md) — 本地 CLI 前端：参数解析、headless、tmux 会话入口；进程级模型按 `--model` > `OPENCODER_MODEL` > Resume/Fork 的 Shared/Act/Plan 会话选择 > per-mode config，恢复后重应用同一显式胜者；新会话懒建，持久化失败传播并补偿磁盘与内存状态。`session list/show/export`、`todos list/show/events` 与 `ts -l` 只读打开（不取写者锁、不建库）；`ts -c`/`ts -d` 直接写入存活会话正打开的 store，无占用保留或等待策略。
- [agents/tui](agents/frontend/tui/index.md) — ratatui 交互界面。运行中 `/model`/`/config` 与模式切换都进入会话的请求边界队列、在下一次 LLM 请求前生效（runner 两个 drain 点兑现），UI 立即提交显示并以 runner 回执对账回滚，提示为瞬态 UI、不进转录；硬取消锁存：保留行绝不自动提交，只等显式提交或整视图替换；`/act`/`/plan` 切换 `AgentSwitch` 先于 `persist_agent`/`harness::prepare`，裸切换与 `/agent` 列表入口跳过全量 registry；运行中切换受 `worker::gate_switch(running, subagents_running)` 门禁——父回合在途或存在 live 子代理一律 busy flash 拒绝、不乐观翻牌（Tab 入队不受门控，执行由 runner 后台停驻门推迟）；压缩重建把无法挂回 spawning 消息的子代理记录/卡片保留在 `Compaction` 块上方（store-aware / 嵌套 store-free / remote 内联同一契约）。本地 Env 管理与 Provider 新增/编辑/删除统一磁盘/仅会话确认；Shared 会话选择立即优先于 `modes.shared.model`；`ApplySession`/`ReloadEnv` 仅成功 ack 后提交外层 config/client/chat，失败保留原运行态；`[tok cost]` 后台估算、`/task` New 继承、会话切换原子化等细节见模块条目。
- [agents/web](agents/frontend/web/index.md) — axum HTTP + SSE 会话管理 + 内嵌 SPA（Step 阶梯默认折叠、计数样式不变 + turn 实时区 `TurnLiveRegion` 位于 transcript 滚动容器内、消息列表之下、与消息共用滚动条：头部 `> streaming` 展开 / `▸ streaming` 收起（dim warn、默认展开、点击头行或 Ctrl/Cmd+L 收起、每个新 turn 重新展开，折叠仅隐藏主体以保留嵌套调用开合状态），主体仅 thinking + 与阶梯 L3 同款调用行（无 Step(k) 计数、无 Say 块）；流式 Say 由 `StreamingSay`（`pendingSay` 原文）渲染在同一滚动流、flush 边界落地为消息，auto-stick 仅贴底跟随；settle 后实时区清空（`findRunningStepsTurn`）：`stepsBlock.jsx`；run 内夹在阶梯与其 Say 之间的 subagent 块吸收进同一气泡（`bubbleItems.js::itemsFromTurns`，`transcript.jsx` 把该段渲染在头行上方（不切入 Say），见 features/changelog/2026-11-27/subagent-section-above-say.md））。转录渲染对齐 TUI（`steps/ladder.js::settledSteps`：运行中阶梯只渲染已落定 step、首个 in-flight step 零行，Say 首个非空分片退役整个阶梯与实时区、封口后回归；`📝 Compaction (N lines)` 折叠块——快照折叠 `[Compaction, tail, continued]`、`compaction_delta` 单展开块、`compaction` 原位定稿去孪生；`model_switched`/`agent_switched` 不留标记；`transcript.jsx::LiveTranscriptFlow` 为 ChatPanel / 执行详情 / DAG agent 步骤共用的直播流，`reduce.js` 拆出 `reduce/snapshot.js`；快照折叠的输入 `reduce/snapshot.js::foldedMessages` 按会话行 `summary`/`summary_seq` 把原始消息行重建成 `[summary, tail]`（`resume.rs` 对齐，`/api/sessions/:id` 从不以消息行携带摘要）；真实浏览器 e2e `scripts/acceptance/conversations/transcript.js`（`ui/scope.js` 的 `chat-transcript`：脚本化回环 LLM + 闸门，核对阶梯 / 切换 / Compaction），见 features/changelog/2026-11-30/spa-tui-render-parity.md）；🤖 块命名显示存储别名（v43）：`reduce/snapshot.js::subagentTurnOf` 读 `record.name || record.kind || 'subagent'`，`subagentView.jsx` 弹窗标题读 `t.name`，`/api/sessions/:id/subagents` `task_json` 携带 `name`，见 features/changelog/2026-12-03/subagent-result-readback-and-random-name.md；subagent 块 `[→ view]` 打开子会话完整视图弹窗（`subagentView.jsx::SubagentViewModal`，`LiveTranscriptFlow` 同流，events 优先 / `?after=0` 回放 / `transcript_reset` 快照重建）；🤖 块恢复单一事实源 `useTranscriptStream.js::subagentTasksOf`（`/subagents` 并行读、失败退扁平行），done 重载 / resync / 空闲 `openDialog` 三路径并入 `turnsFromMessages`，刷新即恢复（见 features/changelog/2026-12-02/spa-subagent-full-view-and-refresh-restore.md）。会话交互对齐 TUI（见 features/changelog/2026-12-04/）：`POST /api/sessions/:id/model` running 改入队 `handle.model_switch_queue`（`{ok,model,queued:true}`，drain 每轮边界吸收、仅 Shared pick 写回 `handle.overrides.model`（Act/Plan 落各自槽位且运行中 pick 按 drain 实际 agent 推导槽位而非残留 `overrides.agent`），`persist_default` 仅 idle、codex 409）；`POST …/subagents/:task_id/cancel` 仅 live token 触发才 200（404 未知/外域、409 非 Running/stale）；`POST /api/sessions/:id/steer` steer-now（running 软取消父轮/硬取消 live 子代理、idle 空 prompt drain、noop 零 token、node 409）；SPA 行级 `✕ cancel` 双击确认（`subagentCancel.js`，1.5s 武装窗）、队列面板 `›`「立即吸收」+ 0→N 自动展开（`queuePanel.jsx`）、applied 帧 toast（`chat/modelNotice.js` 纯函数，ephemeral 帧不落库）。

**ontology**

- [agents/ontology](agents/ontology/index.md) — 独立 `ontology.db`（内嵌 turso 引擎）的类型、实体、关系、图谱切面、目录多归属、数据保鲜与不可变正文。`platform:tui` 登记六个 TUI 命令，`/model`/`/config` 仅 Act/Plan、可在任务运行中保存并在下一次 LLM 请求前生效；复用 `/api/tui` 查询，不新增公共 HTTP 路由或 CLI 命令域；Web 目录资源缓存与渐进加载见 [features/platform/ontology](features/platform/ontology/index.md)。

**workflow**

- [agents/dag](agents/workflow/dag/index.md) — DAG 纯域 + 线协议（DTO LOCKED）。
- [agents/dag-binary](agents/workflow/dag-binary/index.md) — Linux 二进制版本池、只读资源分发与版本固定。
- [agents/dag-runtime](agents/workflow/dag-runtime/index.md) — 每次 DAG 运行归属单个节点、单个容器，共享写时复制工作区；沙箱 `/` 是节点数据目录下运行目录内空锚点（`bundle/root`）上的只读 tmpfs，宿主系统目录与运行器目录（`dag.runners_dir`，回退 `<dag.rootfs_dir>/usr/bin`，绑定在 `/run/opencoder/bin`）只读绑定其上，不再复制 rootfs 镜像；Server 不链接。

**orchestration**

- [agents/brain](agents/orchestration/brain/index.md) — 能力库、分层调度与嵌套计划。
- [agents/team](agents/orchestration/team/index.md) — 团队目录与消息扇出运行时。

**workbench**

- [agents/project](agents/workbench/project/index.md) — 项目、专项、TODO 与 Tag 数据；旧执行链独立保留。
- [agents/todos](agents/workbench/todos/index.md) — 持久化 TODO 工作流：每 TODO 独立 Primary Session。

**platform**

- [agents/control](agents/platform/control/index.md) — 平台控制面：节点调度、五字段执行索引。
- [agents/server](agents/platform/server/index.md) — 版本 Server 与独立只读资源服务入口。
- [agents/node](agents/platform/node/index.md) — 出站 WebSocket：注册、心跳、RPC。
- [agents/agent](agents/platform/agent/index.md) — 稳定 Host、独立版本 Runtime 与兼容节点入口。
- [agents/agents](agents/platform/agents/index.md) — 版本化自定义 Agent：共享池 `v{n}` + meta.json 引用卡 + NFS 只读导出。
- [agents/ctl](agents/platform/ctl/index.md) — `opencoder-cli`：Server API + Bearer + 退出码约定；本机 Turso Storage 维护命令（`serve` 默认只读、`--writable` 才持写者锁，`checkpoint` 须 `--writers-stopped`；Ontology `storage` 条目描述同步）。

**execution**

- [agents/worker](agents/execution/worker/index.md) — 节点执行面：接受/恢复、资源快照、操作适配；默认 `Config::load` 均读取 active Env，显式 `Some(home)`/frozen/operator 加载隔离；配置缓存指纹、Operator bootstrap 串行化与持久化闩锁退避自愈细节见模块条目。
- [agents/computer-use](agents/execution/computer-use/index.md) — 可选 `opencoder-computer`：Cua 桌面任务 CLI、独立模型与运行产物。

**发布与部署**

- [scripts/platform/release](scripts/platform/release/) — 可复现发布与换装链路：`build.sh` 从干净提交构建 7 个二进制并写 manifest / SHA256SUMS；`deploy-local.sh`（`deploy-local.lib/`）校验后带时间戳备份换装、`--data-dir` 在停单元后快照数据目录、重启与探测，`rollback` 恢复 `.bak` + 快照，`rollback_drill.py` 隔离演练。约束：schema 升级使旧二进制拒绝打开已迁移数据目录，仅换回二进制不能回滚；`--data-dir` 拒绝挂载点与 `systemd-run` 瞬态单元（stop 即卸载，须按原属性重建）；发布 worktree 路径固定才能复用 cargo fingerprint。发布记录：[9e70ce71d](features/changelog/2026-11-29/fleet-local-release-9e70ce71d.md)、[5acdbc6d0](features/changelog/2026-11-29/fleet-local-release-5acdbc6d0.md)、[b5385a8a9](features/changelog/2026-12-01/fleet-local-release-b5385a8a9.md)、[89a823ec0](features/changelog/2026-12-01/fleet-local-release-89a823ec0.md)。

OpenCoder 能力入口见 [features/index.md](features/index.md)。

## 仓库规则

- [rules/01-mandatory-tests.md](rules/01-mandatory-tests.md) — 每个功能必须有测试
- [rules/02-regression-gate.md](rules/02-regression-gate.md) — 改动及直接影响链路定向回归 + changelog 附测试清单
- [rules/03-test-pyramid.md](rules/03-test-pyramid.md) — 测试分层与组织：unit/integration/e2e 判层、目录落位、夹具复用与验收脚本归组
- [rules/04-dag-execution-contract.md](rules/04-dag-execution-contract.md) — DAG 单节点单容器与原生步骤执行约定
- [rules/05-ui-acceptance.md](rules/05-ui-acceptance.md) — 只验收本次修改的页面与直接影响链路，页面范围由 `scripts/acceptance/ui/scope.js` 维护
- [rules/06-brain-scheduling-contract.md](rules/06-brain-scheduling-contract.md) — 大脑整层调度、结果评估、返工与恢复约定
- [rules/07-project-module-contract.md](rules/07-project-module-contract.md) — 项目、专项、TODO 的归属、看板、执行关联与进度约定
- [rules/08-infrastructure-scope.md](rules/08-infrastructure-scope.md) — 代码、样例、提示词与文档只保留通用基建内容
- [rules/09-ontology-capabilities.md](rules/09-ontology-capabilities.md) — Ontology 能力目录与 CLI：统一查询入口、同步要求与 opencoder-cli ontology 操作约定
