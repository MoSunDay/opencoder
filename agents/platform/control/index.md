Commit: d0e87cbca

# control 模块

平台控制面：节点接入、全局定义、执行索引与调度；不依赖会话或 workload 运行时。
Server 侧执行索引只保存五字段 `ExecutionIndex`（id / created_at / kind / node_id / status，
[core fleet/protocol.rs](../../../crates/core/src/fleet/protocol.rs)），不加明细字段。

## 索引

- [routes.rs](../../../crates/control/src/routes.rs) — 路由装配
  （`build_app_with_auth` 公共鉴权与机器凭据分置）
- `src/lib.rs` — 以 `#[path]` 挂载 `crates/web/src/` 共享 handler
  （api_agent_*、api_brain、api_dag_binaries*、api_project*、api_todo_* 等）；
  这些文件内的本地 `error_400/404/409/…` 构造不得改为 `crate::api::`：web 错误体为
  `{"ok":false,"error":…}`，control 经 `RpcReply::error` 为 `{"error":…}`，共享文件靠各自本地实现保持两侧 wire 形状
- [bootstrap.rs](../../../crates/control/src/bootstrap.rs) — control.db / definitions.db
  / ontology.db 装配与就绪检查
- `src/role_gate.rs` — 角色门禁
- `src/transport/hub.rs` — Node WS Hub（协议校验、RPC）：`call_with_timeout` 超时即
  `release_claim` 回收 pending 槽位与容量声明，迟到回复由 `resolve` 丢弃（慢节点不能耗尽全局派发上限）；
  `reconcile_reservations` 按持久 Pending 集释放孤儿预留（预留带 `at_ms`，150s 宽限窗防 reserve-先于-持久化竞态误删）
- [transport/reconcile.rs](../../../crates/control/src/transport/reconcile.rs) — 预留对账周期任务（60s；Pending 整页 ≥10000 跳过防误删），
  与开机重预留及 acknowledge / release_claim / unregister 三条释放路径互补
- `src/transport/socket.rs`、`socket_io.rs` — 连接帧处理、心跳与背压写出
- `src/transport/report.rs`、`socket_report/` — 索引报告提交与逐批确认
- `src/transport/layered_tests.rs`、`layered_tests/` — 分层 wake 的 generation 栅栏测试
- [api/session.rs](../../../crates/control/src/api/session.rs) — 会话执行面
  （`?kind=operator|agent` 泳道）
- `src/api/executions/` — 首轮提交、结果读取、能力要求与私有文件合同；执行定义可声明可选
  `memory_estimate_bytes`（非负整数字节，缺省/null 不约束），受理选点时作为硬性内存约束
  （节点未上报内存则不约束，所有节点可用内存都不足时受理为 503；见 [规则 06](../../../rules/06-brain-scheduling-contract.md)）；
  定义形态三种：DAG 放在信封顶层（与 `spec` 并列，`POST /api/dag/defs` 持久化，仅改预估也算编辑，再次保存省略即清空；
  非法值 400，裸 `spec` 携带该键仍 400），Team 为类型化字段（`POST /api/teams` 持久化，内联 `input.definition` 同样适用，
  解析重序列化时保留；非法值 422），Todos 内联 `input.spec` 顶层（`WorkflowSpec` 解码仅校验不重写，原样到达节点）；
  三者均随 Assignment 到达节点（submit / results / capabilities / private_context）。
  SPA：定义编辑器以独立字段回传当前预估（`crates/web/spa/src/dag/defEditor.jsx`，留空保存 = 显式清除、非整数字节本地拒绝；
  信封组装 `dag/definitionEnvelope.js`），内嵌 dist 随下次重建带上该修复
- [api/resource_admission/](../../../crates/control/src/api/resource_admission/mod.rs) — 外部资源提供方准入、查询与释放
- `src/api/users.rs`、`api/users/tokens.rs` — 用户与独立 Token 管理
- `src/api/project/`、`api/project.rs`、`api/project_links/` — Project 中继与 TODO 执行/能力引用
- `src/api/compat/` — 兼容路由（workflows / dag_instances / sessions / todo_review）
- `src/api/brain_runs/` — Brain 计划与运行（`v4/` 语义锚点：agents/brain）；`tui.rs` TUI 能力目录投影；
  `attachments/` 通用图片附件上传与读取
- [api/stream.rs](../../../crates/control/src/api/stream.rs)、`api/streaming/` — SSE 与实例中继；
  [api/stream/fanout.rs](../../../crates/control/src/api/stream/fanout.rs) — 同流同游标观看者共享单轮询（`(StreamKey, 游标)` 分组、广播、末位离开即停）
- `src/api/catalog.rs` — 节点/定义目录
- `src/api/settings/` — Harness 与节点调度配置（Maintenance RPC 转发）
- `src/api/admission.rs` — `/api/ready` 准入与就绪快照
- `src/scheduler.rs`、`src/scheduler/`、`api/schedules/` — cron 调度与定义 CRUD；
  `api/scheduler_metrics.rs` 调度总览（`/metrics` 另含 `api/process_metrics.rs` 的进程 CPU/RSS 序列，
  `/proc/self` 解析为纯函数、仅 Linux 生效、缺失即省略系列）；`src/seed_schedules.rs` 遗留 `schedules.json` 导入（仅 `schedules` 表为空时作种子，不合并）
- `src/catalog_guard/` — DAG / 二进制 / 能力 / Agent 目录写入与删除保护
- `src/ontology.rs`、`src/ontology_catalog/` — `/api/ontology` 挂载与 Brain 目录→Ontology 同步
- `src/project_files/` — TODO 文件 HTTP 操作
- [release/resources.rs](../../../crates/control/src/release/resources.rs)、`src/resource_scope.rs`、
  [release/todo_resources.rs](../../../crates/control/src/release/todo_resources.rs) — 资源服务配置与只读 NFS 导出（含独立 TODO 资源服务）
- [release/outbox.rs](../../../crates/control/src/release/outbox.rs)、`outbox/` — 派发外发箱、退避恢复与资源任务
- [release/http.rs](../../../crates/control/src/release/http.rs) — 进程级共享 loopback HTTP 客户端
  （`AppState.http` 注入 proxy / 退役中继 / 发布信号投递；连接与请求超时、池参数集中声明，不再按请求构建）
- `src/release/ontology_schema/` — 共享 Ontology 结构启动核验
- `tests/e2e/` — 集成测试（`layered_api`、`schedule_api` 家族）

## 相关

- [agents/node](../node/index.md)、[agents/worker](../../execution/worker/index.md)
- [dag-binary](../../workflow/dag-binary/index.md)、[DAG 执行约定](../../../rules/04-dag-execution-contract.md)
- [agents/brain](../../orchestration/brain/index.md)、[运行协议](../../../crates/control/src/api/brain_runs)
- 历史：[阶段二控制面与传输层加固](../../../features/changelog/2026-11-21/phase-two-hardening.md)
