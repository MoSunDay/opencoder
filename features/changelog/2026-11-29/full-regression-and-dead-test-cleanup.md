# 全量回归：Rust 工作区 6768 / 6768 通过，清理 2 处无意义的测试文件

一句话：按用户要求对 `f47c7e59e` 做了一次全量回归——Rust 工作区基线 6438 通过 / 333 失败，
其中 319 个是环境因素（文件描述符上限、DAG 原生镜像与服务端二进制未就绪），14 个是确定性失败；
逐一定位根因并修复（1 处产品缺陷：标题回填让 Web 端跳过了模型标题轮；其余为过期夹具 / 过期断言 /
主机环境），最终 `cargo test --workspace --no-fail-fast --locked` 554 个结果行 6768 通过 / 0 失败 /
7 ignored（均有文档化理由）。同时删除 2 处从未参与编译或完全重复的测试文件（共 22 个用例，
均无独立覆盖），没有删除任何有效断言。

## 背景与范围

- 用户指令：「全量回归测试，清理没意义的测试 case，有用的 case 必须 100% 通过」。本轮因此显式运行
  全量（规则 02 的默认「改到哪里测哪里」在此由用户决策放开）。
- 全部工作在隔离 worktree（`git worktree`，detached 于 `f47c7e59e`）与私有 `CARGO_TARGET_DIR` 中完成，
  避免与主检出上另一会话的未提交改动互相干扰；最终改动按路径复制回主检出提交。
- 基线：`cargo test --workspace --no-fail-fast --locked` → 554 个结果行，6438 通过 / 333 失败
  （54 个失败二进制）。对 54 个二进制备齐环境后复跑：1089 通过 / 14 失败；再把其中 8 个未定位的目标
  单独隔离复跑，14 个全部稳定复现（排除负载抖动）。

## 环境因素（319 个失败，非代码缺陷）

| 现象 | 根因 | 处理 |
|------|------|------|
| ~175 个 `Too many open files` | 主机 shell `ulimit -n` = 1024 | 测试前置 `ulimit -n 65536` |
| 91 个 `stale native test image` / runner 缺失 | `DAG_TEST_ROOTFS` 镜像需用 `scripts/prepare-dag-rootfs.sh` 从当前源码树构建；夹具比对 runner `--build-info` 与测试二进制的完整 `build_info()`，`git_dirty` 不同也会判为过期 | 先构建镜像再跑；注意：**源码树一旦变脏（或提交后 hash 变化），`core` 的 build script 会重新捕获 `git_dirty` / `git_commit`，镜像必须随之重建** |
| 53 个 server / agent 二进制缺失或 `--build-info` 不匹配 | `tests/support/mod.rs::sibling_bin` 校验同目录工作区二进制的 `--build-info` | 源码改动后 `cargo build --workspace --bins --locked` 再跑 |

主机特有问题（记录，不在仓库内修）：

- 默认 `python3`（`/usr/local/bin`，3.13.3）没有 `_sqlite3` 模块，`catalog_maintenance` 的旧库迁移
  用例依赖 `python3` 建库；改用 `PATH=/usr/bin:$PATH`（3.10.12，带 `_sqlite3`）。
- `/tmp` 与 `/root` 位于不同 ZFS 数据集，`cp -al` 跨设备报 `EXDEV`（见下表 `dag_image_recovery`）。
- 主机 `~/.opencoder/config.json` 配置了 `model` 与 `modes.act.model`（`glm-5.2/glm-5.4`）。`Config::load`
  会把全局配置合入夹具，项目级 `model` 不能覆盖全局 `modes.*`，导致 3 个夹具把请求发往主机模型
  （`web_title` 断言到错误 model、`executor_team_dag_brain` 步骤报 `unknown model provider`）。
  修法是夹具用 `opencoder_core::scoped_config_home(<空目录>)` 钉住配置发现范围（线程局部，
  guard 存活于测试期间）。产品行为（全局配置参与合并）不变。

