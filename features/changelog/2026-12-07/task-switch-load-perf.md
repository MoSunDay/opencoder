[perf] TUI `/task` 切换：目标会话行只读一次、子代理卡片并发重建、分段计时日志

一句话：`/task` → Resume/Fork 切换此前对同一目标会话行反复读取（`get_session` 3 次、`harness_runtime` 4 次、
`list_subagent_tasks` 3 次），N 个子代理的转录回放再串行发 N 次 `events_after`；这一切都同步发生在 UI 事件循环上，直接
变成首帧延迟。本次：(Stage 0) 切换按段打 `tracing::debug!` 计时；(Stage 1) 切换读到的 session 行 / harness runtime /
子任务行以 `SwitchPrefetch` 贯穿 resume、转录回放、`[sub x/x]` 重算与 watcher 重新武装，各只读 1 次；(Stage 2) 子代理卡片
用 JoinSet + 信号量并发重建、按记录顺序返回。转录内容、token 账目、错误链与切换失败原子性全部不变。Stage 3（后台加载 +
loading 帧）按决策不做。

## 背景

- 切换入口 `app_task.rs::switch_session` 对 Resume/Fork 调 `load_session_for_switch`，旧路径里：`remote::load` 探测远端
  书签读 `get_session`，`resume` 再读一次 session 行 / runtime / 子任务行，`pending` 提示数读一次子任务行，转录回放
  `replay_into_chat` 第三次读 session 行与子任务行，`[sub x/x]` 重算与 `maybe_spawn_watcher` 各再读一次 `harness_runtime`。
- 回放里每张子代理卡片（`session_ui/subagent_blocks.rs::build_subagent_block`）各自 `events_after(child)`，N 张卡片 =
  N 次串行往返。
- 没有任何分段计时，无法判断一次慢切换卡在哪一段。

## 行为与实现

### Stage 0：分段计时

- `switch_session` 只打一条 `tracing::debug!(target_session_id, load_ms, client_ms, away_registry_ms, replay_ms,
  pending_ms, total_ms, subagents, blocks, "task switch timing")`：`load_ms` = 目标加载（含 resume），
  `client_ms` = client 构造 + 显式模型重应用，`away_registry_ms` = 旧会话注册表基线读取，`replay_ms` = 转录回放，
  `pending_ms` = 仅首次访问时的 steer/queue 两次读取（恢复快照分支为 `None`）。只含 session id 与计数，不含标题、
  prompt 或消息内容（规则 08）。

### Stage 1：行只读一次（`SwitchPrefetch`）

- I1 `app_task.rs::load_session_for_switch` 返回 `SwitchedSession { session, pending, reads: SwitchPrefetch { meta,
  registry, tasks } }`：目标 session 行、`harness_runtime`、`list_subagent_tasks` 各读 1 次（读取顺序 runtime → session 行
  不变，错误链不变：`task switch remote load|resume for session <id>`）。
- I2 session crate 新增公开能力 `resume_with_prefetch(store, id, config, client, workdir, ResumePrefetch { meta,
  harness_runtime, subagent_tasks })`；`resume` = `resume_with_prefetch(.., ResumePrefetch::default())`。每个字段 `None`
  都回退到原来的 store 读取；`meta.id` 与目标不符则忽略并重读，过期预取不可能复活别的会话元数据。重建结果、内存修复与
  持久化修复写入与普通 `resume` 逐项一致。
- I3 `session_ui::replay_into_chat_with(agent, messages, store, id, floor, meta, tasks)`：`replay_into_chat` 的预取形，
  传入行时不再读 session 行 / 子任务行；`[tok cost]` 下限 `max(Σ 回放用量, 注册表 Σ)` 不变。
- I4 `[sub x/x]` 重算与 watcher 重新武装直接用 `SwitchPrefetch::registry`：`switch_session` 不再第二次 `load_registry`，
  `app.rs` 改调 `subtask_events.rs::maybe_spawn_watcher_with_registry(config, id, registry)`（`maybe_spawn_watcher` 保留为
  启动 / `/subtasks` 入口的 store 读取形，二者共用私有 `spawn_watcher_for`）。
- 启动期的 subtask hub 构造（`refresh_caps` + `maybe_spawn_watcher`）抽为 `app_subtask::startup`，让 `app.rs`
  在 rustfmt 之后仍保持在 800 行上限内；行为不变。
