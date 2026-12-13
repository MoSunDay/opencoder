# Project 列表新增创建时间范围检索（默认近 7 天）

一句话：在 Project 表格顶部工具栏最右侧新增「创建时间」范围检索（默认近 7 天，支持快捷预设与清除），与「进行中 / 已归档 / 全部」状态筛选组合生效。纯前端展示层改动，不涉及后端 API 或数据模型变更。

## 行为与实现

- `crates/web/spa/src/project/model/projects.js`：新增 `DEFAULT_PROJECT_CREATED_DAYS = 7`、`PROJECT_EXTRA_FILTERS`、`projectCreatedRangeForDays`、`defaultProjectFilters`、`projectCreatedRangePickerValue`、`projectCreatedRangeSelection` 与 `PROJECT_CREATED_RANGE_PRESETS`（今天 / 近 7 天 / 近 30 天 / 近 90 天）纯函数及不可变常量。
- `crates/web/spa/src/project/views/projectTable.jsx`：支持 `extraFilters`（非表格列筛选定义参与过滤、激活态与清空）及 `renderToolbarEnd`（工具栏最右侧槽位）；规范化日期范围筛选的起止边界至完整自然日（`startOf('day')` ~ `endOf('day')`），空/非法时间戳在激活日期过滤时不误命中。
- `crates/web/spa/src/project/projectsTab.jsx` & `project.css`：在工具栏最右侧放置「创建时间」`DatePicker.RangePicker`（默认近 7 天，支持清除与快捷预设），与「项目状态筛选」和列搜索联动；`≤640px` 窄屏自动换行铺满宽度，无横向溢出。
- `crates/web/spa/dist/static/app.js` & `app.css`：重建 SPA 产物并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 默认筛选、近 N 天起止区间、日期转换与快捷预设纯函数 | `maps project status labels and filter selections consistently`、`computes inclusive created-time ranges, picker conversions, and presets`、`orders projects by updated_at descending with deterministic tie-breaking and without mutating input` | `crates/web/spa/src/project/model/projects.test.js` |
| 日期起止自然日归整、空值拒绝与不可变清理 | `filters text, multiple tags, inclusive numeric ranges and complete date days`、`detects empty filter values and removes cleared keys immutably` | `crates/web/spa/src/project/model/table.test.jsx` |
| 项目列表默认进行中+近7天、状态+时间组合过滤、预设切换、双向同步、全量清除与刷新保留 | `defaults to active projects created within 7 days sorted by latest updated_at and combines status + created time filters`、`filters by custom created date range via presets and syncs with status filter`、`syncs the status column search filter with the toolbar and clears both status and created filters cleanly`、`toggles updated_at column sort order between descending and ascending`、`distinguishes filtered-empty state from truly empty project list and preserves status and date range across refresh` | `crates/web/spa/src/project/projectsTab.dom.test.jsx` |
| 项目面板、导航、子项排序历史与主题变量定向回归 | `npx vitest run src/project/model/projects.test.js src/project/model/table.test.jsx src/project/projectsTab.dom.test.jsx src/project/project.dom.test.jsx src/project/navigation/navigation.dom.test.jsx src/project/sorting/initiatives.dom.test.jsx src/theme.test.js`（7 files / 57 passed） | 见左侧文件清单 |
| SPA 零漂移与内嵌资源白名单 | `./scripts/check-spa-drift.sh`、`cargo test -p opencoder-web --lib html::`（5 passed） | `crates/web/src/html.rs` |
| 实机浏览器四屏宽（1920/1280/768/390）、右对齐布局与状态+时间筛选验收 | `CHROME_PATH=/usr/bin/google-chrome PROJECT_UI_ARTIFACTS=/tmp/opencoder-project-ui-created-filter node scripts/acceptance/project_workbench_ui.js`、`CHROME_PATH=/usr/bin/google-chrome node scripts/acceptance/project/navigation.js /tmp/opencoder-project-nav-created-filter`（PASS，`page_errors: []`） | `scripts/acceptance/project_workbench_ui.js`、`scripts/acceptance/project/navigation.js` |

注：遵循定向测试规则，仅运行受影响的项目工作台前端、SPA 产物与浏览器验收链路，未运行全量测试。
