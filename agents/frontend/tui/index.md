Commit: 0abfe0c77

# tui 模块

ratatui + crossterm 终端交互界面。细节以代码为准；历史只在条目末尾留 changelog 链接。

## 索引

- `src/app.rs`、`src/app_loop.rs` — App 状态与主事件循环；
  [app_loop_actions.rs](../../../crates/tui/src/app_loop_actions.rs)（slash 分发、steer、cancel、
  subtask 回填）与 [app_loop_confirm.rs](../../../crates/tui/src/app_loop_confirm.rs)（清空上下文
  武装守卫）按 800 行上限拆出，`pub(crate)` 项由 `app_loop.rs` 再导出，调用点保持 `app_loop::…` 路径
- [sys_tokens_bg.rs](../../../crates/tui/src/sys_tokens_bg.rs) — 模式切换 / 清空折叠 / skill 镜像的
  `[tok cost]` 后台估算：先折叠 chip（乐观换牌）再发起估算（名字键控共享槽、最新请求胜出、槽深 16），
  `app.rs` 动画 ticker 每 tick 取最新就绪值回填（≤1 tick），热缓存 `peek` 当帧即得；
  `dispatch_mode_switch` Run 臂、`fire_clear_confirm`、`refresh_skill_mirrors` 共用该契约
- [app_switch.rs](../../../crates/tui/src/app_switch.rs) — 会话切换意图原子化：`PendingSwitch` 把
  `TaskPick` 与切换成功后采用的父会话绑在一起；显式切换（含 `/subtasks` Enter 下钻）先丢弃在途
  `/agent` 查询，晚到的查询结果只在暂存槽为空时接受，失败切换不采用父指针
- [app_bootstrap.rs](../../../crates/tui/src/app_bootstrap.rs) — 启动、恢复运行态或远端绑定；
  进程级模型按 `--model` > `OPENCODER_MODEL` > 持久化会话选择 > per-mode config 解析，client 在显式
  覆盖后构造，resume 恢复持久化选择后再重应用同一显式胜者
- [app_task.rs](../../../crates/tui/src/app_task.rs) — 任务管理与本地新任务运行设置。`/task` New 继承
  Shared 有效模型、完整会话元数据与 `providers`（含 session-only 变更），其余从磁盘重载，client 基于
  同一 `new_config` 构造（`inherit_model_overrides` 只对显式选模返回 `Some`）；继承先写内存，首条持久化
  前不落 session 行。Resume/Fork 先恢复持久化选择再重应用显式胜者，恢复 / client 构造 / 模型持久化 /
  新 worker 就绪全部成功后才同步外层 config/client/chat/context，任一失败保留原状态；远端 `remote::load`
  先于本地 resume，错误链带 `task switch remote load|resume for session <id>`，失败只按 session id +
  错误链记 warn（见 [changelog](../../../features/changelog/2026-11-28/task-switch-remote-load-context.md)）。
  Resume/Fork 目标的 session 行、`harness_runtime`、`list_subagent_tasks` 各只读一次（`SwitchPrefetch`），
  供 resume（`resume_with_prefetch`）、转录回放（`replay_into_chat_with`）、`[sub x/x]` 重算与 watcher
  重新武装（`maybe_spawn_watcher_with_registry`）复用；首次访问的 steer / queue 两次 `pending_inputs`
  并发；切换按段打 `tracing::debug!`（`task switch timing`：load / client / away_registry / replay /
  pending / total，只含 id 与计数，见 [changelog](../../../features/changelog/2026-12-07/task-switch-load-perf.md)）
- [worker.rs](../../../crates/tui/src/worker.rs) — 分派 Server 或本地会话 actor，桥接 `SessionEvent`
  到聊天渲染；turn 代标：`ResetCancel(CancellationToken, gen)` / `TurnDone(String, gen)` 携带并回显
  代数，app 逐 turn 比对 `turn_gen` 丢弃旧代结果；回合失败以 per-turn `Arc<AtomicBool>` 去重 Error 事件
