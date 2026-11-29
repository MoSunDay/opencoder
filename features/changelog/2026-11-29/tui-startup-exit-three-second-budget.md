# TUI：启动→首帧与所有退出路径 ≤ 3 s——首帧路径去写事务 / 去进程 spawn，数据库 busy 预算分层，退出各阶段硬上界

一句话：把「3 秒」作为产品契约同时压到启动侧与退出侧。启动：首帧之前不再有任何写事务（会话行惰性创建、resume 修复与显式模型落盘改为后台任务）、不再 spawn 子进程（`tmux -V` 探测在 `run_tui` 开头预热 + 进程级 memo），`boot_clock::mark()` 前移到进程入口；store 层 `PRAGMA busy_timeout` 30 s → 2 s、连接池 30 s → 2 s，BEGIN 重试预算分层为 `STARTUP_RETRY_BUDGET`（5 s，冷打开 schema bootstrap）与 `RETRY_BUDGET`（120 s，后台写者），`wal_checkpoint` 的 NULL 列按 0 解码；退出：输入 drain 80/300 ms → 40/150 ms、最终 flush 新增 500 ms 上界、worker 协作退出 5 s → 1.5 s，`/task` 切换后退出 join 的是当前 worker；tui.log 改为追加写。真实 pty 的进程级 e2e 钉住冷启动、同 workdir 并发启动、写锁被占用时启动、turn 中退出四种场景。**取代 [2026-11-28 tui-task-hides-empty-sessions-startup-creates-row.md](../2026-11-28/tui-task-hides-empty-sessions-startup-creates-row.md) 中「纯 `opencoder tui` 启动即落会话行」的决策**（`/task` 隐藏空会话与标题回填逻辑不变）。

## 背景与决策

- 症状（同 workdir 另一进程持写锁 / 一个慢写者时）：
  - 启动：首帧路径上有三处同步写事务——纯启动 `ensure_session_row`、resume 内联修复（取消卡在 Running 的子任务 + 持久化悬空 tool_use 的合成 tool_result）、显式模型重应用（model + metadata 两次写）；schema bootstrap 的 `BEGIN IMMEDIATE` 用后台写者的 120 s 预算；`busy_timeout` 30 s。
  - 退出：worker 协作退出等 5 s；`flusher.await` 在 turn / compaction 边界无上界（store busy-timeout 30 s/语句时，一个被阻塞的 flush 可以把退出拖到分钟级）；退出提示在终端恢复后 spawn `tmux -V`；`/task` 切换后 `finish` 等待的是启动时那个早已结束的 worker 句柄，当前 worker 可能被进程退出直接撕掉。
  - `wal_checkpoint` 返回 NULL 列时被当作失败 pass → 丢弃并重连专用连接，写者持锁期间每次 pass 都失败、连接反复重建。
  - `tui.log` 每次启动截断，两个进程共用 sink 时互相覆盖出 NUL 空洞。
  - 全新 HOME 的首次启动：`init_logging` 时 `<data_local_dir>/opencoder/` 尚不存在（store 稍后才创建），sink 打开失败后静默回退 temp 文件，`tui.log` 首跑缺失——进程级 e2e 正是读这个文件，暴露了该问题。
