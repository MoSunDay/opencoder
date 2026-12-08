[feat] Repo 级 Config 作用域 + Repo 级 Env 选择：`Auto` 保存只写 repo、`project.env` 选择 Env、CLI/Web/TUI 入口按 repo/global/env 作用域路由

一句话：配置写入从「project 文件不存在就落全局」改为「永远落在 repo 作用域」——repo root 取 `workdir` 最近的 `.git`
祖先（目录或文件），读链在 workdir 项目文件之后插入 repo root 项目文件；repo 配置新增 `project.env` 键选择本地 Env，
优先于全局 marker `~/.opencoder/active_env`，`""`/`null` 显式关闭，引用缺失/非法 Env 时 fail closed。CLI 新增
`config set --global` 与 `config env [--global] [--clear]`，Web `PATCH /api/config` 新增 `scope=repo|global|env`，
TUI `/env` 默认操作 repo 选择、`/env global ...` 操作全局 marker。

## 背景

- 读链（`config/env.rs`）只有 workdir 项目文件 -> 全局 -> XDG，没有 git root 上溯：在子目录启动时读不到 repo root 的配置。
- 写路由（`config/persistence/mod.rs`）的 `Auto` 在 project 文件没有可编辑键时落到 **全局**，用户的一次 `/mcp`、keymap
  保存可能改到 `~/.opencoder`；领域文件（`mcp.json`/`cli.json`/`skills.json`/`schedules.json`）同样在 project 不存在时写全局。
- Env 选择只有全局 marker，无法让不同 repo 使用不同 Env。

## 行为与实现

### 读优先级（core）

活动 Env -> `<workdir>/.opencoder/config.json` -> `<workdir>/opencoder.json` -> `<repo>/.opencoder/config.json` ->
`<repo>/opencoder.json` -> `~/.opencoder/config.json` -> `~/.opencoder/opencoder.json` -> XDG。
`config/repo.rs`（新增）：`repo_root(workdir)` 沿祖先查找 `.git`（`symlink_metadata`，目录或文件均算），找不到回退 `workdir`；
`project_config_paths(workdir)` 给出上述四个项目候选（去重）。`candidates_for_load` 在 workdir 候选后插入 repo root 候选。
领域文件同理：`project_domain_paths` = workdir `.opencoder/<domain>.json`、repo root `.opencoder/<domain>.json`，
`effective_path_for_load` 依次检查。

### 写路由（core）

- `ConfigSaveRoute::Auto` / `Project`：只在 `project_config_paths` 中挑第一个带可编辑键的文件，否则新建
  `<repo>/.opencoder/config.json`；route 一律标记 `Project`，**不再回退全局**。`Config::save`（= `Auto`）因此永远写 repo。
- `Global`：显式全局；`save_with_route(Global)` / `save_global` 拒绝含 `project.env` 的 patch（repo-only 键）。
- `EnvAware` / `ActiveEnv`：按 workdir 解析 Env（见下），命中则写 Env 文件；Env 目标同样拒绝 `project.env`。
- 领域文件 `write_target`：已存在的项目领域文件（workdir 优先，其次 repo root），否则 `<repo>/.opencoder/<domain>.json`。
  **Copy-on-write**：新建 repo 领域文件时先以下一层有效文件（repo root / `~/.opencoder` / XDG）打底再合并 patch，
  避免整体遮蔽导致全局条目丢失；之后全局变更不再穿透（repo 覆盖的预期语义）。`probe_mcp_conflict` 对同一 seed 判定。

### Repo 级 Env 选择（core）

- `ProjectConfig` 新增 `env: Option<String>`（`skip_serializing_if`）；`validate` 允许空串（= 关闭），非空必须通过
  `validate_config_env_name`。
- `resolve_config_env(workdir)`：`repo_env_selection` 为 `Off`（`""`/`null`）-> `NoEnv`；`Name(n)` -> 校验名称并要求
  `~/.opencoder/envs/<n>` 是真实目录，否则 `CoreError::Config`（fail closed，与 marker 的 stale 宽松语义区分）；`Unset` ->
  现有 `resolve_active_config_env()`（全局 marker）。`Config::load` / `load_with_domain_values` / `EnvAware` 保存都用它；
  `load_with_home(Some(home))`、frozen、operator 仍不解析交互 Env。`active_config_env_resolution_for(workdir)` 是给无法
  返回错误的旧接口的 lenient 包装（错误 -> 警告 + `NoEnv`）。