- 启动 / 退出时序 — 契约：启动→首帧与所有退出路径 ≤ 3 s（`src/main.rs` `boot_clock::mark()`，首帧行
  `first frame in Xms`）。首帧路径无写事务、无进程 spawn：会话行惰性落行；resume 走 `resume_deferred`
  → `spawn_repairs`，显式模型走 `apply_explicit_model_deferred` → `spawn_model_persist`，均后台 apply；
  `run_tui` 开头 `prefetch_tool_deps()` 预热退出提示探测。store 层：`busy_timeout` 2 s（`BUSY_TIMEOUT`）、
  `opencoder_database::busy` 的 `RETRY_BUDGET` 120 s（后台写者）/ `STARTUP_RETRY_BUDGET` 5 s（冷打开）。
  退出预算：输入 drain `DRAIN_QUIET` 40 ms / `DRAIN_CAP` 150 ms → 最终 flush `FINAL_FLUSH_TIMEOUT` 500 ms
  （`await_final_flush`）→ worker 退出 `SHUTDOWN_WORKER_TIMEOUT` 1.5 s（超时 abort）；`/task` 切换后
  `TaskSwitchState.worker` 重绑，退出 join 当前 worker。e2e：
  [tests/tui_startup_exit_timing_e2e.rs](../../../tests/tui_startup_exit_timing_e2e.rs)（真实 pty，缺
  `script` 时跳过；见
  [changelog](../../../features/changelog/2026-11-29/tui-startup-exit-three-second-budget.md)）
- `src/key_handler.rs`、`src/keymap.rs` — 键盘分发与映射（模式切换门禁）
- [clear_confirm.rs](../../../crates/tui/src/clear_confirm.rs) — 清空上下文折叠（`/act_clear_context`、
  `/clear_context` 与 plan 下 Shift+Tab）的 TUI 直接武装/触发门禁 `gate(running, agent)`：父任务运行中
  拒绝武装（共享 busy flash）、非 plan 拒绝、否则武装；`/` 弹窗、空闲 Enter / Tab、Shift+Tab 与触发复检
  同走此门，拒绝不武装不动草稿。运行中键入的文本不走此门：Enter 转 steer、Tab 入队，由 runner 在下一
  消费点应用折叠；subagent 聚焦时 Enter / Tab 在键层拒绝。仅 TUI 直接路径受限，runner / Web API / CLI
  任意状态可用（见
  [changelog](../../../features/changelog/2026-11-29/tui-clear-context-plan-idle-gate.md)、
  [changelog](../../../features/changelog/2026-12-01/tui-clear-context-running-queue-steer.md)）
- `src/composer.rs`、`src/chat.rs`、`src/render.rs` — 输入、消息渲染与渲染入口；
  [render_composer.rs](../../../crates/tui/src/render_composer.rs)（composer 区与状态 chip），
  `render_status.rs` / `render_hits.rs` / `render_popups.rs` 为其按职责拆出的子模块
- `src/chat_step_render.rs` — Step 阶梯：纯用户控制、默认折叠（组行 `{▸|❯} N Steps` + 运行中 spinner
  提示），只渲染已落定 step（`chat_steps.rs::settled_steps`；行数镜像 `chat_headers.rs` 与点击目标
  `chat.rs` 同门控）。turn 实时区由 `chat_flatten.rs::flatten_with` 内联在运行中阶梯之后、Subagent 块
  之上，与转录共用滚动窗，首个 step 流式期间阶梯零行；live 区头行 `> streaming`
  （`LIVE_ROW_OPEN_PREFIX`）/ `▸ streaming`（`GROUP_ROW_CLOSED_PREFIX`），默认展开，点击头行
  （`toggle_live_region`）或 Ctrl+L（`collapse_all_collapsible`）收起，每个新 turn 重新展开；
  `chat_live_turn.rs::render_lines` 收起时仅头行，区内只有 thinking + 调用行（无 step 计数、无 Say）。
  open Say 开始其上方阶梯整体退场（`chat_steps.rs::group_before_say`，隔 Subagent 块亦算），seal 后与
  邻接阶梯合并为 `Say(n steps)` 头行（`say_after_group`）；夹在阶梯与其 Say 之间的 Subagent 段提到该
  Say 上方渲染（`chat_steps.rs::render_order`）。copy 模式 `flatten_for_copy` 排除 live 区（见
  [changelog](../../../features/changelog/2026-11-09/live-region-inline-below-ladder-collapsible.md)、
  [changelog](../../../features/changelog/2026-11-09/tui-ladder-retires-on-say-stream.md)、
  [changelog](../../../features/changelog/2026-11-23/subagent-transparent-step-say-pairing.md)、
  [changelog](../../../features/changelog/2026-11-27/subagent-section-above-say.md)）
