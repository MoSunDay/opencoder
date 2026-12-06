# workdir `.agents/skills` 进入 `[skills]` 注入目录

一句话：Primary 会话每次 LLM 调用的 `[skills]` 尾部提醒不再只列 config 启用的全局技能 ——
`<workdir>/.agents/skills`（兼容 `<name>.md` 与 `<name>/SKILL.md` 两种布局）的技能**默认注入**，
排在全局启用项之前，同名 workdir 条目遮蔽全局；config 显式 `enabled:false` 可关掉某个 workdir
技能（否则它无处可关——`/skill` 菜单只持久化全局开关）。无 workdir 条目时输出与改动前逐字节一致。

## 行为与实现

- 新模块 `crates/session/src/skill_context/catalog.rs`（自 `skill_context.rs` 迁出，
  该文件 745 行已接近迭代上限）：
  - `workdir_entries(workdir, config)`：扫描 `<workdir>/.agents/skills`，除显式
    `enabled:false` 外全部入选（默认开）。
  - `merge_catalog(workdir, global)`：workdir 按名在前 → 全局启用按名在后；同名遮蔽
    （first-wins），workdir 内部重名也只列一次。
  - `catalog_entries(config, workdir)`：合并清单 + workdir 根路径（仅当确有 workdir
    条目存活时返回 `Some`，驱动表头双根标注）。
  - `reminder_text` 增加 `workdir_root: Option<&Path>`：有 workdir 条目时表头同时标注两个
    根目录、指引用语切换复数（"under those directories"）；无则维持旧表头与单数指引。
- `agent_pools.rs`：新增 `workdir_skills_root(workdir)`；`session_skill_roots` 插入 workdir
  根（agent 私有池 → workdir → 全局），使 `$name` 解析与 operator 目录列表同源——workdir
  技能可直接 `$name` 激活并遮蔽同名全局技能。headless 直跑与 TUI 的 plain discovery
  维持「只看全局」设计不变；TUI `/skill` 菜单仍只持久化全局开关，故 workdir 技能以
  `enabled:false` 显式关闭是唯一静音通道。
- `tail_reminder` 传入 `session.working_dir`；`runner/llm_call.rs` 与 `compaction/mod.rs`
  的调用点不变（仍经 `tail_reminder`）。TUI `app_helpers.rs` 的 token 估算调用补 `None`
  （纯估算，无行为变化）。
- 无 CLI/API/IO 变更，不涉及 Ontology 登记。

## 功能 → 测试名映射

| 功能 | 测试 | 位置 |
|------|------|------|
| workdir 技能默认注入、双布局、目录缺失为空 | `workdir_entries_discover_both_layouts_and_tolerate_missing_dir` | `crates/session/src/skill_context/catalog.rs` |
| config 显式关闭 workdir 技能 | `workdir_entries_explicit_disable_removes_one` | 同上 |
| 合并排序与同名遮蔽（含 workdir 内部去重） | `merge_catalog_workdir_first_then_global_shadowed` | 同上 |
| 全局根交集排序（迁移不变） | `catalog_entries_in_intersects_and_sorts` | 同上 |
| 表头双根标注 / 无 workdir 单根逐字节一致 | `reminder_text_workdir_root_names_both_dirs_in_order`、`reminder_text_sections` | 同上 |
| `$name` 解析根顺序（池 → workdir → 全局）与 workdir 遮蔽全局 | `workdir_skills_root_sits_between_agent_pool_and_global` | `crates/session/src/agent_pools.rs` |
| 注入清单：workdir 先于全局启用项、表头双根 | `workdir_agents_skills_listed_before_global_enabled_skills` | `crates/session/tests/skill_context_tail.rs` |
| 同名 workdir 遮蔽全局启用技能 | `workdir_skill_shadows_same_name_global_skill` | 同上 |
| workdir 全被显式关闭 → 回退旧表头 | `fully_disabled_workdir_skills_keep_legacy_catalog_header` | 同上 |
| e2e：真二进制，workdir 先于内置 `submit`、双根表头 | `workdir_agents_skills_listed_before_builtin_skills` | `tests/workdir_agents_skills_e2e.rs` |
| e2e：同名遮蔽内置 `submit` | `workdir_skill_shadows_same_name_builtin_skill` | 同上 |
| e2e：无 `.agents` 目录保持旧目录渲染 | `missing_agents_dir_keeps_legacy_catalog` | 同上 |

## 定向回归记录

- `cargo test -p opencoder-session --lib -- skill_context::catalog` → 6 passed。
- `cargo test -p opencoder-session --lib -- agent_pools` → 4 passed。
- `cargo test -p opencoder-session --test skill_context_tail` → 8 passed（含 3 个新用例）。
- `cargo test -p opencoder-session`（定向子集：agent_skill_pools / plain_skill_prompt /
  skill_mid_run / skill_resume / skill_one_shot / skill_display_verbatim /
  skill_tail_cleared_after_run_end / steer_skill_deferral / skill_queue_drain /
  skill_early_exit_clear / skill_body_injection / clear_context_skill_compound /
  mention_expand）→ 全部通过。
- `cargo test --test workdir_agents_skills_e2e` → 3 passed。
- `cargo test -p opencoder-tui --lib -- sys_tokens app_helpers_tests` → 通过
  （`reminder_text` 新参数仅 token 估算路径）。
- `cargo clippy -p opencoder-session --all-targets -- -D warnings`、
  `cargo clippy -p opencoder-tui --all-targets -- -D warnings`、
  `cargo clippy --tests -- -D warnings` → 零告警。
- 测试范围：session 技能链路 + TUI 估算路径 + 根包 e2e（本次改动及直接影响链路）；
  未运行全量 workspace 测试。
- 行数预算：新文件 `catalog.rs` 322 / `workdir_agents_skills_e2e.rs` 247，均在
  新文件 ≤400 限内；`skill_context.rs` 迁出后 632 行、`agent_pools.rs` 300 行、
  `skill_context_tail.rs` 550 行（均 <800 迭代上限）。

## Related Docs

- `agents/runtime/session/index.md`（session 模块索引，catalog 子模块条目）
- `crates/core/src/skill.rs`（`discover_in` 双布局与多根 first-wins 语义）
