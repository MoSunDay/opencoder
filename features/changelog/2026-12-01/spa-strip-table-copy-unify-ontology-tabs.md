# SPA 列表页去表格上方文案 + Ontology tabs 对齐图谱样式

一句话：按线上目视反馈，去掉 Ontology 四个列表页 DataTable 上方的标题文案与 Tag 页 / Brain 运行历史
工具条的说明文案；实体页与数据保鲜页的 Tabs 套用图谱页（`.graph-workspace`）同款 tab 样式（导航条
紧贴内容、窄屏收紧标签留白）。纯展示层改动，无数据与交互逻辑变化。

## 行为与实现

- 去掉 `DataTable` 调用处的 `headerTitle`（表格上方 strong 文本，`ontology/ui/tables.tsx` 渲染）：
  实体页「全部实体」、实体类型页「实体类型」、关系类型页「关系类型」、数据保鲜页
  「全部保鲜策略」（`freshness/PolicyTable.tsx`）及同页其余 tab 的同款标题——「最近运行」
  （`RunsTable.tsx`）、「待评审候选」与「评审记录」（`ReviewQueue.tsx`）。工具条（新建 / 刷新 / 筛选）
  保留在原位；实体类型详情抽屉内的三处小节标题（实体 / 属性定义 / 关系）不在本次范围。
- Tag 页（`project/tags/tab.jsx`）：删除「全局 Tag 在所有项目、子项及未归属 TODO 中可用；同名时子项
  优先，其次项目，最后全局。」说明文本，「新建 Tag」按钮保留；清理未再使用的 `Typography` import。
- Brain 运行历史（`brain/workbench/history/index.jsx`）：删除工具条说明「按创建时间倒序 · 每次执行
  独立记录」，「刷新运行」按钮保留。
- tabs 样式统一：`ontology/styles.css` 新增 `.oc-page .ontology-tabs` 规则（nav 间距 8px；≤767px 时
  6px 且标签 padding-block 8px），数值取自图谱页 `.graph-workspace` 的 tab 规则；实体页与数据保鲜页
  的 `Tabs` 加 `className="ontology-tabs"`。图谱页自身样式不变。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 改动组件定向回归 | `tab.dom.test.jsx`、`history.dom.test.jsx`、`FreshnessPage.dom.test.tsx`、`EntityTypesPage.test.tsx` → 4 files 20 passed | `crates/web/spa/src/project/tags/`、`src/brain/workbench/history/`、`src/ontology/pages/` |
| Ontology 类型检查 | `npm run typecheck:ontology` 通过 | `tsconfig.ontology.json` |
| dist 契约 | `npm run build` + `scripts/check-spa-drift.sh` → `spa dist: no drift` | 环境 |
| 四宽响应式门禁 | 1920 / 1280 / 768 / 390 全部 exit 0、17/17 页、`fixture_misses=[]`、`page_errors=[]`、0 溢出；改动页面（Tag 及弹窗、Ontology 四页及 tab/overlay、大脑调度及 tab）逐一核验 overflow=false | `/tmp/uitest/theme-rollback/responsive2-*/receipt.json` |
| 文案移除核验 | dist 产物 grep「全部保鲜策略 / 按创建时间倒序 / 全局 Tag 在所有项目」= 0；`ontology-tabs` 类在 app.js / app.css 中存在 | 环境 |

- 门禁所测 dist 指纹：`app.js` `e4f4caae8024770b…`、`app.css` `6b8c44bc6982d52b…`、
  `index.html` `6b144618fdffa7bc…`。
- 未运行全量 SPA 测试与 Rust 测试；本改动不触及 Rust 侧，无需 Clippy。
