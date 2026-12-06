# 模型槽位污染取证日志 + 回写/落槽/legacy 钉值去污染

一句话：「所有 mode 都变基础模型（如 glm-5.4）」不是单点 bug：Act 模型有两套来源（config
`modes.*` 与会话行 `model_overrides_json`），多条路径把其中一套折叠进「基础模型」或把 Act
槽位写错，且 queued 输入在下一次 drain/resume/轮次边界重新推导模型时才暴露。本次落地
Phase 0 取证日志（含 TUI 两条显式模型入口）与无契约冲突的 Phase 1 修复；现场环境为
**TUI**，web 专属路径（M1/M2/M3）一并修复但不改变 idle `/model` 不写 mode 槽的既有契约。

## Phase 0 · 取证（不改行为）

- `session/model.rs::sync_request_model`：每个 LLM 请求前 `tracing::info!` 固定一次模型推导
  输入——`session_id/agent/mode/base_model/act_model/plan_model/overrides_json/
  resolved_model/session_created`，一次日志即可区分命中的是 config 折叠、行元数据还是运行时
  覆盖（TUI/web/DAG 全链路生效）。
- `session/model.rs::apply_explicit_model`：清空会话 per-mode 槽位时 `tracing::warn!`。放在
  共用核心而非某个包装器，TUI 两条入口都恰好覆盖一次：启动 resume 走
  `apply_explicit_model_deferred`（`app_bootstrap.rs`），`/task` 切换走
  `apply_explicit_model_and_persist`（`app_task.rs::switch_session`）。
- `session/model.rs::update_mode_model`：legacy 行（NULL 元数据）首次转换时 `tracing::warn!`
  记录钉值来源（`row`/`memory`）与内存基值。
- 待用户环境确认的事实：进程是否带 `--model`/`OPENCODER_MODEL`；出错会话行的
  `model_overrides_json` 与 `sessions.model` 值。上面对应日志可直接作答。

## Phase 1 · 无契约冲突的修复

- **1.4 legacy 转换钉值去污染**：`update_mode_model` 把未选 mode 钉到该行**持久的**
  `sessions.model`（`legacy_row_base_model` 读库，lazy/读失败回退内存基值），而不是可能被
  显式进程模型改过的内存 `config.model`——一次 Act/Plan pick 不再把运行期覆盖物固化进
  其他 mode 的会话槽位。既有契约不变：`selecting_shared_on_legacy_row_pins_other_primary_modes`
  与 `legacy_rows_keep_the_single_model_until_explicitly_converted` 原样通过（resume 后内存
  基值 == 行值，常规路径行为不变）。TUI `display_overrides` 注释同步（显示层只有运行期基值，
  语义差异仅在显式覆盖活跃时出现）。
- **1.2 drain 回写按 mode**：web drain 结束只把 **Shared** pick 镜像回
  `handle.overrides.model`；此前任意 mode 的 `ModelOverrideApplied` 都会回写，下一次 drain
  把 mode 模型塞进基础 `config.model`。
- **1.1 运行中 pick 落对槽**：`SessionHandle.active_agent`（drain 在 resume 后写入
  `session.agent.name`，teardown 清空）；`post_model` running 分支改用它（回退 store meta）
  推导 mode，不再信「永不清空」的残留 `overrides.agent`。
- **1.3 DAG Agent 容器不再注入 `OPENCODER_MODEL`**：`OPENCODER_STEP_CONFIG` 快照已带解析后
  的 model/modes，env 模型只会让容器内任何 `Config::load` 的子进程把 modes 折叠到裸基础
  模型。env 组装抽成 `append_agent_session_env` 供契约测试。

## 压缩链路专项调查（用户线索：压缩后 Act 从 glm-5.3-flash 变 glm-5.4）

静态结论：**压缩核心链路对模型状态零写入**，压缩本身不是污染源。逐点核实：

- `compaction::compact/compact_inner`：只重写 `session.messages` + 状态事件；
  summarize 请求走 `ChatRequest{model: small_model.unwrap_or(config.model)}` 直连
  `session.client`，不改会话模型状态（small_model 未配时 summary 用基础模型，只解释
  summary 调用的模型，不影响后续 act 请求）。
- `SessionState::after_compaction`：只动 summary/summary_seq/handoff/persisted_count/
  last_usage。
- `persist_summary` 的 `SessionPatch`：只写 `summary/summary_seq/summary_images/
  updated_at/clear_handoff`，store 层不触碰 `model`/`model_overrides_json` 列。
- `runner/compact_step.rs`（自动压缩 + 硬限制门）：除 `guards.clear()` 与事件外无副作用；
  TUI `UiCmd::Compact`（worker.rs drain command）同样只发 TranscriptReset/Compaction/Done。
- web `DrainCmd::Compact` 与 `DrainCmd::ReloadConfig`（plain `apply_config_reload`）均不清
  槽位。

压缩可见的「Act 变基础模型」只能来自压缩边界之外的既有向量，按触发面枚举：

