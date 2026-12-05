Commit: d0e87cbca

# agent 模块

`opencoder-agent` 节点入口：稳定 Host（`host`）与独立版本 Runtime（`runtime`）；缺省 `run` 为单进程节点循环
（`--remote` 必填），binarytime/runc 依赖链只在此二进制链接。Windows 的 `opencoder-agent --remote`
提供原生 Operator 节点，安装与运行见 [Windows](../../../features/platform/windows/index.md)。

## 索引
- [main.rs](../../../crates/agent/src/main.rs) — 二进制入口与子命令（host / runtime / run / 内部 `internal-process-supervisor` / `storage migrate-layout`）
- [host/mod.rs](../../../crates/agent/src/host/mod.rs) — Host 装配与 fleet channel
- [host/service.rs](../../../crates/agent/src/host/service.rs) — 维护命令中继与索引上报（`index_changes`）
- [host/client.rs](../../../crates/agent/src/host/client.rs) — 按 Runtime 归属的 RPC 转发，只读结果复用 result_reader；
  HTTP 客户端 builder 级 300s 背压超时（`HTTP_BACKSTOP`，调用点经 `RequestBuilder::timeout` 给出更紧预算）
- [host/lifecycle.rs](../../../crates/agent/src/host/lifecycle.rs)（含 `lifecycle/activity.rs`）— retired Runtime 回收
- [host/runtime.rs](../../../crates/agent/src/host/runtime.rs) — Runtime inventory 状态查询
- [host/inventory/](../../../crates/agent/src/host/inventory/mod.rs) — 各 Runtime 清单变化的增量获取
- [host/deployment.rs](../../../crates/agent/src/host/deployment.rs)、[host/admission.rs](../../../crates/agent/src/host/admission.rs) —
  发布边界（特权 Host 只启动已安装的 release job 模板）与准入边界（按 Runtime 限制冷创建）
- [executor.rs](../../../crates/agent/src/executor.rs) — Runtime 工作线程上限，降低空闲堆驻留
- [storage.rs](../../../crates/agent/src/storage.rs) — 数据目录布局迁移
- [host/tests/](../../../crates/agent/src/host/tests/forwarding.rs) — 转发、休眠、HTTP 背压、清单变化等内联回归

## 相关
- [worker](../../execution/worker/index.md) — 转发目标与 result_reader 生产者
- [dag-runtime](../../workflow/dag-runtime/index.md) — 节点 DAG 执行；历史：[阶段二控制面与传输层加固](../../../features/changelog/2026-11-21/phase-two-hardening.md)
