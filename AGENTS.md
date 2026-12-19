Commit: 418c4c77d

# Repository instructions

Read [rules/README.md](rules/README.md) before changing project code.
OpenCoder 只提供通用基建能力。代码、注释、测试、样例、提示词、文档、仓库记忆和变更记录不得带入具体业务的名称、流程、数据或接入细节；所有改动遵循 [rules/08-infrastructure-scope.md](rules/08-infrastructure-scope.md)。
Before changing DAG definitions, scheduling, execution, resource distribution, or workspace handling, read [rules/04-dag-execution-contract.md](rules/04-dag-execution-contract.md). Do not weaken its invariants without an explicit user decision.
Before changing Brain plans, capability bindings, decisions, dispatch, result assessment, human guidance, or recovery, read [rules/06-brain-scheduling-contract.md](rules/06-brain-scheduling-contract.md). Do not weaken its invariants without an explicit user decision.
Before changing projects, initiatives, TODO boards, tags, execution links, result synchronization, or progress calculations, read [rules/07-project-module-contract.md](rules/07-project-module-contract.md). Do not weaken its invariants without an explicit user decision.

Repository logic index lives in this file (see 逻辑地图 below); code remains the source of implementation detail.

Before changing public capabilities, CLI/API entrypoints, input/output requirements, or dependencies, read [rules/09-ontology-capabilities.md](rules/09-ontology-capabilities.md). Keep the Ontology catalog and affected synchronization tests consistent with the native implementation. 查找、理解和组织现有能力时，从 Ontology 开始；使用或修改 Ontology CLI 前阅读 [rules/09-ontology-capabilities.md](rules/09-ontology-capabilities.md)（含 CLI 操作约定），遵循实体目录挂载、版本校验、软删除和同步检查约定。

## 测试范围

- 改到哪里测哪里：只运行本次改动及其直接影响链路的定向测试，发布时也遵循此规则。
- 不默认运行全量测试，包括 `cargo test --workspace`、SPA 全量测试和全站 UI 验收；只有用户明确要求全量测试时才执行。
- 根据改动选择相关模块、测试文件或用例；只有具体失败或明确的依赖影响需要时，才扩大到相关范围。已通过且代码未再变化的检查不重复运行。
- 记录实际测试范围和结果，不把局部通过写成全量通过。文档改动只检查内容和链接；构建、发布产物核验及线上健康检查按实际需要执行。

## 逻辑地图

Rust 原生编码代理 workspace：`opencoder`（本地 CLI/TUI）、`opencoder-cli`（远程管理）、`opencoder-server`（版本与只读资源服务）、`opencoder-agent`（节点入口）。另有测试用途二进制 `mcp_mock_server`（crates/session）。

仓库只保留通用基建实现和说明；具体任务及其上下文通过运行时接入，遵循 [仓库范围约定](rules/08-infrastructure-scope.md)。

抽象口子：`Arc<dyn Store>`、`Arc<dyn ChatStream>`。细节见各模块索引，代码是最终事实。

### 模块索引

**foundation**

- [agents/core](agents/foundation/core/index.md) — 共享类型与 Config；Shared/Act/Plan 模型/生成参数覆盖、本地 Env 文件分层与保存路由；repo 作用域（最近 `.git` 祖先）：读链 workdir 项目 → repo root 项目 → 全局，`Auto`/`Project` 只写 repo、不再落全局，领域文件新建时 copy-on-write；repo 配置 `project.env` 选择 Env 优先于全局 marker，`""` 关闭，缺失/非法 Env fail closed，清除选择为 unset（无选择时不写盘），`validate_config_env` 是公开的只读严格预检，保存补丁的 null 成员一律删键（`merge_json`；加载侧 `merge_fields` 同规则，非 Option 子块的 `null` 为重置；`merge.rs` 已到 800 行上限）（`config/repo.rs`、`config/local_env/`，`features/changelog/2026-12-07/repo-scoped-config-and-env.md`）；进程级模型按 `--model` > `OPENCODER_MODEL` > Resume/Fork 会话选择 > per-mode config，显式覆盖保留生成参数与 context overlay，显式 `Some(home)`/frozen/operator 加载隔离、非 `NotFound` I/O 错误 fail closed。
- [agents/llm](agents/foundation/llm/index.md) — OpenAI 兼容流式客户端 + `ChatStream` + `MockChatClient` + token 估算；pre-stream 重试 15 次、单次等待 ≤5 min。
- [agents/store](agents/foundation/store/index.md) — `Store` trait 与 Turso（WAL）主后端；Store、Fleet、TsRegistry、Ontology 共用 crates/database 的内嵌 turso 引擎（池打开即挂周期 PASSIVE checkpoint），全部写路径经 `database::busy` 的 BEGIN IMMEDIATE 有界 Busy 重试取跨进程写锁；schema 就绪的暖打开经只读版本探针跳过写锁引导。
- [agents/event](agents/foundation/event/index.md) — `opencoder-event`：事件日志、监听器、广播总线、触发执行与全局暂停门；纯内存、零存储引擎依赖；通用基建，未接生产 dispatcher。

