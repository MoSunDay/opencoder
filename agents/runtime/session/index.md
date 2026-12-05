Commit: 0abfe0c77

# session 模块

会话运行时：drain 循环、工具注册、subagent、压缩、resume、cancel。
接缝：只依赖 `Arc<dyn Store>` 与 `Arc<dyn ChatStream>`，不做 HTTP/终端 IO。

## 索引
- [src/lib.rs](../../../crates/session/src/lib.rs) — 模块根与公共导出
  （`run`、`run_once`、`run_with_images`、`run_with_registry`、`SessionEvent`）；
  `SessionState::record` 在首条消息持久化时懒创建 session 行（标题取首条用户文本，
  并带上内存中已设置的 `requirement`）；append 外键失败时按内存状态重建已删除的
  会话行并重试一次（`INSERT OR IGNORE`，不恢复级联删除的子行）。
  `SessionState::new` 以 `Some(default())` 初始化模式元数据；Web 新建同样显式写入
  该值，历史数据库行和 bundle 中的整体 `NULL` 不改写为模式感知状态
- [src/runner/](../../../crates/session/src/runner) — drain/执行/sidecar/steer；
  [sidecar.rs](../../../crates/session/src/runner/sidecar.rs) `/sidecar` 子循环：零持久化，
  每轮 usage 以带标签的 `SidecarUsage`（成本通道、可落库，不属于 `is_sidecar_frame`）
  记入主任务 `[tok cost]`，但不写主任务 `real_context_tokens`（ctx 表保持主任务自己的
  最近一轮，见 [changelog](../../../features/changelog/2026-11-28/tui-sidecar-usage-cost-only.md)）；
  [subagent.rs](../../../crates/session/src/runner/subagent.rs) 子代理
  （`subagent` 配置开关默认开启，关闭后隐藏 `task` 工具并拒绝派发、跳过
  恢复重放）：`prepare_launch` 校验输入并快照为自持的 `SubagentLaunch`（子硬取消
  token 派生自父；`parent_readback` = 父工具集是否放行 `task_result`；别名去重占用集经
  `list_subagent_task_meta` 只读元数据、不加载结果文本），`run_subagent_body<S: SubagentSink>` /
  `boxed_subagent_body` 让内联与后台子代理共用同一子代理体、只换上报出口；turn 取消分支的
  `SubagentEnd.summary` 为中性 `"cancelled"`（UI 取消与父 steer 共用同一 token，runner 不区分来源）；
  子代理任务的落库 / 完成 / 取消一律按 `(parent_session_id, task_id)` 身份对写入；
  [supervise.rs](../../../crates/session/src/runner/supervise.rs) 两阶段子代理监督（阶段 1
  子代理 vs 中断 / 空闲超时，阶段 2 宽限窗口等其自清理、到期才硬取消），不借用
  `SessionState`（`SuperviseCtx::snapshot` 只取 Arc 句柄、token 与父会话 id，子代理经任意
  `SubagentSink` 上报）；`force_cancel_subagent` 复刻子代理清理副作用（按父会话 id + call_id
  标记 Cancelled、清登记、发终态 `SubagentEnd`，summary `"(cancelled)"`），后台任务 panic 时同样复用；
  [compact_step.rs](../../../crates/session/src/runner/compact_step.rs) 从 run loop 抽出的压缩步
  `maybe_compact`（手动模式硬上限门 + 3 次重试自动压缩）与 `TurnGuards`（doom 签名 /
  工具失败计数 / bash 超时去重的借用句柄），前台 turn 与后台结果注入共用同一压缩入口；
  [bg.rs](../../../crates/session/src/runner/bg.rs) 后台子代理枢纽 `BackgroundHub`：单一有界
  mpsc(512) 通道承载 `Incoming::{Event, Done}`，子帧先于结果入队故保序由构造保证；
  `SubagentSink` trait + `ChannelSink`（`try_send`，满时先丢可丢帧；记录终态 `SubagentEnd`
  是否入队成功，未成功时后台任务在 `Done` 前补发由结果合成的终帧）让子代理体能在
  `tokio::spawn` 中运行；`spawned`/`delivered` 原子计数之差即未投递完成数（`has_pending`）；
  `begin_run()` 每 run 换新通道并清零计数（旧 run 的残留任务发送失败而非串入新流）；
  `BackgroundGuard` Drop 时取消仍存活的后台任务（覆盖含 `?` 传播在内的所有 run 出口）；
  [bg_wait.rs](../../../crates/session/src/runner/bg_wait.rs) 后台结果投递与空闲等待：
  `notification` 合成 user 消息（`synthetic = true`，display 短头——有存储别名时
  `background subagent <别名> (<id 前 8 位>) finished`、无名退 `background subagent <id 前 8 位> finished`（`delivery_label`），模型可见 body **仅为结果文本**（空结果以 `(no output)` 占位——`push_user` 会整体丢弃空 user 消息，请求不得以 assistant 结尾）——经
  `truncate_result(text, limit, pointer)` 按 `subagent_result_max_chars` 截断——默认 32_000 字符、0＝不截断；已落库结果（`persisted`）追加带续读指针的通知 `[truncated: first N of M chars; full result is stored — continue with task_result(task_id="…", offset=K)]`（`K`＝头部换行数 + 1，行中截断重读该行），未落库 / 写库失败退纯通知 `[truncated: first N of M chars]`；`truncate_result` 幂等——仅当末行严格解析为 `[truncated: first N of M chars(; …)]` 且 `N ≤ 当前 limit` 才原样返回（防真实输出末行误命中；父 limit 收紧后仍会重截），通知处的第二次截断不削指针；不含提醒样板 / task_id / 类型 / prompt / status）；`deliver_pending` 按通道
  顺序转发子帧（跳过缓冲的 `Done` 标记，后续子帧不丢）、逐条注入已完成结果，每条之后独立跑一次 `maybe_compact`；`wait` 有偏
  `select!`（父 cancel 转发缓冲子帧但不注入 → turn cancel 重置 token → 通道帧 → 250ms 轮询
  steer/队列）在 run 空闲边界等待全部后台子代理，返回
  `WaitOutcome::{Cancelled, Proceed, Redrain}`（事件通道关闭且仍有待注入 ⇒ `warn!` + `Cancelled` 收尾而非高频轮询；`Redrain` 不触发 LLM，`skip_llm` 重入空闲边界
  吸收唤醒它的输入）；`settle_wait` 折叠注入数与 `Done` 时机（全部投递后才发 `Done`，取消时补
  `apply_queued_model_switches` + `Status("interrupted")` + `Done`）；steer 命中裸控制命令而后台仍有待注入结果时由 run_loop 的 `SteerApplyOutcome::Done` 分支接管——`skip_llm` 重入空闲边界，全部注入完成后才发一次 `Done`（`apply_steer_batch` 不再自发 `Done`，后台子代理不被提前取消，守 drain 不变量）；失败路径的截断与续读指针基于同一份持久化文本（先组 `detail` 再截断，读回 offset 对齐）；`is_droppable` 递归 `SubagentChild` 背压分级；
  [entry/](../../../crates/session/src/runner/entry/mod.rs) 入口 future
  （`entry_registry` 对裸 agent 切换——`split_control_prefix` 判定
  `(SwitchAgent, None)`，与消费点短路同一解析器——返回空 registry：命令在
  `run_with_registry_scoped` 开短路、不触碰工具表，不再为其付全量 registry 的
  逐 server MCP 冷启动等待；复合输入与 ClearContext 仍取全量）、
  [drain.rs](../../../crates/session/src/runner/drain.rs) 队列消费与空闲出口 `IdleAction` /
  `DrainModeAction`（`WaitBackground`：仍有未投递后台结果时停驻而非 `Done`；drain 模式下
  「转录以 User 结尾即刚注入的结果」优先于等待，先作答再等待；**steer 优先于队列、每次提交
  至多吸收一条待处理输入**：`idle_drain` / `drain_mode_step` 在 pop 队列前先探测 pending
  steer，有则直接把控制权交回循环顶的 `claim_steers` 单独提交，队列行留到 steer 轮结束后的
  下一个空闲边界再消费——否则被 pop 的队列文本会与下一轮吸收的 steer 挤进同一个 provider
  请求，见
  [changelog](../../../features/changelog/2026-12-02/steer-priority-one-pending-input-per-submission.md)）。
  `task` 工具（[tools/task.rs](../../../crates/session/src/tools/task.rs)）的 `background` 布尔参数
  （`core/json::prop_bool`）：由 harness 控制路由，未设置 / false / 非 bool 一律前台内联——
  批内并发执行、run 等本批全部 subagent 返回后才继续（无自动「批量→后台」路由）；
  显式 true 时 `execute.rs` 走 `background_dispatch`，调用立即返回「已在后台启动」的
  tool_result，父 run 继续；run 空闲时等待全部后台结果
  （见 [changelog](../../../features/changelog/2026-12-01/background-subagent-delivery.md)、
  [内联默认 + 通知正文只含结果](../../../features/changelog/2026-12-02/task-inline-default-and-background-notification-body.md)）；
  `task_result` 回读工具（[tools/task_result.rs](../../../crates/session/src/tools/task_result.rs)）：
  父转录只留截断头、全文落 `subagent_tasks`（DB 唯一事实源），截断通知携带 `task_id` + offset，
  `task_result(task_id, offset, limit)` 以 `read` 同款窗口语义（行号 / tab / 5000 token 预算 /
  resume footer，[tools/line_window.rs](../../../crates/session/src/tools/line_window.rs) 共享渲染）
  从 store 分页读出；按 `(parent_session_id, task_id)` 身份对查行
  （`get_subagent_task_in_parent`，跨会话同名 task_id 互不可见、也不泄露「运行中」状态），
  运行中拒绝轮询，`limit < 1` 为模型可见错误；执行由 runner 分派（registry 条目是 schema
  存根），subagent 关闭时与 `task` 一起隐藏；act / plan / command `ToolFilter::Allow` 与
  `bash_guard` 准入集同步放行（sidecar 无 store、独立会话 id，读不到任何任务，不放行）；
  截断指针只在父工具集放行 `task_result` 时附带（落库成功 且 `parent_readback`，否则退纯截断
  通知）；子代理任务入库生成 `<形容词>-<名词>`
  存储别名（[runner/subagent_name.rs](../../../crates/session/src/runner/subagent_name.rs)
  `for_task`：call_id 的 FNV-1a 确定性派生、撞名 `-2`/`-3` 去重；store v43 `name` 列 +
  `UNIQUE(parent_session_id, task_id)` best-effort 索引），ack / 通知头 / web API / SPA 显示别名，
  见 [changelog](../../../features/changelog/2026-12-03/subagent-result-readback-and-random-name.md)
