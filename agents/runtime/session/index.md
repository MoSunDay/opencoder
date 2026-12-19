Commit: 0abfe0c77

# session 模块

会话运行时：drain 循环、工具注册、subagent、压缩、resume、cancel。
接缝：只依赖 `Arc<dyn Store>` 与 `Arc<dyn ChatStream>`，不做 HTTP/终端 IO。

## 索引
- [src/lib.rs](../../../crates/session/src/lib.rs) — 模块根与公共导出（`run`、`run_once`、`run_with_images`、
  `run_with_registry`、`SessionEvent`、`EventSink`、`resume`/`resume_deferred`、`ModelSwitchQueue` 系列函数）。
  `SessionState` 是会话内存状态：`record` 在首条消息持久化时懒建 session 行（标题取首条用户文本，带上内存
  `requirement`），append 外键失败时按内存状态重建已删除会话行并重试一次（`INSERT OR IGNORE`，不恢复级联删除
  的子行）；新会话以 `Some(default())` 初始化模式元数据，历史行 / bundle 的整体 `NULL` 不改写；`stuck_task_ids`
  记录 repairs 标记 Cancelled 的子任务 id
- [src/runner/](../../../crates/session/src/runner) — `run_loop` 主体（[mod.rs](../../../crates/session/src/runner/mod.rs)）及子模块：
  - [sidecar.rs](../../../crates/session/src/runner/sidecar.rs) — `/sidecar` 子循环：零持久化；每轮 usage 以
    `SessionEvent::SidecarUsage` 记入主任务成本，不写主任务 `real_context_tokens`；子帧仅展示、不落盘（`is_sidecar_frame`）。见
    [changelog](../../../features/changelog/2026-11-28/tui-sidecar-usage-cost-only.md)
  - [subagent.rs](../../../crates/session/src/runner/subagent.rs) — 子代理（`subagent` 开关默认开启，关闭后隐藏 `task`、
    拒绝派发、跳过恢复重放）：`prepare_launch` 校验并快照为自持 `SubagentLaunch`（子硬取消 token 派生自父；
    `parent_readback` = 父工具集放行 `task_result`；别名占用集经 `list_subagent_task_meta` 只读）；
    `run_subagent_body<S: SubagentSink>` / `boxed_subagent_body` 让内联与后台共用同一子代理体；turn 取消时
    `SubagentEnd.summary` 为中性 `"cancelled"`
  - [supervise.rs](../../../crates/session/src/runner/supervise.rs) — 两阶段子代理监督（阶段 1 中断 / 空闲超时，阶段 2 宽限窗口
    到期才硬取消），不借用 `SessionState`（`SuperviseCtx::snapshot`）；`force_cancel_subagent` 复刻子代理清理副作用（含后台任务 panic）
  - [compact_step.rs](../../../crates/session/src/runner/compact_step.rs) — `maybe_compact`（手动模式硬上限门 + 自动压缩
    最多 3 次尝试）与 `TurnGuards`（doom 签名 / 工具失败计数 / bash 超时去重）；前台 turn 与后台结果注入共用
  - [bg.rs](../../../crates/session/src/runner/bg.rs) — 后台子代理枢纽 `BackgroundHub`：单一有界 mpsc 通道（`CHANNEL_CAPACITY`
    = 512）承载 `Incoming::{Event, Done}`，子帧先于结果入队故保序；`SubagentSink` + `ChannelSink`（`try_send`，满时先丢
    可丢帧 `is_droppable`，终态帧未入队则由结果合成补发）让子代理体可在 `tokio::spawn` 中运行；待投递集合按
    `call_id` 记账（`spawn_started(id)` / `mark_delivered(id)` / `pending_ids()` / `is_pending(id)`，未知 id 的投递
    是 no-op），`has_pending` = 集合非空；`parked_ids()` 暴露 stash 中的 id 供回收排除；`begin_run()` 每 run 换新
    通道并清空集合；`BackgroundGuard` Drop 取消仍存活的后台任务；`truncate_result` 共享截断
  - [bg_recover.rs](../../../crates/session/src/runner/bg_recover.rs) — 后台结果回收（纵深防御）：`recover_due(session,
    seen, grace)` 把仍在待投递集合、未 stash、库行已终态且持续 ≥ `RECOVER_GRACE`(1s) 的 id 从 `subagent_tasks` 行
    重建（`done_from_row`：`status != Completed` ⇒ 错误，`result` 缺失 ⇒ `(cancelled)`，`persisted` = 父工具集放行
    `task_result` 且行有文本），每次 poll 至多一条、按 `started_at`/id 升序；元数据轮询 `list_subagent_task_meta`
    （`NULL result`）后再 `get_subagent_task_in_parent` 取全文并二次校验终态；`seen` 是 per-id 宽限时钟，离开 pending
    或不再终态即剪除。见 [changelog](../../../features/changelog/2026-12-06/background-subagent-done-recovery.md)
  - [bg_wait.rs](../../../crates/session/src/runner/bg_wait.rs) — 后台结果投递与空闲等待：`notification` 合成 user 消息
    （`synthetic`，模型可见 body **仅为结果文本**，空结果以 `(no output)` 占位），按 `subagent_result_max_chars`（默认
    32_000 字符、0＝不截断）经 `truncate_result(text, limit, pointer)` 截断——已落库结果带续读指针
    `[truncated: first N of M chars; full result is stored — continue with task_result(task_id="…", offset=K)]`（K＝头部换行数
    + 1，行中截断重读该行），未落库 / 写库失败退纯通知；截断幂等：末行已是自家通知且 `N ≤ 当前 limit` 即原样返回。
    `deliver_pending` 按通道顺序转发子帧并**每轮至多注入一条结果**（其余暂存 stash、仍计为待投递），注入后立即跑
    `maybe_compact`；两个 `Done` 接收点先查 `is_pending(id)`，重复/未知 id 丢弃（不注入、不入 stash）；`wait` 委托
    `wait_with_grace`（默认 `RECOVER_GRACE`），250ms 轮询先 `bg_recover::recover_due`（命中则走同一 `inject`），
    再查 steer/队列；有偏 `select!`（父 cancel → turn cancel 重置 token → 通道帧 → 250ms 轮询）返回
    `WaitOutcome::{Cancelled, Proceed, Redrain}`（通道关闭且仍有待注入 ⇒ `Cancelled`；`Redrain` 不触发 LLM）；
    `settle_wait`：全部投递后才发 `Done`，取消时补 `apply_queued_model_switches` + `Status("interrupted")` + `Done`。见
    [changelog](../../../features/changelog/2026-12-01/background-subagent-delivery.md)、
    [changelog](../../../features/changelog/2026-12-06/background-subagent-done-recovery.md)
  - [drain.rs](../../../crates/session/src/runner/drain.rs) — 队列消费与空闲出口 `IdleAction` / `DrainModeAction`
    （`WaitBackground`：仍有未投递后台结果时停驻而非 `Done`；drain 模式下「转录以 User 结尾即刚注入的结果」先作答再等待）。
    后台门最先：`has_pending()` 为真时 `idle_drain` / `drain_mode_step` 与循环顶 `claim_steers_after_background`（steer.rs）一律不消费输入、原地停驻（drain 模式按纯函数 `needs_llm` 先作答刚注入的结果）。见
    [changelog](../../../features/changelog/2026-12-05/background-subagent-gates-queued-input-and-mode-switch.md)
    steer 优先于队列、每次提交至多吸收一条待处理输入：`idle_drain` / `drain_mode_step` pop 队列前先探测 pending steer，
    交回循环顶 `claim_steers`（[steer.rs](../../../crates/session/src/runner/steer.rs)）单独提交，队列行顺延到下一空闲
    边界；steer 命中裸控制命令而后台仍有待注入结果时由 `SteerApplyOutcome::Done` 分支接管——`skip_llm` 重入空闲边界，
    全部注入完成后才发一次 `Done`。见
    [changelog](../../../features/changelog/2026-12-02/steer-priority-one-pending-input-per-submission.md)
  - [entry/mod.rs](../../../crates/session/src/runner/entry/mod.rs) — 入口 future 与 `entry_registry`：裸 agent 切换
    （`split_control_prefix`）返回空 registry，在 `run_with_registry_scoped` 开短路、不触碰工具表、不付 MCP 冷启动等待；
    复合输入与 ClearContext 仍取全量
  - 其余：[execute.rs](../../../crates/session/src/runner/execute.rs)（工具批执行、`background_dispatch`）、
    [llm_call.rs](../../../crates/session/src/runner/llm_call.rs)（单次 LLM 调用与请求前工具集过滤）、[registry.rs](../../../crates/session/src/runner/registry.rs)（turn 工具表）、
    [dedup.rs](../../../crates/session/src/runner/dedup.rs)（bash 超时结果去重）、[input_recovery.rs](../../../crates/session/src/runner/input_recovery.rs)（输入投递簿记）、[event.rs](../../../crates/session/src/runner/event.rs)（`SessionEvent`）