**runtime**

- [agents/session](agents/runtime/session/index.md) — 会话运行时：drain 循环、工具注册、subagent、plan 写拦截、压缩、resume、cancel；按 Shared/Act/Plan 解析模型/生成参数/上下文限制，完整会话选择随 resume/fork 保留，Shared 选择立即优先于 `modes.shared.model`。请求边界队列两个 drain 点（请求完成后 + 工具阶段后下一请求前）并有终态退出契约——终态帧前应用排队条目、不跨 turn 残留；显式模型对模式感知行写 `{}`、legacy 行保持 `NULL`，`/env` reload 持久化目标 Shared 并清空全部会话选择。`task` 工具 `background: true` 分离子代理（默认内联）、结果经单一有界通道保序注入，`BackgroundGuard` 在 run 任何出口取消存活后台任务、resume 不跨进程补投；`task_result` 按 `(parent_session_id, task_id)` 身份对回读（`truncate_result` 幂等截断），别名 FNV-1a 确定性生成；后台停驻门 `has_pending()` 为真期间 queued/steer 输入一律不消费；steer 优先于队列、每次提交至多吸收一条待处理输入。压缩仅转写（persist patch 对 config/model_overrides_json/agent 零写入），「压缩后 Act 落基础模型」的归因边界向量钉子测试见 features/changelog/2026-12-05/model-slot-pollution-forensics-and-legacy-pin.md。`resume_with_prefetch` / `ResumePrefetch` 复用调用方已读的 session 行 / harness runtime / 子任务行（`None` 回退自读、id 不符的 meta 重读），重建与修复写入和 `resume` 逐项一致。
- [agents/shellguard](agents/runtime/shellguard/index.md) — shell 安全分类器：rable AST 判定、释放集仅 `/tmp`+`/dev/null`、fail-closed。

**frontend**

