Commit: 024175736

# OpenCoder 逻辑地图

Rust 原生编码代理 workspace：`opencoder`（本地 CLI/TUI）、`opencoder-cli`（远程管理）、`opencoder-server`（版本与只读资源服务）、`opencoder-agent`（节点入口）。另有测试用途二进制 `mcp_mock_server`（crates/session）。

仓库只保留通用基建实现和说明；具体任务及其上下文通过运行时接入，遵循 [仓库范围约定](rules/08-infrastructure-scope.md)。

抽象口子：`Arc<dyn Store>`、`Arc<dyn ChatStream>`。细节见各模块索引，代码是最终事实。

## 模块索引

**foundation**

- [agents/core](agents/foundation/core/index.md) — 共享类型与 Config；Shared/Act/Plan 模型/生成参数覆盖、本地 Env 文件分层与保存路由；进程级模型按 `--model` > `OPENCODER_MODEL` > Resume/Fork 会话选择 > per-mode config，显式覆盖保留生成参数与 context overlay。默认 `Config::load` 均读取 active Env，严格加载与 Env 路由保存单次解析 marker 并复用结果；显式 `Some(home)`/frozen/operator 加载隔离，非 `NotFound` I/O 错误 fail closed，stale 回退，legacy 路由不被活动 Env 劫持。
- [agents/llm](agents/foundation/llm/index.md) — OpenAI 兼容流式客户端 + `ChatStream` + `MockChatClient` + token 估算；pre-stream 重试 15 次、单次等待 ≤5 min。
- [agents/store](agents/foundation/store/index.md) — `Store` trait 与 Turso（WAL）主后端；Store、Fleet、TsRegistry、Ontology 共用 crates/database 的内嵌 turso 引擎（池打开即挂载周期 PASSIVE checkpoint：60s/1MiB 门限、busy 即跳过），全部写路径经 `database::busy` 的 BEGIN IMMEDIATE 有界 Busy 重试（25ms→1s，预算 120s）取跨进程写锁；schema 就绪的暖打开经只读版本探针跳过写锁引导（不等待跨进程写锁）；会话活跃索引 v41 改为普通 `(updated_at DESC, id DESC)`，`IdxDelete` 失步自动重建，坏行列表降级点查；schema v42 的可空 `sessions.model_overrides_json` 支持 Shared/Act/Plan，`{}`/缺省字段继承配置、Shared 值优先于 `modes.shared.model`、整体 `NULL` 保持 legacy；所有生产路径的新会话创建者均显式写 `Some(default())`，底层 `create_session` 与显式历史/legacy import 保留 `NULL`，历史行与旧 bundle 元数据不回填。周期 checkpoint 持常驻专用连接（建池时一次 connect，之后每轮复用，pass 失败才丢弃并在下一轮重开；turso 0.8.3 每次 connect 都跑 shared-WAL authority 修复，旧 run_once 的 build() 因进程内 (dev, ino) 注册表命中并不重开）；compaction 元数据写失败（含瞬时不可读页）有界退避重试且不重跑 summarize，`sessions::update` 在索引重建失败时降级为不刷活跃时间戳。文件库多写者（turso `0.9.0-pre.2` 多进程 WAL：`<db>-wal` + `<db>-tshm`，引擎从不删除它们）：任何进程都是写者，事务由引擎 WAL 写锁 + `BEGIN IMMEDIATE` 有界重试串行化；写者池整个生命周期持 `<db>.maintenance.lock` 的共享租约，首次打开（`-tshm` 缺失：新文件 / 0.8.3 升级 / 裸文件）在独占租约下初始化后降级为共享，其他打开者对共享租约等待（`MaintenanceActive`，120s）；TRUNCATE 与可写 bridge 取独占租约，写者存活时快速失败 `WritersActive`（"writers still active"）（`crates/database/src/{engine,maintenance_lock}.rs`）；checkpoint 句柄经 `Weak` 绑定到发布它的池（池已释放的失效句柄由周期 pass 剔除，每个写者进程各跑 PASSIVE）；`Intent::Reader`/`TursoStore::open_reader` 不取租约、引擎只读、不建库不迁移不 checkpoint、`write` 拒绝；`session list/show/export`、`todos list/show/events`、`ts -l` 与 `storage serve`（默认）走只读打开，`session export` 携带 orphan 输入且不修复；`todos interrupt` 直接以写者提交挂起（不再写 intent 文件）；ts registry 由 TUI 镜像（常驻只读 `TsRegistry::open_reader` + 每次变更一个 `TsRegistry::open` 短写者）与 ts 命令共用，TUI 从不长期持有 `ts.db` 写者。
- [agents/event](agents/foundation/event/index.md) — `opencoder-event`：事件日志、监听器、广播总线、触发执行与全局暂停门；纯内存、零存储引擎依赖；通用基建，未接生产 dispatcher。

