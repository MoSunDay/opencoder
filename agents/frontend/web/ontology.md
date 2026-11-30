Commit: 6c3491fd94ec48f28aa51058feb4dd7c9e3daf83

# Ontology 前端

TypeScript + React + antd 页面通过平台请求访问现有 Ontology API。图谱、详情与表单分别管理状态；环境和实体身份参与异步结果校验。

## 入口与共享状态

- [panels.tsx](../../../crates/web/spa/src/ontology/panels.tsx)、[env.tsx](../../../crates/web/spa/src/ontology/env.tsx)、[api.ts](../../../crates/web/spa/src/ontology/api.ts) 连接五个导航页面（图谱、实体、类型、关系、数据保鲜）与平台身份。页面固定使用 Server 初始化的 `debug` 数据空间，由平台请求地址确定 Server；不读取旧环境选择、不查询环境列表，也不暴露环境管理。写权限来自登录身份的角色，正文保存回执提供新 revision。
- [DraftGuard.tsx](../../../crates/web/spa/src/ontology/navigation/DraftGuard.tsx) 在 Shell 内登记草稿和保存状态，供关闭、导航、退出及浏览器离开检查使用。[ModalForm.tsx](../../../crates/web/spa/src/ontology/ui/ModalForm.tsx) 统一表单提交、错误保留与放弃确认。
- [admin/](../../../crates/web/spa/src/ontology/pages/admin) 提供列表筛选、资源读取状态和危险操作菜单。
- [cache/resourceCache.ts](../../../crates/web/spa/src/ontology/cache/resourceCache.ts) 是 Ontology 目录资源的模块级缓存：`resourceKey(env, name, ...flags)` 生成 `${env}:${name}[:flags]` 键，`loadResource` 合并进行中的请求并以 `{ force }` 强制刷新，失败不入缓存，`invalidateEnv(env, ...names)` 按前缀失效；`peekResource` 供 `useResource` 首帧读缓存。写入方（类型页、关系类型表单、目录面板）负责失效，缓存值统一保持接口返回的 `{ items }` 形状。涉及这些页面的测试须在 `beforeEach` 调用 `clearResourceCache()`。

## 图谱

- [GraphPage.tsx](../../../crates/web/spa/src/ontology/pages/graph/GraphPage.tsx)、[useGraphObservation.ts](../../../crates/web/spa/src/ontology/pages/graph/useGraphObservation.ts) 组织元数据、观测请求和最后成功结果，图谱请求固定启用 `expandNeighbors`；实体分页 `offset` 按本页实际条数推进（服务端可返回少于页大小的页），守护用例 `__tests__/useGraphObservation.test.tsx`；[aspects/](../../../crates/web/spa/src/ontology/pages/graph/aspects) 连接命名切面与自定义范围。元数据分两步：`loadCatalog` 先取实体类型（共享缓存）并置 `metadataReady`，拓扑请求随即可用；实体按 100 / 500 分页逐步发布，关系与关系类型并行补齐后置 `catalogReady`，`correctSelection` 修正范围并触发重新请求。加载器都是可直接调用的函数，`refresh()` 直接驱动加载并返回 Promise，因此可与其他刷新 `Promise.all` 组合，也可在异步 `act` 中等待；仅当刷新后需要修正范围时，由 `setSelection` 触发的 effect 发起拓扑请求，`refresh()` 不等待该次请求。类型表到达前 `changeSelection` 不剪除所选类型，阶段 A 到达后再校验。
- [observationMemory.ts](../../../crates/web/spa/src/ontology/pages/graph/session/observationMemory.ts) 按环境保存成功的范围与命名切面，恢复前以 `validSelectionTypes` 只按实体类型校验；中心与关系类型由 [observationSelection.ts](../../../crates/web/spa/src/ontology/pages/graph/observationSelection.ts) 的 `correctSelectionTypes`（仅类型已知时）与 `correctSelection`（目录齐全时）修正，无失效项时保持原引用、不重复请求；观测记录不保存邻居展开选项。
- [projection/model.ts](../../../crates/web/spa/src/ontology/pages/graph/projection/model.ts) 用纯函数选择画布节点和边，保留实际连接路径；[useProjection.ts](../../../crates/web/spa/src/ontology/pages/graph/projection/useProjection.ts) 管理展示预算。[ResultList.tsx](../../../crates/web/spa/src/ontology/pages/graph/projection/ResultList.tsx) 使用完整查询结果。
- [GraphCanvas.tsx](../../../crates/web/spa/src/ontology/pages/graph/GraphCanvas.tsx) 组织二维有向图、完整列表、展示预算和渲染失败回退，通过 `@ant-design/graphs` 的 FlowDirectionGraph 与 `@antv/g6` 渲染；[graphLifecycle.ts](../../../crates/web/spa/src/ontology/pages/graph/graphLifecycle.ts) 串行化异步渲染与销毁。相同数据刷新、加载与展开沿用同一画布和视口；切面和中心切换在布局完成后定位；搜索先补入目标及路径再定位。
- [canvas/](../../../crates/web/spa/src/ontology/pages/graph/canvas) 保留节点渲染、关系边、完整关系标签、工具栏、视口运行时和名称展示规则；画布展示预算与查询结果分开，起始最多 30 个节点、60 条边并可逐步展开。缩放、平移、放大画布及容器尺寸变化不改变查询范围，窗口或容器调整保留缩放与视口中心；隐藏视口暂停绘制，渲染失败保留完整列表并允许重试，关系名称完整换行。
- [details/](../../../crates/web/spa/src/ontology/pages/graph/details) 保存实体和关系详情的返回路径、标签及滚动位置，并支持以当前实体重新观测。

## 实体详情