- `src/chat.rs` toggle_subagents / `chat_flatten.rs` 分组头 / `chat_headers.rs::subagent_group_headers`
  — Subagent 分组折叠：每段连续 Subagent 块前置 dim warn 分组头，`> subagents` 展开态（其下每行
  `⤷ subagent [kind] prompt …` 保留完整明细）、`▸ subagents` 收起态（只留分组头）。视图级
  `ChatView::subagents_collapsed`（默认展开、跨 turn 持久）；压缩默认折叠 `ChatView::subagents_auto_folded`
  （`compaction_block.rs` 武装，仅覆盖最新 `Compaction` 块上方的分组，摘要后新 run 不受影响，
  `flatten_with` / `collect_headers` / line_accounting 三镜像按 run 首块解析）；点击分组头
  （`app_mouse.rs`，经 `collapse_view` 作用于聚焦子视图）一次折叠 / 展开该视图全部分组并清除压缩默认折叠，
  点击可见 subagent 行进入子代理视角；copy 保留分组头，Ctrl+L 同样收起
  （见 [changelog](../../../features/changelog/2026-11-27/subagent-fold-toggle.md)、
  [changelog](../../../features/changelog/2026-12-06/compaction-auto-folds-subagents-above-summary.md)）
- `src/chat.rs` toggle_queue_panel / `theme.rs` tok_label_fits / `render_hits.rs` queue_toggle_btn —
  queued/steer 面板折叠：body 底边左下 `[tok cost N]` 角标前置 `> ` / `▸ ` 标记，仅 pending（steer +
  queue）> 0 且非 plan 时绘制。顶层 `ChatView::queue_collapsed`（默认展开）：点击标记
  （`app_mouse.rs` → `toggle_queue_panel`）作用于顶层视图，不入 Ctrl+L、不动滚动 / focus；pending 归零
  `app_display::rearm_queue_fold` 自动展开；终端过窄（`tok_label_fits`，< 30 列）标签连同标记整体省略；
  copy 模式不画（见 [changelog](../../../features/changelog/2026-12-02/tui-queue-fold-toggle.md)）
- `render_hits.rs` record_subagent_cancel_hits / `render.rs` draw_subagent_cancel_btns /
  `app_mouse.rs` CancelSubagent / [subagent_cancel.rs](../../../crates/tui/src/subagent_cancel.rs) —
  running 态 subagent 行右缘 ` ✕ cancel ` 按钮（`SUBAGENT_CANCEL_BTN_W` 10 格，正文宽 < 30 不画），双击
  确认：首击武装（`ChatView.cancel_arm`，`SUBAGENT_CANCEL_ARM_MS` 1.5 s，标签换 ` ✕ again? `），窗内
  再击 `MouseOutcome::CancelSubagent` → `after_mouse_outcome` 乐观 `mark_subagent_cancelled`（行即刻置
  cancelled、live 计数递减）；`mark_subagent_done` 仅 running→done 翻转时递减防双计（见
  [changelog](../../../features/changelog/2026-12-02/tui-subagent-cancel-double-click-confirm.md)）
- [chat_steps_replay.rs](../../../crates/tui/src/chat_steps_replay.rs) — 回放侧 Step 阶梯归一：
  `coalesce_steps` 折叠 Thinking、按 Say 闭合并组（与 `chat_steps.rs` 共用阶梯语义）
