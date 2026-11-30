# 审计清单落地：图谱分页跳页（P0）、TUI / Session / Store 五个 P1 缺陷、deploy-local.sh 拆分与守卫 + brain.py stderr 归集（P2）、陈旧注释 / changelog 矛盾修正 + 两个 800 行边界文件拆分（P3）

一句话：按审计简报（37 个提交，基线 b4af2a1fa → 落地时 HEAD 452b278c5）从 P0 到 P3 逐项修复，
每个缺陷都有「旧代码上失败、修复后通过」的回归用例；不改变任何公共 API / CLI / Ontology 目录。

## 背景与范围

- 审计简报列出 1 个 P0、5 个 P1、2 个 P2、若干 P3；本文记录全部落地项、验证方式与保留事项。
- 验证纪律：每个新增用例先在旧实现上跑一次确认失败（把 `git show HEAD:<file>` 还原到临时副本
  后运行，再放回修复；不用共享 stash，避免影响并行工作树），再在修复后运行确认通过。
- 本文只运行改动及其直接影响链路的定向测试（见下），未运行全量 Rust / SPA 测试。

## P0：Ontology 图谱实体分页跳页（`useGraphObservation.ts`）

- 现象：首页固定 100 条，之后每页请求 500 条；服务端一页可返回**少于**请求大小的条数（可见性
  过滤、删除等），原实现把 `offset` 按请求页大小推进，短页之后直接跳到 500，中间的实体永远拉不到。
- 修法：`offset += page.items.length`（按本页实际条数推进），其余请求 / 去重 / 完成态不变。

## P1

| # | 缺陷 | 修法 |
|---|------|------|
| 1 | TUI 视图重建丢失用户的粘性折叠选择（`> subagents` 组头 / 实时区收起态在 reset、resume、远程回放后被重新展开） | 新增 `session_ui/carry.rs::carry_view_state`（纯函数：`subagents_collapsed` / `live_collapsed` 两条标记从旧视图带到重建视图），`replay.rs`、`reset_fold.rs`、`app_loop.rs` 三条重建路径统一调用 |
| 2 | `/task New` 在用户显式选模（`/model` 等 picker）后丢失显式覆盖 | `session/src/model.rs::inherit_model_overrides` 对显式选择返回 `Some(overrides)`（legacy 行回退默认覆盖）；`tui/src/app_task.rs` 所有非 remote 拾取都走显式模型块 |
| 3 | 清空上下文门禁在 skill 持久化**之后**才拒绝：被拒绝的 `/act_clear_context <skill>` 仍把 skill 写进会话 | `tui/src/app_submit.rs` 在 `resolve_persist` 之前对原始文本跑 `clear_confirm::arm_or_refuse`；武装 / 拒绝两条路径都不落 skill |
| 4 | Store 三处裸写（part 删除、input 删除、活跃索引重建）绕过 `busy::run_tx`，撞上外部写租约时直接 `database is locked` 而不是排队 | 三处统一包 `run_tx(conn, "BEGIN IMMEDIATE", …)`，与 `BUSY_TIMEOUT` 2 s 池上的其他写者一样有界重试 |
| 5 | `resume_deferred` 首轮竞态：repairs 尚未落地的窗口里，store 仍为 `Running` 的卡死任务被当成活跃子任务跳过回放，用户首条输入后无人应答 | `SessionState` 新增 `stuck_task_ids`（来自 `ResumeRepairs.cancel_task_ids`），`resume_replay.rs::is_replay_candidate`：Cancelled 恒回放；Running 仅当在 stuck 集合里才回放，其余留给活跃子进程 |

P1-5 说明：`reconcile_dangling_tool_uses` 未改（Running / Cancelled 仍可回放，stuck 任务由回放 / abandon
作答）；只有 `crates/tui/src/app_bootstrap.rs` 使用 `resume_deferred`，内联修复的其他调用方走 `resume`
不受影响。`SessionState` 只有两处构造（`new`、`resume_with_repairs`），均已初始化新字段。

## P2

