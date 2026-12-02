# feat(session): `task` 工具支持 `"background": true`，分离子代理的结果在父 run 结束前投递

一句话：`task` 工具新增布尔参数 `background`（默认 false）。置 true 时调用立即返回
「subagent 已在后台启动」的 tool_result，父 run 继续当前 turn；分离的子代理完成后，其最终结果以一条
合成 user 消息（`[background subagent finished]`，含 task_id / subagent_type / prompt 预览 / status /
result）注入父转录，父 run 在空闲边界等待全部后台子代理（`Status("waiting for N background subagent(s)")`），
每条结果到达后跑一次模型 turn 作答，`Done` 直到全部投递后才发出。

## 背景与决策

- 此前 `task` 只能内联：父 run 阻塞在 `supervise` 直到子代理结束。长耗时调查会卡住父 turn。
- 后台语义的硬约束：
  1. 结果必须**可观测**地进入模型上下文（不是只发事件），且父 run 不得在结果未作答前结束；
  2. 多个子代理同一时刻完成时，每条结果**单独**走一次压缩评估，避免一次性撑爆上下文窗口；
  3. 父被取消 / 以任何出口结束时，仍存活的后台任务必须被取消（run 作用域 guard），不留孤儿；
  4. 后台任务 panic 不得击穿父 run：复用 `force_cancel_subagent` 的清理副作用，结果以错误 tool_result 投递。

## 行为与实现

- `tools/task.rs`：schema 增加 `background`（`json::prop_bool`），描述句说明分离语义；
  `core/agent` BASE_PROMPT 增加一行引导（长调查用 `background: true`）。
- `runner/execute.rs`：`background` 为 true 时走 `background_dispatch`：`hub.spawn_started()`、
  登记子代理 cancel token、`tokio::spawn` 运行 `boxed_subagent_body` + `supervise`
  （`catch_unwind`），完成后经 hub 通道发送 `Incoming::Done(BackgroundDone)`，并立即返回
  "started in the background" tool_result。
- `runner/bg.rs`（既有）：每 run 一对通道（`begin_run`）、pending 计数（spawned − delivered）、
  cancel 登记、`BackgroundGuard`（run 结束时取消仍存活者）。本次去掉 `dead_code` 允许。
- `runner/bg_wait.rs`（新增）：
  - `notification`：合成 user 消息（`synthetic = true`，`display` 为短标题）；
  - `deliver_pending`：按通道顺序转发子事件帧、逐条注入结果并各跑一次 `maybe_compact`，
    返回注入条数；
  - `wait`：有偏 `select!`：父 cancel（转发已缓冲子帧、**不**注入结果）→ turn cancel（重置 token）
    → 通道帧 → 250ms 轮询 steer/队列；返回 `Proceed`（有注入）/ `Redrain`（无注入）/ `Cancelled`；
    "waiting" 状态只在真正停驻时发出一次；
  - `settle_wait`：`Cancelled` 时补 `apply_queued_model_switches` + `Status("interrupted")` + `Done`。
- `runner/compact_step.rs`（新增）：从 `run_loop` 原样抽出的 `maybe_compact`（手动模式硬上限门 +
  3 次重试自动压缩）与 `TurnGuards`（doom 签名 / 工具失败计数 / bash 超时去重的借用句柄），供
  注入路径复用同一压缩步。
- `runner/drain.rs`：`IdleAction::WaitBackground` / `DrainModeAction::WaitBackground`；
  drain 模式下「转录以 User 结尾（即刚注入的结果）」优先于等待，保证注入结果先被作答。
- `runner/mod.rs`：run 开始 `begin_run()` + guard；每轮构建请求前 `maybe_compact` + `deliver_pending`；
  三处空闲出口（drain 模式、skip-LLM 路径、主空闲边界）接到 `wait`：
  `Cancelled` → 结束循环，`Proceed` → 继续（进入模型 turn），`Redrain` → `skip_llm = true`
  重入空闲边界吸收唤醒它的 steer / 队列输入（而非跑一次空模型 turn）。
- `subagent.rs`：子代理取消的 `SubagentEnd.summary` 统一为 `"cancelled"`（UI 取消与父 steer 共用
  同一 token，runner 无法区分来源）；`parent_steer_terminal` 断言同步。

## 测试覆盖

