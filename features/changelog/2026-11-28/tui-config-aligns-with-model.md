# TUI：`/config` 对齐 `/model`——只剩 Act/Plan、任务运行中可打开并保存

一句话：`/config` 与 `/model` 一样只提供 Act/Plan 两个 scope（Shared 不再是菜单选项，顶层生成参数
表单随之删除，只在配置文件维护）；`/config` 在任务运行中可直接打开，Act/Plan 生成参数的 Save
立即写盘、把无 ack 的 `ReloadConfig` 排队给 worker（当前轮次结束时应用）并乐观提交外层显示，
UI 事件循环永不等 worker。承接同日
[tui-model-switch-at-llm-boundary.md](tui-model-switch-at-llm-boundary.md)（`/model` 去 Shared、运行中
经 `ModelSwitchQueue` 切换）。

## 背景与决策

- `/model` 已经去掉 Shared 并支持运行中切换，`/config` 仍是 Shared/Act/Plan 三 scope、且被
  `gate_config_menu` 整体挡在运行中之外。两个入口对同一组 `modes.*` 配置，行为不一致。
- 决策：
  - scope：`ModeMenuKind::Config.modes()` 与 `Model` 一致，只剩 `[Act, Plan]`；`Shared` 请求归一为
    `Act`（`normalize_mode`）。Shared 仍是配置文件中的继承基值，表单里以 `inherit Shared (…)` 展示。
  - 连带删除：原 `/config` 的顶层生成参数 `ConfigForm`（fps / tmux / subagent / 阈值 / base 参数、
    `ConfigPatch`、`ModelMenu::Config` 变体）没有 Act/Plan 语义，不再有入口；这些键继续由配置文件
    维护并在 ReloadConfig 时生效。`/config` 的 slash 描述同步改为"配置 Act / Plan 的生成参数"。
  - 保存路由：`ModeSelection::save_route()` 统一 `ConfigSaveRoute::EnvAware`（与 `/model`、`/cli`、
    `/skill` 一致：有活动 Env 写 Env 文件，无活动 Env 回退 legacy Auto）。原"Shared 配置保存留在
    项目/全局文件"的例外随 Shared scope 一起消失。
  - 运行中：`SlashAction::Model | SlashAction::Config` 在派发层无条件打开，`gate_config_menu` 只
    门控 `/env`（`config_menu_busy_flash` 文案改为 Env 专用）。
  - 运行中 `/config` Save（`ModelMenu::ModeConfig` 表单 → `ModelOutcome::Save`）：
    1. `Config::save_with_route(.., EnvAware)` 立即写盘；
    2. `Config::load` 后用与 worker 相同的 `build_session_client` 预建 client（失败则与空闲路径同样
       标记 `runtime reload failed`，不提交）；
    3. `cmd_tx.try_send(UiCmd::ReloadConfig { scope: Full, ack: None })`——不等待、失败不阻塞；
    4. `commit_saved_config` 乐观提交外层 config / client / 阈值 / context limit / 帧率 / chat 模型
       （与空闲 ack 成功路径共用同一函数，终态一致），再打标记。
    worker 侧 `ack: None` 的 ReloadConfig 失败时转发 `SessionEvent::Error`，不会静默。
  - 仍被运行中拒绝的：`/model` 的 Provider 保存（List 的保存确认 / Provider Form，`ModelOutcome::Save`
    但菜单不是 `ModeConfig`）与 `/env` 的 pending 命令——写盘前拒绝，标记不变。
- 不改 DAG / Brain / Project 模块；worker 侧 `reload_config` 实现未动，只用了既有的 `ack: None` 分支。

## 标记文案

- 运行中保存成功：`[/config] saved → {path} (applies when the current turn ends)`
- 运行中投递失败（通道满 / 关闭）：`[/config] saved → {path}, but reload not queued ({error}); retry when idle; disk changes were saved, live config was not refreshed`
- 空闲保存：`[/config] saved → {path}`（ack 路径，文案不变）
- 运行中 `/env` 派发：`⚠ 任务运行中不可切换配置 Env，请在任务结束后重试`
- 运行中 `/model` Provider 保存：`[/config] busy — change not applied, retry when idle`（不变）

## 实现

- `crates/tui/src/model_menu/mode_select.rs`：`modes()` 两 kind 均 `[Act, Plan]`；`save_route()` →
  `EnvAware`；`enter()` 直接使用已归一的 `selected`。