- `task` 工具（[tools/task.rs](../../../crates/session/src/tools/task.rs)）— `background` 布尔参数（`core/json::prop_bool`）：
  未设置 / false / 非 bool 一律前台内联（批内并发，run 等本批全部返回）；显式 true 时 `execute.rs` 走
  `background_dispatch`，立即返回「已在后台启动」的 tool_result，run 空闲时等待全部后台结果（见
  [changelog](../../../features/changelog/2026-12-02/task-inline-default-and-background-notification-body.md)）
- `task_result` 回读工具（[tools/task_result.rs](../../../crates/session/src/tools/task_result.rs)）— 父转录只留截断头、
  全文落 `subagent_tasks`（DB 唯一事实源）；`task_result(task_id, offset, limit)` 以 `read` 同款窗口语义
  （[tools/line_window.rs](../../../crates/session/src/tools/line_window.rs)：行号 / tab / 5000 token 预算 / resume footer）从
  store 分页读出，按 `(parent_session_id, task_id)` 身份对查行（`get_subagent_task_in_parent`），运行中拒绝轮询；执行由
  runner 分派（registry 条目是 schema 存根）；subagent 关闭时与 `task` 一起隐藏；act / plan / command `ToolFilter::Allow`
  与 `bash_guard` 准入集放行，sidecar 不放行；截断指针只在父工具集放行 `task_result` 时附带（落库成功 且
  `parent_readback`）。子代理任务入库生成 `<形容词>-<名词>` 存储别名（[runner/subagent_name.rs](../../../crates/session/src/runner/subagent_name.rs)
  `for_task`：call_id 的 FNV-1a 确定性派生、撞名 `-2`/`-3` 去重；store `subagent_tasks.name` 列 +
  `UNIQUE(parent_session_id, task_id)` 索引），ack / 通知头 / web API / SPA 显示别名。见
  [changelog](../../../features/changelog/2026-12-04/subagent-task-identity-pair-and-readback-gating.md)、
  [changelog](../../../features/changelog/2026-12-03/subagent-result-readback-and-random-name.md)
