# Project 表格优化：加宽项目名称列并移除关注人列

一句话：移除项目模块各列表表格中的「关注人」列（表单编辑与详情抽屉内的关注人读写保持不变），并将释放出的宽度用于加宽项目名称相关列（「项目」「所属项目」）及对齐横向滚动宽度。纯前端展示层改动，不涉及后端 API 或数据模型变更。

## 行为与实现

- `crates/web/spa/src/project/people/fields.jsx`：`peopleColumns()` 仅保留「负责人」列（`width: 150`），移除「关注人」列（原 `width: 200`）；`PeopleSelect` / `PeopleFields` / `PeopleSummary` 保持不变，详情抽屉与新建/编辑表单继续支持展示与编辑关注人。
- `crates/web/spa/src/project/projectsTab.jsx`：项目表格「项目」列宽度由 `220` 调整为 `440`，`scroll.x` 由 `1350` 调整为 `1390`。
- `crates/web/spa/src/project/initiativesTab.jsx`：子项列定义 `initiativeColumns` 中「所属项目」列宽度由 `300` 调整为 `380`；子项表格 `scroll.x` 由 `1570` 调整为 `1450`。
- `crates/web/spa/src/project/sorting/initiatives.jsx`：项目内子项表格 `scroll.x` 由 `1964` 对齐为 `1244`。
- `crates/web/spa/src/project/todosTab.jsx`：TODO 表格「所属项目」列宽度由 `170` 调整为 `280`，`scroll.x` 由 `1530` 调整为 `1390`。
- `crates/web/spa/dist/static/app.js`：重建 SPA 产物并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 人员列移除关注人、详情与表单保留关注人 | `keeps only the owner column in tables while retaining followers in detail summaries` 等 4 例 | `crates/web/spa/src/project/people/fields.dom.test.jsx` |
| 项目 / 子项 / 项目内子项表无关注人列 | `opens history from projects/initiatives/project-initiatives ...` | `crates/web/spa/src/project/sorting/initiatives.dom.test.jsx` |
| 子项表无关注人列 | `initiative table and create/edit forms have no state, and retain TODO progress` | `crates/web/spa/src/project/views/initiativeStatus.dom.test.jsx` |
| 项目表与 TODO 表列宽及无关注人列 | `has three Overview table tabs and a global TODO table including unassigned work` | `crates/web/spa/src/project/project.dom.test.jsx` |
| Project 表格与编辑表单定向回归 | `npx vitest run src/project/people/fields.dom.test.jsx src/project/sorting/initiatives.dom.test.jsx src/project/views/initiativeStatus.dom.test.jsx src/project/project.dom.test.jsx src/project/model/table.test.jsx src/project/forms/editor.dom.test.jsx` → 6 files 27 passed | `crates/web/spa/src/project/` |
| SPA dist 契约 | `npm run build` + `scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |
| Project 工作台四屏宽浏览器验收 | `CHROME_PATH=/usr/bin/google-chrome-stable PROJECT_UI_ARTIFACTS=/tmp/opencoder-project-table-ui node scripts/acceptance/project_workbench_ui.js` → `PASS`（1920/1280/768/390 无溢出、三表含负责人列且无关注人列、桌面端项目列宽 ≥ 430px、项目 CRUD 保留关注人数据、`page_errors: []`） | `scripts/acceptance/project_workbench_ui.js` |

- 定向回归：6 个 Vitest 测试文件 27 passed / 0 failed；`project_workbench_ui.js` PASS。
- Clippy：不适用（未修改 Rust 代码）。
- 构建产物指纹：`index.html` `6b144618fdffa7bc…`、`app.js` `ef2ba9396b316174…`、`app.css` `a7298c575329ae5c…`。
- 测试范围：本次修改及其直接影响的 Project 表格与工作台 UI 验收链路；未运行全量测试。