**runtime**

- [agents/session](agents/runtime/session/index.md) — 会话运行时：drain 循环、工具注册、subagent、plan 写拦截、压缩、resume、cancel；按 Shared/Act/Plan 解析模型、生成参数与上下文限制，完整会话选择随 resume/fork 及关联新任务保留，Shared 选择立即优先于 `modes.shared.model`，`take_model_switch` 按完整有效模型去重事件；请求边界队列有两个 drain 点——`run_one_llm_call` 返回后（请求在途入队）与 `run_loop` 循环顶部工具执行 / idle drain 之后、下一请求构建前（工具阶段入队的 pick 不再晚一轮生效），上报先于使用它的请求、在途请求沿用开始时的模型/参数（见 features/changelog/2026-12-01/tui-model-pick-applies-before-next-request-and-notice-fades.md）；请求边界队列有终态退出契约——`run_loop` 的所有 Done / Error / 取消退出与 `?` 传播（`run_loop_one_shot`）都在终态帧前应用排队条目、不跨 turn 残留（见 features/changelog/2026-11-29/session-queued-changes-drain-before-terminal.md）；显式模型对模式感知行写 `{}`、legacy 行保持 `NULL`，Env reload 持久化目标 Shared 并清空全部会话选择，Store 错误传播且补偿模型行/内存状态；`task` 工具 `background: true` 分离子代理——结果经单一有界通道保序逐条注入父转录、每条独立评估压缩、run 空闲等待全部投递后才 `Done`，`BackgroundGuard` 在 run 任何出口取消仍存活后台任务，resume 不跨进程补投（Running 子代理照旧记 Cancelled），父 steer 仍取消含后台在内的所有运行中子代理（见 features/changelog/2026-12-01/background-subagent-delivery.md）；`background` 默认内联——未设/false/非 bool 一律前台、批内并发且 run 等全批返回，仅显式 `true` 分离（父继续干活，结果逐轮注入），后台完成通知的模型可见正文只含结果文本、不再带提醒样板（见 features/changelog/2026-12-02/task-inline-default-and-background-notification-body.md）；懒行仅回滚确认本次新建的行，append 外键失败时按内存重建已删除会话行并重试。
- [agents/shellguard](agents/runtime/shellguard/index.md) — shell 安全分类器：rable AST 判定、释放集仅 `/tmp`+`/dev/null`、fail-closed。

**frontend**

