# fix: 近期能力缺陷清零（后台子代理 / MCP 生命周期 / 回读契约 / TUI / SPA / 加固）

一句话：对 12-02~12-03 落地的能力（前台内联 + 后台子代理、空闲边界 steer、`task_result`
回读与随机别名、MCP 并发握手、TUI 队列 steer / 行取消 / token 估算槽、面板折叠、SPA
subagent 视图）做一次审查后修复：33 条经核实的缺陷清零（P1 功能/资源/数据 16、P2 空测试
4、P3 边界加固 13），全部按「功能 → 测试名」落档，未纳入纯增强项。

## 行为与实现

- 后台子代理链路（runner）：
  - steer 命中裸控制命令不再终止回合：`apply_steer_batch` 不再自发 `Done`，run_loop 的
    `SteerApplyOutcome::Done` 分支在 `background.has_pending()` 时 `skip_llm` 重入空闲边界，
    全部注入完成后才发一次 `Done`——`BackgroundGuard::drop` 不再误杀后台子代理（守 drain
    不变量）；队列模型切换同样移至终帧前应用。
  - 空结果通知正文以 `(no output)` 占位（`push_user` 丢弃空 user 消息，请求不得以
    assistant 结尾）；`truncate_result` 幂等守卫改严格解析
    `[truncated: first N of M chars(; …)]` 且 `N ≤ 当前 limit` 才原样返回（防真实输出误命中、
    父 limit 收紧后仍会重截）；失败路径先组 `detail` 再截断、持久化同一份文本，回读 offset
    对齐；`is_droppable` 递归 `SubagentChild`；`forward_buffered_events` 跳过缓冲 `Done`；
    通道关闭且有待注入时 `warn!` + `Cancelled` 收尾；create 撞唯一键 `warn!`。
- MCP 生命周期（mcp）：
  - reader task 改持 `Weak` + `watch` 关闭信号，`Drop for McpClient` 触发关闭；连接在
    握手失败、Phase-3 移除、session cleanup 显式关闭——空闲子进程不再泄漏（注释同步修正）。
  - `current` 只计 `Connected`（`Failed` 本会话可重试）；`sync` 无条件执行（`desired` 为空
    释放全部连接）；Phase-3 锁内按 epoch 复核会话未被 cleanup（有界 in-flight 记账，取消安全）；
    裸 `/agent` 列表与裸切换同走免 registry 短路。
- 回读契约（tools / store / core）：
  - `line_window` 末行超预算必出未完整读信号（`skipped` 计入 `token_capped`）。
  - `complete_subagent_task` / `cancel_subagent_task` 增 `parent_session_id` 条件（trait 加参，
    全部包装与调用点随改），跨父同 task_id 不再互相覆盖；`get` 按 `seq DESC` 取最新；
    `task_result` 校验 `limit ≥ 1`、跨父读不到；`command` agent 放行 `task_result`，
    不放行回读的 agent 不附截断指针；`list` 不携带 result 列；别名兜底尾段正序。
- TUI：
  - clear-confirm 触发按生效模式 `act` 请求估算、flash `→ act mode`（不再以命令名请求出
    `sys_tokens=0` 挤掉在飞估算）；鼠标武装当帧置 `body_refresh_pending`（标签下一帧即翻转）；
    取消武装窗改 `Instant` 单调窗；三处测试 helper 补共享槽守卫。
- SPA：
  - done 重建 / resync 按块 id 合并旧 live 块 `events`/`usage`（展开不空白）；块 key 改
    `'subagent:'+id`（弹窗不串位）；restored 摘要 120 字上限 + 省略号、无事件保留摘要与
    `[→ view]`；`failed`+result `cancelled` 映射灰 `cancelled`；`completionState` 透传
    `subagents`；dist 重建（`scripts/check-spa-drift.sh` 校验无漂移）。