## 14 个确定性失败的根因与处理

| 功能 | 测试名 | 文件 | 根因 → 处理 |
|------|--------|------|-------------|
| 模型标题轮不被标题回填短路 | `successful_drain_persists_generated_title` | `crates/web/tests/web_title.rs` | **产品缺陷**：`99c64fdb`（11-28）让启动时创建的空行在首条用户消息落库时回填 `title`，`maybe_generate_title` 的 `has_title` 守卫随之把该行视为「已有标题」，Web / Worker 的 LLM 标题轮被跳过 → `SessionState` 新增私有 `title_backfilled`（`backfill_title` 成功后置位，`new()` / `resume` 初始化为 false）与 `title_backfilled()` 访问器；`has_title` 把回填标题视作未命名。CLI `generate_title` 本就覆盖回填值，行为一致 |
| 同上（Worker drain） | `drain_cancels_a_hanging_title_request_without_a_seeded_title` | `crates/worker/tests/drain_health/main.rs` | 同上，标题请求此前根本不会发起（`title request must start and remain pending: Elapsed`） |
| 同上（回归防护） | `resume_after_completed_first_turn_does_not_call_the_model_again`、`recovery_admits_once_from_every_pre_execution_fault_point` | `crates/worker/tests/initial_input_recovery.rs` | 该夹具以 `title == prompt` 播种；一次「比较 title 与首条用户文本」的尝试修法会误判它而失败并已回退，标志位修法下两例保持通过 |
| Web 标题夹具隔离 | `successful_drain_persists_generated_title`、`existing_title_skips_generation` | `crates/web/tests/web_title.rs` | `app()` 钉住 `scoped_config_home(workdir/home)`（存于 `Ctx::_config_home`），主机 `modes.act.model` 不再泄漏到 `reqs[0].model` |
| SSE 重放窗口 | `seen_fingerprints_expire_at_first_forwarded_done` | `crates/web/tests/sse_fingerprint_ttl.rs` | `d86663c5` 起重放走 `sse_replay::bounded_replay` → `events_tail`；夹具只在 `events_after` 里播种，默认 `events_tail` 返回空窗口 → 播种钩子改到 `events_tail` 覆写，文档同步 |
| SSE 重放去重（原为空洞通过） | `overlap_window_event_is_deduped_once` | `crates/web/tests/sse_overlap_dedup.rs` | 同上；此前重放窗口为空，去重断言「恰好一次」在没有重放的情况下也成立（空洞通过）。改到 `events_tail` 后窗口非空，断言真正覆盖「持久化 + 广播只投递一次」。`bugfix_contracts.rs::events_subscribe_first_no_loss_no_dup` 复核：使用真实内存 TursoStore，`events_tail` 生效，非空洞 |
| Brain DAG 执行器夹具隔离 | `dag_executor_runs_inline_spec_and_writes_artifacts` 等 5 例 | `crates/project/tests/executor_team_dag_brain.rs` | `harness_on` 钉住 `scoped_config_home(dir/home)`（存于 `Harness::_config_home`）；失败断言补打 `output_md` / `output_ref` / `session_id` |
| Brain v4 表与 schema 版本 | `brain_v4_tables_do_not_increment_current_schema_version` | `crates/store/tests/brain_layered_v4.rs` | v42（`717253091`）加了表但漏了把用例里的版本号从 41 升到 42（`SCHEMA_VERSION = 42` 在 `turso_store/bootstrap/schema/parts/part_1.rs`）→ 用例改为 42；产品未改 |
| 旧库迁移回归 | `v31_migration_restarts_and_restores_old_project_writes_without_auth_changes`、`legacy_v32_catalog_migrates_and_restores_old_writes_without_auth_changes` | `crates/store/tests/catalog_maintenance.rs` | 主机 python 缺 `_sqlite3`（见上）→ 仅环境处理，代码未改 |
| 节点注册删除的鉴权 | `node_registration_delete_requires_admin_identity` | `crates/control/tests/node_registration.rs` | 用例用 `Arc::get_mut` 替换 hub，但 `98d9dc027` 起后台 reconcile 循环持有 `Weak<AppState>`，`get_mut` 返回 `None` 直接 panic；且 401 / 403 来自鉴权层、根本到不了 handler → 去掉替换与 `Arc` 导入，断言不变 |
| 服务端本地定义夹具 | `dag_definitions_crud_roundtrip` | `crates/ctl/tests/server_local_defs.rs` | `Server::new` 把 `agents_dir` 指向不存在的目录，`catalog_guard/references.rs` 对缺失根目录 fail-closed → 夹具先创建该目录 |
| DAG 镜像恢复夹具 | `retained_dag_uses_explicit_image_upgrade_without_replaying_completed_steps` | `crates/worker/tests/dag_image_recovery.rs` | `copy_image` 只用 `cp -al`，跨数据集 `EXDEV` → 失败时清理目标后回退 `cp -a`，两条错误都进断言信息 |
| 运维面配置夹具 | `execution_profile_discovery_is_read_only_and_does_not_expose_settings`（并修好 `operator_initialization_recovery` 的预检） | `crates/worker/tests/support/mod.rs` | `disable_operator_identity` 预发布 `operator-config/config.json`，而 `bootstrap` 只以「`config.json` 缺失」判断未发布，`Config::load_operator` 先合 `config.json` 再合 `opencoder.json`：预发布的裸配置挡住了测试自己的 `work/opencoder.json`（profile / agents_dir / model）→ 覆盖项改写到 `opencoder.json`，bootstrap 仍能冻结真实 live 配置 |
| 运维初始化恢复夹具 | `operator_recovery_completes_each_initialization_stage_and_keeps_server_profile` | `crates/worker/tests/operator_initialization_recovery.rs` | 预检修好后走到 `:128`：seed 1 手写的「`initialize` 之后崩溃」运行时只含 `EXAMPLE` / `HOME`，而 `ae9fc65be`（10-28）起读写层的 launch environment 还包含 `TMPDIR`，`matches_requested_env` 判定不一致 → 夹具改为「请求 envs + `linux_identity::env_pairs(home, ReadWrite)`」，与真实落库状态一致 |
| todos interrupt 端到端 | `interrupt_suspends_the_workflow_a_run_process_is_driving` | `tests/todos_interrupt_e2e.rs` | 用例仍按「写者直接挂起」断言，而实现已改为只读打开 + 持久 intent 握手（见 `2026-11-28/database-multi-writer-wal-and-maintenance-lease.md` 的待决项）→ 用例按现有契约重写：恰好一条 intent、`status == "applied"`、带 `workflow_id` / `reason` / 非空 `request_id`，且 `workflow_interrupted.payload.request_id == intent.request_id`；模块头注释与 `agents/frontend/local/index.md` 同步为握手契约 |
| 双进程节点冒烟 | `smoke_script_two_process_nodes_flow_passes` | `tests/nodes_smoke_proc.rs`、`scripts/smoke_nodes.sh` | `9da01705c`（11-24）把 LLM pre-stream 重试预算提到 10 次（约 8.5 分钟退避），脚本只轮询 ~258 秒 → `execution did not finish`。cargo 包装器用 `tests/support/llm_stub.rs` 起一个应答 `ok` 的本地桩并通过 `OPENCODER_SMOKE_LLM_BASE` 注入节点配置，断言 `llm.request_count() >= 1`；脚本无桩时回退不可达 provider 并把轮询放宽（`POLLS=300`） |