- `session_ui/replay.rs` — 压缩摘要合成消息（`SUMMARY_PREFIX`）由回放入口拦截并就地渲染为
  `Compaction` 折叠块；`/task` 切换、resume 与 mid-run 重建共用 `summary + tail + 续跑` 顺序；
  [session_ui/subagent_blocks.rs](../../../crates/tui/src/session_ui/subagent_blocks.rs) `build_subagent_blocks`
  用 JoinSet + 信号量（8）并发重建整批子代理卡片、按记录顺序返回（不足 2 张内联；panic 的卡由调用方内联补建），
  `replay_into_chat_with` 接收调用方已读的 meta / task 行（`/task` 切换）而不重读；
  `build_subagent_block`
  的卡片 summary 经 `chat_helpers::subagent_summary_preview` 单行化并截断到 `SUBAGENT_SUMMARY_COLS`（120 列），
  与实时 `mark_subagent_done` 行同形——持久化 result 全文只留在 store / 子视图（见
  [changelog](../../../features/changelog/2026-12-07/tui-subagent-summary-bounded-row.md)）；
  `compaction_block.rs::finalize_compaction` 对回放孪生块幂等去重；mid-run 压缩重建丢弃在途 prompt 的
  `User` 回显（clear-context 重建仍补回显边界）。嵌套子视图同契约：`ChatView::apply(TranscriptReset)` →
  `session_ui/reset_fold.rs::rebuild_view_from_messages` 就地折叠（一个摘要块恒在头部，连续压缩只留最新），
  孙代理卡片随折叠重挂——压缩折叠后无法挂回 spawning 消息的卡片/记录置于 `Compaction` 块上方
  （store-aware 与 store-free 及 remote 内联重建同一顺序契约，clear-context 保持末尾/丢弃旧语义；见
  [changelog](../../../features/changelog/2026-12-05/background-subagent-gates-queued-input-and-mode-switch.md)）；
  compacting 回放/重建后武装压缩默认折叠（resume、`/task` 切换、store-aware 重建共用
  `replay_into_chat_inner` 尾部武装点；store-free 折叠自武装），摘要上方失联记录 / 携带卡片默认收起为
  `▸ subagents` 头行（见
  [changelog](../../../features/changelog/2026-12-06/compaction-auto-folds-subagents-above-summary.md)）；[session_ui/carry.rs](../../../crates/tui/src/session_ui/carry.rs) `carry_view_state`
  是重建唯一携带集合（`subagents_collapsed` / `live_collapsed`，三条重建路径同用；见
  [changelog](../../../features/changelog/2026-11-27/subagent-compaction-fold.md)）
- [src/model_menu/](../../../crates/tui/src/model_menu/mod.rs) — `/model` 与 `/config` 只选 Act/Plan
  （Shared 是配置文件中的继承基值；顶层生成参数只在配置文件维护）。Act/Plan 分别编辑 `modes.act`/`modes.plan`，
  两行始终显示有效模型值（未覆盖时继承 Shared 基值），生成参数的 `i`/Delete 以显式 `null` 恢复继承。
  Provider 新增 / 编辑 / 删除统一进入保存范围确认：`y`/Enter 写磁盘、`n` 仅改会话、Esc 取消且不切换
  模型；菜单显示 `Active Env` 与解析后的 `Save target`。`/model` 的 patch 只含 `modes.act|plan.model`
  （`model_menu/patch.rs::to_json_for_mode` 对非 Shared 去掉顶层 `model`，`selection_from_patch` 不把顶层
  `model` 当作会话选择；顶层 Shared 默认仅 onboarding 写入）。legacy 行（NULL 元数据）首次
  Act/Plan 选择把 Shared 与另一模式钉到行持久的 legacy 基值（`crates/session/src/model.rs::
  update_mode_model`；显示副本 `display_overrides` 镜像）；`{}` 表示继承配置，整体 `NULL` 保持 legacy
  单模型语义。模型菜单与 `/cli`、`/skill` 显式使用 `EnvAware`：有活动 Env 写对应 Env 文件，否则回退
  legacy `Auto`（见 [changelog](../../../features/changelog/2026-11-28/tui-config-aligns-with-model.md)）
- [model_menu/env.rs](../../../crates/tui/src/model_menu/env.rs)、
  [env_view.rs](../../../crates/tui/src/model_menu/env_view.rs) — `/env`、`/envs` 本地 Env 管理
  （`use`/`activate`、`create`/`new`、`delete`/`rm`、`off`/`none`；Enter 使用、`n` 新建、`o` 不使用、`d`
  删除）；`/env <name>` / `off` 默认操作 **repo 级选择**（repo 配置 `project.env`：激活先经 core `validate_config_env`
  只读预检再 `set_repo_config_env`；`off` 走 `clear_repo_config_env`，是 unset 而非显式关闭，marker 重新生效、无选择时不写
  文件），`/env global <name>` / `global off` 操作全局 marker；
  菜单经 `config_env_status_for(workdir)` 显示 `Repo Env | Global Env | Effective`，`*` 标记生效 Env，
  repo 选择引用缺失/非法 Env 时显示错误、`off` 可恢复；删除 repo 选中的 Env 前先清除选择；
  `SaveTargetInfo::resolve` 同样 repo-aware，`/model`、`/config`、`/cli`、`/skill` 的 `EnvAware` 保存无 Env 时落
  repo 文件（见 [changelog](../../../features/changelog/2026-12-07/repo-scoped-config-and-env.md)）；
  切换后重载配置/client 与 CLI/Skill 状态、同步 MCP pool，并以 `{}` 清除 Shared/Act/Plan 会话
  覆盖；已落行会话持久化目标 Env 的 Shared 基值；已消费的一次性 Skill body 标记保留
