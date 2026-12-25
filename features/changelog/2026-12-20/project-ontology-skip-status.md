# 项目与子项 Ontology 状态支持「跳过」

一句话：在项目与子项的 Ontology 状态中新增「已跳过」（`skipped`），支持对无需入 Ontology 的项目/子项一键标记或取消跳过，同时保留已有变更记录防冲突与录入变更自动清除跳过状态的不变量。

## 行为与实现

- **存储层**（`crates/store/src/project/ontology_changes.rs`、`crates/store/src/project.rs`、`crates/store/src/turso_store/projects/project/ontology_changes.rs`、`crates/store/src/turso_store/bootstrap/schema/parts/part_1.rs`、`crates/store/src/turso_store/projects/project/implementation/methods/part_1.rs`）：
  - 增量建表 `project_ontology_skips`（含 `project`/`initiative` 删除清理触发器，不提升 `SCHEMA_VERSION`，保持既有数据库暖升级与回滚兼容）。
  - `ProjectStore` 新增 `list_ontology_skips` 与 `set_ontology_skip`：已有直接或所属子项变更记录时拒绝标记跳过（`OntologyChangeError::Conflict`）；录入变更时在同一事务中自动清除自身及（子项录入时的）所属项目跳过记录；删除项目清理自身跳过记录同时保留已解绑子项跳过记录。
- **控制面 API 与纯函数投影**（`crates/control/src/api/project/ontology_conflicts/`、`crates/control/src/api/project/ontology_changes/`、`crates/control/src/routes.rs`）：
  - 新增 `PUT /api/project/goals/:id/ontology-status` 与 `PUT /api/project/initiatives/:id/ontology-status`（body `{"skipped": bool, "note"?: string}`；404 不存在、409 已有记录冲突、403 Viewer 拒绝），返回更新后的 `ScopeOntologyReport`。
  - `ChangeSummary` 新增 `skipped: bool`，`ScopeOntologyReport` 新增 `skipped: bool` 与 `skip_note: String`，防御性保证有记录时 `skipped=false`，并在 `/api/project/overview` 全量空变更快路径下仍正确透出 `skipped`。
- **CLI 与权限**（`crates/ctl/src/cmd/project.rs`、`crates/ctl/src/cmd/project/ontology.rs`、`crates/core/src/identity/permissions.rs`）：
  - 新增 `opencoder-cli project goals|initiatives ontology-skip <ID> [--undo] [--note <TEXT>]`。
  - 权限测试覆盖 Viewer 只读拒绝与 Editor/Admin 可写。
- **Web SPA**（`crates/web/spa/src/project/ontology/`、`projectsTab.jsx`、`views/projectDrawer.jsx`、`dist/static/app.js`）：
  - `OntologySummaryBadge` 支持三种状态：`{n}实体` + 冲突标签 / `已跳过` / `未录入`；列搜索支持按「已跳过」筛选。
  - 项目表「Ontology 变更」列点击统一跳转至项目详情「Ontology 变更」页签；项目行「操作」菜单支持对未录入项目一键「跳过 Ontology / 取消跳过 Ontology」。
  - `ProjectOntologyPanel`（项目页签与子项折叠区共用）支持工具栏与空态内一键「跳过 / 取消跳过」，并在跳过态仍可直接「录入 Ontology 变更」（保存后自动清除跳过）。
- **无新增 Ontology 能力目录条目**：路由归属既有 `platform:project`（`/api/project`），已通过目录同步检查。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 角色权限（`PUT .../ontology-status` Viewer 拒绝 / Editor 允许） | `project_ontology_conflicts_preflight_is_readable_by_viewer_while_writes_require_editor` | `crates/core/src/identity/permissions.rs` |
| 存储跳过生命周期、冲突拦截、录入自动清除、级联清理与暖升级 | `ontology_skip_lifecycle_conflict_guards_auto_clear_and_cleanup`、`warm_open_installs_missing_ontology_skips_table_without_bumping_schema_version` 等 6 项 | `crates/store/tests/project_ontology_changes.rs` |
| 纯函数跳过状态投影与有记录优先覆盖 | `skipped_projection_populates_overview_and_yields_to_recorded_changes` 等 3 项 | `crates/control/src/api/project/ontology_conflicts/tests/mod.rs` |
| Control HTTP E2E（404/403/409/200、overview 透出、录入自动清除、取消跳过）与目录同步 | `project_ontology_skip_status_permissions_conflicts_and_auto_clear` 等 2 项；`platform_project_entry_synchronizes_ontology_changes_and_conflicts` | `crates/control/tests/e2e/project_api/ontology_changes/mod.rs`、`crates/control/tests/ontology_catalog.rs` |
| CLI 路由映射与真实 Server `ontology-skip` 联调 | `ontology_skip_routes_map_for_goals_and_initiatives` 等 6 项；`project_ontology_cli_roundtrip_against_real_server` 等 2 项 | `crates/ctl/src/cmd/project.rs`、`crates/ctl/tests/project_ontology.rs` |
| SPA 模型、徽标、面板跳过/取消跳过、项目行操作菜单与回归 | `npx vitest run src/project/ontology/model.test.js src/project/ontology/panel.dom.test.jsx src/project/projectsTab.dom.test.jsx src/project/project.dom.test.jsx src/project/sorting/initiatives.dom.test.jsx`（5 files / 25 passed） | `crates/web/spa/src/project/` |
| SPA 构建、零漂移与内嵌白名单 | `npm run build`、`./scripts/check-spa-drift.sh`、`cargo test -p opencoder-web --lib html::`（5 passed） | `crates/web/src/html.rs` |

- 定向回归：核心权限 7 passed；store lib 3 passed + integration 6 passed；control lib 3 passed + e2e 2 passed + catalog 1 passed；cli lib 6 passed + integration 2 passed；web html 5 passed；SPA 5 files / 25 passed。
- Clippy：`cargo clippy -p opencoder-core -p opencoder-store -p opencoder-control -p opencoder-cli --all-targets -- -D warnings` → 零警告。
- 格式：`rustfmt --edition 2021 --check` 对本次修改全部 Rust 文件通过（工作区既有无关文件 `crates/web/tests/bg_shells_api.rs`、`crates/session/...` 存在未格式化项，未越界改动）。
- 测试范围：本次修改及直接影响链路定向测试；未运行全量测试。