## 删除的测试（清理无效用例，非为让结果通过）

- `crates/session/src/bash_guard_bypass_regression.rs`（326 行、19 例）：自 `2ee2dc36e` 起没有任何
  `mod` 声明引用它，从未进入任何测试目标（删除前后结果行总数不变）。其用例与 shellguard 单元测试
  （`analyzer_control_flow.rs`、`handlers/find.rs`、`handlers/sed.rs`、`analyzer_sandbox_tests.rs`）及
  session 的 `bash_guard_compat_tests{,2}.rs` 重叠；仅它独有的断言（未知命令默认拦截）与 2026-09-20
  已接受的「未知命令默认放行」策略相悖，接入即需重写断言。`2026-10-19/unused-code-and-test-cleanup.md`
  曾保留原样，本轮按用户「清理没意义的测试」指令删除。
- `crates/tui/src/chat_tests/subagent.rs`（121 行、3 例 + 1 辅助函数）：`crates/tui/src/subagent_tests.rs`
  （`chat.rs:771-772` 已接入）的逐字子集，父模块相同、`use super::*` 解析一致 → 删除文件与
  `chat_tests/mod.rs` 的 `mod subagent;`。

静态扫描其余结论（保留不动）：7 处 `#[ignore]` 均带文档化理由（需旧版二进制 / 挂载权限 / 浸泡测试 /
显式性能对比 / 需 Chromium）；76 个「无断言」用例均为 wrapper 或 must-not-panic 契约；
`restore_none_is_noop`、`token_file_is_trimmed_and_empty_file_is_rejected`、`resume_hint_is_copyable_command`
名称相近但断言不同；`crates/store/tests/contracts/*.rs` 经 `crates/store/Cargo.toml` 的 `[[test]]` 接入。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 回填标题不阻止模型标题轮 | `successful_drain_persists_generated_title`、`existing_title_skips_generation` | `crates/web/tests/web_title.rs` |
| 回填标题不阻止 Worker drain 标题轮 | `drain_cancels_a_hanging_title_request_without_a_seeded_title` | `crates/worker/tests/drain_health/main.rs` |
| 首条输入恢复不受标题标志影响 | `resume_after_completed_first_turn_does_not_call_the_model_again`、`recovery_admits_once_from_every_pre_execution_fault_point` | `crates/worker/tests/initial_input_recovery.rs` |
| 会话状态 / 恢复构造 | `opencoder-session --lib` 495 例 | `crates/session/src/**` |
| SSE 有界重放指纹 TTL 与去重 | `seen_fingerprints_expire_at_first_forwarded_done`、`overlap_window_event_is_deduped_once` | `crates/web/tests/sse_fingerprint_ttl.rs`、`crates/web/tests/sse_overlap_dedup.rs` |
| 运维执行面只读发现 / 对话清理 | `execution_profile_discovery_is_read_only_and_does_not_expose_settings`、`dialogs_clear_*` 3 例 | `crates/worker/tests/maintenance_dialogs_clear.rs` |
| 运维初始化各阶段恢复 | `operator_recovery_completes_each_initialization_stage_and_keeps_server_profile`、`read_write_tier_sets_the_tmpdir_pair_and_a_private_tmp` | `crates/worker/tests/operator_initialization_recovery.rs`、`crates/worker/tests/operator_access_tiers.rs` |
| DAG 镜像升级不重放已完成步骤 | `retained_dag_uses_explicit_image_upgrade_without_replaying_completed_steps` | `crates/worker/tests/dag_image_recovery.rs` |
| todos interrupt 持久握手 | `interrupt_suspends_the_workflow_a_run_process_is_driving` | `tests/todos_interrupt_e2e.rs` |
| 双进程节点冒烟（注入 LLM 桩） | `smoke_script_two_process_nodes_flow_passes` | `tests/nodes_smoke_proc.rs`、`scripts/smoke_nodes.sh` |
| Brain v4 表与当前 schema 版本 | `brain_v4_tables_do_not_increment_current_schema_version` | `crates/store/tests/brain_layered_v4.rs` |
| 旧库迁移（v31 / v32） | `v31_migration_restarts_and_restores_old_project_writes_without_auth_changes`、`legacy_v32_catalog_migrates_and_restores_old_writes_without_auth_changes` | `crates/store/tests/catalog_maintenance.rs` |
| 节点注册删除鉴权 | `node_registration_delete_requires_admin_identity` | `crates/control/tests/node_registration.rs` |
| 本地服务端定义 CRUD / 鉴权契约等 | `server_local` 13 例（含 `dag_definitions_crud_roundtrip`） | `crates/ctl/tests/server_local_defs.rs` 及同目标文件 |
| Brain DAG / team 执行器 | `executor_team_dag_brain` 5 例 | `crates/project/tests/executor_team_dag_brain.rs` |
| TUI 子代理渲染（去重后） | `chat::subagent_tests` 11 例 | `crates/tui/src/subagent_tests.rs` |

