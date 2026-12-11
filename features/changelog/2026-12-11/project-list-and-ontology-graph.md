# Project 列表状态筛选与更新时间倒序 + Ontology 图谱自动居中适配缩放

一句话：优化 Project 项目列表与 Ontology 图谱画布的默认展示体验——项目列表默认仅显示「进行中」项目并按最近更新时间倒序排列，工具栏快捷状态筛选与表格「状态」列搜索双向同步；Ontology 图谱在加载、切换切面、拓扑变化及由隐藏转可见时自动居中并选取合适缩放比例。纯前端展示层改动，不涉及后端 API 或数据模型变更。

## 行为与实现

- `crates/web/spa/src/project/model/projects.js`：新增纯函数投影与口径模块（`DEFAULT_PROJECT_FILTERS`、`PROJECT_STATUS_OPTIONS`、`PROJECT_STATUS_FILTER_OPTIONS`、`projectStatusLabel`、`projectStatusFilterValue`、`projectStatusFilterSelection`、`compareProjectsByUpdatedAsc`、`compareProjectsByUpdatedDesc`、`projectRows`），默认按 `updated_at` 倒序（再按 `created_at` 倒序、`id` 升序稳定决胜）且不修改原数组。
- `crates/web/spa/src/project/views/projectTable.jsx`：支持 `defaultFilters`、`renderToolbar`、`filteredEmptyText`；新增纯函数 `hasFilterValue` / `applyFilterValue`，提交空筛选值时清理对应筛选键，避免列筛选图标残留激活态。
- `crates/web/spa/src/project/projectsTab.jsx` & `project.css`：接入 `defaultFilters={{ status: ['进行中'] }}` 与工具栏 `Segmented` 状态筛选（进行中 / 已归档 / 全部），与「状态」列搜索共享同一筛选状态；「状态」列显式提供固定选项与状态色标；「更新时间」列启用 `sorter`（`sortDirections: ['descend', 'ascend']`、`defaultSortOrder: 'descend'`），区分空列表与筛选无匹配文案。
- `crates/web/spa/src/ontology/pages/graph/canvas/presentation.ts`：新增 `AUTO_FRAME_MIN_ZOOM = 0.4`、`AUTO_FRAME_MAX_ZOOM = 1`、`AUTO_FRAME_PADDING = 36` 及纯函数 `resolveAutoFrame`、`graphFrameKey`。
- `crates/web/spa/src/ontology/pages/graph/canvas/useCanvasRuntime.ts` & `GraphCanvas.tsx`：将图谱内边距调整为 `36px`；统一初次加载、切换切面、自定义观测拓扑变化、容器由隐藏转可见及点击「自动取景」的取景路径——同步画布尺寸、执行 `fitView`，将缩放收敛至 `[0.4, 1.0]` 舒适区间并调用 `fitCenter` 居中全图，同时在同图刷新或用户手动缩放后调整视口大小时保留用户缩放。
- `crates/web/spa/dist/static/app.js` & `app.css`：重建 SPA 产物并通过零漂移校验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 项目状态口径与 `updated_at` 倒序纯函数 | `maps project status labels and filter selections consistently`、`orders projects by updated_at descending with deterministic tie-breaking and without mutating input` | `crates/web/spa/src/project/model/projects.test.js` |
| 表格空筛选值判定与不可变清理 | `detects empty filter values and removes cleared keys immutably` | `crates/web/spa/src/project/model/table.test.jsx` |
| 项目列表默认进行中过滤、双向同步、排序切换、空态区分与刷新保留 | `defaults to active projects sorted by latest updated_at and switches status via toolbar`、`syncs the status column search filter with the toolbar and clears all filters cleanly`、`toggles updated_at column sort order between descending and ascending`、`distinguishes filtered-empty state from truly empty project list and preserves status across refresh` | `crates/web/spa/src/project/projectsTab.dom.test.jsx` |
| Ontology 图谱自动居中、缩放上下限约束、拓扑变更重取景与隐藏转可见重取景 | `auto-frames a switched aspect using fitted zoom when in comfortable range`、`caps oversized fit zoom to 100 percent and centers the whole graph`、`clamps overly shrunk huge graphs to minimum readable zoom and centers the whole graph`、`re-frames automatically when displayed graph topology changes in custom observation`、`updates canvas dimensions when its container changes without a window resize`、`chooses a visible center and resolves auto-frame zoom bounds purely` | `crates/web/spa/src/ontology/pages/graph/__tests__/GraphCanvas.test.tsx` |
| Ontology TypeScript 类型检查 | `npm run typecheck:ontology` → 0 errors | `crates/web/spa/tsconfig.ontology.json` |
| 定向 Vitest 回归 | 11 files 64 passed / 0 failed | `crates/web/spa/src/{project,ontology/pages/graph}/` |
| SPA dist 契约 | `scripts/build-spa.sh` + `scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |
| 内嵌 SPA 资产单测 | `cargo test -p opencoder-web --lib html::` → 5 passed / 0 failed | `crates/web/src/html.rs` |
| Project 工作台四屏宽浏览器验收 | `CHROME_PATH=/usr/bin/google-chrome PROJECT_UI_ARTIFACTS=/tmp/opencoder-project-list-ui node scripts/acceptance/project_workbench_ui.js` → `PASS`（含默认仅显示进行中、按 `updated_at` 倒序、状态列筛选与工具栏同步、`page_errors: []`） | `scripts/acceptance/project_workbench_ui.js` |
| Ontology 图谱实机浏览器居中与缩放验收 | Playwright Chromium 验证 2/10/28 节点拓扑与 1920/1280/768/390 屏宽：`offsetX=0, offsetY=0`、缩放分别为 100%/75%/40%、无溢出、`page_errors: []` | 临时验收脚本 |

- 定向回归：11 个 Vitest 测试文件 64 passed / 0 failed；`typecheck:ontology` 通过；`opencoder-web --lib html::` 5 passed；`project_workbench_ui.js` PASS；Ontology 图谱多规模与四屏宽浏览器校验 PASS。
- Clippy：不适用（未修改 Rust 代码）。
- 构建产物指纹：`index.html` `6b144618fdffa7bc…`、`app.js` `d59395d75f279716…`、`app.css` `11618ed6589f7ad8…`。
- 测试范围：本次修改及其直接影响的 Project 项目列表、Ontology 图谱画布与 SPA 资产链路；未运行全量测试。