- 决策：
  - 首帧路径「无写事务、无进程 spawn」写成源码级守卫（`startup_path_performs_no_synchronous_session_writes`），不靠人记。
  - 会话行默认惰性：首条持久化记录物化行（`persist`），`ensure_session_row` 保留为需要提前落行的前端的显式 API；空行本就被 `/task`/`/fork` 隐藏，启动落行没有收益。
  - resume 修复显式建模为 `ResumeRepairs`（幂等、下次 resume 会重派生）：`resume` 就地 apply，`resume_deferred` 交给调用方（TUI 用 `spawn_repairs` 后台 apply）。
  - 显式模型：`apply_explicit_model_deferred` 内存同步更新并返回 `PendingModelPersist`（TUI 用 `spawn_model_persist` 后台写，失败只 warn：内存已是新模型、下次启动会重应用）。`/task` 切换仍用同步版 `reapply_session_model`。
  - busy 预算由调用方指定：`run_tx_bounded` / `begin_with_retry_bounded` / `immediate_with_retry_bounded`；旧 API 委托 `RETRY_BUDGET`，行为不变。`bootstrap_bounded` 取代 `bootstrap`；store 的 `tx` 模块收缩为对 `opencoder_database::busy` 的 re-export。
  - 退出预算自洽：drain quiet 40 ms（吸收 kitty release 上报）+ cap 150 ms + 最终 flush 500 ms + worker 1.5 s + 终端恢复 < 3 s；三个常量各有「必须落在预算内」的单测。超时 abort 是安全的：事件写入是事务性的，最坏丢已放弃 turn 的事件尾部。
  - `check_tool_deps` 进程级 memo（`OnceLock`），`$TMUX` 存在时短路不 spawn；`prefetch_tool_deps` 幂等、独立线程。
  - 3 s 契约由真实二进制 + 真实 pty 的 e2e 钉住，而不是只测常量。

## 变更

| 文件 | 变更 |
|------|------|
| `src/main.rs` | `boot_clock::mark()` 前移到 `main()` 入口（首帧行覆盖参数解析 / 日志初始化 / skill 播种）；修正 headless 日志去向注释 |
| `Cargo.toml` / `Cargo.lock` | 根包 dev-dependency 增加 `opencoder-database`（e2e 以第二写者身份持 `BEGIN IMMEDIATE`）；无新第三方 crate |
| `crates/database/src/busy.rs` | `RETRY_BUDGET`（120 s）/ `STARTUP_RETRY_BUDGET`（5 s）常量；`begin_retry_delay` / `retry_delay` 接收 `budget_ms`；新增 `*_bounded` 三件套，旧 API 委托默认预算 |
| `crates/database/src/pool.rs` | `BUSY_TIMEOUT` 常量 30 s → 2 s |
| `crates/database/src/checkpoint/handle.rs` | `checkpoint_stats_from_columns`：`wal_checkpoint` NULL 列按 0 解码 |
| `crates/store/src/turso_store/bootstrap/schema/parts/part_1.rs` | `PRAGMA busy_timeout=2000`；`bootstrap()` → `bootstrap_bounded(conn, budget)`；catalog 打开用 `STARTUP_RETRY_BUDGET` |
| `crates/store/src/turso_store/bootstrap/connection/mod.rs` | 冷打开 `bootstrap_bounded(.., STARTUP_RETRY_BUDGET)` |
| `crates/store/src/turso_store/tx.rs` | 收缩为 `opencoder_database::busy` 的 re-export（`run_tx_bounded`、`STARTUP_RETRY_BUDGET`） |
| `crates/core/src/tool_deps.rs`、`crates/core/src/lib.rs` | 进程级 memo、`inside_tmux` 短路、`prefetch_tool_deps`（导出） |
| `crates/local/src/lib.rs` | `open_log_append`：日志 sink 追加写，并按需创建父目录（全新 HOME 首次启动也能落到正式 sink，而不是回退 temp 文件——e2e 依赖 `tui.log`） |
| `crates/session/src/model.rs` | `PendingModelPersist` + `apply_explicit_model_deferred` |
| `crates/session/src/resume.rs` | `ResumeRepairs` + `resume_deferred` + `resume_with_repairs`；为守 800 行上限，子任务 replay 部分纯移动到 `resume_replay.rs`（`resume_and_replay`、`replay_cancelled_tasks` 等）与 `resume_replay_child.rs`（`replay_child`），对外路径 `opencoder_session::resume_and_replay` 不变 |
| `crates/session/src/lib.rs`、`crates/session/src/runner/entry/mod.rs`、`crates/session/tests/{resume_replay,replay_cancelled_empty_guard,replay_skips_answered_cancelled,subagent_toggle}.rs` | 导出新 API；`replay_cancelled_tasks` 调用路径改为 `resume_replay::` |
| `crates/tui/src/lib.rs` | `run_tui` 开头 `prefetch_tool_deps()` |
| `crates/tui/src/app_bootstrap.rs` | 纯启动不再 `ensure_session_row`；resume 走 `resume_deferred` + `spawn_repairs`；模型走 deferred + `spawn_model_persist`；`SHUTDOWN_WORKER_TIMEOUT` 5 s → 1.5 s，超时 abort 并 warn；store 计时覆盖真实打开 |
| `crates/tui/src/app_helpers.rs` | `reapply_session_model_deferred`、`spawn_model_persist` |
| `crates/tui/src/app_task.rs`、`crates/tui/src/app.rs` | `TaskSwitchState.worker`：`/task` 切换后主循环重绑 worker，`finish` join 当前 worker |
| `crates/tui/src/input.rs` | `DRAIN_QUIET` 80 → 40 ms、`DRAIN_CAP` 300 → 150 ms |
| `crates/tui/src/worker.rs` | `FINAL_FLUSH_TIMEOUT` 500 ms + `await_final_flush`，替代两处裸 `flusher.await` |
| `tests/tui_startup_exit_timing_e2e.rs` + `tests/tui_startup_exit_timing_e2e/parse.rs`（新，`#[path]` 挂载） | 真实 pty 进程级 e2e：四种场景 ≤ 3 s；缺 `script` / macOS 跳过。日志行解析（剥 ANSI SGR、取第 n 个进程的 `first frame`）与单测拆到同名目录以守 400 行上限 |
| `tests/tui_exit_restore_e2e.rs` | 注释随 drain 窗口更新 |
| `agents/frontend/tui/index.md`、`agents/runtime/session/index.md`、`repo-memory.md` | 同步惰性落行、时序预算与 resume 拆分 |

