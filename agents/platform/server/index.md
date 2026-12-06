Commit: 4a6a4181c3cce8359e1668735b4e69695a0daf2a

# server 模块

`opencoder-server` 舰队控制面二进制：Web 控制台、全局定义与调度，不做本地执行；
`--resources` / `--todo-resources` 时作为独立只读资源服务入口，不启动平台 Server。

## 索引

- [main.rs](../../../crates/server/src/main.rs) — 二进制装配与启动参数
  （`--web`、`--auth-enabled`、`--data-dir`、`--resources`、`--todo-resources`、`--build-info`）
- 能力复用 [control](../control/index.md)、[web](../../frontend/web/index.md)；
  资源导出（release/resources.rs）实现在 control 模块，见
  [control 索引](../control/index.md)；TODO 导出见
  [release/todo_resources.rs](../../../crates/control/src/release/todo_resources.rs)
- 资源画像：[resource-profile.md](resource-profile.md)（常驻资源实测、负载路径热点、风险分级、
  容量与监控建议；共享 HTTP 客户端与进程资源序列见 `crates/control/src/release/http.rs`、
  `crates/control/src/api/process_metrics.rs`）
- 发布部署：[rolling/config.py](../../../scripts/platform/rolling/config.py)（部署声明：持久根与服务设置）、
  [rolling/storage](../../../scripts/platform/rolling/storage/__init__.py)（持久部署根，外部源工作区只读）、
  [rolling/maintenance](../../../scripts/platform/rolling/maintenance/__init__.py)（停机升级与回滚，重开写入前允许恢复）
- 备份与数据归档：[rolling/backup.py](../../../scripts/platform/rolling/backup.py)、
  [data_archive.py](../../../scripts/platform/data_archive.py)（一致备份与隔离恢复）、
  [backup_files/scope.py](../../../scripts/platform/rolling/backup_files/scope.py)
- 就绪探针 [rolling/probes.py](../../../scripts/platform/rolling/probes.py)（要求候选的 DAG 容器内完成一次持久原生执行）；
  发布验收：[smooth_release/live.py](../../../scripts/acceptance/smooth_release/live.py)、
  [smooth_release/main.py](../../../scripts/acceptance/smooth_release/main.py)、
  [signal_release/main.py](../../../scripts/acceptance/signal_release/main.py)

维护升级不得改动源工作区等约束见 [DAG 执行约定](../../../rules/04-dag-execution-contract.md)。