- 加固：
  - `persist_agent` 跳过键改「会话行不存在」探测（不再依赖内存 `session_created` 标志，
    store 注入故障可观测）；`harness::prepare` 失败回滚已应用步骤（快照恢复 + 复发
    prev 事件 + 尽力重持久化）；runtime 目录登记 + 弃管回收（`spawn_blocking` 不可取消的
    孤儿目录由下轮 `materialize` 扫除）；bootstrap 建唯一索引前对旧库重复
    `(parent_session_id, task_id)` 行确定性去重（保 `MAX(seq)`）。

## 测试矩阵（功能 → 测试名）

| 场景 | 测试 | 位置 |
| --- | --- | --- |
| 裸控制命令 steer 不杀后台 / Done 仅一次且在最后 | `bare_command_steer_keeps_background_alive` | `crates/session/src/runner/bg_wait_tests.rs` |
| 空结果通知上线可见（末条 `role=user`） | `empty_result_notification_is_visible_on_wire` | `crates/session/src/runner/bg_notification_tests.rs` |
| 截断守卫严格解析 + 按当前 limit 判定 | `truncate_result_guard_parses_the_notice_strictly_and_honours_the_current_limit` | `crates/session/src/runner/bg_tests.rs` |
| 失败路径截断指针与持久化文本 offset 对齐 | `failed_result_pointer_offsets_line_up_with_the_persisted_text` | `crates/session/tests/subagent_failure_truncation.rs` |
| 背压分级递归子帧 | `droppable_recurses_into_nested_subagent_child_frames` | `crates/session/src/runner/bg_sink_tests.rs` |
| 缓冲转发跳过 Done / 关闭通道有待注入收尾 | `forward_buffered_skips_done_keeps_events` / `closed_channel_with_pending_results_ends_the_run_instead_of_spinning` | `bg_wait_cancel_tests.rs` / `bg_wait_tests.rs` |
| drop/close 客户端 1s 内杀空闲子进程 | `dropping_client_kills_idle_child` / `closing_client_kills_idle_child` | `crates/session/tests/mcp_client_lifecycle.rs` |
| Failed 可重试 / 空 desired 释放 / cleanup 后不复活 | `sync_retries_failed_server` / `empty_desired_releases_connections` / `sync_does_not_resurrect_cleaned_session` | `crates/session/tests/mcp_pool_sync.rs` |
| 裸切换 / 裸 agent 列表不连 MCP（真实 poll + 超时断言） | `bare_switch_skips_mcp_connect`（重写）/ `bare_agent_list_does_not_wait_for_mcp_connect` | `crates/session/tests/bare_switch_skips_mcp_connect.rs` |
| 末行超预算仍报未完整读 / 命名续读 offset | `oversized_last_line_still_signals_incomplete_read` / `oversized_last_line_of_a_limited_window_names_the_resume_offset` | `crates/session/src/tools/line_window.rs` |
| command agent 放行回读 / 不放行不附指针 | `task_capable_agents_also_allow_the_result_readback` / `parent_readback_follows_the_parents_tool_allow_list` | `crates/core/src/agent/tests/mod.rs` / `crates/session/src/runner/subagent_launch_tests.rs` |
| 回读按父会话过滤（跨父不可见）/ limit<1 拒绝 | `task_result_scopes_readback_to_parent_session` / `limit_below_one_is_a_model_visible_error` | `crates/session/src/tools/task_result_tests.rs` |
| 跨父同 task_id complete/cancel 隔离 / list 不带 result 列 / get 取最新 | `cross_parent_same_task_id_is_isolated_on_complete_and_cancel` / `list_meta_never_carries_the_result_column` / `get_by_task_id_prefers_the_most_recent_row` | `crates/store/src/turso_store/conversation/subagent_tasks.rs` |
| 别名兜底尾段正序 | `exhausted_suffixes_fall_back_to_a_forward_call_id_tail` | `crates/session/src/runner/subagent_name.rs` |
| fire 按 act 模式估算（sys_tokens>0、错误名不落） | `fired_guard_requests_the_estimate_under_the_act_mode` | `crates/tui/src/app_loop_dispatch_cmd_tests/act_clear_fire_estimate.rs` |
| 鼠标武装当帧置脏 / 窗口毫秒级含端点 | `armed_outcome_marks_the_body_dirty_so_the_next_frame_flips_the_label` / `window_is_live_through_its_last_millisecond_and_never_panics` | `crates/tui/src/app_loop_tests/` / `subagent_cancel.rs` |
| live→done 保留 events/usage / 弹窗不串位 / 摘要上限与 cancelled 映射 / completion 透传 | `reduce.subagentCarry.test.js` / `subagentFold.dom.test.jsx` / `subagentBlock.dom.test.jsx` / `completion.dom.test.jsx` | `crates/web/spa/src/` |
| 持久化跳过按行存在性（故障 store 必被命中） | `persist_agent_keys_skip_on_row_existence_not_the_flag` / `store_failure_leaves_queue_pending_unpromoted`（重写）/ `row_absent_switch_skips_store_write` | `crates/session/src/control_cmd_tests.rs` / `crates/session/tests/input_delivery_recovery.rs` |
| prepare 失败回滚 | `apply_switch_rolls_back_when_harness_prepare_fails` | `crates/session/src/control_cmd_tests.rs` |
| 孤儿 runtime 目录回收（5 例，含确定性排队构造） | `abandoned_awaiter_removes_the_root_after_rename` 等 | `crates/session/src/harness/resources_tests.rs` |
| 旧库重复行去重后建唯一索引 | `legacy_duplicate_parent_task_rows_are_deduplicated_on_bootstrap` | `crates/store/tests/store_migrations/subagent_alias.rs` |

