# 模式切换即时换牌：全新会话 `/plan`（Shift+Tab）agent chip <0.5s 翻转

一句话：全新（无落库行）会话内发起裸 agent 切换（TUI Shift+Tab → `/plan`，或文本 `/plan` `/act`
`/agent <name>`）时，UI chip 翻转不再被 token 估算与 runner 侧 IO 拖住——四层配合：(1) TUI 先行折叠
agent、token 估算移入后台（下一个动画 tick 回填）；(2) runner 把 `AgentSwitch` 事件挪到持久化与
harness 准备之前，且全新会话跳过落库（惰性行创建已随 meta 携带 agent）；(3) 裸切换跳过全量工具
registry 构建（内含逐个 MCP 冷启动连接）；(4) MCP 池第二阶段并发连接、harness 物料化移到阻塞线程池。
复合输入（命令+尾文）、清空上下文折叠、运行中拒绝等既有门禁行为不变。

## 背景与决策

- 用户决策：模式切换是纯内存状态翻转，全新会话上却要付出 <0.5s 远超的等待：串行链是
  「同步 token 估算（读 instructions + skill 目录 + 工具 schema）→ 写 session 行 → harness 准备
  （FS 物料化）→ 全量 registry（MCP 池对每个启用 server 串行 init，超时可达 30s/10s）→ UI 才换牌」。
  要求换牌 <0.5s，其余工作异步或不做。
- 分层归属：UI 侧先换牌（乐观更新）是 TUI 职责；估算移后台是 TUI 内部调度；事件先于持久化、全新
  会话免落库、裸切换免 registry、MCP 并发、物料化进阻塞池均为 runner 侧职责。两侧改动互不依赖，
  任一侧单独落地都已改善延迟。
- 全新会话免落库不丢信息：`session_meta()` 在惰性建行时已携带 `agent`，行内 agent 列由 meta 写入，
  `persist_agent` 的先行 UPDATE 对未建行会话是零行写入，跳过无副作用。
- gen-mismatch TurnDone 不触碰 chip 已由既有测试覆盖，本步不加新测试。

## 行为与实现

- TUI 乐观换牌（`crates/tui/src/app_loop_actions.rs` `dispatch_mode_switch` Run 臂）：
  `chat.fold_agent_switch(name)` 先行 → `sys_tokens_bg::request` 发起后台估算，命中热缓存时 `peek`
  即刻回填 `sys_tokens` → mode flash → `start_turn`。`sys_tokens_for` 同步估算不再位于该路径。
- 后台估算模块（新 `crates/tui/src/sys_tokens_bg.rs`）：名字键控 pending 槽（最新请求胜出，槽深
  上限 16）；`poll()` 由动画 ticker 驱动（`crates/tui/src/app.rs`），取最新就绪值回填并清掉更旧
  残留；同名并发请求幂等（值相同）。清空上下文触发路径 `fire_clear_confirm`
  （`crates/tui/src/app_loop_confirm.rs`）与 skill 镜像刷新（`crates/tui/src/app_helpers.rs`
  `refresh_skill_mirrors`，改返回 `Option<EstimateCell>`）走同一契约。
- runner 事件序（`crates/session/src/control_cmd.rs`）：`on_event(AgentSwitch)` 提前到
  `persist_agent` / `harness::prepare` 之前——UI 事件不再被持久化与 IO 阻塞；`persist_agent` 在
  `!session.session_created` 时直接返回 `Ok(())`。
- 裸切换免 registry（`crates/session/src/runner/entry/mod.rs` 新 `entry_registry`）：入口判定
  `split_control_prefix` 为 `(SwitchAgent, None)`（裸命令、无尾文）时返回空 registry；复合输入、
  ClearContext（保留种子路径落到需要工具的 LLM 轮）仍取全量 registry。
- MCP 池并发连接（`crates/session/src/mcp/pool.rs`）：第二阶段逐 server 串行连接改为
  `join_all` 并发（超时上限不变：init 30s / list 10s），单 server 冷启动不再放大总等待。
- harness 物料化出 UI/事件线程（`crates/session/src/harness/resources.rs` + `harness/mod.rs`）：
  `prepare` 改 async，FS 重活 `materialize(MaterializePlan)` 移到 `spawn_blocking`（一层递归 boxed）。
- Flash 生命周期（`MODE_FLASH_TICKS`）与 `await_final_flush` 本步不动。

## Impact Surface

- runner 控制命令、Web API、SPA、CLI 同享 (2)(3)(4) 层收益；TUI 侧 (1) 仅影响 TUI。
- 裸切换的空 registry 依赖既有事实：`run_with_registry_scoped` 在消费点短路裸切换、不触碰工具表；
  若未来裸切换需要工具，必须先收回该跳过（对应测试会失败）。