- `config_env_status_for(workdir)`（严格）返回 `ConfigEnvStatus { active, active_path, stale_marker, marker_path,
  source: Repo|Global|None, repo_env, global_env }`；`config_env_status()` 保留为全局 marker 视图。
- `set_repo_config_env(workdir, name)` 走 `Project` 路由。`clear_repo_config_env(workdir)` 只改写仍带 `project.env` 的项目配置
  文件（`null` 递归合并为删除，避免子目录清除后低优先级 repo 选择残留），返回最具体的一个；没有任何文件选择 Env 时不写任何
  文件（不再凭空生成 `{"project": {}}`），只返回 repo 选择将落的 `Project` 目标路径。清除是 **unset**（全局 marker 重新生效），
  不是显式关闭；"本 repo 不用任何 Env" 仍手写 `project.env = ""`。
- `validate_config_env(name)`：公开只读严格 Env 预检（名称合法、目录真实、`config.json` 与 Env 领域文件通过 marker 激活的同款
  校验），不碰 marker；`activate_config_env` 复用同一实现。
- `merge_json`：补丁里的 `null` 成员一律删键，父对象由补丁新引入时也一样（此前会原样落盘字面量 `null`）。`project.env: null`
  经 `Config::save` 或 Web `PATCH /api/config?scope=repo` 写入无 `project` 键的 repo 文件时，不再变成显式关闭，而与递归合并
  一致：删除 = unset（marker 重新生效）。加载侧同一规则经 `merge_fields`（先序列化当前块再合并再反序列化）：文件对
  **非 Option 子块**写 `null`（如 `modes.shared: null`）由「字面量 null 反序列化失败 -> 整块忽略、保留下层值」变为
  「删键 -> 取 serde default 重置该块」，兄弟块保留；Option 字段两种路径都是 `None`，不受影响。

### 入口

- 本地 CLI（`crates/local`）：`config set <model>` 默认 `Config::save`（repo），`--global` 走 `save_global`；新增
  `config env [name] [--global] [--clear]`：默认写 repo `project.env`，`--clear` 清除，`--global` 操作全局 marker，
  无参数打印 repo/global/effective 三个状态。配置命令从 `session_cmd.rs` 拆到 `config_cmd.rs`。
- Web（`crates/web`）：`PATCH /api/config?scope=repo|global|env`，默认 `repo`（`Auto`），`global` -> `Global`，
  `env` -> `EnvAware`；非法 scope 400；`scope=global` 或 Env 目标携带 `project.env` -> 400。路由路径不变。
- TUI（`crates/tui`）：`/env <name>` / `use|activate` 经 `validate_config_env` 预检后写 repo 选择，`off|none|deactivate` 清除
  repo 选择（unset，全局 marker 重新生效，提示文案明示；无选择时不写文件），
  `/env global <name>` / `global off` 操作全局 marker；菜单显示 Repo Env / Global Env / Effective，`*` 标记生效 Env；
  删除 repo 选中的 Env 前先清除选择。`SaveTargetInfo::resolve` 使用 repo-aware 状态；`/model`、`/config`、`/cli`、`/skill`
  继续 `EnvAware`，无 Env 时落 repo 文件；`/mcp`、keymap 的 `Auto` 保存现在落 repo 领域文件。
- Worker：配置缓存指纹纳入 repo root 配置/领域文件、repo 选择与 marker；`config_key` 改用 `config_env_status_for`。

## 兼容性与风险

- **行为变更**：`Auto` 不再写全局。依赖「无 project 文件时写全局」的调用方需改用 `--global` / `scope=global` /
  `ConfigSaveRoute::Global`。
- **workdir 级文件仍保留**且优先于 repo root；写目标优先更新已存在的 workdir 文件，否则落 repo root。
- **`$HOME` 本身是 git 仓库**（如 dotfiles 裸仓库带 `~/.git`）时，home 下的非 git 目录会解析到 `~` 作为 repo root，
  此时 `<repo>/.opencoder/config.json` 与全局主文件同路径，route 虽标记 `Project` 但实际写的是全局文件；
  需要避免时请在项目目录内初始化自己的 git 仓库。
- **repo 配置引用缺失 Env 会 fail closed**：`Config::load`、`EnvAware` 保存与 `config_env_status_for` 都报错；
  `project.env` 建议加入 `.gitignore` 或确保目标机器存在该 Env。CLI `config env <name>` 只校验名称、不要求 Env 已存在，
  随后 `Config::load` 失败只打印 warning。
