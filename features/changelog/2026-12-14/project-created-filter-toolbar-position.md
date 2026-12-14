# Project 列表创建时间筛选调整至清除筛选按钮旁

一句话：将 Project 表格顶部的「创建时间」范围筛选从工具栏最右侧移至「进行中 / 已归档 / 全部」与「清除全部列筛选」按钮旁，收拢筛选区并减少宽屏视觉跨度。

## 行为与实现

- `crates/web/spa/src/project/projectsTab.jsx`：将「创建时间」`DatePicker.RangePicker` 放回 `renderToolbar`，并去掉多余的嵌套 `<Space>`，使「新建项目」「状态筛选」「创建时间」「清除全部列筛选」直接复用 `.project-table-toolbar` 的 flex 排列与换行。
- `crates/web/spa/src/project/views/projectTable.jsx` & `project.css`：移除不再使用的 `renderToolbarEnd` 槽位与 `.project-table-toolbar-end` 右贴边样式。
- `crates/web/spa/dist/static/app.js` & `app.css`：重建 SPA 产物并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 状态筛选、创建时间筛选与清除全部列筛选 DOM 邻接顺序与筛选行为 | `defaults to active projects created within 7 days sorted by latest updated_at and combines status + created time filters` 等 5 项 | `crates/web/spa/src/project/projectsTab.dom.test.jsx` |
| 模型、表格日期范围与主题变量回归 | `npx vitest run src/project/projectsTab.dom.test.jsx src/project/model/projects.test.js src/project/model/table.test.jsx src/theme.test.js`（4 files / 37 passed） | 见左侧文件清单 |
| SPA 零漂移与内嵌白名单 | `./scripts/check-spa-drift.sh`、`cargo test -p opencoder-web --lib html::`（5 passed） | `crates/web/src/html.rs` |
| 四屏宽（1920/1280/768/390）工具栏邻接间距与交互验收 | `CHROME_PATH=/usr/bin/google-chrome PROJECT_UI_ARTIFACTS=/tmp/opencoder-project-ui-toolbar-adj node scripts/acceptance/project_workbench_ui.js`（PASS，`page_errors: []`） | `scripts/acceptance/project_workbench_ui.js` |

注：遵循定向测试规则，仅运行受影响的项目工作台前端、SPA 产物与浏览器验收链路，未运行全量测试。