- `scripts/platform/release/deploy-local.sh`：拆为入口（326 行：usage / 参数 / 校验 / `cmd_*` /
  dispatch，经 `SELF_DIR` source 子库）+ `deploy-local.lib/{bundle,data,record,units}.sh`
  （均 < 100 行，头 `# shellcheck shell=bash disable=SC2154,SC2034`）。新增守卫：
  - `refuse_mount_point`（data.sh）：`--data-dir` 的每个数据目录经 realpath 后用 `mountpoint -q`
    拒绝挂载点（需 `mountpoint(1)`，可用 `MOUNTPOINT` 覆盖；缺命令 die 3），rollback 快照路径同样检查；
  - `refuse_transient_units`（units.sh）：`systemctl show -p Transient --value` 为 `yes` 的单元
    拒绝 `--data-dir`（die 4：瞬态单元 stop 即卸载，快照回滚无法 `systemctl start`），`--no-restart` 跳过；
  - dry-run 摘要改为 `probes planned: N (not run)`，不再打印误导性的 `probes ok`。
  头部 usage 文档同步（瞬态拒绝、`mountpoint(1)` 依赖、`MOUNTPOINT` 覆盖、目录布局）。
- `scripts/ci/brain.py`：`LIBTEST_FAILURE` 同时匹配 `---- name stdout ----` 与 `---- name stderr ----`
  （rustc 1.100 libtest 把 panic 信息与两个流都放在输出块下，stderr 块此前被漏归集）；删除 `annotation`
  里死的 `.replace('\r', '%0D')`（`splitlines()` 已消费 `\r`）。

## P3

- 陈旧注释修正（仅注释 / 文档，无逻辑改动）：`tui/src/task.rs`（`visible` / `TaskPicker::new` 不再声称
  启动即有会话行，改述 `ensure_session_row` / legacy 行）、`session/src/lib.rs` `backfill_title` 文档、
  `session/src/resume.rs` title_pending 说明、`store/.../sessions/activity.rs` 模块文档 + 换名注释、
  `store/src/store/errors.rs`、`bootstrap/schema/{parts/part_1.rs,migrations.rs,session_activity.rs}`、
  `sessions/listing.rs`、`database/tests/checkpoint.rs:178`（「Observed with Turso 0.8.3」改述为当时观测，
  守卫保留）、`store/src/ts_registry.rs:82`、`tui/src/chat_flatten.rs` 重复文档删除、
  `tui/src/chat_tests/sidecar_fold.rs` 引用改指 `chat_tests/subagent_fold.rs`。
- changelog 矛盾修正（commit 3e27f6502）：两项功能实际随同一提交落地且 `dist/static/app.js` 有差异，
  但 `subagent-fold-toggle.md` 写「Web dist 未改动」、`subagent-section-above-say.md` 写「dist 含同期未提交
  改动」「index.html / app.css 刷新」「随第二个提交进入」——均改为与提交一致的事实。
- 800 行边界文件拆分（均未超限，拆分目的为下一次迭代留余量）：
  - `tui/src/app_loop_actions.rs` 799 → 518 行：清空上下文武装守卫四个函数
    （`fire_clear_confirm` / `fire_clear_confirm_now` / `handle_confirm_key` / `confirm_tick`）
    移入新文件 `app_loop_confirm.rs`（301 行）；`app_loop.rs` 的再导出改为从新模块取，
    `crate::app::app_loop::…` 调用路径不变；
  - `tui/src/render.rs` 797 → 647 行：`render_composer` / `render_status_chip` 移入 `render_composer.rs`
    （159 行，`pub(crate)` 与 `render_status` 同可见性），`render.rs` 以 `use composer_area::{…}`
    保持测试的 `use super::*` 可达；`copy_mode/mod.rs` 指向 `render_status_chip` 的注释同步。
- 保留：`tui/src/app.rs`（798 行）几乎全是单个 `run_app` 异步函数（约 735 行），拆分等于重构函数体，
  不在本次 P3 范围，建议单独一次「事件循环分段」改动；`web/spa/src/reduce.js` 由并行的 SPA 工作处理。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| P0 短页后 offset 按实际条数推进 | `requests offset 100 right after the short first page instead of skipping ahead to 500` | `crates/web/spa/src/ontology/pages/graph/__tests__/useGraphObservation.test.tsx` |