- `crates/tui/src/model_menu/reasoning.rs`（新建）：`Reasoning` 从已删除的 `config_form.rs` 迁出。
- `crates/tui/src/model_menu/{config_form.rs, tests/config_tests.rs}`：删除；`patch.rs` 删 `ConfigPatch`；
  `state.rs` 删 `ModelMenu::Config` 变体（含 paste / key 分支）；`view.rs` 删顶层表单渲染；
  `mode_config_form.rs` 改用 `super::Reasoning`；`mod.rs` 导出更新。
- `crates/tui/src/app_loop_model.rs`：`save_route` 简化；`config_form` 识别 + 运行中 Save 豁免；
  `Save` arm 分运行中（`try_send` 无 ack + `commit_saved_config`）与空闲（等待 ack）两路；
  `commit_saved_config` / `surface_env_model_override` 抽出共用。
- `crates/tui/src/app_loop_actions.rs`：`Model | Config` 无条件打开，仅 `Env` 走 `gate_config_menu`。
- `crates/tui/src/app_helpers.rs`：`config_menu_busy_flash` 文案与注释改为 `/env` 专用。
- `crates/tui/src/worker.rs`：`ConfigMenuGate` / `ReloadConfig.ack` 注释更新（实现不变）。
- `crates/tui/src/command.rs`：`/config` 的 slash 描述。
- `crates/core/src/ontology/platform.rs`：`platform:tui` 描述同步（Ontology 同步内容）；
  `crates/control/tests/ontology_catalog.rs` 断言更新。
- `agents/frontend/tui/index.md`、`repo-memory.md`：说明同步。

## 测试覆盖

| 功能 | 测试名 | 文件 |
| --- | --- | --- |
| 两个菜单的 scope 都只有 Act/Plan；Shared 归一为 Act | `model_selector_lists_only_act_and_plan`、`model_selector_normalizes_shared_to_act` | `crates/tui/src/model_menu/mode_select.rs` |
| 选择器只渲染 Act/Plan 两行且不含 Shared | `model_scope_renders_only_act_and_plan_with_values` | `crates/tui/src/model_menu/tests/scoped_tests.rs` |
| `/config` Enter 打开 Act 表单（Shared 请求归一），Cancel/Esc 回到 scope 选择 | `config_cancel_and_escape_return_to_scope_selection` | `crates/tui/src/model_menu/tests/scoped_tests.rs` |
| 表单 Esc 取消 | `esc_cancels_any_mode` | `crates/tui/src/model_menu/tests/provider_form_tests.rs` |
| 默认 / none / minimal / 自定义 effort 在 Act 表单里可区分并写回 | `default_none_minimal_and_custom_effort_are_distinct_and_survive_save` | `crates/tui/src/model_menu/tests/responses.rs` |
| Act/Plan 生成参数保存走 Env 文件、项目文件不动 | `act_and_plan_config_use_env_without_touching_project_file` | `crates/tui/src/app_loop_tests/env_model_tests.rs` |
| 活动 Env 下 Act 保存落在 Env 文件 | `act_mode_config_save_with_active_env_writes_env_file` | `crates/tui/src/app_loop_tests/model_outcome_tests.rs` |
| 保存目标：`/model` 与 `/config`（含归一后的 Shared 请求）都走 `ActiveEnv`，不再有项目文件例外 | `save_target_views_follow_model_and_config_scope_routes` | `crates/tui/src/model_menu/tests/env_tests.rs` |
| 保存后 client 构建失败：不投递、不提交外层 | `client_build_failure_does_not_dispatch_or_commit_outer_state`、`endpoint_resolve_failure_does_not_dispatch_or_commit_outer_state` | `crates/tui/src/app_loop_tests/model_outcome_tests.rs` |
| 运行中 `/model`、`/config` 派发打开各自 ModeSelect，无 UiCmd、无 flash | `slash_action_model_and_config_running_open_menus_without_worker_command` | `crates/tui/src/app_loop_slash_action_tests.rs` |
| 运行中 `/env` 仍拒绝并 flash | `slash_action_env_running_refuses_with_busy_flash` | `crates/tui/src/app_loop_slash_action_tests.rs` |
| 空闲三个菜单打开且不发命令 | `slash_action_config_menus_idle_open_without_worker_command` | `crates/tui/src/app_loop_slash_action_tests.rs` |
| 运行中 `/config` Save：立即写盘、排队无 ack 的 `ReloadConfig{Full}`、提交外层 config/client、标记文案 | `config_generation_save_while_running_writes_disk_queues_reload_and_commits` | `crates/tui/src/app_loop_tests/config_midturn_save_tests.rs` |
| 运行中通道满：写盘保留、不提交、`reload not queued` | `config_generation_save_while_running_with_full_channel_keeps_outer_unchanged` | `crates/tui/src/app_loop_tests/config_midturn_save_tests.rs` |
| 运行中通道关闭：同上 | `config_generation_save_while_running_with_closed_channel_keeps_outer_unchanged` | `crates/tui/src/app_loop_tests/config_midturn_save_tests.rs` |
| 空闲 `/config` Save 仍等待 ack，标记不含轮次提示 | `config_generation_save_while_idle_waits_for_the_worker_ack` | `crates/tui/src/app_loop_tests/config_midturn_save_tests.rs` |
| 运行中 `/model` Provider 保存仍在写盘前拒绝 | `shared_save_while_running_is_refused_before_disk_write` | `crates/tui/src/app_loop_tests/config_busy_gate_tests.rs` |
| 运行中 `/env` pending 命令仍拒绝 | `env_pending_command_while_running_is_refused_before_execution`、`drain_pending_env_while_running_keeps_command_pending` | `crates/tui/src/app_loop_tests/config_busy_gate_tests.rs` |
| `gate_config_menu` 仍按 busy 拒绝（现在只服务 `/env`） | `gate_config_menu_runs_when_idle`、`gate_config_menu_rejects_when_running` | `crates/tui/src/worker/tests.rs` |
| Ontology `platform:tui` 描述同步 | `platform_tui_entry_synchronizes_interactive_env_and_mode_model_configuration` | `crates/control/tests/ontology_catalog.rs` |