## 定向回归（实际范围与结果）

- `cargo test -p opencoder-session --lib -- runner:: tools:: mcp:: line_window task_result
  subagent_name harness::resources control_cmd` → 352 passed / 0 failed；
- `cargo test -p opencoder-session`（integration 定向 10 个二进制：bare_switch_skips_mcp_connect /
  background_subagent_delivery / parent_steer_terminal / subagent_failure_truncation /
  mcp_pool_sync / mcp_client_lifecycle / input_delivery_recovery / background_subagent_cancel /
  steer_batch_recovery / no_session_row_side_effects）→ 30 passed / 0 failed；
- `cargo test -p opencoder-store --test store_migrations` → 16 passed；
- `cargo test -p opencoder-tui --lib`（dispatch_cmd_tests / sys_tokens_bg / subagent_cancel /
  clear_confirm，`--test-threads=16`）→ 79 passed / 0 failed（另有 @16/@32 多轮复跑无抖动）；
- `cargo test -p opencoder-core --lib -- agent::` → 42 passed；
- `cargo test -p opencoder-web --test subagent_cancel_api --test subagent_list_api` → 6 passed；
- SPA `npx vitest run`（10 个改动覆盖文件）→ 121 passed；`bash scripts/check-spa-drift.sh`
  → no drift；
- `cargo clippy -p opencoder-session -p opencoder-store -p opencoder-tui -p opencoder-core
  -p opencoder-llm --all-targets -- -D warnings` → 0 警告；
- 各包实现时的定向链路（steer/model_switch/resume 系列 13+26 个二进制、store 双实现 26 处
  编译验证等）随包通过。未运行全量回归（`cargo test --workspace` / SPA 全站 / 全量 UI 验收）。

## 未纳入

纯增强（折叠面板键盘展开、窄宽降级、`rearm_queue_fold` 作用域语义）、既有无交集项
（`rounded_block_line_tok` 分隔符宽度）。遗留观察：`SidecarChild` 与 `SubagentChild` 帧形
一致但 `is_droppable` 仅递归后者（sidecar 观察帧不参与背压分级，属既有语义）。
