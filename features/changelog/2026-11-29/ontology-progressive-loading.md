# Ontology Web：目录资源共享缓存与请求合并，实体页 / 图谱 / 类型详情 / 评审队列渐进加载

一句话：实体类型、关系类型等目录资源改为模块级缓存（同键并发合并、失败不入缓存、写入按前缀失效），
类型页首帧展示缓存并在后台刷新；实体列表改走分页接口（首屏 100 条，后续每页 500 条后台追加），实体页、
图谱观测、实体类型详情抽屉和评审队列都按「先渲染可用部分、后台补齐」拆分，页面不再等待整个数据空间
加载完成；接口与 Rust 侧无改动。

## 背景与决策

- 原实现：实体页、图谱页、实体类型详情抽屉都先 `api.entities` 一次拉全量实体（500 条一页串行拼接），再与类型、
  关系、目录一起 `Promise.all`，任何一路慢都阻塞首屏；类型页每次挂载重新请求类型表。
- 决策：
  - 新增 `src/ontology/cache/resourceCache.ts`：键 `${env}:${name}[:flags]`，`loadResource` 合并进行中的请求、
    `{ force }` 强制刷新、失败不入缓存、失效后的进行中请求不回写；`invalidateEnv(env, ...names)` 按
    `${env}:${name}` 前缀失效（覆盖不同 flags 变体）。缓存值统一保持接口返回的 `{ items }` 形状，
    `useResource` 通过 `cacheKey` 首帧 `peekResource` 并后台刷新（`refreshing`）。
  - `api.entityPage(env, { offset, limit, includeDeleted })` 暴露既有分页接口；`entityList.appendEntities`
    按 ID 去重顺序追加，`api.entities` 内部改用它，全量读取只保留给必须全量的调用方。
  - 实体页：首页 100 条与类型并行到达即渲染，后续分页与目录信息（关系、关系类型缓存、目录树）并行后台补齐；
    三路错误（`实体加载失败` / `其余实体加载失败，已显示已加载部分`+「继续」 / `目录信息加载失败`）各自独立与重试。
  - 图谱：阶段 A 实体类型（缓存）→ `metadataReady`，恢复已保存范围只按类型校验（`validSelectionTypes`）并立即请求
    拓扑；阶段 B 实体分页逐步发布 + 关系 + 关系类型 → `catalogReady`，`correctSelection` 修正中心 / 关系类型，
    无失效项时保持原引用不重复请求。`refresh()` 直接驱动加载器并返回 Promise，可在异步 `act` 中等待。
  - 实体类型详情抽屉拆 `core`（属性、Action、类型缓存）/ `catalog`（实体、关系、关系类型缓存）两路；评审队列把
    实体级别徽标拆成独立资源，运行项与评审记录先渲染。
  - 写入方（类型页新增 / 停用、关系类型表单、目录面板、实体删除）按资源名失效缓存。

## 变更