- [agents/local](agents/frontend/local/index.md) — 本地 CLI 前端：参数解析、headless、tmux 会话入口；进程级模型按 `--model` > `OPENCODER_MODEL` > Resume/Fork 的 Shared/Act/Plan 会话选择 > per-mode config，恢复后重应用同一显式胜者；新会话懒建，持久化失败传播并补偿磁盘与内存状态。`session list/show/export`、`todos list/show/events` 与 `ts -l` 只读打开（不取写者锁、不建库）；`ts -c`/`ts -d` 直接写入存活会话正打开的 store，无占用保留或等待策略。
- [agents/tui](agents/frontend/tui/index.md) — ratatui 交互界面。运行中 `/model`/`/config` 与模式切换都进入会话的请求边界队列、在下一次 LLM 请求前生效（runner 两个 drain 点兑现），UI 立即提交显示并以 runner 回执对账回滚，提示为瞬态 UI、不进转录；硬取消锁存：保留行绝不自动提交，只等显式提交或整视图替换；`/act`/`/plan` 切换 `AgentSwitch` 先于 `persist_agent`/`harness::prepare`，裸切换与 `/agent` 列表入口跳过全量 registry；运行中切换受 `worker::gate_switch(running, subagents_running)` 门禁——父回合在途或存在 live 子代理一律 busy flash 拒绝、不乐观翻牌（Tab 入队不受门控，执行由 runner 后台停驻门推迟）；压缩重建把无法挂回 spawning 消息的子代理记录/卡片保留在 `Compaction` 块上方（store-aware / 嵌套 store-free / remote 内联同一契约）。本地 Env 管理与 Provider 新增/编辑/删除统一磁盘/仅会话确认；Shared 会话选择立即优先于 `modes.shared.model`；`ApplySession`/`ReloadEnv` 仅成功 ack 后提交外层 config/client/chat，失败保留原运行态；`[tok cost]` 后台估算、`/task` New 继承、会话切换原子化等细节见模块条目。`/task` Resume/Fork 切换把目标 session 行 / harness runtime / 子任务行各读一次（`SwitchPrefetch`）并贯穿 resume、转录回放、`[sub x/x]` 重算与 watcher 重新武装，子代理卡片经 `session_ui/subagent_blocks.rs` 并发重建（JoinSet + 信号量 8、顺序与 token 折算不变），切换按段打 `task switch timing` debug 计时（`features/changelog/2026-12-07/task-switch-load-perf.md`）。
- [agents/web](agents/frontend/web/index.md) — axum HTTP + SSE 会话管理 + SPA。会话交互对齐 TUI：`POST /api/sessions/:id/model` running 入队 `handle.model_switch_queue`（drain 每轮边界吸收、仅 Shared pick 写回 `handle.overrides.model`，Act/Plan 落各自槽位并按 drain 实际 agent 推导、`persist_default` 仅 idle、codex 409）；`…/subagents/:task_id/cancel` 仅 live token 触发才 200（404 未知/外域、409 非 Running/stale）；`…/steer` steer-now（running 软取消父轮 / 硬取消 live 子代理、idle 空 prompt drain、noop 零 token、node 409）；SPA 行级 `✕` 双击确认（1.5s 武装窗）、队列面板「立即吸收」+ 0→N 自动展开、applied 帧 toast（ephemeral 帧不落库）。折叠转录 `foldedMessages` 按会话行 `summary`/`summary_seq` 重建（`resume.rs` 对齐、API 不携带摘要行）；🤖 块命名显示存储别名、`[→ view]` 打开子会话完整视图弹窗、恢复单一事实源 `useTranscriptStream.js::subagentTasksOf`；SPA 会话门控对齐 TUI：运行中裸模式切换拒绝（父回合在途或 live 子代理，草稿保留）、运行中 Enter 直走 `/steer`、忙时 `/compact` 拒绝（无 POST 无流重置）、清空上下文 5s 武装确认（Esc 回撤原样退草稿、到期点火携带裸命令且不合并输入）、队列入口「排队」按钮 + Tab 热键；门控纯函数在 `chat/sessionGates.js`（对位 `control_cmd.rs`/`key_handler.rs`/`clear_confirm.rs`/`worker.rs`）。e2e 验收 `scripts/acceptance/conversations/transcript.js`（`ui/scope.js` 的 `chat-transcript`）与 `conversations/gates.js`（`chat-gates`：忙切换拒绝 / 空闲清空拒绝 / 武装自动折叠）。会话图片附件：`POST /api/sessions`、`/prompt`、`…/steer` 的 `images` 只收 `data:image` 与 `http(s)`（≤6 张、单图 4 MiB、URL ≤4096 字符，base64 + 魔数校验先于会话行/pending input 写入，create 的首条 prompt 随创建经 `post_prompt` 受理），三条路由 body limit 36 MiB（nginx 36m）；SPA 📎/粘贴/拖拽 + 缩略图条，纯图片草稿 Enter/按钮均可发送，转录渲染 `img.oc-chat-image`（`chat/attachments.js`、`ui/imageSrc.js`），e2e `conversations/attachments.js`（`chat-attachments`）。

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