- 无 Ontology 变更：未新增 / 修改公共能力、CLI、API 入口或依赖。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| Run 臂换牌先于估算落地：请求入槽、估算不阻塞 dispatch、ticker 回填 | `mode_switch_request_defers_the_token_estimate` | `crates/tui/src/app_loop_tests/switch_gate_tests.rs` |
| 空闲裸切换 chip 翻转 + 控制命令 turn 启动（chip 断言更新） | `mode_switch_from_idle_submits_control_prompt` | 同上 |
| 活跃 subagent 下父空闲边界的换牌 chip 断言更新 | `mode_switch_with_live_subagent_runs_at_parent_idle_boundary` | 同上 |
| 运行中拒绝 + busy flash（行为不变，回归） | `mode_switch_while_running_refuses_with_busy_flash` | 同上 |
| 目标名映射（回归） | `mode_switch_target_maps_primary_agent_names` | 同上 |
| 后台估算契约：与同步估算等值 / 携带 skill 正文 / 空槽 poll 为 None / 最新就绪值一次落地 / 新请求取代 pending / `poll_named` 只服务自身目标 / 同名替换 | `request_matches_synchronous_estimator` 等 7 例 | `crates/tui/src/sys_tokens_bg_tests.rs` |
| skill 镜像刷新延迟估算并返回 cell（改 `#[tokio::test]`，cell 等待；`apply_skill_tokens_*` 6 例为未改动的同步 skill 路径回归） | `refresh_skill_mirrors_syncs_name_body_and_tokens_from_handle` / `refresh_skill_mirrors_derives_plan_flag_only_on_body_change` | `crates/tui/src/app_helpers_tests/skill_apply.rs` |
| `AgentSwitch` 事件先于持久化（spy store 断言事件序） | `agent_switch_event_precedes_persistence` | `crates/session/tests/no_session_row_side_effects.rs` |
| 全新会话裸切换零行写入（spy store `updates` 计数） | `fresh_session_switch_writes_nothing` | 同上 |
| 控制命令路径全新会话切换不落库 | `fresh_session_switch_materializes_no_row` | `crates/session/tests/control_cmd.rs` |
| 裸 `/plan` 不等 MCP 冷启动连接（30s 假 server，<5s 完成）；复合输入仍等工具（>3s） | `bare_plan_switch_does_not_wait_for_mcp_connect` / `compound_plan_switch_still_waits_for_tools` | `crates/session/tests/bare_switch_skips_mcp_connect.rs` |
| gen-mismatch TurnDone 不动 chip（既有，回归） | `stale_turn_done_tests` 各例 | `crates/tui/src/app_loop_tests/stale_turn_done_tests.rs` |
| 槽共享测试互斥：触发/等待共享槽的测试全部持 `test_slot_guard()`（含 `act_clear.rs::fire_armed` 辅助的清空触发路径），防同名替换/整槽清空饿死 waiter 或污染槽形状断言 | switch_gate 4 例 + `sys_tokens_bg::tests` 7 例 + `refresh_skill_mirrors` 2 例 + act_clear 全部经 `fire_armed` 的用例（守卫为测试装置，非新用例） | `switch_gate_tests.rs` / `sys_tokens_bg_tests.rs` / `skill_apply.rs` / `app_loop_dispatch_cmd_tests/act_clear.rs` |

回归证据：临时移除 `entry_registry` 的裸切换短路 → `bare_plan_switch_does_not_wait_for_mcp_connect`
失败（5.06s 超限 panic），恢复后 2/2 通过——证明测试钉住该跳过。

- 定向回归：
  `cargo test -p opencoder-session --test control_cmd --test no_session_row_side_effects --test agent_switch_roundtrip --test mcp_integration --test agent_switch_file --test agent_skill_pools`
  → 10/8/2/7/6/2 passed, 0 failed；`cargo test -p opencoder-session --test bare_switch_skips_mcp_connect`
  → 2 passed / 0 failed；`cargo test -p opencoder-tui --lib -- switch_gate_tests sys_tokens_bg::tests refresh_skill_mirrors`
  → 14 passed / 0 failed；`cargo test -p opencoder-tui --lib -- act_clear sys_tokens_bg::tests`
  → 20 passed / 0 failed；补齐共享槽互斥守卫后 `cargo test -p opencoder-tui --lib`（全 lib
  并行一次，验证守卫）→ 2034 passed / 0 failed。
- Clippy：`cargo clippy -p opencoder-session -p opencoder-tui` → 零警告；
  `cargo build -p opencoder-session -p opencoder-tui` 通过。
- 测试范围：本次修改及其直接影响的链路（TUI 换牌/清空/估算槽、session 控制命令/落库/MCP 池/
  harness 物料化）；未运行全量 workspace 测试（仅 `cargo check --workspace` 编译核验依赖方）。
- 新文件行数均在 400 行限内（`sys_tokens_bg.rs` 115、`sys_tokens_bg_tests.rs` 165、
  `bare_switch_skips_mcp_connect.rs` 134）。

## Related Docs

- [2026-09-01 act-shift-tab-mode-aware-switch.md](../2026-09-01/act-shift-tab-mode-aware-switch.md)（模式感知换牌，本步保留其门禁）
- [2026-11-29 tui-clear-context-plan-idle-gate.md](../2026-11-29/tui-clear-context-plan-idle-gate.md)（清空折叠门禁，触发路径同用后台估算契约）
- [2026-11-30 doom-loop-30-connect-retry-15.md](../2026-11-30/doom-loop-30-connect-retry-15.md)（MCP 连接重试参数，本步未改超时）
- [rules/04-dag-execution-contract.md](../../../rules/04-dag-execution-contract.md)、
  [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
