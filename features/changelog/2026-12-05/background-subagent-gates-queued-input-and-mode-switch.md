# 后台子代理完成前不消费 queued/steer 输入、不切换模式；压缩重建保留失联子代理记录

一句话：run 因 detached（`background: true`）子代理停驻（`session.background
.has_pending()`）期间，runner 一律不消费 queued / steer 输入（含裸 `/plan`），
TUI 直连模式切换一律拒绝（busy flash）；压缩重建后无法挂回原消息的子代理记录
保留并渲染在 Compaction 块上方。

## 背景

- runner 侧：`idle_drain` / `drain_mode_step` 只在 `Empty` 臂（队列已空）才检查
  `has_pending()`，循环顶 `claim_steers` 则完全不检查；`bg_wait` 的 250ms
  POLL_TICK 一见 steer/queue 就 `Redrain`。于是 act 模式下 build 子代理还在跑时，
  Tab 排队的 `/plan` 或 web steer 的 `/plan` 在下一次轮询唤醒即被消费——模式切换
  与子代理结果赛跑。
- TUI 侧：`worker::gate_switch(busy)` 只看父会话 `running`，live 子代理不拦切换
  （有测试钉住"live subagent does NOT count"）。
- 重建侧：store-aware 压缩重建把 `parent_message_id` 指向已被折掉消息的 task
  静默丢弃；嵌套 store-free 折叠把失联 live 卡片 append 到末尾（Compaction 块
  下方）；remote 内联重建用纯 `replay_messages`，子代理卡片全丢。

## 行为（不变量）

- I1 `has_pending()` 为真期间：不 claim、不 apply 任何 queued / steer 输入；run
  持续停在 `WaitBackground` 直到全部结果注入。drain 模式下"转录以刚注入的结果
  结尾"（纯函数 `needs_llm`）仍先作答再等待。
- I2 TUI 直连模式切换（Ctrl+T / Shift+Tab / Enter `/plan` / picker）在父 turn
  运行中**或** `subagents_running > 0` 时一律拒绝（busy flash），不做乐观翻牌；
  Tab→Queue 入队仍允许，执行由 I1 推迟。
- I3 压缩重建后，无法挂回 spawning message 的子代理记录必须保留，渲染在
  Compaction 块上方，顺序契约 `[失联子代理记录, Compaction, 保留 tail, 继续的
  run]`；token 计账沿用 `push_subagent_block` / carry，不重复累加。

## 实现

- runner（`crates/session/src/runner/`）
  - `drain.rs`：提取纯函数 `needs_llm(session)`（尾部 `Role::Tool` 或非
    clear-context 哨兵的 `Role::User`）；`idle_drain` 入口第一件事
    `has_pending() → WaitBackground`（空闲边界只在转录已作答时到达，无需
    needs_llm）；`drain_mode_step` 入口第一件事 `has_pending() → needs_llm ?
    Proceed : WaitBackground`。两处 `Empty` 臂的既有 `has_pending()` 检查保留为
    兜底。
  - `steer.rs`：新增 `claim_steers_after_background`（pending 时返回空 Vec、行
    不动，否则转调 `claim_steers`）。
  - `mod.rs`：循环顶 `claim_steers` 换成 `claim_steers_after_background`（3 行
    注释，其余流程不动：`wait_background!`、POLL_TICK/Redrain、硬取消路径原样）。
- TUI 门禁（`crates/tui/src/`）
  - `worker.rs`：`gate_switch(busy, subagents_running)`，`busy ||
    subagents_running > 0 → SkipRunning`，doc 注释重写（删除"live subagent does
    NOT count"）。
  - `app_loop_actions.rs`：`dispatch_mode_switch` 改传
    `gate_switch(*running, chat.subagents_running)`（签名与调用点不变），doc 同步。
  - `clear_confirm.rs`：ClearGate 的交叉引用注释更正（该门语义不变，不数子代理）。
- 压缩重建（`crates/tui/src/session_ui/`）
  - `replay.rs`：tasks 三分（attached = 父消息在转录内 / missing = 父消息被折掉 /
    orphan = 无父），各自按 `started_at` 排序；compacting 时在消息循环之前按序推入
    `missing ++ orphan`（天然位于循环中推入的 Compaction 块上方），attached 仍挂
    tail Assistant 下；非 compacting（clear-context）保持旧语义——orphan 追加末尾、
    missing 丢弃；`push_compaction_summary_block` 顺序契约注释更新。
  - `reset_fold.rs`：`replay_messages_with` 末尾在 `has_compaction_summary` 时把
    leftover 卡片 splice 到第一个 `ChatBlock::Compaction` 之前（无 Compaction 块
    fallback 追加末尾）；非压缩仍 `extend`。
  - `app_loop.rs`：remote `TranscriptReset` 内联重建改用
    `rebuild_view_from_messages`（与嵌套视图同一套 carry 规则）后重设
    `remote`/`submitted`。

## 边界（有意不变的部分）

- LLM error / doom-loop / tool-failure / 硬取消等**异常退出**仍结束 run 并由
  `BackgroundGuard::drop` 取消存活子代理（失败的 run 无法回答结果）；"任务不能
  结束"只约束正常完成与输入消费。
- clear-context 的失联卡片仍按旧语义（末尾/丢弃），本次只改压缩路径。
- 停驻期间 pending 的 steer/queue 行仍会唤醒 `bg_wait`（250ms 一次 `Redrain` 后
  重新停车，有 DB 轮询、无热循环）。
- 裸控制命令 steer 在结果注入后于循环顶被吸收：drain 模式下 `needs_llm` 先作答；
  非 drain 模式裸命令直接终态（与既有竞态窗口行为一致，本次未收紧）。

## 功能 → 测试名