- [agents/local](agents/frontend/local/index.md) — 本地 CLI 前端：参数解析、headless、tmux 会话入口；`--model` > `OPENCODER_MODEL` > Resume/Fork 的 Shared/Act/Plan 会话选择 > per-mode config，恢复后重应用同一显式胜者并保留生成参数/context overlay，新会话保持懒建，持久化失败传播且补偿磁盘与内存状态。`session list/show/export`、`todos list/show/events` 与 `ts -l` 只读打开（不取写者锁、不建库），ts 写者只在注册/删行期间短期持有（store 被存活写者占用时 `ts -c` 保留并报告、`ts -d` 有界等待后给出可重试错误）。
- [agents/tui](agents/frontend/tui/index.md) — ratatui 交互界面，支持 Act/Plan 的 `/model`/`/config` 菜单（两者运行中均可打开：模型选择与 `/config` 保存都进入会话的请求边界队列、在下一次 LLM 请求前生效（runner 两个 drain 点兑现：请求完成后 + 工具阶段后下一请求前），UI 立即提交显示并以 runner 回执对账回滚，其 "the next request uses it" 提示为瞬态 UI（`pending_model_picks[].notice` / `pending_config_notice`，`model_session_switch.rs::pending_notice_lines` 经 `flatten_opts` 渲染在转录底部、不进 copy、回执即消失，不写转录标记；见 features/changelog/2026-12-01/tui-model-pick-applies-before-next-request-and-notice-fades.md）；硬取消 / 出错退出时 runner 在终态帧前应用已排队变更、不带到下一 turn，见 features/changelog/2026-11-29/session-queued-changes-drain-before-terminal.md）、本地 Env 管理及 Provider 新增/编辑/删除统一的磁盘/仅会话确认；Shared 会话选择立即优先于 `modes.shared.model`，`ApplySession`/`ReloadEnv` 仅在成功 ack 后提交外层 config/client/chat，失败保留原运行时；单独模型切换复用 client，Provider 变化才重建，`/task` New 继承完整 providers 并基于同一 `new_config` 构造 client，Resume/Fork 重应用显式模型且仅在新 worker 就绪后提交切换；普通 ReloadConfig 与 `/cli` `/skill` 失败路径不提交未成功的 live 状态（Step 阶梯默认折叠、计数样式不变（运行中折叠组行 + running 提示）+ turn 实时区经 flatten 内联在运行中阶梯下方、Subagent 块之上（阶梯只渲染已落定 step，首个 in-flight step 期间阶梯零行），`> streaming` 头行默认展开、点击/Ctrl+L 可收起，与转录共用同一滚动窗，settle 后完整 step 落入阶梯：`chat_live_turn`（见 features/changelog/2026-11-09/live-region-inline-below-ladder-collapsible.md）；open Say 一开始其阶梯整体退场（与 live 区同时清空，流式期间转录仅 `say:` 头行 + running 提示 + raw body 全量，共享滚动），seal 后合并为 `Say(n steps)` 头行、步数回归（见 features/changelog/2026-11-09/tui-ladder-retires-on-say-stream.md）；夹在阶梯与其 Say 之间的 Subagent 块对配对透明（`chat_steps.rs::say_after_group`/`group_before_say`，flatten/headers 共用同一查找，见 features/changelog/2026-11-23/subagent-transparent-step-say-pairing.md）；该段整体提到 Say 对上方渲染、段与 Say 之间空一行（`chat_steps.rs::render_order`/`opens_with_say`，flatten/headers/测试镜像共用，见 features/changelog/2026-11-27/subagent-section-above-say.md）；每段极大连续 Subagent 块前置一行 `> subagents` / `▸ subagents` 分组头（dim warn、与 live 区头行同款；视图级 `ChatView::subagents_collapsed` 跨 turn 持久，点击组头一次折叠 / 展开该视图全部分组、Ctrl+L 只收起，收起态 subagent 行不渲染但组头保留，copy 保留组头；`chat_flatten.rs` / `chat_headers.rs::subagent_group_headers`，见 features/changelog/2026-11-27/subagent-fold-toggle.md）；一次性 `@capability` 子任务派发）；回合失败 Error 事件按 per-turn 标志去重。ts 镜像常驻只读 registry、每次镜像变更只持一个短写者，从不长期持有 `ts.db` 写者。`/task`/`/fork` 只列出已有用户消息的会话；会话行默认惰性创建，纯 `opencoder tui` 启动不落行、首条持久化记录物化行并回填标题（见 features/changelog/2026-11-28/tui-task-hides-empty-sessions-startup-creates-row.md，启动落行决策由 2026-11-29/tui-startup-exit-three-second-budget.md 取代）。TUI 启动→首帧与所有退出路径 ≤3 s：`boot_clock::mark()` 在进程入口打点；会话行 / resume 修复（`resume_deferred`+`spawn_repairs`）/ 显式模型落盘（`apply_explicit_model_deferred`+`spawn_model_persist`）均移出首帧路径，`prefetch_tool_deps` 预热退出提示探测；store `busy_timeout` 2 s、冷打开 `STARTUP_RETRY_BUDGET` 5 s、后台写者 `RETRY_BUDGET` 120 s（`busy::run_tx_bounded`）；退出预算 = drain 40/150 ms + 最终 flush 500 ms + worker 1.5 s，`/task` 切换后退出 join 新 worker；e2e tests/tui_startup_exit_timing_e2e.rs。清空上下文折叠的直接武装/触发路径（`/` 弹窗、空闲 Enter / Tab、plan 下 Shift+Tab）仅在父任务空闲且 agent 为 plan 时可武装（TUI 侧门禁 `clear_confirm::gate`：运行中拒绝武装、非 plan 提示切 plan、触发时复检）；运行中键入的命令文本不走此门，Enter 转 steer、Tab 入队，原始文本由 runner 在下一消费点应用折叠，subagent 聚焦时键层拒绝（会应用到子会话）；runner / Web API / CLI 不受限，见 features/changelog/2026-11-29/tui-clear-context-plan-idle-gate.md 与 features/changelog/2026-12-01/tui-clear-context-running-queue-steer.md。模式切换即时换牌：TUI `dispatch_mode_switch` Run 臂先 `fold_agent_switch` 乐观翻转 chip，token 估算经 `sys_tokens_bg`（名字键控共享槽、ticker ≤1 tick 回填）移出换牌帧，`fire_clear_confirm` / `refresh_skill_mirrors` 同契约；runner 侧 `AgentSwitch` 事件先于持久化与 harness 准备，`persist_agent` 对未建行会话零写入（惰性建行的 `session_meta()` 已携带新 agent，外部 `mark_session_created` 行仍原地更新），裸 agent 切换（`split_control_prefix` 判 `(SwitchAgent, None)`，与消费点短路同解析器）入口免全量 registry，MCP 池第二阶段并发握手（超时上限不变），`harness/resources::prepare` 物料化移 `spawn_blocking`（见 features/changelog/2026-12-02/mode-switch-instant-chip-bare-switch-io-skip.md）；subagent 行 `✕ cancel` 双击确认（首击武装 ` ✕ again? ` 1.5s 窗口，窗内再击乐观取消：`mark_subagent_cancelled` 即刻置行 + 递减 live，`mark_subagent_done` 仅 running→done 翻转时递减防双计，见 features/changelog/2026-12-02/tui-subagent-cancel-double-click-confirm.md）。queued/steer 面板折叠：body 底边左下 `[tok cost]` 角标前置 `> `/`▸ ` 标记（仅 pending > 0 且非 plan 时绘制，点击切顶层 `queue_collapsed`、不经 `collapse_view`、不入 Ctrl+L，pending 归零 `rearm_queue_fold` 自动展开，过窄经 `tok_label_fits` 连同标签整体省略，见 features/changelog/2026-12-02/tui-queue-fold-toggle.md）。
- [agents/web](agents/frontend/web/index.md) — axum HTTP + SSE 会话管理 + 内嵌 SPA（Step 阶梯默认折叠、计数样式不变 + turn 实时区 `TurnLiveRegion` 位于 transcript 滚动容器内、消息列表之下、与消息共用滚动条：头部 `> streaming` 展开 / `▸ streaming` 收起（dim warn、默认展开、点击头行或 Ctrl/Cmd+L 收起、每个新 turn 重新展开，折叠仅隐藏主体以保留嵌套调用开合状态），主体仅 thinking + 与阶梯 L3 同款调用行（无 Step(k) 计数、无 Say 块）；流式 Say 由 `StreamingSay`（`pendingSay` 原文）渲染在同一滚动流、flush 边界落地为消息，auto-stick 仅贴底跟随；settle 后实时区清空（`findRunningStepsTurn`）：`stepsBlock.jsx`；run 内夹在阶梯与其 Say 之间的 subagent 块吸收进同一气泡（`bubbleItems.js::itemsFromTurns`，`transcript.jsx` 把该段渲染在头行上方（不切入 Say），见 features/changelog/2026-11-27/subagent-section-above-say.md））。转录渲染对齐 TUI（`steps/ladder.js::settledSteps`：运行中阶梯只渲染已落定 step、首个 in-flight step 零行，Say 首个非空分片退役整个阶梯与实时区、封口后回归；`📝 Compaction (N lines)` 折叠块——快照折叠 `[Compaction, tail, continued]`、`compaction_delta` 单展开块、`compaction` 原位定稿去孪生；`model_switched`/`agent_switched` 不留标记；`transcript.jsx::LiveTranscriptFlow` 为 ChatPanel / 执行详情 / DAG agent 步骤共用的直播流，`reduce.js` 拆出 `reduce/snapshot.js`；快照折叠的输入 `reduce/snapshot.js::foldedMessages` 按会话行 `summary`/`summary_seq` 把原始消息行重建成 `[summary, tail]`（`resume.rs` 对齐，`/api/sessions/:id` 从不以消息行携带摘要）；真实浏览器 e2e `scripts/acceptance/conversations/transcript.js`（`ui/scope.js` 的 `chat-transcript`：脚本化回环 LLM + 闸门，核对阶梯 / 切换 / Compaction），见 features/changelog/2026-11-30/spa-tui-render-parity.md）；subagent 块 `[→ view]` 打开子会话完整视图弹窗（`subagentView.jsx::SubagentViewModal`，`LiveTranscriptFlow` 同流，events 优先 / `?after=0` 回放 / `transcript_reset` 快照重建）；🤖 块恢复单一事实源 `useTranscriptStream.js::subagentTasksOf`（`/subagents` 并行读、失败退扁平行），done 重载 / resync / 空闲 `openDialog` 三路径并入 `turnsFromMessages`，刷新即恢复（见 features/changelog/2026-12-02/spa-subagent-full-view-and-refresh-restore.md）。