1. **M6 显式进程模型**（`--model`/`OPENCODER_MODEL`）：每次启动 resume 与 `/task` 切换
   `apply_explicit_model*` 清空 Act/Plan 槽位并落库 → 长会话重启 resume 后压缩很快触发，
   时间上与压缩强相关（Phase 2.2 待拍板）。
2. **`/env` reload**（`UiCmd::ReloadEnv` → `apply_env_reload`）：清空 Act/Plan 槽位并落库
   是文档化行为（切 Env 语义）；空闲门控，紧邻压缩使用时易误归因。
3. **legacy NULL 行 + config overlay**：resume 读到 NULL 元数据时 `effective_config_for`
   的 `(Act|Plan, None) => config.clone()` 分支**跳过 `modes.act.model` overlay**，Act 直接
   落行基值（契约注释声明为有意行为；Phase 2.3 待拍板）。
4. **turn 边界 reconcile 时序**：中 turn `/model`/`/config` Save 排队的 ack-free
   `ReloadConfig{Full}` 在压缩 Done 后立刻被 worker 处理；已核实该路径不清槽位、
   `candidate.model == base` 时无 Shared 写入，但它是压缩后紧邻的状态变更点。
   取证日志 `request model derivation`（base/act/plan/overrides_json/resolved_model）一次
   压缩复现即可在 1–4 之间定谳。

钉子测试（压死 in-session 干净性，破窗即回归）：

| 功能 | 测试 | 文件 |
|---|---|---|
| 压缩保 Act 槽位 + config overlay + 行元数据 | `compaction_preserves_act_slot_config_overlay_and_row_metadata` | `crates/session/tests/compaction_and_model.rs` |
| 压缩 → 边界 Full reload 保 Act 槽位 | `compact_then_queued_full_reload_keeps_act_slot` | `crates/tui/src/worker/tests_compact_done.rs` |

## Phase 2 · 待用户决策（未动）

- 2.1 空闲 `/model` 写 mode 槽（修「改回无效」的根治项）；2.2 显式模型不再落库清空会话槽位
  （**TUI 现场 M6 的根治项**——现有 `--model`/`OPENCODER_MODEL` 下每次启动 resume 与 `/task`
  切换都会持久化清空 Act/Plan 选择）；2.3 legacy NULL 行读取/迁移策略。三者均有契约测试钉死，
  需明确放行后再改。

## 功能 → 测试映射

| 功能 | 测试 | 文件 |
|---|---|---|
| 运行中 pick 按 drain 实际 agent 落槽 | `running_pick_uses_drain_agent_not_stale_override` | `crates/web/tests/model_switch_running_queue.rs` |
| drain 回写仅 Shared | `plan_pick_does_not_rewrite_shared_override`；既有 `pick_while_draining_returns_queued_and_applies_before_next_request`、`pick_queued_after_last_boundary_applies_on_next_drain` 断言由「任意 mode 回写」改为「Act pick 不回写」 | 同上 |
| legacy 转换钉行值非运行期覆盖 | `legacy_conversion_pins_row_model_not_runtime_override` | `crates/session/tests/mode_model_persistence/shared.rs` |
| Agent 容器 env 无进程模型 | `agent_step_env_carries_no_process_model` | `crates/dag-runtime/src/exec/agent.rs`（tests 模块） |
| 请求模型推导取证日志 | 既有契约回归（行为不变） | `crates/session/tests/mode_model_requests.rs` 等 |

## 定向回归记录

- `cargo test -p opencoder-session --test mode_model_requests --test mode_model_persistence`
  → 5 + 17 passed（含新 legacy 钉值用例与全部既有契约）。
- `cargo test -p opencoder-web --test model_switch_running_queue
  --test agent_model_toctou --test session_model_metadata` → 7 + 2 + 2 passed。
- `cargo test -p opencoder-dag-runtime --lib agent_step` → 2 passed。
- 规则 04 沙箱验收：rootfs 镜像经 `scripts/prepare-dag-rootfs.sh target/debug/dag-rootfs`
  重建后，`cargo test -p opencoder-dag-runtime --test run_loop single_agent_step` → 1
  passed（runc 1.1.12 真实沙箱内完成 agent step 全流程）。
- `cargo test -p opencoder-tui --lib model_session` → 8 passed；
  `cargo test -p opencoder-tui --lib model_override` → 7 passed（TUI 显式模型/legacy 显示链路）。
- 压缩专项：`cargo test -p opencoder-session --test compaction_and_model` → 11 passed；
  `cargo test -p opencoder-tui --lib tests_compact_done` → 4 passed；两 crate clippy
  `--all-targets` 复跑零告警。
- `cargo clippy -p opencoder-session -p opencoder-web -p opencoder-dag-runtime
  -p opencoder-tui --all-targets` → 零告警。
- 测试范围：本次改动及其直接影响链路；未运行全量 workspace 测试。
- 行数预算：`session/model.rs` 477、`web/tests/model_switch_running_queue.rs` 431，
  均在迭代 ≤800 限内；无新增超限文件。

## Related Docs

- `agents/foundation/store/index.md`（`model_overrides_json` NULL=legacy、`{}`=mode-aware 语义）
- `rules/04-dag-execution-contract.md`（Agent 步骤快照与 env 约定）