- [agents/control](agents/platform/control/index.md) — 平台控制面：节点调度（CPU 0.7 / 内存 0.3 加权负载选点，定义 `memory_estimate_bytes` 为硬约束：DAG 放信封顶层、Team 为定义字段）、五字段执行索引。
- [agents/server](agents/platform/server/index.md) — 版本 Server 与独立只读资源服务入口；常驻资源实测、负载热点与容量建议见 [resource-profile.md](agents/platform/server/resource-profile.md)（共享 loopback HTTP 客户端、`/metrics` 进程 CPU/RSS 序列）。
- [agents/node](agents/platform/node/index.md) — 出站 WebSocket：注册、心跳、RPC；心跳快照携带 cgroup/procfs 探测的 CPU 配额与内存容量/可用（探测失败为未知）。
- [agents/agent](agents/platform/agent/index.md) — 稳定 Host、独立版本 Runtime 与兼容节点入口。
- [agents/agents](agents/platform/agents/index.md) — 版本化自定义 Agent：共享池 `v{n}` + meta.json 引用卡 + NFS 只读导出。
- [agents/ctl](agents/platform/ctl/index.md) — `opencoder-cli`：Server API + Bearer + 退出码约定；本机 Turso Storage 维护命令（`serve` 默认只读、`--writable` 才持写者锁，`checkpoint` 须 `--writers-stopped`；Ontology `storage` 条目描述同步）。

**execution**

- [agents/worker](agents/execution/worker/index.md) — 节点执行面：接受/恢复、资源快照、操作适配；默认 `Config::load` 均读取 active Env，显式 `Some(home)`/frozen/operator 加载隔离；配置缓存指纹、Operator bootstrap 串行化与持久化闩锁退避自愈细节见模块条目。

**发布与部署**

- [scripts/platform/release](scripts/platform/release/) — 可复现发布与换装链路：`build.sh` 从干净提交构建 7 个二进制并写 manifest / SHA256SUMS；`deploy-local.sh`（`deploy-local.lib/`）校验后带时间戳备份换装、`--data-dir` 在停单元后快照数据目录、重启与探测，`rollback` 恢复 `.bak` + 快照，`rollback_drill.py` 隔离演练。约束：schema 升级使旧二进制拒绝打开已迁移数据目录，仅换回二进制不能回滚；`--data-dir` 拒绝挂载点与 `systemd-run` 瞬态单元（stop 即卸载，须按原属性重建）；发布 worktree 路径固定才能复用 cargo fingerprint。发布记录：[9e70ce71d](features/changelog/2026-11-29/fleet-local-release-9e70ce71d.md)、[5acdbc6d0](features/changelog/2026-11-29/fleet-local-release-5acdbc6d0.md)、[b5385a8a9](features/changelog/2026-12-01/fleet-local-release-b5385a8a9.md)、[89a823ec0](features/changelog/2026-12-01/fleet-local-release-89a823ec0.md)、[bf64838bf](features/changelog/2026-12-06/fleet-release-bf64838bf.md)、[fbb6c7982 cli → node05](features/changelog/2026-12-17/opencoder-cli-node05-install-fbb6c7982.md)、[6f76a188a client + cli → node03](features/changelog/2026-12-18/opencoder-node03-install-6f76a188a.md)、[7a145de12 fleet + node02/03/04/05](features/changelog/2026-12-19/fleet-release-7a145de12.md)。

OpenCoder 能力入口见 [features/index.md](features/index.md)。

### 规则索引

- [rules/01-mandatory-tests.md](rules/01-mandatory-tests.md) — 每个功能必须有测试
- [rules/02-regression-gate.md](rules/02-regression-gate.md) — 改动及直接影响链路定向回归 + changelog 附测试清单
- [rules/03-test-pyramid.md](rules/03-test-pyramid.md) — 测试分层与组织：unit/integration/e2e 判层、目录落位、夹具复用与验收脚本归组
- [rules/04-dag-execution-contract.md](rules/04-dag-execution-contract.md) — DAG 单节点单容器与原生步骤执行约定
- [rules/05-ui-acceptance.md](rules/05-ui-acceptance.md) — 只验收本次修改的页面与直接影响链路，页面范围由 `scripts/acceptance/ui/scope.js` 维护
- [rules/06-brain-scheduling-contract.md](rules/06-brain-scheduling-contract.md) — 大脑整层调度、结果评估、返工与恢复约定
- [rules/07-project-module-contract.md](rules/07-project-module-contract.md) — 项目、专项、TODO 的归属、看板、执行关联与进度约定
- [rules/08-infrastructure-scope.md](rules/08-infrastructure-scope.md) — 代码、样例、提示词与文档只保留通用基建内容
- [rules/09-ontology-capabilities.md](rules/09-ontology-capabilities.md) — Ontology 能力目录与 CLI：统一查询入口、同步要求与 opencoder-cli ontology 操作约定