- 实体详情可返回 `management`，标明平台生成的数据与原模块 CLI/API 入口。生成实体的基本信息、来源和定义属性只读；补充说明与自定义属性沿用编辑流程。同步生成的能力直接进入已有实体页和图谱切面。

- [EntityDetailDrawer.tsx](../../../crates/web/spa/src/ontology/pages/entityTypes/EntityDetailDrawer.tsx) 组织基本信息、普通属性、拓展信息、来源四个标签；正文按所选标签读取，草稿状态留在详情层。
- [EntityTypeDetailDrawer.tsx](../../../crates/web/spa/src/ontology/pages/entityTypes/EntityTypeDetailDrawer.tsx) 把类型详情拆为 `core`（属性定义、Action、实体类型缓存）与 `catalog`（全部实体、关系、关系类型缓存）两路资源：抽屉框架与属性 / Action 先渲染，实体与关系列表在后台补齐；关系变更只刷新 `catalog`。
- [useStructuredDrafts.ts](../../../crates/web/spa/src/ontology/pages/entityTypes/details/useStructuredDrafts.ts)、[useTextDrafts.ts](../../../crates/web/spa/src/ontology/pages/entityTypes/details/useTextDrafts.ts) 分别维护结构化值和正文的原值、草稿、版本与保存状态；环境、实体和请求代次共同阻止旧结果覆盖当前内容。提交成功后采用回执中的新版本，刷新失败仍保留已提交内容。
- [TextPreview.tsx](../../../crates/web/spa/src/ontology/pages/entityTypes/details/TextPreview.tsx) 区分 Markdown 与 HTML；HTML 使用隔离 iframe 和 CSP，源码编辑保留原格式。NFS 路径输入与读取出的正文分别保存。

## 实体页

实体页内容区为 Tabs【实体 | 目录】，默认「实体」：
[EntitiesPage.tsx](../../../crates/web/spa/src/ontology/pages/EntitiesPage.tsx)
的数据由
[entities/useEntitiesProgressive.ts](../../../crates/web/spa/src/ontology/pages/entities/useEntitiesProgressive.ts)
提供：首页 100 条与实体类型并行到达即渲染，后续分页（每页 500 条，`entityList.appendEntities` 去重）在后台追加并由
[ListFilters.tsx](../../../crates/web/spa/src/ontology/pages/admin/ListFilters.tsx)
显示「已加载 N 条」，目录信息（关系、关系类型缓存、目录树）并行补齐后才启用「目录」tab；三路各自保留错误（`error` / `moreError` / `catalogError`）与重试入口，`reload()` 重新执行整轮：期间保留已显示的行、类型与目录（表格只显示加载态，已打开的抽屉不关闭），首页到达后整体替换，失败保留旧行并显示错误。搜索、类型与状态筛选和分页
作用于全量列表；「所属目录」列用
[directoryModel.ts](../../../crates/web/spa/src/ontology/pages/directories/directoryModel.ts)
的 `entityDirectories` 把多个归属渲染为 Tag，点击 Tag 经 `focusDirectory`
切到「目录」tab 并聚焦该目录。「目录」tab 由
[DirectoryPanel.tsx](../../../crates/web/spa/src/ontology/pages/directories/DirectoryPanel.tsx)
组合 [DirectoryTree.tsx](../../../crates/web/spa/src/ontology/pages/directories/DirectoryTree.tsx)
与 [MembersPanel.tsx](../../../crates/web/spa/src/ontology/pages/directories/MembersPanel.tsx)：
`createRelationship` 挂载成员、`updateRelationship` 软删除移出。目录
管理行为口径以
[功能规则](../../../features/platform/ontology/index.md) 为准。实体的详情
沿用既有导航与草稿保护。

## 数据保鲜

- [FreshnessPage.tsx](../../../crates/web/spa/src/ontology/pages/FreshnessPage.tsx) 为导航「数据保鲜」页面，内容区为 Tabs【策略 | 运行 | 评审】；触发运行后自动切到「运行」tab 并聚焦新运行，tab 切换走草稿保护。列表、详情抽屉均为只读展示。
- [freshness/](../../../crates/web/spa/src/ontology/pages/freshness) 中 PolicyTable 列出策略（执行器、并发、回写属性，管理角色可创建、更新、软删除与触发运行），RunsTable 列出运行的状态与统计，ReviewQueue 按运行分组展示待评审候选与评审历史；[LevelBadge.tsx](../../../crates/web/spa/src/ontology/pages/freshness/LevelBadge.tsx) 与 [levels.ts](../../../crates/web/spa/src/ontology/pages/freshness/levels.ts) 提供级别阶梯的中文名称与配色。
- 评审流程：对成功且带候选的运行项提交通过或拒绝与备注；通过后实体的数据级别上升一级（confident 封顶），配置回写属性的策略同时生成新的正文版本，级别徽标即时反映新级别。
- 运行 tab 在存在排队中或运行中的运行时每 5 秒自动刷新，全部收敛后停止轮询。实体列表与详情抽屉均展示数据级别徽标。
- ReviewQueue 的运行项与评审记录先渲染，实体级别（全部实体的 `data_level`）作为独立资源在后台补齐，未到达时徽标显示占位。

## 验证与接缝

- 单元及 DOM 测试与上述模块相邻；[testSetup.ts](../../../crates/web/spa/src/ontology/testSetup.ts) 提供浏览器环境适配。
- [Ontology 浏览器验收](../../../scripts/acceptance/ontology/main.py)、[详情与图谱操作](../../../scripts/acceptance/ontology/experience.mjs) 使用独立 Server 和真实只读 NFS，检查草稿、图谱控制、观测恢复、列表定位及品牌一级导航（分类 tab）。
- [Ontology 服务](../../ontology/index.md) · [功能规则](../../../features/platform/ontology/index.md) · [Web 索引](index.md)
