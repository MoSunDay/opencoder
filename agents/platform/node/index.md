Commit: 6c3491fd94ec48f28aa51058feb4dd7c9e3daf83

# node 模块

节点侧运行时：出站 WebSocket 向中心 Server 注册、心跳、RPC 与报告，本地执行派发任务并回传事件。
仅依赖 core/llm/session/store，不拉入 HTTP 服务栈。

## 索引

- `src/lib.rs` — 节点装配入口
- `src/runner.rs` — 注册与心跳主循环：认领派发任务、逐个本地执行
- `src/executor.rs` — 单任务执行（session 公共原语）；`src/batcher.rs` — 节点→服务器事件批处理（纯累积逻辑，无 IO）
- `src/control.rs` — 节点侧控制面（`fetch_messages` 控制任务）；`src/uplink.rs` — REST 上行（共享 Bearer）
- [fleet/mod.rs](../../../crates/node/src/fleet/mod.rs) — 出站多路复用传输与 `NodeService` trait
- [fleet/client.rs](../../../crates/node/src/fleet/client.rs) — Bearer WS 注册、心跳及
  连接内 RPC/报告调度
- [fleet/client/report.rs](../../../crates/node/src/fleet/client/report.rs) — 有界报告游标与逐批发送
- [fleet/cpu.rs](../../../crates/node/src/fleet/cpu.rs)、[fleet/memory.rs](../../../crates/node/src/fleet/memory.rs) — 心跳用的 CPU 配额与内存容量/可用探测（cgroup 限额优先，否则宿主 procfs；
  纯解析函数带单测，探测失败上报 `None` = 未知，不按 0 处理）
- [fleet/client/skip.rs](../../../crates/node/src/fleet/client/skip.rs) — 快照对比纯函数
- [fleet/client/delta.rs](../../../crates/node/src/fleet/client/delta.rs) — 连接内增量基准
- `src/fleet/client/tests/` — 客户端测试（heartbeat / incremental / publication / report_failure / skip）
- [protocol.rs](../../../crates/core/src/fleet/protocol.rs) — 协议定义（core）；
  `NodeOperation` 区分只读查询与状态变更

[control](../control/index.md) · [agent](../agent/index.md)