- [src/model_switch.rs](../../../crates/session/src/model_switch.rs) — 请求边界变更队列 `ModelSwitchQueue`
  （`Arc<Mutex<VecDeque<RoundBoundary>>>`，前端经 `SessionState` 句柄 push、永不阻塞，runner 是唯一 drainer）：
  `RoundBoundary::ModelPick { mode, model }`（`queue_model_switch`）与 `RoundBoundary::ConfigReload { config, client }`
  （`queue_config_reload`）；两个 drain 点调用 `apply_queued_model_switches`（按提交顺序逐项应用，失败项报告 error、不中断
  后续）：① `run_one_llm_call` 返回后（Codex harness turn 后同样）；② `run_loop` 循环顶部、工具执行 / idle drain 之后、
  下一请求构建前。均先于使用该变更的请求的 `LlmRoundStart` 上报；在途请求沿用开始时的模型 / 生成参数（见
  [changelog](../../../features/changelog/2026-12-01/tui-model-pick-applies-before-next-request-and-notice-fades.md)）：
  - model pick：`set_mode_model_override` → `take_model_switch`（有效模型有变化才发 `ModelSwitch`）→ display-only 的
    `SessionEvent::ModelOverrideApplied { mode, model, error }`；
  - config reload：Shared 基值（`config.model`）变化先 `set_shared_model`，Store 失败只发 `ConfigReloadApplied { error: Some(..) }`、
    运行时保持旧配置；否则 `apply_config_reload(config, client)`，有效模型有变化手发 `ModelSwitch`，再发
    `ConfigReloadApplied { error: None }`；不在请求边界同步 MCP，由轮次边界 `ReloadConfig` 对账。两事件均
    `is_ephemeral_frame`（不落盘）；`pending_model_switches` 返回待应用数，`drain_round_boundaries` 取走全部。
  - **终态退出契约**：`run_loop` 每条退出路径（硬取消、drain-mode / idle 的 `Done`、压缩 / 持久化 / doom-loop /
    工具失败守卫的 `Error`、steer 哨兵与裸控制命令的 `Done`）都在终态帧前调用 `apply_queued_model_switches`；entry
    两处在 `clear_on_run_end` 之前，`?` 传播退出由 `run_loop_one_shot` 的 `Err` 分支应用——回执永远先于终态
    `Done` / `Error`，不把条目带到下一 turn；语义是「应用」而非「丢弃」（见
    [changelog](../../../features/changelog/2026-11-29/session-queued-changes-drain-before-terminal.md)）