- [src/model_switch.rs](../../../crates/session/src/model_switch.rs) — 请求边界变更队列
  `ModelSwitchQueue`（`Arc<Mutex<VecDeque<RoundBoundary>>>`，句柄经 `SessionState` clone 给
  前端；push 永不阻塞、runner 是唯一 drainer）：前端在 LLM 请求进行中 push
  `RoundBoundary::ModelPick { mode, model }`（`/model` session-only 选择，
  `queue_model_switch`）或 `RoundBoundary::ConfigReload { config, client }`（已落盘的
  `/config` 保存，`queue_config_reload`，client 由前端用与 worker 相同的构造器从 config
  预建），runner 在**两个 drain 点**调用 `apply_queued_model_switches` 按提交顺序逐项应用（失败项
  报告 error、不中断后续项）：① `run_one_llm_call` 返回后（Ok/Err 均调用，Codex harness
  `run_turn` 后同样；覆盖请求在途期间入队的变更）；② `run_loop` 循环顶部、工具执行 / idle
  drain 之后、`harness::prepare` / 硬限制 / 压缩门 / `sync_request_model` 之前（无请求在途；
  工具阶段入队的 pick 不再晚一轮生效，压缩簿记与下一次请求同时看到新配置）。两处都先于使用
  该变更的请求的 `LlmRoundStart` 上报；在途请求始终用它开始时显示的模型 / 生成参数
  （见 [changelog](../../../features/changelog/2026-12-01/tui-model-pick-applies-before-next-request-and-notice-fades.md)）：
  - model pick 走与空闲 `/model` 相同的持久化路径 `set_mode_model_override` →
    `take_model_switch`（有效模型有变化才发 `ModelSwitch`）→ 发 display-only 的
    `SessionEvent::ModelOverrideApplied { mode, model, error }`；
  - config reload 走与 worker 轮次边界 `reload_config` 相同的规则：Shared 基值
    （`config.model`）变化先 `set_shared_model`，Store 失败只发
    `ConfigReloadApplied { error: Some(..) }`、运行时保持旧配置；否则
    `apply_config_reload(config, client)`，有效模型有变化手发 `ModelSwitch`
    （`apply_config_reload` 会重置去重台账），再发 `ConfigReloadApplied { error: None }`；不在
    请求边界同步 MCP（工具即将执行），由轮次边界的 `ReloadConfig` 对账完成。
  两个事件均 `is_ephemeral_frame`（持久化门不落盘）；`pending_model_switches` 返回待应用项
  数，`drain_round_boundaries` 取走全部待应用项。
  **终态退出契约**：`run_loop` 的每条退出路径——循环头 / 工具批次 / steer 批次的硬取消、drain-mode
  与 idle 的 `Done`、manual-compact 门 / 压缩失败 / 持久化失败 / doom-loop / 工具失败守卫的 `Error`、
  steer 哨兵与裸控制命令的 `Done`——都在终态 `Done` / `Error` 帧之前调用 `apply_queued_model_switches`
  （`run_loop` 自身发出的 `Status("interrupted")` 同样在回执之后；LLM 流中取消与压缩中取消的 `Status`
  由深层 helper 先发，回执仍先于其后的终态帧）；entry 的两处放在 `clear_on_run_end` 之前，不被 skill
  清理失败的 `Error` 抢先；`?` 传播退出的条目由 `run_loop_one_shot` 的 `Err` 分支应用（此时 session 侧
  尚未发终态）。回执因此永远先于终态 `Done` / `Error`，任何退出都不把条目带到下一 turn（否则下一 turn
  首请求返回后会用残留项覆盖用户空闲时的最新修改）；语义是「应用」而非「丢弃」——UI 已提交显示、
  配置已落盘（见 [changelog](../../../features/changelog/2026-11-29/session-queued-changes-drain-before-terminal.md)）。
