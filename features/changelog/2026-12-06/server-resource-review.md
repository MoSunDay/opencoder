[review] Server 资源画像与低风险修复（共享 loopback HTTP 客户端 + 进程资源序列 + LimitNOFILE）

一句话：对 Server 常驻资源做了一轮实测评审——常驻 21–24 MB RSS、峰值/常驻 ≤1.5、线程 23、FD 30 出头、
空闲 CPU 0%、4 天 20 小时与 7 小时实例 RSS 差异 <2 MB，**无泄漏迹象**；风险集中在负载路径与可观测性。
本轮交付 Phase 1 文档 + Phase 2 低风险修复：proxy / relay 不再按请求构建 `reqwest::Client`，
`/metrics` 增加 `process_resident_memory_bytes` 与 `process_cpu_seconds_total`，server 单元补
`LimitNOFILE`。流式转发、节点内存上报与内存感知调度、SSE 扇出批处理、能力目录同步节奏与 cgroup
内存/CPU 上限只作为建议写入画像文档（Phase 3，未实施）。

## 背景

- 评审口径：对运行中的 release 实例采样 `ps` RSS 与 `/proc/<pid>/status` 的 `VmHWM`、`Threads`、
  FD 计数与生命周期平均 CPU，节点侧取 systemd cgroup 的 `memory.current` / `cpu.stat`。
- 三种运行形态（关 Web / 开 Web / 调试日志）与节点入口的完整数据、采样方法与读法见
  [资源画像](../../../agents/platform/server/resource-profile.md)。
- 热点与行号（本文提交时）：`release/proxy.rs:28`、`release/relay.rs:69` 每请求建客户端；
  `release/proxy.rs:41-58`、`106-112`、`140` 整体缓冲 48 MiB / 16 MiB；
  `api/scheduler_metrics.rs:132-170` 每次抓取重算全量快照（逐定义 N+1）；
  `ontology_catalog/sync.rs:26`、`33-39` 与 `scheduler.rs:40`、`42-92`、`transport/reconcile.rs:17`、
  `22`、`38` 的空闲周期任务；`api/stream.rs:18-33` 每观看者轮询；
  `crates/core/src/fleet/protocol.rs:176-191` 心跳无内存字段、`crates/core/src/fleet/scheduling.rs:4-74`
  调度只按 CPU 容量归一。

## 改动

- 新增 `agents/platform/server/resource-profile.md`（125 行）：测量方法与实测画像表、七项热点清单
  （机制 + 影响面）、P2/P3 风险分级（标注已修/未修）、容量与监控建议（含建议阈值与采样口径）、
  Phase 3 建议值。索引同步：`agents/platform/server/index.md` 指向画像文档，
  `agents/platform/control/index.md` 补 `release/http.rs` 与 `api/process_metrics.rs` 两条，
  `repo-memory.md` 的 server 条目追加一行指针。
- 共享 HTTP 客户端：新增 `crates/control/src/release/http.rs`。`client(Limits, Policy)` 为纯构建函数，
  `Limits` 显式给出连接/请求超时、`Policy` 区分不可按请求覆盖的策略（内部调用保留库默认重定向与解压；
  中继关闭 gzip/brotli/deflate/zstd、不跟随重定向、不重试）。池参数（idle 60s、每 host 8 条、keepalive 30s）
  与 `CONNECT_TIMEOUT=2s`、`BOUNDED_REQUEST_TIMEOUT=10s` 在注释中说明取值理由。
  `bootstrap.rs` 经 `shared()` 只构建一次并挂到 `AppState.http`；`proxy.rs::forward` 改用注入的
  `internal` 客户端，`bounded` 分支用 `RequestBuilder::timeout` 施加 10s（无总超时的下载路径不变）；
  `relay.rs::forward` 增加 `&reqwest::Client` 参数，由 `release/mod.rs::track` 传入 `state.http.relay`。
  行为不变量：内部调用仍要求 loopback HTTP、仍带服务凭据；中继仍不改写调用方凭据、不跟随重定向、不解码响应体。
