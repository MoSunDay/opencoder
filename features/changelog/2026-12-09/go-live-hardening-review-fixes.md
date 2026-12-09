# 上线前稳定性、安全与传输加固

## 背景

在主线准备发布前执行系统性上线评审，识别并修复了 SSE 单飞扇出锁间隙竞态、基础设施 NFSv3 导出管理端点 RBAC 越权、协议 `10 → 11` 兼容升级阻断、节点 WebSocket 大图写超时/超限断连/高负载背压断连、控制面 `POST /api/sessions` 缺少前置图片校验、`view_image` 无上限阻塞读盘及事件帧上限冲突、启动期资源服务健康检查无超时、Web SPA Team 编辑器丢失 `memory_estimate_bytes` 以及 2 条既有测试基线漂移。

## 改动摘要

- **SSE 单飞扇出原子性与防锁中毒**（`crates/control/src/api/stream/fanout.rs`）：
  - `Registry::subscribe` 将 `group.sinks` 挂载移入 `self.groups` 锁作用域内（与 `poll`/`prune` 保持一致的 `groups -> sinks` 加锁顺序），消除翻页/合并/注销窗口导致的事件遗漏、过早 EOF 与僵尸轮询器。
  - `poll` 在合并到目标组后立即 `return`。
  - 统一经 `lock_or_recover` 获取互斥锁，避免单任务 panic 导致 `Registered::drop` 二次 panic abort 或全站注册表锁中毒。
- **基础设施 NFSv3 导出 RBAC 收口**（`crates/core/src/identity/permissions.rs`）：
  - `/api/agents/nfs`、`/api/dag/binaries/nfs`、`/api/dag/workspace/nfs`、`/api/ontology/nfs`、`/api/project/todos/nfs` 的非读操作仅允许 `Role::Admin`，`Viewer`/`Editor` 保持只读查询。
- **节点协议 `10..=11` 向后兼容**（`crates/core/src/fleet/protocol.rs`、`crates/control/src/transport/hub.rs`）：
  - 新增 `MIN_PROTOCOL_VERSION = 10` 与 `protocol_compatible`，服务端接受协议 `10..=11` 节点（协议 `10 → 11` 仅新增 `#[serde(default)]` 内存快照字段，未上报时按 `None` 处理），支持先升 Server 再升节点的平滑升级。
- **节点 WebSocket 传输韧性**（`crates/core/src/fleet/protocol.rs`、`crates/control/src/transport/hub.rs`、`crates/control/src/transport/socket_io.rs`、`crates/node/src/fleet/client.rs`）：
  - 新增纯函数 `frame_write_timeout(bytes)`：小帧维持 5s 死链探测下限，大帧（最高 37 MiB）按保守吞吐按比例放宽至上限 90s；节点侧 `Ping` 回复 `Pong` 同步加写超时。
  - 服务端 `hub.call` 前置零分配计算序列化长度，超 `MAX_COMMAND_BYTES` 直接对该单次 RPC 返回 `413` 而不写入 socket；`socket_io` 保留防线并在超限时仅失败该 `request_id` 而不撕毁节点通道；大于 `MAX_FRAME_BYTES` 的命令自动延长 RPC 超时。
  - 节点侧 `client::send` 对超 `MAX_REPLY_BYTES` 的 `NodeFrame::Reply` 降级回传 `413` 而不中断连接；并发许可或准入队列满时经 `reply_busy` 非致命返回 `503`，不再因 outgoing `tx` 瞬时满队断开节点。
- **共享图片附件校验与控制面入口前置拦截**（`crates/core/src/image_input.rs`、`crates/web/src/api_images.rs`、`crates/control/src/api/session.rs`）：
  - 将图片附件校验收口为单一事实源 `opencoder_core::image_input`（补充 base64 解码前长度预检与 `validate_images_json`），`opencoder-web` 直接重导出。
  - 控制面 `POST /api/sessions` 在 `executions::submit` 前同步校验 `images`，非法载荷直接返回 `400` 且不写入 `control.db` 或节点日志。
- **`view_image` 异步安全边界与 Worker 事件/回复帧适配**（`crates/session/src/tools/view_image.rs`、`crates/worker/src/operations/query/mod.rs`）：
  - `view_image` 改为 `tokio::fs::metadata` + `tokio::fs::read`，仅允许非空常规文件且上限对齐 `MAX_IMAGE_BYTES`（4 MiB）。
  - `worker::operations::query::read_reply` 预留 `4096` 字节信封余量，超限返回清晰 `413` 而非 `500`。
  - 新增 `pack_event_frames`：常规多事件分页仍封顶于 `MAX_FRAME_BYTES - 2048`（~2 MiB），单条合法大图事件（如 `view_image` 的 `ToolEnd`）允许单帧放行至 `MAX_REPLY_BYTES - 4096`，避免远程 SSE 永久卡死于 `413`。