**ontology**

- [agents/ontology](agents/ontology/index.md) — 独立 `ontology.db`（内嵌 turso 引擎）的类型、实体、关系、图谱切面、目录多归属、数据保鲜与不可变正文；既有 `platform:tui` 登记六个 TUI 命令 `/env`、`/envs`、`/model`、`/config`、`/cli`、`/skill`，其中 `/model`、`/config` 均只提供 Act/Plan（Shared 为配置文件继承基值），`/config` 只编辑 Act/Plan 生成参数并可在任务运行中保存（与 session-only 模型选择一样都在下一次 LLM 请求前生效），包含 Shared 会话选择的即时优先级、Provider session-only 选择、`/cli`/`/skill` 的 `EnvAware` 保存及 Resume/Fork 外层运行时同步；复用 `/api/tui` 查询，不新增公共 HTTP 路由或 `opencoder-cli` 命令域。Web 端目录资源（实体类型 / 关系类型）由 `crates/web/spa/src/ontology/cache/resourceCache.ts` 按 `${env}:${name}[:flags]` 模块级缓存并合并并发请求，写入按 `${env}:${name}` 前缀失效，缓存值统一为接口的 `{ items }` 形状；实体列表走 `api.entityPage` 分页渐进加载（首屏 100、后续每页 500），图谱 / 实体页 / 实体类型详情抽屉 / 评审队列按「先渲染可用部分、后台补齐」拆分，涉及页面测试在 `beforeEach` 调 `clearResourceCache()`（见 features/changelog/2026-11-29/ontology-progressive-loading.md）。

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