## 排查记录

- 进程级 e2e 首跑：4 个 pty 场景全部在 60 s 上限处失败于「no `first frame` line in …/tui.log」，终端恢复 e2e 4 例正常。手工以全新 HOME 复现：TUI 正常进入 alt screen，但 `<HOME>/.local/share/opencoder/tui.log` 不存在，日志落在回退文件 `/tmp/opencoder-tui.log`。定位：`open_log_append` 不创建父目录，而 `opencoder/` 目录要到打开 store 时才被创建；第二次启动目录已存在，所以此前无人察觉。修复后手工复现 `first frame in 503ms` 落在正式 sink。
- 修复 sink 后 e2e 仍失败于同一断言，而手工 `grep first frame` 能命中：文件 sink 的日志行带 ANSI SGR 颜色码（`ESC[32m INFO ESC[0m first frame in 72ms`），测试用裸字符串 `"INFO first frame in "` 匹配永远不中。解析器改为先剥 CSI 序列再匹配，并用真实带 ESC 的行做单测。
- 同轮 clippy 抓到 `app_helpers_tests/model_override_tests.rs` 里一个返回借用入参的 `async move` 块的闭包（edition 2021 下 `lifetime may not live long enough`，该测试此前从未被编译）；改为嵌套 `async fn`。
- `crates/session/src/resume.rs` 本次增长到 855 行（上限 800）：子任务 replay 部分纯移动为 `resume_replay.rs`（366 行）与 `resume_replay_child.rs`（156 行），调用方路径同步，既有 `resume_replay` / `replay_*` / `subagent_toggle` 测试全部通过。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 启动预算 5 s 是默认 120 s 调度的严格前缀、同一退避表被截断；两个预算以 Duration 暴露 | `startup_budget_cuts_the_same_schedule_short` / `budgets_are_exposed_as_durations` | `crates/database/src/busy.rs` |
| `wal_checkpoint` NULL 列按 0 解码、busy 仅非零为真 | `null_checkpoint_columns_decode_as_zero` | `crates/database/src/checkpoint/handle.rs` |
| store 连接 `PRAGMA busy_timeout` = 2000 | `pragma_busy_timeout_is_2000`（原 `pragma_busy_timeout_is_30000`） | `crates/store/tests/store_concurrency.rs` |
| 工具探测进程级 memo；prefetch 幂等且 memo 可读；`$TMUX` 短路 | `check_is_memoised_per_process` / `prefetch_warms_the_memo` / `inside_tmux_reads_the_env_marker` | `crates/core/src/tool_deps.rs` |
| 日志 sink 追加而非截断；父目录缺失时按需创建 | `log_sink_appends_instead_of_truncating` / `log_sink_creates_missing_parent_directory` | `crates/local/src/lib.rs` |
| 纯启动惰性：挂 store 不写，首条记录物化唯一行且可见、带标题 | `plain_startup_stays_lazy_until_the_first_record` | `crates/session/tests/startup_session_row.rs` |
| `resume_deferred` 交回修复而不写；apply 后 task → Cancelled、合成消息落库；再次 resume 修复为空；干净会话修复为空 | `resume_deferred_hands_back_repairs_without_writing_them` / `resume_writes_repairs_inline_so_later_resume_deferred_is_empty` / `resume_deferred_on_clean_session_returns_empty_repairs` | `crates/session/tests/resume_deferred_repairs.rs`（新） |
| resume 子任务 replay 拆分后行为不变 | `resume_replay.rs` / `replay_cancelled_empty_guard.rs` / `replay_skips_answered_cancelled.rs` / `subagent_toggle.rs` 既有用例 | `crates/session/tests/` |
| 显式模型 deferred：只有 `persist` 运行才写 | `deferred_reapply_writes_only_when_the_pending_persist_runs` | `crates/tui/src/app_helpers_tests/model_override_tests.rs` |
| 启动路径无同步会话写（源码级守卫）；worker 退出窗 ≤ 2 s 且 = 1.5 s；卡死 worker 在上界后被 abort | `startup_path_performs_no_synchronous_session_writes` / `shutdown_grace_window_fits_the_three_second_exit_budget` / `finish_aborts_stalled_worker_within_bound` | `crates/tui/src/app_bootstrap.rs` |
| drain 窗口落在退出预算内 | `production_drain_windows_fit_the_exit_budget` | `crates/tui/src/input.rs` |
| 最终 flush：完成的 flusher 跑完；卡住的在上界后 abort；上界 ≤ 600 ms | `final_flush_wait_is_bounded` / `final_flush_bound_fits_the_exit_budget` | `crates/tui/src/worker/tests.rs` |
| 进程级：冷启动首帧 + 空闲退出、同 workdir 并发启动、写锁被占用时启动、turn 中退出，均 ≤ 3 s；首帧行解析跳过 WARN 孪生行、按进程序号取值 | `startup_and_idle_quit_stay_within_three_seconds` / `concurrent_same_workdir_startup_stays_within_three_seconds` / `startup_under_a_held_write_lock_stays_within_three_seconds` / `quit_mid_turn_stays_within_three_seconds` | `tests/tui_startup_exit_timing_e2e.rs`（新） |
| 首帧行解析：剥 ANSI SGR 后匹配 INFO 行、跳过 WARN 孪生行、按进程序号取值 | `parses_the_info_line_and_skips_the_warn_twin` / `parses_a_colourised_line_from_the_file_sink` / `strip_ansi_sgr_keeps_text_and_drops_sequences` / `nth_metric_counts_one_line_per_process` | `tests/tui_startup_exit_timing_e2e/parse.rs`（新） |
| 终端恢复 e2e 回归 | `sigterm_after_capture_restores_terminal` / `normal_quit_restores_terminal` / `normal_quit_absorbs_kitty_release_reports` / `onboarding_quit_absorbs_delayed_kitty_release_reports` | `tests/tui_exit_restore_e2e.rs` |

