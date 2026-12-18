# Server Project 新增 Ontology 实体与关系变更追踪及快速冲突检查

一句话：为 OpenCoder Server 的 `project` 模块新增项目（`goal`）与子项（`initiative`）级 Ontology 实体/关系变更追踪、实时本体状态诊断及四维度快速冲突检查能力，打通存储层、Ontology 只读快照接缝、Control HTTP API、`opencoder-cli`、平台能力目录登记与 Web SPA 交互界面。

## 背景与能力边界

- 当代码库或平台对象模型已录入 Ontology 后，多个进行中项目与子项往往并发变更重叠或相互依赖的本体实体与关系；此前项目模块与 Ontology 之间缺少显式变更关联与冲突检查能力。
- 本能力遵循通用基建边界（`rules/08`）与原模块归属边界（`rules/09`）：变更记录保存在 `ProjectStore`（表 `project_ontology_changes`，保持 `SCHEMA_VERSION = 43` 且经 `bootstrap_is_noop` 检测表存在性，旧二进制无损回滚兼容），Ontology 侧仅新增只读快照接缝 `AppState::inspect_snapshot`，**零 `ontology_schema.sql` 改动**。

## 行为与实现

- **存储与领域**（`crates/store/src/project/ontology_changes.rs`、`crates/store/src/turso_store/projects/project/ontology_changes.rs`）：
  - 支持 `project`/`initiative` 两层作用域对 `entity`/`relationship` 记录 `create`/`update`/`delete` 动作、说明（<=2000 字符）、`env_key`（默认 `debug`）、`recorded_revision` 与 `recorded_by`。
  - 按 `(scope_type, scope_id, env_key, target_kind, target_id)` 幂等 Upsert（保留原 `id` 与 `created_at`），支持 `replace` 模式单空间覆盖；删除项目清理自身变更并保留已解绑子项的变更，删除子项同步清理其变更。
- **Ontology 只读快照接缝**（`crates/ontology/src/inspect.rs`）：
  - 在 `opencoder_ontology::AppState` 暴露 `inspect_snapshot(&self, env)`，经 `database.db.read` 与 `Active` 退休保护读取活跃与软删除类型/实体/关系（排除 `revision == 0` 占位）。
- **纯函数冲突检测与 Control HTTP API**（`crates/control/src/api/project/ontology_conflicts/`、`ontology_changes/`、`routes.rs`、`crates/core/src/identity/permissions.rs`）：
  - 项目视图自动汇总自身直接录入与所属全部子项的变更并区分来源；实时展示本体名称、类型、关系端点、`active`/`deleted`/`missing`/`unavailable` 状态与 `revision_drifted` 版本漂移提示。
  - 纯函数检测 4 类冲突：`entity_overlap`（高）、`relationship_overlap`（高）、`entity_relationship_coupling`（中，实体与关联关系端点耦合）、`adjacent_dependency`（低，活跃非目录归属关系直连波及，自动忽略 `is_directory_membership` 目录边）；区分 `cross_project` 与 `intra_project`，排除父项目与自身子项误报，默认排除已归档项目。
  - 新增 6 个 `/api/project/*` 路由：`GET/POST /api/project/{goals,initiatives}/:id/ontology-changes`、`DELETE /api/project/{goals,initiatives}/:id/ontology-changes/:change_id`、`GET /api/project/ontology-conflicts`、`POST /api/project/ontology-conflicts/check`（纳入只读操作，Viewer 可预检），并在 `GET /api/project/overview` 附带轻量 `ontology_summary`。
- **CLI 与 Ontology 能力登记**（`crates/ctl/src/cmd/project/ontology.rs`、`crates/ctl/src/cmd/project.rs`、`crates/core/src/ontology/platform.rs`）：
  - 新增 `opencoder-cli project goals|initiatives ontology-changes|ontology-record|ontology-remove` 与 `opencoder-cli project ontology-conflicts list|check`。
  - 同步更新 `platform:project` 能力目录描述并通过 `sync/check` 一致性校验。
- **Web SPA 界面**（`crates/web/spa/src/project/ontology/`、`projectsTab.jsx`、`initiativesTab.jsx`、`projectDrawer.jsx`、`initiativeDrawer.jsx`、`project.jsx`）：
  - 项目表与子项表新增 `Ontology 变更` 状态徽标列，项目表顶栏新增「Ontology 冲突总览」弹窗入口；项目详情新增 `Ontology 变更` 页签，子项详情沿用无页签约定在元信息与 TODO 看板间嵌入可折叠的 Ontology 变更与冲突检查区块；支持录入前「预检冲突」、Popconfirm 删除、Viewer 只读门禁、失败重试与切换对象请求隔离。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 存储领域校验与 Turso 持久化、旧 v43 暖升级与删除级联 | `cargo test -p opencoder-store --lib project::ontology_changes`（3 passed）；`cargo test -p opencoder-store --test project_ontology_changes`（4 passed） | `crates/store/src/project/ontology_changes.rs`、`crates/store/tests/project_ontology_changes.rs` |
| Ontology 只读快照接缝（含软删除与排除 staged） | `cargo test -p opencoder-ontology --test inspect`（2 passed） | `crates/ontology/tests/inspect.rs` |
| 纯函数四类冲突引擎、富化与降级 | `cargo test -p opencoder-control --lib api::project::ontology_conflicts`（2 passed） | `crates/control/src/api/project/ontology_conflicts/tests/mod.rs` |
| 角色权限（Viewer 只读/预检，写操作拒绝）与平台能力路由登记 | `cargo test -p opencoder-core --lib identity::permissions`（7 passed）；`cargo test -p opencoder-core --lib ontology::platform`（2 passed） | `crates/core/src/identity/permissions.rs`、`crates/core/src/ontology/platform.rs` |
| Control 真实 HTTP E2E 全链路与 Ontology 目录同步 | `cargo test -p opencoder-control --test e2e project_ontology_changes`（1 passed）；`cargo test -p opencoder-control --test ontology_catalog platform_project_entry_synchronizes_ontology_changes_and_conflicts`（1 passed） | `crates/control/tests/e2e/project_api/ontology_changes/mod.rs`、`crates/control/tests/ontology_catalog.rs` |
| CLI 参数解析、路由映射与真实 Server 联调 | `cargo test -p opencoder-cli --lib cmd::project`（5 passed）；`cargo test -p opencoder-cli --test project_ontology`（2 passed） | `crates/ctl/src/cmd/project.rs`、`crates/ctl/tests/project_ontology.rs` |
| Web SPA 纯模型、DOM 组件、项目全量回归与主题校验 | `cd crates/web/spa && npx vitest run src/project/ src/theme.test.js`（34 files / 185 passed）；`npm run build`；`cargo test -p opencoder-web --lib html::` | `crates/web/spa/src/project/ontology/`、`crates/web/spa/src/project/projectsTab.dom.test.jsx` |
| 四屏宽真实浏览器验收（1920/1280/768/390） | Playwright + `/usr/bin/google-chrome` 4 屏宽 × 4 视图 16 次布局测量均 0 溢出、0 控制台报错及截图目视核查 | `crates/web/spa/dist/` |

- 格式与 Clippy：受影响 crate `cargo fmt --all -- --check`、`cargo clippy` 均 `-D warnings` 零警告通过。
- 测试范围：仅运行本次改动及直接影响链路的定向测试（遵循 `rules/02-regression-gate.md`）；另记录既有无关路由 `/api/config`（`compat/mod.rs`）在 `public_control_routes_have_platform_catalog_ownership` 中已有未登记问题，未越界改动。