- I5 首次访问分支的 `pending_inputs(Steer)` 与 `pending_inputs(Queue)` 用 `tokio::join!` 并发；恢复快照分支不读。
- 旧会话的注册表基线读取（`away_registry`，决定快照里的 `subtask_seen`）刻意保留在回放之前且不与之并发：恢复下限
  `subtask_restore_floor(snapshot.tokens_total, snapshot.subtask_seen, Σ 目标注册表)` 依赖旧会话基线先落盘，同 id 切回
  时快照必须先 insert 后 remove。

### Stage 2：子代理卡片并发重建

- `session_ui/subagent_blocks.rs`（新，自 `replay.rs` 抽出）：`build_subagent_blocks(order, store)` 用
  `JoinSet` + `Semaphore(8)`（`CARD_CONCURRENCY`，store 读池小，更宽只是排队）并发跑 `build_subagent_block`，
  结果按 `order` 的槽位回填，调用方仍按转录顺序 `push_subagent_block` 折算 token。不足 2 张卡片直接内联（单子代理会话
  不上调度器）；某张卡片任务 panic 只记 warn 并由调用方内联补建，转录形状与 token 折算不缺项。`card_order` 同时产出
  回放推送顺序与批构建顺序，二者不可能漂移。

### 不变量（未削弱）

- 转录回放输出与串行路径逐字节相同（`replay_into_chat_with(预取行)` ≡ `replay_into_chat`，整 `ChatView` 相等）。
- 切换失败原子性不变（`app_task/load_failure.rs` 的拒绝用例继续通过）：任一加载步骤失败不取消、不快照、不重建、不重绑。

## 改动

- `crates/session/src/resume.rs`、`crates/session/src/lib.rs`：`ResumePrefetch`、`resume_with_prefetch`（导出）。
- `crates/tui/src/app_task.rs`：`SwitchPrefetch` / `SwitchedSession` / `load_session_for_switch`、分段计时、`tokio::join!`。
- `crates/tui/src/app.rs`：切换后 watcher 重新武装改为传入已读注册表（1 行，文件保持 800 行）。
- `crates/tui/src/remote/session.rs`：`load_with(id, runtime, meta, ..)`，`load` 委托之；`remote/mod.rs` 以 `pub(crate)` 再导出 `load_with`。
- `crates/tui/src/subtask_events.rs`：`maybe_spawn_watcher_with_registry`、私有 `spawn_watcher_for`。
- `crates/tui/src/session_ui.rs`、`session_ui/replay.rs`（`ReplayReads`、`replay_into_chat_with`、`card_order`）、
  `session_ui/subagent_blocks.rs`（新）。
- 测试基建：`app_task/counting_store.rs`（转发全部 store 方法的计数桩）、`app_task/read_counts.rs`（新）、
  `session_ui/subagent_batch_tests.rs`（新）。