## 回归证据

- 全量 Rust（隔离 worktree，`CARGO_TARGET_DIR` 私有，`ulimit -n 65536`，`PATH=/usr/bin:$PATH`，
  `DAG_TEST_ROOTFS` 指向本轮重建的镜像，`cargo build --workspace --bins --locked` 已重建）：
  `cargo test --workspace --no-fail-fast --locked` → 554 个结果行，**6768 passed / 0 failed / 7 ignored**，
  退出码 0（编译 8m07s，总耗时约 23.5 分钟）。相对基线 6438 + 333 + 7 = 6778，少 3 例 = 删除的
  `chat_tests/subagent.rs` 三个重复用例。
- 定向复跑（每个修复点）：`opencoder-worker` 5 个目标（`dag_image_recovery` 1、`drain_health` 4、
  `initial_input_recovery` 2、`maintenance_dialogs_clear` 4、`operator_initialization_recovery` 1）、
  `opencoder-store` 2 个目标 15 例、`opencoder-control --test node_registration` 2 例、
  `opencoder-cli --test server_local` 13 例、`opencoder-web` 6 个目标（`web_title` 2、`running_mode_gate`、
  `sse_fingerprint_ttl` 1、`sse_overlap_dedup` 1、`bugfix_contracts`、`store_error_surfacing`）、
  `opencoder-session --lib` 495 例、`todos_interrupt_e2e` 1 例、`nodes_smoke_proc` 1 例（1.92 秒）均通过。