| 断言 | 用例 | 位置 |
|------|------|------|
| 通知消息的头部 / 字段 / 状态 / prompt 截断 200 字 / 每次 id 不同 | `notification_*` ×2 | `runner/bg_delivery_tests.rs`（unit） |
| `deliver_pending` 按通道顺序注入全部结果，子帧先于结果转发，pending 清零 | `deliver_pending_injects_every_result_in_channel_order` | 同上 |
| 两条结果连续到达时每条注入各触发一次压缩（第二个摘要在第一个之上）且清空 turn guards | `deliver_pending_compacts_between_injections_not_after_the_burst` | 同上 |
| `wait` 停驻后收到结果 → `Proceed`，事件序列 waiting → finished | `wait_returns_proceed_once_a_result_arrives_and_is_injected` | `runner/bg_wait_tests.rs`（unit） |
| 结果在进入 `wait` 前已排队（或在其循环顶部被取走）→ 仍为 `Proceed`，无 waiting 状态 | `wait_reports_proceed_for_a_result_already_queued` | 同上（修复回归：此前误报 `Redrain` 导致跳过作答 turn） |
| 父 cancel：转发缓冲子帧、不注入结果、`Cancelled` | `wait_on_parent_cancel_forwards_frames_but_never_injects_results` | 同上 |
| turn cancel：重置 token、`Redrain`、子代理仍 pending | `wait_on_turn_cancel_resets_the_token_and_redrains` | 同上 |
| `settle_wait` 取消路径发 interrupted + Done（Done 为末帧） | `settle_wait_emits_terminal_frames_on_cancel` | 同上 |
| 空闲边界：有 pending 后台子代理时 `idle_drain` / `drain_mode_step` 返回 WaitBackground 而非 Done | `idle_drain_parks_on_pending_background_instead_of_done` | `runner/drain_tests.rs`（unit） |
| drain 模式下刚注入的结果（转录以 User 结尾）先作答再等待 | `drain_mode_answers_an_injected_result_before_waiting_again` | 同上 |
| 抽出的 `maybe_compact`：手动模式超硬上限报 hint 错误；预算内 no-op 且不动 guards | `maybe_compact_*` ×2 | `runner/compact_step_tests.rs`（unit） |
| 端到端：task 立即返回、父继续、park（waiting）→ 子完成 → 通知进入父请求 → 父作答 → Done 末帧、任务行 Completed | `background_subagent_result_is_delivered_before_the_run_ends` | `tests/background_subagent_delivery.rs`（integration） |

## 回归证据

- `cargo check -p opencoder-session -p opencoder-core` → 通过。
- `cargo test -p opencoder-session --lib -- bg runner::compact_step runner::bg_wait runner::drain::drain_tests`
  → 52 passed / 0 failed。
- `cargo test -p opencoder-session --lib` → 522 passed / 0 failed。
- `cargo test -p opencoder-session --test subagent_toggle --test task_plan_build_strip --test parent_steer_terminal
  --test subagent_timeout_cancel --test subagent_timeout_summary --test hard_abort_subagent
  --test background_subagent_delivery --test background_subagent_cancel` → 20 passed / 0 failed（新用例连续 8 次运行稳定）。
- `cargo clippy -p opencoder-session -p opencoder-core --all-targets` → 0 warning / 0 error。
- `cargo fmt --all -- --check`：本次改动文件无差异（tui 侧他人未提交改动不在本次范围）。
- 测试范围：session runner 的后台投递 / 等待 / 空闲边界 / 压缩步及其直接链路；未运行全量测试。

## Impact Surface 披露

- 公共能力：`task` 工具 schema 新增可选参数 `background`（向后兼容，默认 false）。
- Ontology：无变更——能力目录未登记 `task` 的参数级 schema。
- 代码、注释、测试与本文均不含具体业务名称、流程或数据。

## Related Docs

- [rules/04-dag-execution-contract.md](../../../rules/04-dag-execution-contract.md)（未改动 DAG 约定）
- [rules/01-mandatory-tests.md](../../../rules/01-mandatory-tests.md)

## 追加：终态帧保证与取消路径覆盖

一句话：子体的终态 `SubagentEnd` 属结构帧，通道满时仅告警丢弃，父随后注入结果而 UI 子代理行
仍显示运行中（带可用的取消按钮）。现在 `ChannelSink` 记录终态帧是否成功入队，后台任务在发送
`Done` 前核对，缺失则先以 awaited send 补发一帧由结果合成的 `SubagentEnd`，保证每个结果到达前
父都已收到该 id 的终帧；同时补齐两条取消路径的端到端用例。

### 行为与实现