- [agents/worker](agents/execution/worker/index.md) — 节点执行面：接受/恢复、资源快照、操作适配；默认 `Config::load` 均读取 active Env，显式 `Some(home)`/frozen/operator 加载保持隔离；配置缓存指纹覆盖活动 Env、发现目录身份及无活动 Env 时纯 XDG 三类文件的创建/同长编辑/删除，并区分 `Missing`/`Regular`/`Directory`/`Other`，元数据错误不得复用旧缓存；Operator 以一次严格 Config+raw-domain 同源快照初始化，私有按目录 `.bootstrap-lock` 串行化并在锁后复查 marker，完整 bootstrap 后才发布 completion marker，marker 存在即冻结、缺失时失败可重试；持久化闩锁指数退避自愈（成功派发周期即清双闩锁，读取统一走 node_error/error 访问器）。
- [agents/computer-use](agents/execution/computer-use/index.md) — 可选 `opencoder-computer`：Cua 桌面任务 CLI、独立模型与运行产物。

**发布与部署**

- [scripts/platform/release](scripts/platform/release/) — 可复现发布与换装链路：`build.sh` 从干净提交构建 7 个二进制并写入 manifest / SHA256SUMS（commit、`spa_sha256` 注入 `--build-info`）；`deploy-local.sh`（入口 + `deploy-local.lib/{bundle,data,record,units}.sh`）校验包后带时间戳备份换装、`--data-dir` 在停单元后 / 起新二进制前快照数据目录、重启与探测，`rollback` 恢复 `.bak` + 快照，`list` 列记录；`--data-dir` 拒绝挂载点（需 `mountpoint(1)`，`MOUNTPOINT` 可覆盖）与 `systemd-run` 瞬态单元（dry-run 只打印 `probes planned`，不探测）；`rollback_drill.py` 在隔离目录演练「新写入 → 停 → 旧打开读回 → 新再打开」。约束：schema 升级（`SCHEMA_VERSION`）使旧二进制拒绝打开已迁移的数据目录，**仅换回二进制不能回滚**，回滚依赖 `.pre-deploy-<stamp>` 快照；`systemd-run` 瞬态单元 stop 即卸载，须按原属性重建而非 `systemctl start`。 发布记录（含包元数据、换装 stamp、回滚预案与遗留）：[9e70ce71d](features/changelog/2026-11-29/fleet-local-release-9e70ce71d.md)、[5acdbc6d0](features/changelog/2026-11-29/fleet-local-release-5acdbc6d0.md)、[b5385a8a9](features/changelog/2026-12-01/fleet-local-release-b5385a8a9.md)、[89a823ec0](features/changelog/2026-12-01/fleet-local-release-89a823ec0.md)（热修基线 = 已部署 b5385a8a9 + cherry-pick，main 被 4028bce03 缺失 bg.rs 破坏期间以分支 release-hotfix-spa-copy-strip 保活）；发布 worktree 路径固定才能复用 cargo fingerprint。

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