| P1-1 携带集合只含两条折叠标记、旧视图为准 | `carries_both_disclosure_flags_and_nothing_else`、`previous_view_is_the_authority_in_both_directions` | `crates/tui/src/session_ui/carry.rs` |
| P1-1 store-free / store-aware 重建保留折叠 | `store_free_rebuild_keeps_sticky_disclosure_choices`、`store_aware_rebuild_keeps_sticky_disclosure_choices` | `crates/tui/src/session_ui/reset_fold_tests.rs` |
| P1-1 内联远程回放保留折叠 | `remote_reset_still_replays_synchronously`（扩展断言） | `crates/tui/src/app_loop_tests/transcript_reset_echo_tests.rs` |
| P1-2 显式模型经 New / resume / fork 保留 | `explicit_model_survives_new_resume_and_fork_without_losing_generation_overlays` | `crates/tui/src/app_task/resume_new.rs` |
| P1-2 legacy 行 → New 任务按模式感知继承 | `fresh_task_inheriting_from_a_legacy_row_becomes_mode_aware` | `crates/session/tests/mode_model_persistence.rs` |
| P1-3 被拒 / 武装的清空命令不落 skill，普通 skill 提示仍落 | `refused_clear_context_does_not_activate_or_persist_skill`、`armed_clear_context_defers_skill_to_fire_time`、`plain_skill_prompt_still_activates_and_persists` | `crates/tui/src/app_submit_tests/clear_gate_skill.rs` |
| P1-4 外部写租约下各写入排队而非报锁 | `create_session_queues_past_external_write_lease`、`token_create_queues_past_external_write_lease`、`schedule_upsert_queues_past_external_write_lease`、`delete_session_queues_past_external_write_lease`、`delete_input_queues_past_external_write_lease` | `crates/store/tests/write_lock_contention.rs` |
| P1-5 首轮新输入前 repairs 落地：stuck 任务被 abandon | `first_turn_with_new_input_before_deferred_cancel_lands_abandons_stuck_task` | `crates/session/tests/resume_deferred_first_turn.rs` |
| P1-5 首轮无新输入：stuck 任务被回放 | `first_turn_without_new_input_before_deferred_cancel_lands_replays_stuck_task` | 同上 |
| P1-5 未标记 stuck 的 Running 任务留给活跃子进程 | `running_task_not_marked_stuck_is_left_for_its_live_child` | 同上 |
| P2 数据目录为挂载点时拒绝（deploy / rollback / 每个目录） | `test_deploy_refuses_data_dir_on_a_mount_point_before_any_mutation`、`test_deploy_checks_every_data_dir_against_mount_points`、`test_rollback_refuses_data_dir_that_became_a_mount_point` | `scripts/platform/release/test_deploy_local_guards.py` |
| P2 瞬态单元 + `--data-dir` 拒绝（deploy / dry-run / no-restart 跳过 / 无 data-dir 放行 / rollback） | `test_deploy_with_data_dir_refuses_transient_unit_before_any_mutation`、`test_deploy_with_data_dir_dry_run_reports_the_transient_refusal`、`test_deploy_with_data_dir_and_no_restart_skips_the_transient_check`、`test_deploy_without_data_dir_still_restarts_a_transient_unit`、`test_rollback_with_data_snapshot_refuses_transient_unit_before_any_mutation` | 同上 |
| P2 dry-run 摘要说 planned 不说 ok | `test_dry_run_summary_says_probes_planned_not_ok` | 同上 |
| P2 deploy-local 入口拆分后既有行为不变 | `test_deploy_local.py` 全部 16 例（stub 增加 `show` / `mountpoint`，调用序列断言 `show → stop → start → is-active`） | `scripts/platform/release/test_deploy_local.py` |
| P2 libtest stderr 块与 stdout 同样归集 | `test_libtest_stderr_block_is_collected_like_stdout` | `scripts/ci/test_brain.py` |
| P2 annotation 的 `\r` 由 splitlines 消费 | `test_annotation_consumes_carriage_returns_with_splitlines` | 同上 |
| P3 拆分后清空守卫 / composer 渲染行为不变 | 既有 `app_loop_dispatch_cmd_tests/act_clear*.rs` 13 例、`render_tests/{composer,cursor,status_ctx,status_bar}.rs` 既有用例（见定向回归） | `crates/tui/src/app_loop_dispatch_cmd_tests/`、`crates/tui/src/render_tests/` |