- [src/model.rs](../../../crates/session/src/model.rs) — 按请求解析 Shared/Act/Plan
  有效模型与生成参数；只有精确匹配的内置主 `act`/`plan` agent 使用对应覆盖，
  自定义 agent、build/subagent/workflow 与辅助会话使用 Shared。请求保留完整
  `provider/model` 供 `ChatClient::prepare` 重路由并在 wire 请求中移除 provider
  前缀；有效生成参数和当前模式 `context_limit` 同时供请求、压缩与硬限制检查。
  `take_model_switch` 按完整有效 `provider/model` 去重 `ModelSwitch`：重复调用和仅
  生成参数变化不发事件，同裸模型 ID 的 provider 变化只发一次；`LlmRoundStart` 前
  与 reload/set 共用 `active_model` 同步，避免下一请求重复发事件。
  `inherit_model_overrides[_from]` 供关联新任务继承完整 Shared/Act/Plan 选择。
  Shared 会话选择经 `set_shared_model_override` 持久化并立即成为有效模型，优先于
  `modes.shared.model`；`{}`/缺省字段表示继承配置，整体 `NULL` 保持 legacy。
  显式模型优先级为 `--model` > `OPENCODER_MODEL` > Resume/Fork 会话选择 >
  per-mode config；resume 后重应用同一显式胜者，模式感知行清空 Shared/Act/Plan
  为 `{}`，legacy 行保持 `NULL`，同时保留分模式生成参数与 context overlay。
  Env reload 持久化目标 Env 的 Shared 到 `sessions.model` 并清空全部会话选择为
  `{}`，避免 resume 回到旧 Env。两条路径均传播 Store 错误，`sessions.model` 成功而
  元数据写失败时补偿第一步，显式路径还恢复 config、模型标签与请求身份。
  新会话保持首次输入才落行；启动显式覆盖和关联任务继承只改内存。会话模型操作需要
  物化懒行时，以最终模型/元数据一次插入，后续 harness 写失败只回滚确认由本次新建的
  行，已有行只更新且绝不作为补偿删除对象；回滚失败会明确报告残留。Env reload 保留
  `skill_body_delivered`，不重复投递已消费的一次性 Skill body