- 进程资源序列：新增 `crates/control/src/api/process_metrics.rs`。`resident_bytes`（`/proc/self/statm`
  第二个字段 × 页大小）与 `cpu_seconds`（`/proc/self/stat` 的 `utime+stime`，从最后一个 `)` 之后重新计位，
  按 `CLK_TCK` 折算）为纯解析函数，输入 `&str` 样本；`sample()` 仅在 Linux 读取，非 Linux / 不可读 /
  样本畸形一律返回 `None`，抓取照常 200 且不带 `process_*` 系列。页大小与 `CLK_TCK` 经 `sysconf`
  读取，避免非 4 KiB 页机型上的成倍偏差。`scheduler_metrics::prometheus` 在调度序列后追加这两条
  （无标签、低基数）；`/api/metrics/scheduler` 的 JSON 形状不变。
- systemd：`deploy/systemd/opencoder-server.service` 增加 `LimitNOFILE=1048576`（与节点单元对齐，附一行理由）。
  `MemoryMax` / `MemoryHigh` / `CPUQuota` 只作为建议值写在画像文档，未写入单元。
- Ontology：未新增路由、未改鉴权与既有响应形状，能力目录登记保持不变。核验：`/metrics` 已由
  `platform:metrics` 能力条目覆盖（`crates/core/src/ontology/platform.rs` 的
  `&["/api/metrics", "/metrics"]`），路由归属枚举测试 `public_control_routes_have_platform_catalog_ownership`
  无需改动并通过；向已登记的运维端点追加序列不构成新的公共能力。

## 测试映射

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 内部策略应用配置的请求超时（慢 peer 被截断，`is_timeout`） | `internal_policy_applies_the_configured_request_timeout` | `crates/control/src/release/http.rs` |
| 无总超时的内部客户端完成慢响应（边界：流式不被截断） | `internal_policy_without_request_timeout_completes_a_slow_response` | `crates/control/src/release/http.rs` |
| 中继策略不跟随重定向、不解码响应体 | `relay_policy_preserves_redirect_status_and_encoded_body` | `crates/control/src/release/http.rs` |
| `shared()` 的两个客户端均可访问 loopback peer | `shared_clients_both_reach_a_loopback_peer` | `crates/control/src/release/http.rs` |
| 内部客户端对同一 peer 的顺序请求只建立 1 条连接（连接池复用，本次修复的核心收益） | `internal_client_reuses_one_pooled_connection_for_sequential_requests` | `crates/control/src/release/http.rs` |
| 注入客户端后中继保留调用方查询、流帧与 trailer | `relay_preserves_caller_query_stream_frames_and_trailers` | `crates/control/src/release/relay.rs` |
| 注入客户端后中继保留 307 与未解码响应体 | `relay_returns_redirect_and_encoded_body_without_following_or_decoding` | `crates/control/src/release/relay.rs` |
| `statm` 第二字段按页大小折算（含非 4 KiB 页） | `resident_bytes_reads_the_second_statm_field_in_pages` | `crates/control/src/api/process_metrics.rs` |
| `statm` 截断 / 非数字 / 乘法溢出返回 `None` | `resident_bytes_rejects_truncated_or_overflowing_samples` | `crates/control/src/api/process_metrics.rs` |
| `stat` 的 `utime+stime` 求和（comm 含空格与括号）、零 tick 率钳制 | `cpu_seconds_sums_utime_and_stime_after_a_parenthesised_comm` | `crates/control/src/api/process_metrics.rs` |
| `stat` 缺字段 / 缺 comm / 非数字返回 `None` | `cpu_seconds_rejects_a_truncated_stat_line` | `crates/control/src/api/process_metrics.rs` |
| 两条序列的文本渲染（无标签） | `render_emits_both_series_without_labels` | `crates/control/src/api/process_metrics.rs` |
| 本进程采样：RSS > 0 且 CPU 计数单调不减 | `sample_reads_this_process_and_cpu_never_decreases` | `crates/control/src/api/process_metrics.rs` |
| 调度快照序列保持显式零值、无高基数标签（回归） | `empty_snapshot_has_explicit_zeroes_and_no_unbounded_labels` | `crates/control/src/api/scheduler_metrics.rs` |
| `/metrics` 经真实鉴权路由返回本进程内存与 CPU 序列（HTTP 层，Linux） | `scrape_reports_this_process_memory_and_cpu` | `crates/control/tests/e2e/scheduler_metrics.rs` |
| `/metrics` 既有调度序列与凭据边界（回归） | `reports_cluster_capacity_and_schedule_outcomes_without_task_labels` | `crates/control/tests/e2e/scheduler_metrics.rs` |
| release 状态经共享客户端转发（回归） | `release_status_without_platform_reports_disabled`、`release_status_with_platform_merges_state_and_host` | `crates/control/tests/e2e/release_status.rs` |
| 退役中继经注入客户端转发（回归） | `retiring_server_accepts_late_ingress_connections_until_workers_exit` 等 5 例 | `crates/control/tests/release_handoff.rs` |
| 会话中继路径（回归） | `sessions_relay::*` 12 例 | `crates/control/tests/e2e/sessions_relay.rs` |
| 资源服务原生导出（回归） | `resource_service_publishes_native_versions_to_its_exported_pool` | `crates/control/tests/resource_service_native.rs` |
| 公共路由能力归属枚举（Ontology 核验，未改动） | `public_control_routes_have_platform_catalog_ownership` | `crates/control/tests/ontology_catalog.rs` |
| 能力目录同步与发布切换（回归） | `ontology_catalog` 11 例全通过 | `crates/control/tests/ontology_catalog.rs` |