- 索引：`agents/frontend/tui/index.md`、`agents/runtime/session/index.md`、`repo-memory.md`。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| session：预取 resume 与普通 resume 在同种子 store 上重建结果、内存修复、持久化修复逐项一致 | `prefetched_resume_matches_plain_resume_on_identically_seeded_stores` | `crates/session/tests/resume_prefetch.rs` |
| session：`ResumePrefetch::default()` 每行都自行读取（等于 `resume`） | `default_prefetch_reads_every_row_from_the_store` | `crates/session/tests/resume_prefetch.rs` |
| session：任一行缺失只回退该行的一次读取 | `every_missing_row_falls_back_to_its_own_store_read` | `crates/session/tests/resume_prefetch.rs` |
| session：别的会话的 meta 被忽略并重读 | `meta_of_another_session_is_ignored_and_reread` | `crates/session/tests/resume_prefetch.rs` |
| session：会话不存在时有 / 无预取行同样 `not found` | `absent_session_is_still_not_found_with_or_without_a_prefetched_row` | `crates/session/tests/resume_prefetch.rs` |
| TUI：`/task` → Resume 切换目标三行各读 1 次、旧会话只读注册表 1 次；装回的视图 = 注册表 3 / done 2 / 三张卡片按序各带自身用量 / `[tok cost]` 取注册表下限 | `resume_switch_reads_each_target_row_once_and_installs_the_full_view` | `crates/tui/src/app_task/read_counts.rs` |
| TUI：预取回放 ≡ 读 store 的回放（整 `ChatView` 相等），且不再读 session 行 / 子任务行 | `prefetched_replay_is_the_store_reading_replay_without_the_row_reads` | `crates/tui/src/app_task/read_counts.rs` |
| TUI：测试桩 `CountingStore` 转发切换可达的全部 `Store` 方法（两个 DAG run 状态迁移保留 trait 默认）并记录会话行读取（经上面两例间接断言） | — | `crates/tui/src/app_task/counting_store.rs` |
| TUI：批构建 ≡ 逐卡串行重建（内容、顺序、token 折算一次） | `batch_matches_the_serial_rebuild_in_content_order_and_token_fold` | `crates/tui/src/session_ui/subagent_batch_tests.rs` |
| TUI：卡片读取真的并发，且同时在飞数恰为信号量上限 8 | `batch_overlaps_the_child_reads_up_to_the_concurrency_bound` | `crates/tui/src/session_ui/subagent_batch_tests.rs` |
| TUI：watcher 重新武装直接用传入注册表（无 store）；启动入口仍从 store 读 | `rearm_with_registry_watches_pending_entries_without_a_store`、`rearm_reads_the_registry_and_watches_pending_entries` | `crates/tui/src/subtask_events.rs` |
| TUI：loader 把已读行交回调用方（压缩会话） | `load_session_for_switch_on_compacted_session_loads_summary_then_offset_tail` | `crates/tui/src/app_task/compacted_switch.rs` |
| 既有回归：切换拒绝原子性、恢复持久化模型、Fork 失败、远端书签、`/task` 恢复下限、子代理回放与折叠 | `app_task` 模块全部、`subtask_restore_floor`、`subagent_replay`、`session_ui::subagent_*`/`reset_fold` | 见下方命令 |

## 实际执行结果

- 定向回归（`cargo test -p opencoder-tui --lib -- <filter>`，按模块过滤）：
  - `app_task`：24 passed（含 `read_counts` 2 例、`compacted_switch`、`load_failure` 拒绝原子性、`switch`/`restored_active`/`explicit_model`/`resume_new`）。
  - `session_ui`：61 passed（含 `subagent_batch_tests` 2 例、`subagent_block_tests`、`reset_fold` 12、`handoff_card` 3 —— 后者覆盖恢复的 `rebuild_after_reset`）。
  - `subtask_events`：10 passed（含 `rearm_*` 2 例）；`subtask_watcher`：3 passed；`remote::`：34 passed。
- 定向回归（集成测试）：`cargo test -p opencoder-session --test resume_prefetch`（5 passed）、
  `--test resume_deferred_repairs`（3 passed）、`--test resume_cancelled_pending`（2 passed）；
  `cargo test -p opencoder-tui --test subagent_replay`（6 passed）、`--test subtask_restore_floor`（2 passed）、
  `--test session_switch_restore`（3 passed）、`--test tok_cost_replay`（8 passed）。
- Clippy：`cargo clippy -p opencoder-tui -p opencoder-session --all-targets -- -D warnings` 通过，0 warning。
- 测试范围：只跑本次改动及其直接影响链路（切换编排、转录回放 / 子代理卡片、watcher 重新武装、session resume）；未运行全量测试。
- 提交前复跑（触及文件 rustfmt + 抽出 `app_subtask::startup` 之后）：`cargo clippy -p opencoder-core -p opencoder-session -p opencoder-tui -p opencoder-web --all-targets -- -D warnings`
  零警告；`cargo test -p opencoder-tui --lib -- app_task session_ui subtask_events subtask_watcher remote:: command:: env` 213 passed；
  上述 TUI 集成 19 passed、session 集成 10 passed 全部通过；触及文件 `rustfmt --check` 零差异。
- 首次编译暴露并修正的问题：`replay.rs` 抽出子代理卡片时误删了 `rebuild_after_reset`（已原样恢复，传入空 `ReplayReads`）；
  `CountingStore` 的转发宏需先把条目折叠成方法 token 再给 impl 加 `#[async_trait]`（属性宏看不到仍为宏调用的方法），
  导入跟随 store / core 的当前模块布局（`reporting::*`、`inventory::InventorySources`、`fleet::MessageCursor`），
  `update_dag_run_status` / `finalize_dag_run` 签名引用 TUI 不依赖的 crate，保留 trait 默认实现。
