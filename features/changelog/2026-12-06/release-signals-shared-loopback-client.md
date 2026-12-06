[feature] 发布信号投递复用共享 loopback HTTP 客户端（请求级 15s 截止 + 非 loopback 前置拒绝）

一句话：`release/signals.rs` 不再在每次 deploy / rollback 投递时现场构建 `reqwest::Client`，改为由
调用方注入进程级共享客户端（生产为 `AppState.http.internal`，连接池与策略集中在 `release/http.rs`）；
15s 总截止保留但下沉到单次请求（`.timeout(REQUEST_TIMEOUT)`），因为共享客户端本身不带总超时——同
客户端上的流式 / 制品下载必须保持无界。非 loopback 的 `host_service` 在取凭据前即被拒绝。

## 背景

- Server 资源评审（2026-12-06）已把 proxy / relay 收敛到共享 loopback 客户端，发布信号投递仍在
  调用点建客户端；其目标固定为 loopback host 服务，可复用同一 internal 客户端。资源提供方调用
  允许非 loopback https 端点且策略不同，继续按请求构建（见
  `agents/platform/server/resource-profile.md` 第 6 项）。
- 请求级超时不能去掉：host 可能正忙于部署，15s 是宽松上界；若给共享客户端加总超时会误伤同
  客户端上的无界下载，故截止只加在 `deliver` 的单次请求上。

## 行为（不变量）

- `signals::request(client, state, action)`：`client` 由调用方注入；action 白名单、retiring 拒绝、
  平台配置存在、`host_service` 必须为 `http://127.0.0.1`、凭据存在五道校验顺序不变，均发生在
  任何网络投递之前。
- `deliver` 只发一次 `POST {host}/deployment-signal`（bearer + `{action, release_id}`）；非 2xx 把
  host 状态与响应体带进错误串，拒绝原因可达日志；截止作用于整个请求（连接 + 响应）。
- `REQUEST_TIMEOUT = 15s` 是本次唯一新增的公共项。共享客户端的 `CONNECT_TIMEOUT` 仍为 2s，
  沉默 host 的失败由请求截止而非连接截止触发（单测断言耗时小于连接截止）。
- `release/http.rs` 的测试夹具 `spawn_peer` 改为 `pub(crate)`（仅 `cfg(test)`），供兄弟模块驱动
  原始 loopback peer；生产路径不变。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 沉默 host 按请求截止失败（而非连接截止） | `deliver_bounds_a_silent_host_by_the_request_deadline` | `crates/control/src/release/signals.rs` |
| 慢 host 在 15s 截止内正常受理并返回回执 | `deliver_waits_for_a_busy_host_within_the_request_deadline` | 同上 |
| 非 loopback host 在任何投递前被拒绝 | `signals_reject_a_non_loopback_host_before_any_delivery` | `crates/control/tests/release_signals.rs` |
| 共享客户端下的受理 / 拒绝 / retiring 全链路 | `signals_forward_authenticated_actions_and_propagate_rejection_without_retiring` | 同上 |

- 定向回归：`cargo test -p opencoder-control --lib release::signals` → 2 passed / 0 failed；
  `cargo test -p opencoder-control --test release_signals` → 2 passed / 0 failed。
- Clippy：`cargo clippy -p opencoder-control --all-targets -- -D warnings` → 零警告；
  `rustfmt --check`（本次修改的 4 个 Rust 文件）零差异。
- 构建：`cargo build --workspace` → 通过。
- 测试范围：本次改动及其直接影响链路（发布信号投递、共享 loopback 客户端）；未运行全量测试。

## 边界（有意不变的部分）

- 资源提供方调用仍按请求建客户端（允许非 loopback https 端点，策略不同），留待后续单独评估。
- action 白名单、retiring 语义与失败日志（server remains serving）不变。
