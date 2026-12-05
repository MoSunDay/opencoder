Commit: 4a6a4181c3cce8359e1668735b4e69695a0daf2a

# ctl 模块

`opencoder-cli`：Server API 远程管理客户端，输出 JSON；本机 Turso Storage 维护命令本地执行、不走 HTTP。

## 索引

- `src/lib.rs` — clap 命令分发；`Storage(maintenance::StorageAction)`
  在 HTTP 装配前本地处理
- `src/http.rs` — `RequestPlan` + Bearer + 退出码（`exit_code`）
- [connection.rs](../../../crates/ctl/src/connection.rs)、
  [ctx.rs](../../../crates/ctl/src/ctx.rs) — 连接默认值与配置解析（文件/环境/参数）
- [maintenance/](../../../crates/ctl/src/maintenance/mod.rs) — `storage` 子命令组（Serve / Query / Backup / Checkpoint），
  检查/备份本机内嵌 Turso 数据库（`engine: turso`），底层 `opencoder_database::maintenance`：
  - `serve` 默认只读（不取维护租约，写者存活时仍可巡检），`--read-only` 为兼容 no-op；写入需显式 `--writable`
    （与 `--read-only` 互斥）。可写桥是离线维护：stdin 关闭前持有 `<db>.maintenance.lock` 独占租约，任一写者池存活时
    快速失败 "writers still active"；stdin 上回滚空闲超过 30s 的写事务（database crate `maintenance/bridge.rs` 的 `IDLE_WRITE_TX_LIMIT`）
  - `query` / `backup` 只读、不取租约；`checkpoint`（TRUNCATE）必须显式 `--writers-stopped`（clap `required`），
    取同一独占租约并持有到文件自包含。多写者 WAL 下 TUI / run / CLI 可并存，只有离线维护要求无写者
  - 契约回归 `tests/parse_storage.rs`（serve 默认只读 / `--read-only` no-op / `--writable` / 互斥 / `--writers-stopped` 必填）；
    Ontology `platform:storage` 条目与 CLI 语义同步（entrypoint 仅 `opencoder-cli storage --help`，无 HTTP API）：
    `crates/core/src/ontology/platform.rs` 的 `storage_entry_documents_read_only_default_and_stopped_writer_checkpoint` 与
    `crates/control/tests/ontology_catalog.rs` 的 `platform_storage_entry_synchronizes_read_only_default_and_checkpoint_gate`（含 `sync/check` 无漂移）；
    见 [changelog](../../../features/changelog/2026-11-28/database-multi-writer-wal-and-maintenance-lease.md)
- `src/cmd/` — 按域子命令（纯 `plan()` 映射：subcommand → `RequestPlan`）
- `src/cmd/ontology/` — Ontology 数据操作、检查与补同步；
  见 [Ontology CLI](../../../rules/09-ontology-capabilities.md)
- [cmd/brain.rs](../../../crates/ctl/src/cmd/brain.rs) — brain 子命令，与 Web 共用 API
- [cmd/project.rs](../../../crates/ctl/src/cmd/project.rs)、`src/cmd/project/` — 项目、专项与 TODO API 映射
  （comments / context / conversation / summary / tags / files）；任务文件见 [project_files](../../../crates/control/src/project_files)，
  概述 API 见 [web api_project/summary.rs](../../../crates/web/src/api_project/summary.rs)
- [cmd/dag.rs](../../../crates/ctl/src/cmd/dag.rs)、`cmd/dag_steps/`、
  [cmd/executions.rs](../../../crates/ctl/src/cmd/executions.rs) — DAG 与执行查询
- [cmd/mod.rs](../../../crates/ctl/src/cmd/mod.rs) — HTTP 结果到退出码的映射
- `tests/` — 子命令→RequestPlan 契约与集成 e2e

## 相关

- [brain](../../orchestration/brain/index.md)、[运行协议](../../../crates/control/src/api/brain_runs)