| 区域 | 内容 |
|------|------|
| `crates/web/spa/src/ontology/cache/resourceCache.ts`（新） | `resourceKey` / `peekResource` / `loadResource` / `invalidateResource` / `invalidateEnv` / `clearEnv` / `clearResourceCache` |
| `crates/web/spa/src/ontology/entityList.ts`（新） | `appendEntities(previous, incoming)` 去重追加 |
| `crates/web/spa/src/ontology/api.ts` | 新增 `entityPage`；`entities` 改为基于 `entityPage` + `appendEntities` 逐页合并（纯函数返回新数组，调用方回赋） |
| `crates/web/spa/src/ontology/pages/admin/useResource.ts` | `cacheKey`：首帧读缓存、后台刷新（`refreshing`），`reload()` 强制刷新并回写缓存 |
| `crates/web/spa/src/ontology/pages/admin/ListFilters.tsx` | `loaded` 属性显示「已加载 N 条」 |
| `crates/web/spa/src/ontology/pages/entities/useEntitiesProgressive.ts`（新） | 实体页渐进加载 hook（首页 / 后台分页 / 目录信息三路，`reload` / `resume` / `retryCatalog`）；`reload` 期间保留已显示行、类型与目录，首页到达后整体替换，失败保留旧行并报错 |
| `crates/web/spa/src/ontology/pages/EntitiesPage.tsx` | 接入 hook、三路 Alert 与重试、目录列占位、「目录」tab 在目录信息到达前禁用、删除后按名失效缓存 |
| `crates/web/spa/src/ontology/pages/graph/useGraphObservation.ts` | 阶段 A/B 两步加载、`catalogReady` / `catalogLoading`、`refresh()` Promise；类型表到达前 `changeSelection` 不剪除所选类型 |
| `crates/web/spa/src/ontology/pages/graph/observationSelection.ts` | `SelectionMetadata`、`correctSelectionTypes`、`selectableRelationshipTypeIds`、`correctSelection`（引用保持） |
| `crates/web/spa/src/ontology/pages/graph/session/observationMemory.ts` | `validSelection` → `validSelectionTypes`（只按实体类型校验） |
| `crates/web/spa/src/ontology/pages/graph/GraphPage.tsx` | 刷新按钮加载态并入 `catalogLoading`；恢复按 `validSelectionTypes` |
| `crates/web/spa/src/ontology/pages/EntityTypesPage.tsx` / `RelationshipTypesPage.tsx` / `relationshipTypes/RelationshipTypeForm.tsx` | 类型表缓存优先 + 写入后 `invalidateEnv`；关系类型页从缓存读实体类型 |
| `crates/web/spa/src/ontology/pages/entityTypes/EntityTypeDetailDrawer.tsx` | `core` / `catalog` 两路资源 |
| `crates/web/spa/src/ontology/pages/freshness/ReviewQueue.tsx` | 运行项 / 评审记录先渲染，级别徽标独立资源后台补齐 |
| `features/platform/ontology/index.md`、`agents/frontend/web/ontology.md`、`repo-memory.md` | 渐进加载与缓存约定、测试 `beforeEach` 清缓存约定 |

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 缓存合并并发请求、复用结果；`force` 刷新仍合并进行中请求；失败不入缓存；前缀 / 跨环境失效；失效后进行中请求不回写 | `shares one in-flight request and reuses the resolved value` / `forces a fresh fetch while still joining an in-flight request` / `does not cache failures and lets the next call retry` / `invalidates by prefix and environment without touching other keys` / `does not write back an in-flight value that was invalidated` | `crates/web/spa/src/ontology/cache/resourceCache.test.ts` |
| `api.entities` 分页合并：逐页追加并按 ID 去重、短页停止、`include_deleted` 与环境编码进入 URL | `merges every page and drops duplicate ids` / `stops on a short page and honours the deleted flag` / `encodes the environment segment` | `crates/web/spa/src/ontology/api.test.ts` |
| `appendEntities` 按 ID 去重顺序追加、不改原数组；`incoming` 为空时返回同一引用 | `appendEntities` 3 例 | `crates/web/spa/src/ontology/entityList.test.ts` |
| 实体页首页立即渲染并追加后续分页（`已加载 100 条` → `匹配 101 条`）；后续分页失败保留已加载行并可「继续」；目录列占位、「目录」tab 禁用直到目录信息到达 | `renders the first page immediately and appends later pages` / `keeps loaded rows and resumes after a later page fails` / `keeps the directory column as a placeholder until the catalog arrives` | `crates/web/spa/src/ontology/pages/entities/EntitiesPage.test.tsx` |
| 实体页首屏、错误重试（`实体加载失败` / `重试`）、默认 tab、目录 Tag 聚焦、目录面板 | `shows all entities on first load and applies search` / `shows load errors and lets retry restore the list` / `keeps the entities tab active by default and hides the directory workspace` / `shows directory tags and focuses the directory tree on click` / `renders the directory panel from the directory tab` | `EntitiesPage.test.tsx` |
| 实体页 `reload` 期间保留已显示行与类型且 `loading` 为真，首页到达后整体替换；刷新失败保留旧行并给出错误 | `keeps the displayed rows while the new first page is pending, then replaces them` / `keeps the old rows and reports the error when the reload fails` | `crates/web/spa/src/ontology/pages/entities/useEntitiesProgressive.test.tsx` |
| 图谱：目录就绪后才判定加载完成；刷新剪除已删除中心 / 已删除实体类型及其依赖选择；卸载后旧分页请求不发布；拓扑失败后 `refresh()` 重新拉取分页与拓扑 | `prunes deleted centers when metadata refreshes` / `prunes deleted entity types with their dependent selections when metadata refreshes` / `does not publish an old metadata request after unmounting` / `reports graph errors and refreshes metadata on retry` / `keeps the chosen entity types before the type table arrives`（其余用例回归） | `crates/web/spa/src/ontology/pages/graph/__tests__/useGraphObservation.test.tsx` |
| 选择修正：无失效项保持引用；阶段 A 只剪类型；阶段 B 剪中心与关系类型；展开邻居时保留全部关系类型 | `selection correction` 4 例 | `crates/web/spa/src/ontology/pages/graph/__tests__/observationSelection.test.ts` |
| 观测记忆只按实体类型恢复、拒绝已删除 / 未知类型 | `restores a saved scope from entity types alone and rejects deleted or unknown types` / `isolates observation memory by ENV and rejects malformed state` | `crates/web/spa/src/ontology/pages/graph/session/observationMemory.test.ts` |
| GraphPage / 保存切面（恢复、切面 tab、抽屉、保存 / 覆盖 / 删除切面、多中心） | `GraphPage` 12 例 / `GraphPage saved observation` 6 例 | `graph/__tests__/GraphPage.test.tsx` / `graph/__tests__/GraphPageAspects.test.tsx` |
| 实体类型页缓存优先列表与类型详情抽屉两路资源（含嵌套实体详情内联编辑） | `EntityTypesPage 实体类型详情抽屉` 8 例 | `crates/web/spa/src/ontology/pages/entityTypes/EntityTypesPage.test.tsx` |
| `useResource` `cacheKey` 首帧读缓存、后台刷新不清空列表（每例从空缓存开始） | `EntityTypesPage 实体类型详情抽屉` 8 例 | `crates/web/spa/src/ontology/pages/entityTypes/EntityTypesPage.test.tsx` |
| 关系类型页从缓存读实体类型、筛选已知类型 | `RelationshipTypesPage` 4 例 | `crates/web/spa/src/ontology/pages/relationshipTypes/CreateRelationshipModal.test.tsx` |
| 评审队列运行项与评审记录先渲染，级别徽标独立资源后台补齐 | `queues review candidates with level badges and the review history` | `crates/web/spa/src/ontology/pages/FreshnessPage.dom.test.tsx` |
| ListFilters 匹配计数（「已加载 N 条」由 `EntitiesPage.test.tsx` 的分页用例断言） | `applies status and case-insensitive text together` | `crates/web/spa/src/ontology/pages/admin/ListFilters.test.ts` |
| Shell 页面注册（直接渲染 Ontology 面板） | `headerContract.dom.test.jsx` / `appNavigation.dom.test.jsx` 全部 | `crates/web/spa/src/shell/headerContract.dom.test.jsx` / `crates/web/spa/src/appNavigation.dom.test.jsx` |