## 回归证据

- 旧代码失败验证：P0、P1-3、P1-4、P1-5 两例、P2 守卫 9 例中 7 例、brain.py stderr 用例——均先把
  旧实现放回去运行确认失败再修复；P1-1 以变异验证（`carry_view_state` 改成不复制 → 对应 5 例全部
  失败），P1-2 以变异验证（`inherit_model_overrides` 还原为 `overrides.cloned()` → session 用例失败；
  `app_task.rs` 还原仅 Resume/Fork 的显式模型条件 → TUI 用例失败）；变异均已还原并复跑通过。
- TUI：`cargo test -p opencoder-tui --lib -- carry_view_state sticky_disclosure reset_fold
  transcript_reset clear_gate app_task act_clear confirm_tick handle_confirm_key fire_clear_confirm
  subtask_append render_composer status_chip switch_gate copy_mode` → 102 passed / 0 failed；
  `cargo test -p opencoder-tui --lib -- guard clear_context manual_confirm shift_tab esc_cancel retyped
  enter_with_typed backtab composer place_cursor status_bar editor` → 224 passed / 0 failed。
- Session：`cargo test -p opencoder-session --test resume_deferred_first_turn --test mode_model_persistence
  --test resume_replay --test resume_deferred_repairs` → 3 + 16 + 8 + 3 passed / 0 failed。
- Store：`cargo test -p opencoder-store --test write_lock_contention` → 5 passed / 0 failed。
- SPA：`npx vitest run src/ontology/pages/graph`（`crates/web/spa`）→ 7 files 全部通过，其中
  `useGraphObservation.test.tsx` 14 passed。
- SPA 构建：`npm run build`（`crates/web/spa`）→ 成功，`dist/static/app.js` 刷新（仅此一文件有差异）。
- 脚本：`python3 -m pytest -q scripts/platform/release/test_deploy_local.py
  scripts/platform/release/test_deploy_local_guards.py` → 25 passed；`test_rollback_drill.py` → 5 passed；
  `python3 -m pytest -q scripts/ci/test_brain.py`（在 `scripts/ci` 下运行）→ 13 passed；
  `shellcheck -x deploy-local.sh deploy-local.lib/*.sh` 无告警。
- 构建：`cargo build -p opencoder-tui --all-targets` → 成功、零警告。
- Clippy：`cargo clippy -p opencoder-tui -p opencoder-session -p opencoder-store -p opencoder-database
  --all-targets` → 零警告；`cargo fmt -p <同四 crate> -- --check` 无差异。
- 测试范围：本次修改及其直接影响链路；未运行全量 Rust / SPA 测试与浏览器验收。

## 保留事项

- `crates/web/spa/dist/static/app.js`：并行 SPA 改动（26130483e）提交后，在工作树执行 `npm run build`
  （`scripts/build-spa.sh` 的 vite build 步骤，跳过 `npm ci`）→ 32 s 成功，仅 `app.js` 一行有差异
  （`index.html` / `app.css` 与 HEAD 一致），产物已含 `offset += page.items.length`；未重建 Web crate。
- `tui/src/app.rs` 的 `run_app` 单函数拆分（见 P3）另开一次改动。
- `turso` 仍钉在 `=0.9.0-pre.2`；注释改述为「当时观测」而非版本断言，升级未验证，本次不动。

## Impact Surface

- Ontology Web 图谱：短页之后不再漏实体（多出若干此前拉不到的请求页）。
- TUI：重建视图保留 `> subagents` / 实时区折叠态；`/task New` 继承显式模型；被拒的清空命令不再落
  skill；resume 首轮不再跳过已判定卡死的任务。无新按键 / 命令。
- Store：三处写入在锁竞争下改为有界排队（最多 `RETRY_BUDGET`），不再立即失败。
- 脚本：`deploy-local.sh --data-dir` 新增两类拒绝（挂载点 die 3、瞬态单元 die 4）；dry-run 文案变化；
  行为对不带 `--data-dir` 的路径不变。
- 未改 API / CLI / 依赖 / Ontology 目录。