- [src/model.rs](../../../crates/session/src/model.rs) — 按请求解析 Shared/Act/Plan 有效模型与生成参数（`effective_config_for`）：
  只有精确匹配的内置主 `act`/`plan` agent 用对应覆盖，自定义 agent、build/subagent/workflow 与辅助会话用 Shared；请求保留
  完整 `provider/model` 供 `ChatClient::prepare` 重路由；`take_model_switch` 按完整有效 `provider/model` 去重 `ModelSwitch`，
  `sync_request_model` 在 `LlmRoundStart` 前同步 `active_model`。会话模型选择：Shared 经 `set_shared_model_override` 持久化
  并立即生效（优先于 `modes.shared.model`），`{}`/缺省字段继承配置，整体 `NULL` 保持 legacy；显式模型优先级
  `--model` > `OPENCODER_MODEL` > Resume/Fork 会话选择 > per-mode config，`apply_explicit_model[_and_persist/_deferred]` 对
  模式感知行清空 Shared/Act/Plan 为 `{}`、legacy 行保持 `NULL`，保留分模式生成参数与 context overlay；legacy 行首次转为
  模式感知元数据（`update_mode_model`）时为未选择的模式钉住原 legacy 模型；`apply_env_reload` 持久化目标 Env 的 Shared
  到 `sessions.model` 并清空全部会话选择，保留 `skill_body_delivered`。两条路径均传播 Store 错误并在元数据写失败时补偿
  （`persist_model_row`）；新会话首次输入才落行，物化懒行失败只回滚本次新建的行、已有行绝不作为补偿删除对象；
  `inherit_model_overrides[_from]` 供关联新任务继承完整选择
- [src/control_cmd.rs](../../../crates/session/src/control_cmd.rs) — 控制命令（`/act` `/plan` `/agent` `/act_clear_context`）：
  `apply` 先发 `AgentSwitch` 事件再持久化 / harness 准备；`persist_agent` 对未建行会话直接返回，切换后的 agent 由惰性建行的
  `session_meta()` 随建行写入（见 [changelog](../../../features/changelog/2026-12-02/mode-switch-instant-chip-bare-switch-io-skip.md)）