## 回归记录（2026-11-28，最终代码）

- `cargo check -p opencoder-tui --tests` → 通过。
- `cargo test -p opencoder-tui --lib --no-run` 后直接运行测试二进制
  （`target/debug/build/opencoder-tui/57569e9a6c19ed40/out/opencoder_tui-57569e9a6c19ed40`）：
  - `model_menu app_loop worker keymap session_only slash_action model_scope model_session_switch app_helpers command`
    → 516 passed / 0 failed
  - 追加 `app:: chat key_handler remote onboarding app_tests app_subtask dispatch_cmd_tests switch_gate`（与上一组
    合并运行）→ 1026 passed / 0 failed
- `cargo test -p opencoder-control --test ontology_catalog platform_tui_entry`
  → 1 passed / 0 failed（Ontology 同步后的 `platform:tui` 描述断言）。
- Clippy：`cargo clippy -p opencoder-tui --tests -- -D warnings` → 零警告；
  `cargo clippy -p opencoder-core -- -D warnings` → 零警告；
  `cargo clippy -p opencoder-control --test ontology_catalog -- -D warnings` → 零警告。
- `cargo fmt -p opencoder-tui -- --check` → 通过。
- 测试范围：本次修改及其直接影响的链路（TUI 菜单、派发、worker 门控、Ontology 清单）；未运行全量测试，
  未运行 `crates/control` 的其他集成测试，未运行 SPA / Web 链路（无改动）。

## 随功能删除的测试

- `crates/tui/src/model_menu/tests/config_tests.rs`（30 个用例）整体删除：它们全部针对已删除的
  顶层 `ConfigForm` / `ConfigPatch`（fps / threshold / context_size 输入、校验、patch 序列化、光标），
  被测对象不再存在。Act/Plan 表单的等价能力（数字输入 / 粘贴 / 光标 / Ctrl+L/U / Delete / 校验 /
  patch 序列化）由 `cursor_editing_tests.rs`、`scoped_tests.rs`、`responses.rs` 继续覆盖。
- `cursor_editing_tests.rs::config_form_cursor_renders_at_edit_position` 删除：`ModeConfigForm` 的
  `mode_config_view` 不设置终端光标，该断言无对应行为。

## 遗留说明

- 顶层生成参数（fps / tmux / subagent / 阈值 / base 参数）不再有 TUI 入口，只能改配置文件；
  如需入口，建议作为独立的"界面设置"菜单而非回到 `/config`。