- 领域文件 copy-on-write 只在**新建** repo 领域文件时发生；之后全局变更不再穿透。
- 行数限制：`config.rs` 761、`merge.rs` 800、`domain.rs` 760 均未超 800（`merge.rs` 已到上限，再增需按职责拆分）；新增逻辑集中在
  `config/repo.rs`（273）。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| repo root：`.git` 目录 / `.git` 文件（worktree）/ 非 git 回退 / 嵌套 repo | `repo_root` 单元测试 | `crates/core/src/config/repo.rs` |
| `project.env` 选择：Unset / Off / Name / 非字符串报错 / 损坏文件跳过 | `repo_env_selection` 单元测试 | `crates/core/src/config/repo.rs` |
| 读优先级 workdir > repo root > 全局；repo root 上溯 | `repo_root_is_the_nearest_git_ancestor_and_fallback_is_the_workdir`、`read_priority_is_workdir_then_repo_root_then_global` | `crates/core/tests/config_repo_scope.rs` |
| `Auto` 无 project 文件时写 `<repo>/.opencoder/config.json` 且不写全局；workdir 级文件对保存同样遮蔽 | `auto_save_without_a_project_file_writes_repo_scope_and_never_global`、`workdir_level_file_shadows_the_repo_root_for_saves_too` | `crates/core/tests/config_repo_scope.rs` |
| 既有 `Auto` 深合并 / 嵌套删除 / 写前拒绝用例跟随新的 repo 回退路径 `<workdir>/.opencoder/config.json`（拒绝用例断言新旧两条路径都不存在）；已有 `opencoder.json` 带服务端配置时保存仍写回该文件 | `disk_patches_deep_merge_and_delete_nested_mode_overrides`、`malformed_nested_model_patches_are_rejected_before_writing`、`project_server_connection_round_trips_without_a_token_field` | `crates/core/tests/config_modes.rs`、`crates/core/tests/server_config.rs` |
| `Global` 路由写全局并拒绝 `project.env` | `global_route_writes_global_and_rejects_the_repo_env_key` | `crates/core/tests/config_repo_scope.rs` |
| 领域文件 copy-on-write 保留全局条目 | `domain_copy_on_write_keeps_global_entries_visible` | `crates/core/tests/config_repo_scope.rs` |
| 领域写目标改为 repo；两者都不存在时新建 repo 文件而非 workdir；损坏全局领域文件不阻塞 repo 保存 | `save_creates_repo_domain_file_when_neither_exists`、`corrupt_global_domain_file_does_not_block_a_repo_save` 及既有用例 | `crates/core/tests/domain_config_files.rs` |
| repo 选择优先于 marker，`EnvAware` 写 repo 选中 Env | `repo_env_selection_beats_the_global_marker_and_routes_env_aware_saves` | `crates/core/tests/config_repo_env.rs` |
| `""` 关闭 marker Env | `empty_repo_env_disables_the_marker_env` | `crates/core/tests/config_repo_env.rs` |
| 缺失 / 非法 Env fail closed | `missing_or_invalid_repo_env_fails_closed` | `crates/core/tests/config_repo_env.rs` |
| `set_repo_config_env` / `clear_repo_config_env` 往返与 status 字段 | `set_and_clear_repo_config_env_round_trip` | `crates/core/tests/config_repo_env.rs` |
| clear 无选择时不写文件、不改无关键的项目文件；多处选择逐一删除、其他键保留、返回最具体文件 | `clearing_without_any_repo_selection_writes_nothing` | `crates/core/tests/config_repo_env.rs` |
| `merge_json` 的 null 成员一律删键：`project.env: null` 写入无 `project` 键的 repo 文件得到 unset（marker 重新生效）而非显式关闭；新引入的父对象下不落字面量 null | `null_patch_members_are_deleted_even_under_a_new_parent` | `crates/core/tests/config_repo_env.rs` |
| `merge_json` null 删键在加载侧的语义（`merge_fields`）：文件 `modes.shared: null` 把该非 Option 子块重置为默认值（此前整块被忽略、保留下层值），兄弟块保留 | `null_member_resets_a_non_optional_block_instead_of_being_ignored` | `crates/core/tests/config_contract.rs` |
| `validate_config_env` 只读预检：合法 Env 通过、缺失 / 非法名 / 损坏 config.json 与 Env 领域文件拒绝、`modes: null` 放行、不写 marker | `validate_config_env_preflights_without_touching_the_marker` | `crates/core/tests/config_local_env.rs` |
| `resolve_config_env`：Name 命中 / Off 隐藏 marker / Unset 回退 / 缺失与非法报错 | `repo_selection_names_the_env_and_beats_the_global_marker`、`repo_off_hides_the_marker_and_unset_falls_back_to_it`、`missing_or_invalid_repo_env_is_an_error` | `crates/core/src/config/local_env/resolution.rs` |
| `project.env` 校验：空串允许、非空须合法 | `env_selection_validates_names_and_accepts_off` | `crates/core/src/config/project/mod.rs` |
| 候选顺序加入 repo root；marker Env 加载链回归 | `config_contract`、`config_local_env`、`config_local_env_loading` 既有与更新用例 | `crates/core/tests/` |
| CLI 解析：`config set --global`、`config env` 各变体、`--clear` 与位置参数冲突 | `config_set_global_flag_parsed`、`config_env_subcommand_variants`、`config_env_rejects_name_with_clear_and_extra_positional` | `crates/local/tests/cli_parse.rs` |
| CLI：`config set` 默认写 repo、不建全局；`--global` 只写全局；`config env` repo/global/clear 往返、缺失 Env 保存并 warning、非法名拒绝、stale marker 提示 | `config_set_persists_model_to_disk`、`config_set_global_writes_global_config_only`、`config_env_subcommand_pins_the_repo_selection`、`config_env_selects_repo_then_global_then_clear`、`config_env_selecting_a_missing_env_saves_and_warns`、`config_env_status_notes_a_stale_global_marker` | `crates/local/src/config_cmd/tests.rs` |
| Web：scope 名到路由映射；默认 `repo` 只写 repo；`repo` 写 `project.env`；`global` 写全局且拒绝 `project.env`；`env` 写活动 Env 且拒绝 `project.env`、无活动 Env 回退 repo；非法 scope 400 | `config_save_route_maps_scope_names_onto_core_save_routes`、`patch_config_default_scope_writes_repo_config_not_global`、`patch_config_scope_repo_writes_repo_env_selection`、`patch_config_scope_global_writes_global_and_rejects_repo_env_key`、`patch_config_scope_env_routes_to_active_env_and_rejects_repo_env_key`、`patch_config_scope_env_without_active_env_falls_back_to_repo`、`patch_config_invalid_scope_returns_400` | `crates/web/tests/web_api_config_scope.rs` |
| Web：既有 `PATCH /api/config`（Auto = repo）与 MCP 冲突 400 回归 | `web_api_ops`、`web_contract` 全部用例 | `crates/web/tests/` |
| Worker：候选覆盖嵌套 workdir 的 repo root 配置/领域文件；repo 选择变化、marker 变化（repo 生效时不失效）、清除选择、repo root 文件编辑/创建触发失效 | `candidate_files_cover_the_repo_root_of_a_nested_workdir`、`candidate_files_cover_core_discovery_and_domain_routing`（扩展）、`configuration_cache_tracks_repo_env_selection_and_repo_root_files` | `crates/worker/src/state/config_cache.rs`、`crates/worker/src/state/tests.rs` |
| TUI 解析：`/env global <name>` / `global use` / `global off`，缺操作数报 usage | `env_commands_parse_global_scope_and_reject_missing_operands` | `crates/tui/src/command/env_tests.rs` |
| TUI：repo 选择写 `project.env` 并压过 marker、`off` 清除选择后 marker 重新生效且无选择时不写文件、global 子命令只改 marker、缺失 Env 显示错误且 `off` 恢复、激活缺失 Env 被拒且保留原选择、删除 repo 选中 Env 先清选择、SaveTarget 偏好 repo 选择、弹窗显示 Repo/Global/Effective 与 stale/非法提示 | `repo_activation_writes_project_env_and_overrides_global_marker`、`repo_off_clears_the_selection_so_the_marker_applies_again`、`global_subcommands_edit_marker_not_repo`、`repo_selection_of_missing_env_shows_error_and_off_recovers`、`activating_a_missing_env_is_rejected_and_keeps_the_previous_selection`、`deleting_repo_selected_env_clears_selection_before_reload`、`save_target_views_prefer_the_repo_selection_over_the_global_marker`、`env_popup_shows_repo_global_and_effective_envs`、`stale_marker_and_invalid_selection_are_visible_in_the_popup`、`save_target_views_follow_model_and_config_scope_routes` | `crates/tui/src/model_menu/tests/{env_tests,repo_env_tests}.rs` |
| TUI：repo 级激活先经 core `validate_config_env` 预检，损坏 / 缺失 Env 被拒并给出具名错误、保留原选择 | `invalid_env_preflight_keeps_previous_active_env_and_shows_error`（`env_tests.rs`）、`activating_a_missing_env_is_rejected_and_keeps_the_previous_selection`（`repo_env_tests.rs`） | `crates/tui/src/model_menu/tests/` |
| TUI app loop：`/env` 激活经 runtime 重载、busy gate、失败标记文案；`/skill`、`/cli`、`/mcp` 的领域保存落 repo 作用域、无 Env 时绝不写全局 | `app_loop_tests::{env_model_tests,env_model_failure_tests,config_busy_gate_tests}` 既有用例；`skill_outcome_tests`、`cli_outcome_tests`、`mcp_outcome_tests` 全部用例（断言由"写全局"改为"写 repo"） | `crates/tui/src/app_loop_tests/` |
| Ontology：`platform:tui` 能力描述含 `/env global`，CLI 能力清单不变 | `platform_tui_entry_synchronizes_interactive_env_and_mode_model_configuration` | `crates/control/tests/ontology_catalog.rs` |