- [model_session_switch.rs](../../../crates/tui/src/model_session_switch.rs)、
  [worker/model_commands.rs](../../../crates/tui/src/worker/model_commands.rs) — 会话级 Act/Plan 选择
  持久化到可选模式覆盖元数据，随 resume/fork 保留；完整配置 reload 才更新 legacy Shared 基值
  `sessions.model`，Shared 会话选择优先于配置 `modes.shared.model`（`session/model.rs::
  effective_config_for`）；session-only Provider patch 只合并进候选内存 `Config`、不写磁盘，单独模型切换复用 client，
  Provider 实际变化才重建。`ApplySession` / `ReloadEnv` / 普通 `ReloadConfig` 均在 client 构造、持久化
  与 worker 运行时应用成功后 ack，UI 仅在 `Ok` ack 后提交外层 config/client/chat/context，失败保留原
  运行时；`ModelSwitch` 事件只同步 `chat.model`，不插入转录行。worker 只在 turn 之间 ack：运行中 `/env`
  由 `gate_config_menu` 拒绝并显示 `config_menu_busy_flash`（`handle_model_outcome` / `drain_pending_env`
  对已打开菜单兜底；见
  [changelog](../../../features/changelog/2026-11-27/tui-model-switch-marker-and-busy-gate.md)）。
  运行中 `/model`、`/config` 不受门控，都进入会话 `ModelSwitchQueue`（`crates/session/src/model_switch.rs`，
  不经 worker 命令通道；含 `providers` 的 session-only patch 仍拒绝）：`/model` 经 `queue_session_switch`
  入队并立即 `commit_display`（`model_overrides` / `shared_model` / `chat.model`），提交前快照连同 pick
  记入 `ChatView.pending_model_picks`；`/config` Save 写盘 + `Config::load` 后经 `queue_config_reload` 入队，
  再以无 ack 的 `ReloadConfig` 作轮次对账。"the next request uses it" 提示是瞬态的
  （`PendingModelPick.notice` / `ChatView.pending_config_notice`，`pending_notice_lines` 经 `flatten_opts`
  渲染在转录底部，copy 不含，回执即消失，不写转录）。runner 在两个 drain 点应用
  （`crates/session/src/model_switch.rs::apply_queued_model_switches`：`run_one_llm_call` 返回处；循环顶部
  工具阶段后、`sync_request_model` 之前）：持久化覆盖 → `ModelSwitch` → display-only
  `ModelOverrideApplied` / `ConfigReloadApplied`，在途请求始终用开始时的模型；UI `fold_ui_events` →
  `commit_model_override` 对账（Ok 移除 pending；Err 还原快照、重放其后 pick 并追加失败标记）。硬取消 /
  出错退出时 runner 在终态帧前应用排队变更，不带到下一 turn（见
  [changelog](../../../features/changelog/2026-12-01/tui-model-pick-applies-before-next-request-and-notice-fades.md)、
  [changelog](../../../features/changelog/2026-11-29/tui-model-config-apply-at-request-boundary.md)、
  [changelog](../../../features/changelog/2026-11-29/session-queued-changes-drain-before-terminal.md)）
- [app_display.rs](../../../crates/tui/src/app_display.rs) — `compute_display` 标题优先取会话内当前
  模型（`chat.model`），空态才回退配置默认
- 模式切换（`/act`、`/plan`；非 plan 下的 Shift+Tab 经 `KeyAction::SwitchAgent` 汇入同一入口）—
  [app_loop_actions.rs](../../../crates/tui/src/app_loop_actions.rs)
  `dispatch_mode_switch`：`worker::gate_switch(running, subagents_running)` 判 Run 时先 `fold_agent_switch`
  乐观翻转 chip、token 估算经 `sys_tokens_bg` 后台回填，再 `start_turn`；父回合在途或存在 live 子代理时
  拒绝（`mode_switch_busy_flash`，不换牌、不入队，空闲后重试）；Tab 入队的切换不受此门控。runner 侧
  （`crates/session/src/control_cmd.rs`）：`AgentSwitch` 事件先于 `persist_agent` / `harness::prepare`，
  失败整体回滚；`persist_agent` 对未建行会话零写入（惰性建行的 `session_meta()` 已携带新 agent）；裸
  切换（`runner/entry/mod.rs::entry_registry` 判 `(SwitchAgent | AgentList, None)`）跳过 registry 构建与
  MCP 池同步，复合输入仍取全量 registry；MCP 池第二阶段 `join_all` 并发连接（超时上限不变）；
  `harness/resources.rs` 物料化移 `spawn_blocking`（见
  [changelog](../../../features/changelog/2026-12-02/mode-switch-instant-chip-bare-switch-io-skip.md)）
