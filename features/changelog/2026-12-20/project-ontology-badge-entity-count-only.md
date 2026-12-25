# 项目 Ontology 关联摘要仅展示实体数

一句话：将项目与子项的 Ontology 变更关联摘要统一精简为 `{count}实体`，不再在列表徽标、详情摘要、面板统计栏及冲突总览标签中展示关系数；后端接口、关系变更录入与明细表保持不变。

## 行为与实现

- `crates/web/spa/src/project/ontology/summaryBadge.jsx`：`OntologySummaryBadge` 统一展示 `{entity_count}实体`（与原有冲突状态标签并列），移除紧凑/展开态下的关系数文案与不再使用的 `compact` 开关；同步清理 `projectsTab.jsx` 与 `initiativesTab.jsx` 调用处的 `compact` 属性。
- `crates/web/spa/src/project/ontology/model.js`：`ontologySummarySearchText` 同步移除 `{relationship_count}关系`，使表格筛选检索词与展示一致。
- `crates/web/spa/src/project/ontology/panel.jsx` & `conflictsModal.jsx`：项目/子项 Ontology 面板顶部统计标签改为 `{entity_count}实体` 并移除关系数标签；全局冲突总览弹窗移除 `涉及关系` 标签，保留 `涉及实体` 与冲突明细列表。
- `crates/web/spa/dist/static/app.js`：重建 SPA 产物并通过零漂移校验。
- 无 Ontology 能力目录变更：未新增或修改公共能力、CLI、API 路由或响应结构。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| Ontology 摘要检索文案（不含关系数） | `normalizes summary/report payloads and computes search text & active conflict counts` | `crates/web/spa/src/project/ontology/model.test.js` |
| `OntologySummaryBadge`、面板统计栏与全局冲突总览不展示关系数 | `renders OntologySummaryBadge as entity count only without relationship counts`、`renders changed entities, relationships, drift/deleted badges, conflicts with filtering and jumps, and delete confirmation`、`displays global Ontology conflicts modal and jumps to conflicting project` | `crates/web/spa/src/project/ontology/panel.dom.test.jsx` |
| 项目列表 Ontology 列徽标显示 `2实体` | `shows Ontology change summary badges and opens global conflicts modal without disturbing filter toolbar` | `crates/web/spa/src/project/projectsTab.dom.test.jsx` |
| 项目总览与子项表回归 | `npx vitest run src/project/project.dom.test.jsx src/project/sorting/initiatives.dom.test.jsx`（2 files / 9 passed） | `crates/web/spa/src/project/project.dom.test.jsx`、`crates/web/spa/src/project/sorting/initiatives.dom.test.jsx` |
| SPA 构建、零漂移与内嵌白名单 | `npm run build`、`./scripts/check-spa-drift.sh`、`cargo test -p opencoder-web --lib html::`（5 passed） | `crates/web/src/html.rs` |

- 定向回归：`npx vitest run src/project/ontology/model.test.js src/project/ontology/panel.dom.test.jsx src/project/projectsTab.dom.test.jsx` → 3 files / 14 passed；`npx vitest run src/project/project.dom.test.jsx src/project/sorting/initiatives.dom.test.jsx` → 2 files / 9 passed；`cargo test -p opencoder-web --lib html::` → 5 passed / 0 failed。
- Clippy：不适用（未修改 Rust 代码）。
- 测试范围：本次修改的项目工作台 Ontology 前端展示、直接调用页面、SPA 零漂移与内嵌校验；未运行全量测试。