- [src/subagent_steer_gate.rs](../../../crates/session/src/subagent_steer_gate.rs)
  — 非中断 subagent steer 的运行时准入门，锚定 provider-turn 边界；
  `lib.rs` re-export `SteerReservation`/`SubagentSteerGate`
- [src/harness/](../../../crates/session/src/harness) — 前端共用的执行器准备与
  续会话校验（`SessionState` 入口）
- [src/control_cmd.rs](../../../crates/session/src/control_cmd.rs) — 控制命令
  （`/act` `/plan` `/agent` `/act_clear_context`）：`apply` 先发
  `AgentSwitch` 事件再持久化 / harness 准备（前端换牌不被 IO 拖住；worker 命令
  串行故无后继命令可观察乱序）；`persist_agent` 对未建行会话直接返回——零行
  UPDATE 只付写锁延迟，切换后的 agent 由惰性建行的 `session_meta()` 随建行写入，
  已有行（外部 `mark_session_created`）仍原地更新（见
  [changelog](../../../features/changelog/2026-12-02/mode-switch-instant-chip-bare-switch-io-skip.md)）
- [src/mcp/pool.rs](../../../crates/session/src/mcp/pool.rs) — 连接池：Phase 2
  新增 server 并发握手（`join_all`，结果保序），单 server 冷启动不再以自身
  init 超时（30s/10s 上限不变）拖住其余 server 与其后的控制命令；Phase 1 差集
  计算、Phase 3 短锁应用与断开（kill_on_drop）不变