- 定向回归（SPA，`crates/web/spa`；复审修复后重跑）：
  - `npx tsc -p tsconfig.ontology.json` → 通过。
  - `npx vitest run src/ontology/entityList.test.ts src/ontology/api.test.ts src/ontology/pages/entities/ src/ontology/pages/relationshipTypes/CreateRelationshipModal.test.tsx src/ontology/pages/FreshnessPage.dom.test.tsx` → 8 files / 27 passed / 0 failed。首轮 2 失败：`entityList.test.ts` 一例误把「同页内重复」也纳入去重预期（函数只对已显示行去重，改测试不改函数）；`EntitiesPage.test.tsx` 首例在并行 cargo 门禁（load 26+）下冷启动超过 5 s 默认超时，重跑通过，未改代码与超时。
  - `npx vitest run entityTypes/EntityTypesPage.test.tsx` → 1 file / 8 passed / 0 failed（75 s；其中「类型详情抽屉属性Tab展示属性定义并可新增」48.9 s，在 HEAD 上即约 52 s，属既有 jsdom 慢例）。
  - `npx vitest run src/ontology/pages/graph/__tests__/GraphPage.test.tsx src/ontology/pages/graph/__tests__/GraphPageAspects.test.tsx src/ontology/pages/graph/__tests__/useGraphObservation.test.tsx src/ontology/pages/graph/__tests__/observationSelection.test.ts` → 4 files / 39 passed / 0 failed（`useGraphObservation` 13 例，含新增「类型表到达前保留所选类型」）。
  - 变异核验：临时撤回三处修复（`api.entities` 回赋、`reload` 清空、`changeSelection` 守卫）各只跑对应新测试，均按预期失败（`expected [] to deeply equal [...]`），恢复后通过。
  - 上一轮已通过、本轮代码未变未重跑：`cache/resourceCache.test.ts`、`graph/session/observationMemory.test.ts`、`admin/ListFilters.test.ts`（与 `EntitiesPage` / 图谱用例合跑 8 files / 54 passed）、`src/shell/headerContract.dom.test.jsx` + `src/appNavigation.dom.test.jsx`（3 files / 47 passed）。