- SPA 全量（用户要求的全量范围）：`cd crates/web/spa && npx vitest run` → 205 个文件、**1413 passed / 0 failed**
  （272.88 秒）。基线为 1410 通过 / 3 失败，3 个过期 DOM 用例已由 `2cb0fd600` 修正，本轮未再改 SPA 代码。
- `cargo clippy --workspace --all-targets --locked -- -D warnings` → 零警告（4m58s）；
  `cargo fmt --all -- --check` 与 `git diff --check` 通过。
- 测试范围说明：Rust 与 SPA 均为全量（用户明确要求）；未做全站 UI 验收，未发布。

## 保留事项与待决

- todos interrupt「只读 + 持久握手」vs「写者直接提交」仍是 `2026-11-28/database-multi-writer-wal-and-maintenance-lease.md`
  记录的待决项；本轮只把端到端用例对齐到现有握手契约，没有替用户做决定。
- plan 模式写拦截把 `sudo rm …`、`setsid rm …`、`stdbuf … rm`、`ionice … rm` 归为 ReadOnly：这是从被删
  旧回归文件中发现的识别缺口（shellguard 现有单元测试同样未覆盖），属产品行为，留给用户决策。
- 2026-10-28 之前已受理、尚在飞的运维执行（harness runtime 没有 `TMPDIR`）在新版本节点上 resume 会被
  `matches_requested_env` 拒绝（`environment is fixed when the session starts`）。本轮只修正了夹具的
  过期状态，没有为该一次性升级边角增加兼容路径。
- 主机 `~/.opencoder/config.json` 的 `modes.*` 会进入任何未钉住 `scoped_config_home` 的 `Config::load`
  夹具；本轮只修了实际失败的 3 个夹具，其余夹具若将来出现同类「unknown model provider」先查这里。