- `runner/bg.rs`：`ChannelSink` 新增共享标志（`Arc<AtomicBool>`，克隆共享——supervise、子体与
  `force_cancel_subagent` 回退都经同一 sink 上报）：`emit` 在 `SubagentEnd` 的 `try_send` 成功时置位，
  满 / 关闭丢弃时保持未置位；`terminal_enqueued()` 读标志；
  `missing_terminal_frame(call_id, &output)` 为纯决策：已置位 → `None`（不重复），否则
  `synthesized_terminal_frame`：`id: call_id`、`ok: !output.is_error`、`cancelled: false`、
  summary 取中性短标签 `finished` / `failed`（与子体自身出口的 `cancelled` / `(cancelled)` /
  预览风格一致）。`SubagentSink` trait 未改。
- `runner/execute.rs` `background_dispatch`：`supervise` / `catch_unwind` 解析后、awaited 发送
  `Incoming::Done` 之前，若 `missing_terminal_frame` 返回帧则先 awaited 发送 `Incoming::Event(帧)`，
  同一 sender 顺序发送故父先转发终帧再注入结果；panic 回退里 `force_cancel_subagent` 经同一 sink
  发终帧，标志自动适用，不重复补发。

### 测试覆盖

| 断言 | 用例 | 位置 |
|------|------|------|
| `ChannelSink` 成功入队 `SubagentEnd` 后置位（非终帧不置位；克隆共享标志）；满 / 关闭时被丢弃的终帧不置位 | `channel_sink_records_a_terminal_frame_that_reached_the_channel` / `channel_sink_leaves_the_flag_unset_while_the_terminal_frame_is_shed` | `runner/bg_tests.rs`（unit） |
| 合成决策：未置位时按结果生成终帧（error → `ok: false`，`summary: failed`；ok → `ok: true`，`summary: finished`；均 `cancelled: false`，`id` 回显）；置位后返回 `None` 不重复；合成帧为结构帧（`is_droppable` 为 false） | `missing_terminal_frame_is_synthesized_from_the_result_until_one_is_enqueued` / `synthesized_terminal_frame_is_structural_and_worded_like_the_body_exits` | 同上 |
| 端到端：UI 取消按钮（`fire_child_cancel`）→ 子体自身 `SubagentEnd{cancelled: true, "cancelled"}` 先于注入 → 通知 `status: failed` 且含 `cancelled` → 父作答 → `Done` 末帧且唯一；父 cancel 未触发；任务行 Failed | `steer_child_cancel_terminates_a_background_subagent_and_its_result_is_injected` | `tests/background_subagent_cancel.rs`（integration） |
| 端到端：父 turn cancel（`fire_turn_cancel`）→ 子的 gate 调用以 `turn interrupted` 结束（子帧转发）并再次卡住 → 宽限期到 `force_cancel_subagent` 发 `SubagentEnd{cancelled: true, "(cancelled)"}` → 结果 `turn interrupted` 注入（`status: failed`）→ 父作答 → `Done` 末帧且唯一；父 cancel 未触发；任务行 Cancelled | `parent_turn_cancel_terminates_a_background_subagent_with_turn_interrupted` | 同上 |
| 端到端：父 turn cancel（`fire_turn_cancel`）→ 子的 gate 调用以 `turn interrupted` 结束（子帧转发）但子不再回到 gate、在宽限期内自行结束（非强制取消路径）→ 无 `force_cancel_subagent`，唯一终帧为子体自身正常完成出口 `SubagentEnd{ok: true, cancelled: false, "(1 tool calls) <findings>"}` → 结果以 `status: completed` 注入、含子体 findings 且不含 `turn interrupted` → 父作答 → `Done` 末帧且唯一；父 cancel 未触发；任务行 Completed | `parent_turn_cancel_within_the_grace_window_lets_the_child_finish` | 同上 |

### 回归证据

- `cargo test -p opencoder-session --lib bg` → 37 passed / 0 failed（含 `runner::bg` / `runner::bg_wait`
  / `runner::bg_delivery` 及名称含 `bg` 的 `tools::bg` 用例）。
- `cargo test -p opencoder-session --test background_subagent_cancel` → 3 passed / 0 failed（新用例连续 5 次运行稳定）。
- `cargo clippy -p opencoder-session --all-targets` → 0 warning。
- `rustfmt --check`：本次改动的 4 个 Rust 文件无差异。
- 测试范围：session runner 的后台通道 / 终帧保证 / 取消投递链路；未运行全量测试。