- **启动期资源服务健康检查超时**（`crates/control/src/bootstrap.rs`）：
  - 复用 `state.http.internal` 并附加 `BOUNDED_REQUEST_TIMEOUT`（10s），消除无超时挂起风险。
- **Web SPA Team 编辑器 `memory_estimate_bytes` 展示与回传**（`crates/web/spa/src/fleet/teams/editor.jsx`、`list.jsx`）：
  - 与 DAG 编辑器对齐：列表显示已声明内存预估，编辑弹窗回显、实时校验并回传 `memory_estimate_bytes`（留空即省略清除），避免保存 Team 时静默抹除内存约束；同步重建 `crates/web/spa/dist/`。
- **MCP 子进程 `stderr` 异步排空、有界行读与 `pending` RAII 清理**（`crates/session/src/mcp/transport.rs`、`crates/session/src/mcp/client.rs`）：
  - `StdioTransport::spawn` 异步持续排空 `child.stderr`（仅留 4 KiB 尾部用于诊断），消除子进程 stderr 超 64 KiB 管道缓冲后的写死锁；`stdout` 经 `read_bounded_line` 封顶单行 16 MiB（`MAX_MCP_LINE_BYTES`）。
  - `McpClient::request` 通过 `PendingGuard` 在发送失败、future 取消或超时时必然清理 `self.pending`。
- **`GET /api/dag/binaries/:name/versions/:v/binary.bin` 名称校验与流式下载**（`crates/web/src/api_dag_binaries.rs`）：
  - 入口补齐 `validate_name(&name)`（拒绝路径穿越与响应头参数注入，返回 400），补 `X-Content-Type-Options: nosniff`，并将同步 `std::fs::read` 替换为 `tokio::fs::File` 64 KiB 异步流式返回。
- **控制面 `session::relay` 对 `/prompt`、`/steer` 前置图片校验**（`crates/control/src/api/session.rs`）：
  - 非法/超限 `images` 直接在控制面 400 拦截，不再穿过节点 WebSocket。
- **两条既有失败测试修复**：
  - `crates/store/tests/brain_layered_v4.rs`：watermark 断言对齐当前 schema `43`。
  - `tests/dag_e2e/clone3_agent.rs`：OCI 首挂载 `/` tmpfs 断言按 `receipt["backend"] == "clone3"` 区分（`runc` 后端按契约在宿主命名空间锚点挂载并省略 OCI `/` mount）。

## 验证

