Commit: 4a6a4181c3cce8359e1668735b4e69695a0daf2a

# ontology 模块

类型、实体、关系、图谱切面、属性正文与向量的独立存储及 HTTP 接口；版本 Server 持有数据库
（内嵌 turso 引擎，经 `opencoder-database`），只读资源服务持有正文导出。

## 索引
- `crates/ontology/src/http.rs`、`api/mod.rs` — `/api/ontology` 路由与
  `AppState::open/ready/drained` 生命周期
- `crates/ontology/src/database/schema/`、`database/store.rs` — 独立 `ontology.db`；Rust 与发布预检共用
  SQL 定义（`CONTRACT`）逐项比对；`SchemaPolicy::{InitializeEmpty,Validate,Maintenance}` 区分空库初始化、只校验与维护迁移
- `crates/ontology/src/mutations.rs` — 每请求独占连接与事务
- `crates/ontology/src/database/model/`、`domain/validation.rs` — 类型、属性、Action 配置、关系、
  切面、向量与 revision 校验
- `crates/ontology/src/text_store.rs`、`database/text_revision.rs` — UUID+revision 不可变正文路径
  （单份上限 `MAX_TEXT_BYTES` = 4 MiB）
- `crates/ontology/src/database/values.rs` — 结构化属性值、必填校验与 `intrinsic_complete`，
  按单个实体读取（详情与创建校验不整环境加载）
- `crates/ontology/src/api/graph/` — 有向范围、多跳中心与邻居
- `crates/ontology/src/api/directories.rs` — 目录树与目录创建/移动/更新；`validate_membership` 归属校验：
  目标须为活跃目录，目录节点保持单一父级（移动换父传 `allow_existing` 并查环），普通实体可归属多个目录、仅拒绝重复归属同一目录
- `crates/ontology/src/api/relationships.rs` — 关系读写；类型带 `is_directory_membership` 时
  创建关系先经 `validate_membership` 校验
- `crates/ontology/src/api/entity_creation.rs` — 实体创建（`store.rs::claim_creation` 按 request_id+指纹
  幂等）；携带 `directory_id` 时校验活跃目录并在同一事务补建「目录归属」关系，创建实体即自动入目录
- `crates/ontology/src/database/seeding.rs` — 环境种子：系统「目录」实体类型、根目录实体与
  `belongs_to` 等系统关系类型（`belongs_to` 标记 `is_directory_membership`）
- `crates/ontology/src/database/vectors.rs`、`api/vectors.rs` — 向量读写、非零向量校验与余弦搜索
- `crates/ontology/src/catalog.rs`、`database/catalog/` — 控制面能力快照的目录同步
- `crates/ontology/src/inspect.rs` — 无表结构变更的只读快照接缝 `AppState::inspect_snapshot`（含已软删除记录、排除 `revision=0` 占位、参与 `Active` 退休保护），供 Project 变更富化与冲突检测读取
- `crates/core/src/ontology/platform.rs` — 平台能力清单 `platform_capabilities`（`platform:<id>` 实体；`cli` 字段中
  `TUI /…` 为交互式斜杠命令，不是公共 CLI 域）；行为口径见 [Ontology 能力](../../features/platform/ontology/index.md)

## 测试
- `crates/ontology/tests/`：`storage_root.rs`（正文根绑定）、`storage.rs`（HTTP 存储）、`graph.rs`（图谱与权限）、
  `entity_lookup.rs`（实体查询范围）、`directory_membership.rs`（目录归属）、`catalog.rs`（能力目录同步）
- `crates/control/tests/`：`ontology.rs`（控制面与 NFS 导出）、`ontology_catalog.rs`、`ontology_freshness.rs`、
  `tui_catalog.rs`（`/api/tui/agent-capabilities` 读取 `platform:tui` 登记）

## 接缝
- [control](../platform/control/index.md) 初始化与角色门禁、就绪和退休生命周期；
  [core](../foundation/core/index.md) 提供配置与平台身份
- `crates/control/src/ontology.rs` — 正文根校验与 `ontology` 只读 NFS 导出
- `crates/control/src/ontology_catalog/` — 能力目录同步（`sync.rs` 启动/变更触发与 30 秒检查、空闲连续命中退避到 300s、`api.rs` 查询与同步路由）；
  `crates/control/src/api/brain_runs/tui.rs` — `/api/tui/agent-capabilities`，TUI 复用此查询、不新增 HTTP 入口
- [Web 页面](../frontend/web/index.md) — 类型与表单位于 `crates/web/spa/src/ontology/`，图谱用 `@ant-design/graphs` + `@antv/g6`
  的二维有向图；实体类型/关系类型模块级缓存 `cache/resourceCache.ts`，实体分页 `api.ts::entityPage` 与
  `pages/entities/useEntitiesProgressive.ts`（首屏 100、后续每页 500），页面测试在 `beforeEach` 调 `clearResourceCache()`
- [Server 与备份](../platform/server/index.md) 同时保存数据库和正文；维护升级见
  [发布约定](../../scripts/acceptance/smooth_release/main.py)
- `crates/database/src/lib.rs` — `opencoder-database` 独立读写执行器；全部 ontology 写路径经
  `busy::begin_with_retry` 有界 Busy 重试取跨进程写锁（mutations.rs / catalog.rs / schema /
  freshness.rs），store 经 `ConnectionLease` 共用同一 crate

## 数据保鲜
- `crates/ontology/src/domain/freshness.rs` — 纯域：`DataLevel` 四级阶梯（draft→confident，serde 默认 draft，
  实体 body 内 `data_level`）、策略/运行/评审类型与结算规则，限额 `MAX_CONCURRENCY`=30、`MAX_RUN_ITEMS`=500、
  `MAX_CANDIDATE_CHARS`=8000；`domain/types.rs` 实体携带 `data_level`
- `crates/ontology/src/database/freshness.rs`、`freshness_review.rs` — 三张 JSON 正文表
  （policies/runs/reviews）读写与单事务评审（重复 409、目录托管保护、回写正文版本、级别 +1）
- `crates/ontology/src/api/freshness.rs` — `/api/ontology/envs/:env/freshness/*` 数据平面路由，写入
  `require_manage`；`crates/ontology/src/freshness.rs` — `AppState::freshness` 操作面，运行仅经此创建与更新
- 控制面对应实现 `crates/control/src/ontology_freshness/`（`api.rs` 触发路由、`orchestrator.rs` 派发编排、`reconcile.rs` 重启回收）；
  不变量与限额口径以 [功能规则](../../features/platform/ontology/index.md) 的「数据保鲜」为准

## 相关
- [Ontology 能力](../../features/platform/ontology/index.md)