- [agent_menu.rs](../../../crates/tui/src/agent_menu.rs)、
  [remote/selection.rs](../../../crates/tui/src/remote/selection.rs) — `/agent` 菜单
- [remote/](../../../crates/tui/src/remote/mod.rs) — Server HTTP/SSE、历史恢复与任务绑定；
  [remote/transcript.rs](../../../crates/tui/src/remote/transcript.rs) 远端消息恢复；
  [remote/subtasks.rs](../../../crates/tui/src/remote/subtasks.rs) `@capability` 派发，`cancel` 返回
  `CancelOutcome`（响应终态 status，缺失 / 未知为 `None`，继续由观察器跟踪）
- [subtask_watcher.rs](../../../crates/tui/src/subtask_watcher.rs) — 一次性 `@capability` 子任务后台
  观察：5 秒轮询 Server 至注册项终结（经 `settle_status` 映射）后经 UI 通道各回报一次；某目标连续
  5 轮传输失败只把该目标按 error 结算；已由取消响应本地结算的目标移出观察集；独立于 session worker，
  `/task` 切换后写回仍流入父会话注册表
- [subtask_registry.rs](../../../crates/tui/src/subtask_registry.rs) — 纯函数注册表：`settle_status`
  把只报 `Idle` 的成功收敛为 `done`、`Interrupted` 结算为终态 `interrupted`；`settle_status_only`
  只改状态，供取消响应本地结算覆盖迟到的 `error`；`apply_update` 幂等应用回报并折算 token 增量；
  `bound_summary` 截断摘要至 2048 字符
- [bg_detail.rs](../../../crates/tui/src/bg_detail.rs)、[bg_detail_render.rs](../../../crates/tui/src/bg_detail_render.rs)、[app_bg.rs](../../../crates/tui/src/app_bg.rs) — `/bg` 会话级后台 Shell 全屏查看器（窄屏堆叠/宽屏分栏、异步分页尾部日志、`c` 二次确认单任务取消，兼容本地与远端 `/api/sessions/:id/bg*`）
- [chat_bg.rs](../../../crates/tui/src/chat_bg.rs)、[session_ui/replay_bg.rs](../../../crates/tui/src/session_ui/replay_bg.rs) — `ChatBlock::BgShell` 渲染与行计账三镜像（`chat_flatten.rs`/`chat_headers.rs`/`line_accounting.rs`）、状态栏 `bg: N` 徽章（`render_status.rs`）、`/plan`/`/act`/`/compact`/双击 Esc/`/stop` 忙门控与 Compaction 摘要上方历史 `/bg` 块默认折叠（`▸ bg shells`），摘要下方新块保持展开。见 [changelog](../../../features/changelog/2026-12-18/bash-timeout-and-bg-shell-parity.md)
- [subtask_detail.rs](../../../crates/tui/src/subtask_detail.rs) — `/subtasks` 全屏视图（列表 + 详情）：
  `j/k` 选择、`r` 刷新、`c` 取消、`Enter` 进入子会话、`Ctrl+Enter` 把结果追加回主任务
- [app_subtask.rs](../../../crates/tui/src/app_subtask.rs) — 启动期 subtask hub 构造（`startup`：能力目录预热 + 本地 poller 恢复）、`/subtasks` 键路由与 tick 轮询：先收取消
  响应的终态、再收 watcher 回报；本地已结算目标丢弃迟到更新；追加回主任务前校验 `main_task_id`
- [tests/subtask_restore_floor.rs](../../../crates/tui/tests/subtask_restore_floor.rs) — `/task` 切换
  恢复下限回归：切回恢复 `max(回放用量, 快照 + 休眠期注册表增量)`，不回退也不重复计数