- [src/subagent_steer_gate.rs](../../../crates/session/src/subagent_steer_gate.rs) — 非中断 subagent steer 的运行时准入门，
  锚定 provider-turn 边界；lib.rs re-export `SteerReservation`/`SubagentSteerGate`
- [src/compaction/](../../../crates/session/src/compaction) — 上下文压缩；`SUMMARY_PREFIX` 是合成摘要消息的公开标记（前端回放
  据此渲染）；`persist_summary` 对元数据写失败（含瞬时不可读页）有界退避重试且不重跑 summarize，该类失败 runner 不再重试
- [src/bash_guard.rs](../../../crates/session/src/bash_guard.rs) — plan/sidecar 只读执行门，Bash 判定走 [shellguard](../shellguard/index.md)
- [src/prompt.rs](../../../crates/session/src/prompt.rs)、[prompt/operator.rs](../../../crates/session/src/prompt/operator.rs) — 系统提示构建与 Operator 规则
- [skill_resolve.rs](../../../crates/session/src/skill_resolve.rs)（复合控制命令的 `$skill` 令牌解析）、[skill_context.rs](../../../crates/session/src/skill_context.rs)（Skill body 一次性投递）、
  [skill_context/catalog.rs](../../../crates/session/src/skill_context/catalog.rs)（`[skills]` 尾部提醒的注入清单：workdir `.agents/skills` 默认注入、全局根按
  config 启用，workdir 优先且同名遮蔽全局，表头仅在确有 workdir 条目时标注双根。见
  [changelog](../../../features/changelog/2026-12-05/workdir-agents-skills-catalog.md)）、
  [skill_lifecycle.rs](../../../crates/session/src/skill_lifecycle.rs)（`$skill` 一次性生命周期）、[mention_resolve.rs](../../../crates/session/src/mention_resolve.rs)（`@path` 提及展开）、
  [agent_pools.rs](../../../crates/session/src/agent_pools.rs)（随当前 agent 切换的 tools PATH / skill roots；`session_skill_roots` 顺序为
  agent 私有池 → workdir `.agents/skills` → 全局）
- [src/handoff.rs](../../../crates/session/src/handoff.rs)（转录折叠为单条 synthetic 指令消息，store 不动）、[tool_guard.rs](../../../crates/session/src/tool_guard.rs)（工具失败阈值守卫）、
  [dangling_tools.rs](../../../crates/session/src/dangling_tools.rs)（悬空 tool_use 修补）、[streamline.rs](../../../crates/session/src/streamline.rs)（assistant 文本保义精简）、
  [event_sink.rs](../../../crates/session/src/event_sink.rs)（`EventSink` 批量落盘事件）、[loop_registry](../../../crates/session/src/loop_registry/mod.rs)（活跃 drain 计数）、
  [extensions](../../../crates/session/src/extensions/mod.rs)（宿主注入的作用域工具）
- [src/harness/](../../../crates/session/src/harness) — 前端共用的执行器准备与续会话校验；
  [harness/resources.rs](../../../crates/session/src/harness/resources.rs) — agent 资源物料化 `prepare`：FS 重活（canonicalize、git-exclude 探测、
  递归 copy + 原子 rename）经 `MaterializePlan` 快照移到 `spawn_blocking`，裸切换控制路径不停滞 worker；
  [codex/launch.rs](../../../crates/session/src/harness/codex/launch.rs)、[process.rs](../../../crates/session/src/harness/codex/process.rs) — Codex 进程启动与管理；
  [codex/control/](../../../crates/session/src/harness/codex/control/mod.rs) — 可选外部输入协议；[harness/output.rs](../../../crates/session/src/harness/output.rs) — 共享模型最终文本的 JSON 提取
- [src/mcp/pool.rs](../../../crates/session/src/mcp/pool.rs) — 进程级连接池：Phase 2 新增 server 并发握手（`join_all`，结果保序），
  单 server 冷启动不拖住其余 server；Phase 1 差集、Phase 3 短锁应用与断开