- 定向回归（改动及其直接影响链路；提交前最终一轮，本机负载较高、耗时仅供参考）：
  - `cargo fmt -p opencoder-core -p opencoder-database -p opencoder-store -p opencoder-local -p opencoder-session -p opencoder-tui -p opencoder --check` → 通过（无差异）。
  - `cargo test -p opencoder-core tool_deps` → 5 passed / 0 failed（`all_installed_truth_table`、`default_status_is_not_installed`、`inside_tmux_reads_the_env_marker`、`check_is_memoised_per_process`、`prefetch_warms_the_memo`）。
  - `cargo test -p opencoder-database` → 65 passed / 0 failed / 1 ignored。
  - `cargo test -p opencoder-store --no-fail-fast` → 430 passed / 2 failed。失败的 2 例是 `catalog_maintenance.rs` 的 `v31_migration_restarts_and_restores_old_project_writes_without_auth_changes` 与 `legacy_v32_catalog_migrates_and_restores_old_writes_without_auth_changes`：夹具调用本机 `/usr/local/bin/python3` 生成旧库，该解释器缺 `_sqlite3` 模块（`ModuleNotFoundError: No module named '_sqlite3'`），属环境缺失，与本次改动无关；其余 75 个测试二进制全部通过。
  - `cargo test -p opencoder-local` → 191 passed / 0 failed（含新增 `log_sink_creates_missing_parent_directory`）。
  - `cargo test -p opencoder-session` → 915 passed / 0 failed（含新增 `resume_deferred_repairs` 3 例）。
  - `cargo test -p opencoder-tui` → 2097 passed / 0 failed（lib 单元测试 1984 例，含源码级守卫 `startup_path_performs_no_synchronous_session_writes`）。
  - `cargo test -p opencoder --bin opencoder` → 2 passed / 0 failed。
  - `cargo test -p opencoder --test tui_startup_exit_timing_e2e --test tui_exit_restore_e2e` → 8 + 4 passed / 0 failed。开发期间一次带打印的运行实测：首帧 38–79 ms、空闲退出 141–161 ms、turn 中退出约 60 ms、同 workdir 写锁被占用时首帧 54–55 ms。
