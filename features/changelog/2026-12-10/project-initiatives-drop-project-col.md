# Project 详情内子项表格移除「所属项目」列

一句话：移除项目详情抽屉内子项表格（`ProjectInitiatives`）的「所属项目」列，释放空间给「子项」名称列并收敛横向滚动宽度；顶层「子项」Tab 表格、子项详情抽屉及表单中的所属项目信息保持不变。纯前端展示层改动，不涉及后端 API 或数据模型变更。

## 行为与实现

- `crates/web/spa/src/project/initiativesTab.jsx`：`initiativeColumns` 增加 `includeProject = true` 选项；顶层「子项」Tab 保持默认 `true` 继续展示「所属项目」列，传 `false` 时省略「所属项目」列并让「子项」名称列自适应吸收释放空间。
- `crates/web/spa/src/project/sorting/initiatives.jsx`：项目详情内子项表格调用 `initiativeColumns({ openInitiative, includeProject: false })`，并将 `scroll.x` 由 `1244` 收敛为 `864`（拖拽手柄 44 + 子项最小 300 + TODO 数 100 + 负责人 150 + 进度 170 + 操作 100）。
- `crates/web/spa/dist/static/app.js`：重建 SPA 产物并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 顶层子项表保留所属项目列、项目内子项表移除所属项目列 | `opens history from projects/initiatives/project-initiatives ...` | `crates/web/spa/src/project/sorting/initiatives.dom.test.jsx` |
| 项目详情子项表无所属项目列且顶层子项表保留所属项目列 | `initiative table and create/edit forms have no state, and retain TODO progress`、`project detail creates initiatives without state` | `crates/web/spa/src/project/views/initiativeStatus.dom.test.jsx` |
| 从项目进入子项列表无所属项目列 | `opens project progress, then the initiative board and TODO in full-width right-side drawers` | `crates/web/spa/src/project/project.dom.test.jsx` |
| 定向 Vitest 回归 | `npx vitest run src/project/sorting/initiatives.dom.test.jsx src/project/views/initiativeStatus.dom.test.jsx src/project/project.dom.test.jsx src/project/people/fields.dom.test.jsx src/project/model/table.test.jsx` → 5 files 22 passed | `crates/web/spa/src/project/` |
| SPA dist 契约 | `npm run build` + `scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |
| 内嵌 SPA 资产单测 | `cargo test -p opencoder-web html::` → 5 passed / 0 failed | `crates/web/src/html.rs` |
| Project 工作台四屏宽浏览器验收 | `CHROME_PATH=/usr/bin/google-chrome PROJECT_UI_ARTIFACTS=/tmp/opencoder-project-inner-table-ui node scripts/acceptance/project_workbench_ui.js` → `PASS`（1920/1280/768/390 无溢出、顶层子项表保留所属项目列、项目内子项表移除所属项目列且桌面端无横向滚动条、`page_errors: []`） | `scripts/acceptance/project_workbench_ui.js` |

- 定向回归：5 个 Vitest 测试文件 22 passed / 0 failed；`opencoder-web html::` 5 passed；`project_workbench_ui.js` PASS。
- Clippy：不适用（未修改 Rust 代码）。
- 构建产物指纹：`index.html` `6b144618fdffa7bc…`、`app.js` `1e44cfa4d84f1c8f…`、`app.css` `a7298c575329ae5c…`。
- 测试范围：本次修改及其直接影响的项目内子项表格、SPA 资产与 Project 工作台 UI 验收链路；未运行全量测试。