- [src/runner/bg_shell.rs](../../../crates/session/src/runner/bg_shell.rs) — 会话级后台 Shell（`bash(background: true)` / `powershell(background: true)`）调度与生命周期闭环：通过 oneshot barrier 保证注册/DB 落库（Store v44 `bg_shells` 表）/`SessionEvent::BgShellStart` 严格先于退出/`BgShellEnd`/`Incoming::Done`；接入统一 `BackgroundHub`（`BackgroundKind::{Subagent, Shell}`）与 `bg_wait` 完成门控（全部后台 Shell 结束并串行逐轮投递结果前不发 `Done`），截断结果附带 `bg(action="read", id=..., offset=K)` 幂等行对齐续读指针；父硬取消清理整组后台 Shell，`bg_wait` 250ms 轮询通过 `SessionState::activity_tx` 静默续期避免 `build` 嵌套后台等待触发看门狗
- [src/tools/](../../../crates/session/src/tools) — 工具注册与实现；[command/](../../../crates/session/src/tools/command/mod.rs) 共享命令执行与后台任务；[bash/timeout.rs](../../../crates/session/src/tools/bash/timeout.rs) 统一 Unix/PowerShell 显式超时解析与 GNU `timeout` 裕量保障（无 130s 截断）；[bash/bg_launch.rs](../../../crates/session/src/tools/bash/bg_launch.rs) + [bash/bg_registry.rs](../../../crates/session/src/tools/bash/bg_registry.rs) 会话级进程组启动与孤儿回收；[bg_tool.rs](../../../crates/session/src/tools/bg_tool.rs) 唯一极简 `bg` 工具（`list`/`read`/`stop`，仅向 `act`/`plan`/`command`/`build` 开放，Schema Token 预算受单测锁定）；[view_image.rs](../../../crates/session/src/tools/view_image.rs) + [image_data.rs](../../../crates/session/src/tools/image_data.rs) 原生光栅图查看工具（严格魔数校验 PNG/JPEG/GIF/WebP、拒绝 SVG 并提示先光栅化、解析宽高元信息、走本地快速工具超时并向主 Agent `act`/`plan`/`command` 开放，Schema Token 预算 ≤120 受单测锁定，`plan` 经 `PLAN_ADMITTED` 放行）。见 [bg changelog](../../../features/changelog/2026-12-18/bash-timeout-and-bg-shell-parity.md) 与 [view_image changelog](../../../features/changelog/2026-12-19/native-view-image-primary-agents.md)
- [src/resume.rs](../../../crates/session/src/resume.rs) — 会话恢复（`resume` / `resume_deferred`、`ResumeRepairs`、后台标题生成）；
  `resume_with_prefetch` / `ResumePrefetch`：调用方已读的 session 行、harness runtime 与子任务行直接复用
  （`None` 或 id 不符的 meta 回退自行读取），重建结果与修复写入和普通 `resume` 逐项一致（TUI `/task` 切换用）；
  [src/fork.rs](../../../crates/session/src/fork.rs) — 会话派生（CLI `--fork`、Web API、TUI `/fork` 共用）；两者保留完整 Shared/Act/Plan
  可选覆盖及整体 `NULL`
- [src/resume_replay.rs](../../../crates/session/src/resume_replay.rs) — resume 的子任务 replay 编排（`resume_and_replay`、
  `replay_cancelled_tasks`）；`is_replay_candidate`：store `Cancelled` 行总是候选，`Running` 行仅当在 `stuck_task_ids` 中，
  其余 `Running` 留给活跃子进程；[src/resume_replay_child.rs](../../../crates/session/src/resume_replay_child.rs) — 单个子任务 replay（`replay_child`）
- [src/process/](../../../crates/session/src/process) — 进程身份与平台进程树（[identity.rs](../../../crates/session/src/process/identity.rs)、
  [windows.rs](../../../crates/session/src/process/windows.rs)）
- [tests/](../../../crates/session/tests) — 集成回归；支持边界见 [Windows](../../../features/platform/windows/index.md)