- [task.rs](../../../crates/tui/src/task.rs) — `/task` 列表：行内任务文本优先 preview、缺失回退
  title，经终端安全清洗与显示宽度判空，皆空显示 ≥10 列占位；`src/app_submit.rs` 提交前对原始文本
  复检清空上下文门禁（`clear_confirm::arm_or_refuse`），拒绝时不做 skill 持久化
- `/task`/`/fork` 会话可见性 — 只列出已持久化用户消息的会话（`SessionListItem.has_user_message`）；
  会话行默认惰性创建，纯 `opencoder tui` 启动路径无写事务（`app_bootstrap.rs` 的
  `startup_path_performs_no_synchronous_session_writes` 源码级守住），首条持久化记录物化行并由首条
  用户文本回填 `title`；需提前落行的前端显式调用 `SessionState::ensure_session_row`（见
  [changelog](../../../features/changelog/2026-11-28/tui-task-hides-empty-sessions-startup-creates-row.md)）
- 硬取消锁存 — `app_loop_actions.rs::cancel_running_turn` 置 `ChatView.interrupt_latched`（不变量：
  latched ⇒ `drain_pending == false`）：取消回合的 `Done` 与卡在 Done/TurnDone 之间的 stale `TurnDone`
  （仅 `cancelled` 时）连带清 `drain_pending` 武装；锁存期 idle `Done` 只重同步 queue/steer 镜像绝不
  武装，`idle_rekick::on_admit_done` 拒绝 re-kick（`apply_done` 照常落账）；保留行只等显式 Enter
  （`app_submit::begin_submitted_turn` 统一清 `cancelled` + 锁存）或 `>` submit-now
  （`steer_submit_after_mouse` StartTurn 分支），整视图替换自然重置；双 Shift+Tab 接续回合
  （`cancelled=false`）的武装保留语义不变（见
  [changelog](../../../features/changelog/2026-12-05/tui-hard-cancel-suppresses-auto-drain.md)）
- [control_helpers.rs](../../../crates/tui/src/control_helpers.rs) — 复合控制命令组装
- `src/notepad/` — 全屏文件树 + vim 编辑器；`src/vim/` — vim 引擎
- `src/ts_mirror.rs` — tmux 会话冷启动恢复；`TsMirrorStore` 原样委托模式模型元数据的创建 / 读取 /
  更新接口（保留 `NULL`、`{}` 与显式值），`load_messages_after` 显式委托 inner 保留原生 OFFSET 尾部
  读取。registry 写者纪律：`maybe_wrap_at` 仅在 `ts.db` 已存在且能以只读 `TsRegistry::open_reader`
  打开时包裹（打不开则跳过镜像），reader 常驻 TUI 生命周期；每次镜像变更经 `TsRegistry::open` 取一个
  只用一次的写者、完成即释放，多写者 WAL 下与 ts 命令 / 其他 TUI 并存（`ts_mirror_tests.rs` 的
  `mirror_mutations_commit_beside_a_live_writer`；见
  [changelog](../../../features/changelog/2026-11-28/database-multi-writer-wal-and-maintenance-lease.md)）
- [hooks.rs](../../../crates/tui/src/hooks.rs) — `~/.opencoder/hooks.json` TUI 事件命令
- [clipboard.rs](../../../crates/tui/src/clipboard.rs)、
  [app_loop_paste.rs](../../../crates/tui/src/app_loop_paste.rs) — 剪贴板图片转 PNG 附件
- [windows_console.rs](../../../crates/tui/src/windows_console.rs) — 控制台模式与 VT 输出
- `tests/` — 集成测试（agent_menu_catalog / question_flow / notepad_* 等）

## 边界

- 不持有 SessionState（worker 持有）；notepad 与本地 `!cmd` 不进模型 context。
- 本地任务复用共享 `SessionState`，Codex 执行与事件解码见
  [session](../../runtime/session/index.md)；远端任务使用 Server 注册的执行器。
- 远端绑定保存在 Harness 运行态；凭据仅由连接层读取 `OPENCODER_SERVER_TOKEN`。
- 切换意图（pick + 父指针）单点暂存与消费；取消响应的终态优先于观察器迟到的 `error`。

相关模块：[core](../../foundation/core/index.md)、[session](../../runtime/session/index.md)、
[control](../../platform/control/index.md)、[web](../web/index.md)。行为规则见
[Agent 调度平台](../../../features/platform/agent-platform/index.md)。