| 功能 | 测试名 | 文件 |
| --- | --- | --- |
| SSE 并发订阅与翻页/合并无漏页、互斥锁中毒可自愈 | `concurrent_subscribe_while_polling_never_misses_a_page`、`poisoned_registry_mutex_recovers_without_aborting_future_subscribers` | `crates/control/src/api/stream/fanout/tests.rs` |
| 5 个基础设施 NFSv3 导出管理端点 RBAC 仅限 Admin 写 | `nfs_export_mutations_require_administration`、`non_admin_roles_cannot_toggle_infrastructure_nfs_exports` | `crates/core/src/identity/permissions.rs`、`crates/control/tests/node_registration.rs` |
| 协议 `10..=11` 兼容校验与动态帧写超时 | `protocol_compatibility_accepts_v10_and_v11_only`、`frame_write_timeout_scales_for_large_payloads_and_caps`、`protocol_10_node_can_join_protocol_11_server`、`future_protocol_node_is_rejected` | `crates/core/src/fleet/protocol.rs`、`crates/control/src/transport/hub_tests.rs` |
| 超限命令/回复降级 413 且不断连、满队背压非致命 503 | `oversized_command_returns_413_without_disconnecting_node`、`oversized_reply_degrades_to_413_without_closing_channel`、`reply_busy_does_not_fail_when_outgoing_queue_is_full` | `crates/control/src/transport/hub_tests.rs`、`crates/node/src/fleet/client/tests.rs` |
| 共享图片校验与控制面 `POST /api/sessions` 前置拦截 | `validate_images_json_accepts_absent_null_or_valid_array_and_rejects_bad_shapes`、`session_create_command_frame_exceeds_the_node_client_default`、`session_create_rejects_invalid_and_oversized_images_before_dispatch` | `crates/core/src/image_input.rs`、`crates/control/tests/e2e/sessions/images.rs` |
| `view_image` 体积/常规文件边界与 Worker 单条大图事件/回复上限 | `oversized_empty_and_directory_paths_return_error_without_reading`、`read_reply_returns_413_when_response_exceeds_reply_budget`、`pack_event_frames_delivers_single_large_image_event_and_splits_regular_pages` | `crates/session/src/tools/view_image.rs`、`crates/worker/src/operations/query/tests.rs` |
| Web SPA Team 内存预估展示、回传、本地校验与清空 | `displays and preserves memory_estimate_bytes when saved unchanged`、`rejects malformed estimates locally and omits the key when emptied` | `crates/web/spa/src/fleet/teams/teams.dom.test.jsx` |
| MCP 大量 stderr 不死锁、有界 stdout 行读、`pending` 发送失败/取消清理 | `stdio_transport_drains_large_stderr_without_deadlocking`、`read_bounded_line_reads_crlf_and_rejects_oversized_lines`、`request_cleans_up_pending_entry_on_send_error_and_cancellation` | `crates/session/src/mcp/transport.rs`、`crates/session/src/mcp/client.rs` |
| DAG 二进制下载拒绝非法/穿越池名（400）与流式下载契约 | `download_rejects_invalid_and_traversal_pool_names_with_400`、`put_rolls_versions_and_rollback_never_reuses` | `crates/web/tests/web_dag_binary_errors.rs`、`crates/web/tests/web_dag_binary.rs` |
| 控制面 `session::relay` 转发 `/prompt`、`/steer` 前置拦截非法图片 | `session_relay_rejects_invalid_images_before_forwarding_to_node` | `crates/control/tests/e2e/sessions/images.rs` |
| Schema 43 水位线断言与此前免测 `config_contract` 回归 | `brain_v4_tables_do_not_increment_current_schema_version`、`null_member_resets_a_non_optional_block_instead_of_being_ignored` | `crates/store/tests/brain_layered_v4.rs`、`crates/core/tests/config_contract.rs` |

- 定向回归：
  - `cargo test -p opencoder-core --lib image_input` → 10 passed / 0 failed
  - `cargo test -p opencoder-core --lib identity::permissions` → 3 passed / 0 failed
  - `cargo test -p opencoder-core --lib fleet::protocol` → 8 passed / 0 failed
  - `cargo test -p opencoder-core --test config_contract null_member_resets_a_non_optional_block_instead_of_being_ignored` → 1 passed / 0 failed
  - `cargo test -p opencoder-store --test brain_layered_v4 brain_v4_tables_do_not_increment_current_schema_version` → 1 passed / 0 failed
  - `cargo test -p opencoder-session --lib tools::view_image` → 5 passed / 0 failed
  - `cargo test -p opencoder-node -p opencoder-worker -p opencoder-control --lib -- fanout hub_tests socket_io fleet::client operations::query` → 69 passed / 0 failed / 1 ignored（`control` 17、`node` 22+1 ignored、`worker` 30）
  - `cargo test -p opencoder-control --lib transport::hub` → 14 passed / 0 failed
  - `cargo test -p opencoder-web --test prompt_image_validation` → 7 passed / 0 failed
  - `cargo test -p opencoder-control --test node_registration` → 3 passed / 0 failed
  - `cargo test -p opencoder-session --lib mcp::` → 26 passed / 0 failed
  - `cargo test -p opencoder-web --test web_dag_binary --test web_dag_binary_errors` → 8 passed / 0 failed（5 + 3）
  - `cargo test -p opencoder-control --test e2e -- image` → 7 passed / 0 failed
  - SPA `npx vitest run src/fleet/teams/teams.dom.test.jsx src/fleet/fleet.dom.test.jsx src/dag/defsTab.dom.test.jsx` → 47 passed / 0 failed；`scripts/check-spa-drift.sh` → `spa dist: no drift`
- Clippy：`cargo clippy -p opencoder-core -p opencoder-control -p opencoder-node -p opencoder-web -p opencoder-session -p opencoder-worker -p opencoder-store --all-targets -- -D warnings` 及 `cargo clippy --test dag_e2e -- -D warnings` → 零警告
- 格式：`rustfmt --edition 2021 --check` 全部触及 Rust 文件零差异
- 测试范围：本次修改及其直接影响链路；未运行全量 workspace 测试与 `dag_e2e` 实机容器测试。