定向验证命令：

```bash
cargo test -p opencoder-core --test config_repo_scope --test config_repo_env --test config_local_env --test config_local_env_loading --test config_contract --test domain_config_files
cargo test -p opencoder-core --lib config::
cargo test -p opencoder-core --test config_modes --test server_config
cargo test -p opencoder-local --test cli_parse && cargo test -p opencoder-local --lib config_cmd
cargo test -p opencoder-tui env && cargo test -p opencoder-tui command:: && cargo test -p opencoder-tui app::app_loop::tests
cargo test -p opencoder-worker --lib configuration_cache && cargo test -p opencoder-worker --lib config_cache
cargo test -p opencoder-web --test web_api_config_scope --test web_api_ops --test web_contract
cargo test -p opencoder-control --test ontology_catalog
cargo clippy -p opencoder-core -p opencoder-tui -p opencoder-worker -p opencoder-web -p opencoder-local -p opencoder-control --all-targets -- -D warnings
```

未运行全量 workspace 测试与 SPA 测试（本次无前端改动）。TUI crate 的 lib + 集成测试在收尾阶段整体运行过一次（`Auto` 路由改动
的直接影响链），据此把 `skill_outcome_tests`、`cli_outcome_tests`、`mcp_outcome_tests` 中 8 个仍断言"写全局"的旧用例改为"写 repo"。
提交前复跑补齐 core 的 `Auto` 直接链路：`config_modes` 两个用例的旧路径断言改为新的 repo 回退路径
（拒绝用例同时断言两条路径都不存在），`server_config` 验证已有 project 文件仍被原样写回；复跑结果见文末「提交前复跑」。