- [harness/resources.rs](../../../crates/session/src/harness/resources.rs) —
  agent 资源物料化 `prepare` 改 async：FS 重活（canonicalize、git-exclude 探测、
  递归 copy + 原子 rename）经 `MaterializePlan` 快照移到 `spawn_blocking`
  （一层递归 boxed），异步调用方——尤其必须零延迟的裸切换控制路径——不再停滞
  worker 运行时；同根同名命中仍同步读小 snapshot 快速返回
- [codex/launch.rs](../../../crates/session/src/harness/codex/launch.rs)、
  [process.rs](../../../crates/session/src/harness/codex/process.rs) — Codex
  进程启动与管理
- [codex/control/](../../../crates/session/src/harness/codex/control/mod.rs)
  — 可选外部输入协议
- [harness/output.rs](../../../crates/session/src/harness/output.rs) — 共享模型
  最终文本的 JSON 提取
- [src/tools/](../../../crates/session/src/tools) — 工具注册与实现；
  [command/](../../../crates/session/src/tools/command/mod.rs) 共享命令执行与
  后台任务
- [src/bash_guard.rs](../../../crates/session/src/bash_guard.rs) — plan/sidecar
  只读执行门，Bash 判定走 [shellguard](../shellguard/index.md)
- [src/compaction/](../../../crates/session/src/compaction) — 上下文压缩；
  `SUMMARY_PREFIX` 是合成摘要消息的公开标记（前端回放据此渲染压缩内容）
- [src/prompt.rs](../../../crates/session/src/prompt.rs)、
  [prompt/operator.rs](../../../crates/session/src/prompt/operator.rs) — 系统提示
  构建与 Operator 规则
- [skill_resolve.rs](../../../crates/session/src/skill_resolve.rs) —
  技能与 `@` 提及解析
- [src/resume.rs](../../../crates/session/src/resume.rs) — 会话恢复；
  [src/fork.rs](../../../crates/session/src/fork.rs) — 会话派生；两者保留完整
  Shared/Act/Plan 可选覆盖及整体 `NULL`。legacy 行首次转为模式感知元数据时，会为
  未选择的模式显式保留原 legacy 模型，不追溯套用新的模式配置覆盖
- [src/resume_replay.rs](../../../crates/session/src/resume_replay.rs) — resume 的子任务
  replay 编排（`resume_and_replay`、`replay_cancelled_tasks`）；`SessionState::stuck_task_ids`
  记录 repairs 标记 Cancelled 的任务 id，`is_replay_candidate` 在 `resume_deferred` 首轮
  （repairs 未落地）只把这些 Running 任务当回放候选，其余 Running 留给活跃子进程；
  [src/resume_replay_child.rs](../../../crates/session/src/resume_replay_child.rs) — 单个子任务
  replay（`replay_child`）
- [src/process/](../../../crates/session/src/process) — 进程身份与平台进程树
  （[identity.rs](../../../crates/session/src/process/identity.rs)、
  [windows.rs](../../../crates/session/src/process/windows.rs)）
- [tests/](../../../crates/session/tests) — 集成回归；支持边界见
  [Windows](../../../features/platform/windows/index.md)
