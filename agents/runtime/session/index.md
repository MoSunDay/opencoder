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
  恢复重放）、
  [entry/](../../../crates/session/src/runner/entry/mod.rs) 入口 future、
  [drain.rs](../../../crates/session/src/runner/drain.rs) 队列消费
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