## 实测记录

- `cargo test -p opencoder-control --lib release::` → 17 passed / 0 failed（含 `release::http` 5 例、
  `release::relay` 2 例）；`--lib release::http` 连跑 3 次 → 每次 5 passed，耗时 0.44–0.47s
  （连接池复用用例在 `drop(client)` 后由对端读到 EOF 立即结束，不再等待空闲回收）。
- `cargo test -p opencoder-control --lib process_metrics` → 6 passed / 0 failed。
- `cargo test -p opencoder-control --lib scheduler_metrics` → 1 passed / 0 failed。
- `cargo test -p opencoder-control --test e2e scheduler_metrics` → 2 passed / 0 failed（含新增
  `scrape_reports_this_process_memory_and_cpu`）。
- `cargo test -p opencoder-control --test e2e release_status` → 2 passed / 0 failed；
  `--test e2e relay` → 12 passed / 0 failed；`--test release_handoff` → 5 passed / 0 failed；
  `--test resource_service_native` → 1 passed / 0 failed。
- `cargo test -p opencoder-control --test ontology_catalog` → 11 passed / 0 failed（含路由归属枚举与
  `release::` 切换用例，覆盖共享客户端在资源转发路径上的行为）。
- `cargo clippy -p opencoder-control --all-targets -- -D warnings` → 零警告。
- `cargo fmt -p opencoder-control --check`：本次新增/修改文件无漂移；剩余漂移全部位于
  `crates/web/src/`（`#[path]` 挂载的共享 handler，既有），未改动。
- `cargo check -p opencoder-server` → 通过（`AppState` 新增字段只在本 crate 的 bootstrap 构造）。
- 测试范围：本次改动及其直接影响链路（共享客户端、进程资源序列、发布状态/中继、能力目录归属）；
  未运行全量 workspace 测试。

## 边界（有意不变的部分）

- 代理整体缓冲与 48 MiB 上限保持原样（Phase 3：流式转发 + 逐块计数）；`status()` 的 16 MiB 上限不变。
- 心跳快照未加内存字段、调度权重仍只按 CPU 容量归一（Phase 3：需协议版本递增与兼容降级）。
- SSE 每观看者轮询、能力目录同步节奏（30s/120s/600s heal）、预留对账节奏均未调整。
- server 单元未加 `MemoryMax` / `MemoryHigh` / `CPUQuota`；建议值只写在画像文档。
- 发布信号投递与资源提供方调用仍在调用点建客户端：前者 loopback、可复用共享客户端，后者允许非
  loopback https 端点且策略不同，均留待后续单独评估。