| 功能 | 测试 | 位置 |
|---|---|---|
| `idle_drain`：pending + 队列行 → `WaitBackground`，行不被 claim/promote | `idle_drain_with_pending_background_leaves_queued_row_pending` | `crates/session/src/runner/drain_bg_gate_tests.rs`（新） |
| `drain_mode_step`：pending + 队列行 → `WaitBackground`，行不动 | `drain_mode_step_with_pending_background_leaves_queued_row_pending` | 同上 |
| `needs_llm` 时即使 pending 仍 `Proceed`（先作答） | `drain_mode_step_answers_injected_result_even_with_background_pending` | 同上 |
| `idle_drain`：pending steer 不再被 steer 优先旁路 | `idle_drain_parks_instead_of_claiming_pending_steer` | 同上 |
| `claim_steers_after_background`：pending → 空、行留 pending | `claim_steers_after_background_defers_while_background_pending` | `crates/session/src/runner/steer.rs` 内联 |
| 同上：交付后正常 claim | `claim_steers_after_background_claims_once_background_clears` | 同上 |
| run 级：停驻期间 admit 的裸 `/plan` 在注入前不被消费，子代理存活，恰一个末帧 `Done` | `bare_command_steer_is_held_until_background_result_injected`（替换 `bare_command_steer_keeps_background_alive`） | `crates/session/src/runner/bg_wait_tests.rs` |
| 集成：停驻期间队列 `/plan` 600ms（≥2 tick）内无 `AgentSwitch`、行仍 pending；注入→作答→切换→末帧 `Done`、任务行 Completed | `queued_mode_switch_is_held_until_background_results_delivered` | `crates/session/tests/background_subagent_delivery.rs` |
| `gate_switch` 四象限 | `gate_switch_runs_only_when_fully_idle` / `gate_switch_rejects_when_running` / `gate_switch_rejects_while_subagents_running` / `gate_switch_rejects_when_running_with_subagents` | `crates/tui/src/worker/tests.rs` |
| live 子代理时切换被拒（busy flash、无 `UiCmd`、chip 不翻） | `mode_switch_with_live_subagent_is_refused`（替换原 pin） | `crates/tui/src/app_loop_tests/switch_gate_tests.rs` |
| store 重建：missing/None 父记录在 Compaction 上方、attached 挂 tail | `replay_keeps_detached_subagent_records_above_the_compaction_block` | `crates/tui/tests/subagent_replay.rs` |
| 嵌套折叠后失联卡片在 Compaction 上方；非压缩 reset 仍追加末尾 | `child_live_reset_keeps_grandchild_cards_whose_spawning_message_was_folded`（改断言）/ `non_compacting_reset_still_appends_carried_cards`（新） | `crates/tui/src/session_ui/reset_fold_tests.rs` |
| remote TranscriptReset 保留子代理卡片于压缩块上方 | `remote_transcript_reset_keeps_subagent_cards_above_compaction` | `crates/tui/src/app_loop_tests/transcript_reset_echo_tests.rs` |

既有 `drain_tests.rs` 的
`drain_mode_answers_an_injected_result_before_waiting_again` /
`idle_drain_parks_on_pending_background_instead_of_done` 未改动，继续通过。

## 验证（定向，未跑全量）

- `cargo test -p opencoder-session --lib -- runner::drain runner::steer runner::bg_wait` → 53 passed / 0 failed
- `cargo test -p opencoder-session --test background_subagent_delivery --test serial_delivery` → 2 + 2 passed / 0 failed
- `cargo test -p opencoder-tui --lib -- session_ui app::app_loop::tests::switch_gate_tests worker::tests` → 103 passed / 0 failed
- `cargo test -p opencoder-tui --test subagent_replay --test compaction_summary_replay` → 5 + 7 passed / 0 failed
- 直接影响链路补充：`--lib transcript_reset` 10 passed；`--test switch_blocked_while_running` 2 passed；session 侧 steer/queue/后台消费链路（`steer_reabsorb` `parent_steer_terminal` `bare_steer_short_circuit` `subagent_steer` `steer_followup` `drain_mode` `reabsorb_checks_queues` `parent_turn_cancel_steer` `bg_kill_all` `child_cancel` `background_subagent_cancel` `subagent_toggle` `hard_abort_subagent` `steer_batch_recovery`）全部通过，无既有测试断言需改。
- 判别力：临时关闭三处 runner 门 / TUI 门 / 压缩前置推入后，新增用例各自失败，恢复后全过。
- `cargo clippy -p opencoder-session -p opencoder-tui --all-targets -- -D warnings` → 零警告。

## 收尾补验（提交后追加）

- web 直接影响链路：`cargo test -p opencoder-web --test web_drain_contract --test drain_no_restart_on_error` → 7 + 2 passed / 0 failed（在含并行流未提交改动的混流树下执行，`drain_mode_step` 门与 web drain 契约无冲突）。
- 凭据扫描：`de915a530` diff 无 key/secret/token/password/私钥命中（`sk-` 类命中均为 `task-attached` 等单词误报，已排除复核）。
- 格式检查：`cargo fmt -p opencoder-session -p opencoder-tui -- --check` 的漂移为仓库既有——8 个改动文件中 6 个父版本即漂移，全仓 `cargo fmt --all -- --check`（CI lint 同款命令）实测 532 处，系 rustfmt 1.11 新默认风格与本仓历史风格（uppercase-first import 等）系统性不一致所致；本次新增代码遵循仓库既有风格，未夹带无关重排。全仓风格统一 + CI fmt 绿化属另立专项。
- CI：本地 gh 未认证无法核验 `de915a530` 的 workflow 结果，需人工在 GitHub Actions 页面确认（lint 的 fmt 项按上条归因大概率红色，属既有状态）。