- Clippy：`cargo clippy -p opencoder-core -p opencoder-database -p opencoder-store -p opencoder-local -p opencoder-session -p opencoder-tui -p opencoder --all-targets -- -D warnings` → 零警告通过；本次改动未新增任何 `#[allow]`。
- 测试范围：本次修改及其直接影响的链路（core / database / store / local / session / tui / 根包 e2e）；未运行全量测试。

## Impact Surface 披露

- 无 Ontology 变更：未新增公共 CLI/API；`resume_deferred` / `ResumeRepairs` / `PendingModelPersist` / `prefetch_tool_deps` 是 Rust crate 的库 API（供 TUI 使用），`opencoder_session::resume_and_replay` 对外路径不变。
- 行为变化需知：`busy_timeout` 从 30 s 降到 2 s，交互路径上的锁冲突更快失败并交给 BEGIN 重试（后台写者仍最多等 120 s）；冷打开遇到外部长事务时最多等 5 s 后报错而非长时间等待；未发消息就退出的纯启动不再留下隐藏空会话行；退出时超过 1.5 s 仍不合作的 worker 会被 abort（事件尾部可能丢失，消息正文不受影响）。
- `dist/` 与二进制未重建。

## Related Docs

- [TUI 前端](../../../agents/frontend/tui/index.md)
- [session 运行时](../../../agents/runtime/session/index.md)
- [2026-11-28 tui-task-hides-empty-sessions-startup-creates-row.md](../2026-11-28/tui-task-hides-empty-sessions-startup-creates-row.md)（本记录取代其启动落行决策）
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