- Rust：未修改 Rust 源码，Clippy 不适用。
- 浏览器验收脚本 `scripts/acceptance/ontology/*.mjs` 需独立 Server，本轮未运行。
- 测试范围：本次修改及其直接影响的链路；未运行全量测试。

## 排查记录

- React 18.3 的 `act(async () => …)` 在回调 Promise 完成前不刷新 act 队列：若 `refresh()` 依赖 `setToken` 触发 effect
  才能完成，`await act(async () => { await refresh(); })` 会互相等待直至超时。加载器改为可直接调用的函数，
  `refresh()` / `reload()` 自行 `await`，不再经 effect 转一手。
- Testing Library 的 role 查询失败时会用 `prettyRoles` 枚举整棵 DOM 并经 jsdom `getComputedStyle` 判断可见性，
  大表格下一条错误消息要构造 50 s 以上，表现为「测试挂死」。antd 两字按钮会自动插空格（「继 续」），
  用精确名称 `getByRole("button", { name: "继续" })` 必然失败；按既有写法改用 `/继\s*续/`。
- 复审发现 `api.entities` 调用 `appendEntities(items, page.items)` 后丢弃了返回值：该函数是纯函数、返回新数组，`items` 因此永远为空，所有依赖全量实体的调用方都拿到空列表。页面测试全部 `vi.mock("../../api")` 替换了整个 `api` 对象，缺陷因此逃逸；修复为回赋返回值，并新增 `api.test.ts` 只 mock 底层 `apiJson`、按两页（500 + 2 条含重复 ID）断言合并结果与请求 URL。
- 同轮复审发现实体页 `reload()` 先清空行 / 类型 / 目录再请求，导致抽屉 `onChanged={reload}` 后 `open={Boolean(entity)}` 的抽屉被关闭一帧；首页到达时本就 `setItems(first.items)` 整体替换，`offset` 也已重置，故删除清空逻辑并补 hook 测试守住「reload 期间保留已显示行」。
- 缓存值形状必须一致：类型页曾把 `items` 数组写入 `entity-types` 键，抽屉按 `{ items }` 读取得到空类型列表，
  导致嵌套实体详情不再加载；统一为接口形状 `{ items }`。

## Impact Surface 披露

- 无 Ontology 变更：未新增 / 修改公共能力、CLI、API 或依赖；`entityPage` 只是既有分页接口的前端封装。
- `dist/`：`crates/web/spa/dist/static/app.js` 为当前源码（最后一次源码改动 19:51）的 `vite build` 产物，已含本功能，随本提交入库以消除 dist 漂移；线上生效仍需以本提交重建 server 二进制（SPA 由 `crates/web/src/html.rs` 编译期内嵌）。

## Related Docs

- [Ontology 功能规则](../../platform/ontology/index.md)
- [Ontology 前端](../../../agents/frontend/web/ontology.md)
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