已知取舍：

- Web `?scope=global` 下的 MCP 名冲突由 core 保存期守卫拒绝（500 `config save: ...`），不再经 repo 路由的 400 预检；
  默认 / `env` scope 的 400 预检不变。
- Worker 缓存键在 repo 选择生效期间不纳入 marker 文件：加载不看 marker，repo 配置文件本身在候选中；
  `config_env_status_for` 每次仍读取 marker（I/O 错误照常上抛）。
- repo 级清除是 unset（全局 marker 重新生效），不是显式关闭；只在有文件带 `project.env` 时写盘，无选择时只回报
  `Project` 目标路径（CLI 第二行 `repo config -> <path>`，与 set 的 `saved -> <path>` 区分）。

提交前复跑（同一工作区；触发原因：首轮门禁中 `config_modes::disk_patches_deep_merge_and_delete_nested_mode_overrides` 仍读
`<workdir>/opencoder.json` 而失败，属旧路径预期过期，修正断言后复跑；同时对触及文件补齐 rustfmt）：

- `cargo test -p opencoder-core --test config_modes --test server_config` → 6 + 2 passed。
- `cargo clippy -p opencoder-core -p opencoder-session -p opencoder-tui -p opencoder-web --all-targets -- -D warnings` → 零警告。
- `cargo test -p opencoder-tui --lib -- app_task session_ui subtask_events subtask_watcher remote:: command:: env` → 213 passed。
- `cargo test -p opencoder-web --test web_api_config_scope --test web_api_ops --test web_contract` → 38 passed。
- `cargo test -p opencoder-session --test resume_prefetch --test resume_deferred_repairs --test resume_cancelled_pending` → 10 passed。
- 触及的 `.rs` 文件 `rustfmt --check` 零差异；仓库其余未触及文件的既有格式差异不在本次范围。
