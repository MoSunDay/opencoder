[feature] control Phase 3 资源优化：目录同步退避 + SSE 单飞扇出 + 代理流式转发（附 transcript 验收契约对齐）

一句话：落实 server 资源评审（55c86807d，`agents/platform/server/resource-profile.md`）Phase 3 建议
中的三项负载路径优化——能力目录同步空闲退避（H4）、SSE 同游标观看者共享单次轮询（H5）、发布代理
64 KiB 分块流式转发（H2）；并把会话验收脚本 `transcript.js` 的模型切换场景对齐 2e1a6c7e1 起的
queued 契约。全部定向测试与验收通过，同步/转发/SSE 的既有不变量逐项保留。

## 背景

- 资源评审把 H2/H4/H5 列为 P3 热点并给出建议值；本次按建议值实施，H6（节点内存上报 +
  内存感知调度）与 H7（systemd 资源上限）仍为建议项。
- `transcript.js` switch 场景自 2e1a6c7e1 起漂移：`modelModal.jsx` 对运行中切换按
  `queued:true` 受理（200 + 「模型将在下一次请求生效」notice），脚本仍断言 409 拒绝。

## 行为与实现

### H4 能力目录同步退避（`crates/control/src/ontology_catalog/sync.rs`）

- 节奏决策抽为纯函数：`advance_hits(hits, changed, memo_hit)` 与 `next_interval(hits, changed)`。
  变更通知 / 新鲜 Apply / TTL heal / 错误 → 30s；连续 memo 命中 120s → 240s → 300s 封顶；
  任何 `catalog_changed` 通知清零连胜并立即回到 30s；600s 强制 heal 窗口不变（cap < TTL 有断言）。
- 同步语义零变化：最后成功内容保留、后台重试、状态/错误上报、`select!` 循环与取消结构不动。
- 文档同步：`rules/09-ontology-capabilities.md`、`agents/ontology/index.md`、
  `features/platform/ontology/index.md` 的节奏措辞更新为实际值；不变量条文未动。

### H5 SSE 单飞扇出（新增 `crates/control/src/api/stream/fanout.rs`，`stream.rs` 接线）

- `Registry` 以 `(StreamKey, 轮询器当前游标)` 分组：首个订阅者 spawn 组轮询器，同键后来者挂
  有界 mpsc 广播（16 页）；末位退订即停轮询；游标分叉自然拆组、追平后合并。
- 每观看者首屏仍自带一次状态透传页（HTTP 状态直传语义保留）；慢消费者队列打满以
  `reconnect`「stream lag」让位而非无界缓冲；300ms 首轮 / 1s 空闲上限节奏不变。
- `AppState.sse_groups` 注入；`Registered` drop guard 保证 panic 路径注销；锁序 registry → sinks → key。

### H2 代理流式转发（`crates/control/src/release/proxy.rs`）

- 请求与响应均按 64 KiB 分块转发，纯计数器 `counted()` 逐块累计：声明 `Content-Length` 超限
  在转发前拒绝（沿用原文案）；无长度声明的流在超限处中止——`io::Error(ConnectionAborted)` +
  锁存标志，客户端看到连接关闭而非截断 200。
- JSON 路径仍 ≤16 KiB 缓冲；`status()` 保留 16 MiB 收集（需解析 JSON，已注释）。
- 并发下载瞬时占用从每腿 N×48 MiB 降到每连接 ~1–2 MiB 在途（hyper 自适应读缓冲 + ≤16×64 KiB
  写分片），与 body 大小无关。

### transcript.js switch 场景（`scripts/acceptance/conversations/transcript.js`）

- 新契约断言：运行中 pick → `POST /api/sessions/:id/model` 200 `{ok, model, queued:true}`，
  notice 为「模型将在下一次请求生效」且转录无 `model_switched`/marker，执行不受扰（停止键在、
  草稿原样、单一用户气泡）；放行后恰好一条 durable `model_switched`（`model_override_applied`
  为 ephemeral 帧，不落盘，断言其缺席）；下一轮在新模型上执行（LLM 请求日志双模型核对）；
  空闲切换即刻生效（200，无 `queued`，快照 `meta.model` 更新）。
- 健壮性修复：后续轮 wire 证据改走 `/api/executions/:id/events-page`（空闲期打开的 SSE 录制器
  只能看到 `stream_end`，旧计数为空转）；压缩块「无重放孪生」断言改为等待收敛（瞬态双块 <1s）。

## 测试映射

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 变更/新鲜工作保持 30s 常规节奏 | `next_interval_keeps_normal_cadence_for_fresh_work_and_changes` | `crates/control/src/ontology_catalog/sync.rs` |
| 连续 memo 命中按 120/240/300 退避 | `next_interval_backs_off_across_consecutive_memo_hits` | 同上 |
| 退避上限不越过 600s heal 窗口 | `next_interval_stays_inside_the_heal_window` | 同上 |
| 胜负只计连续未打断命中 | `advance_hits_counts_only_uninterrupted_memo_hits` | 同上 |
| 端到端轮次序列遵循文档化节奏 | `cadence_rounds_follow_the_documented_schedule` | 同上 |
| 目录同步集成回归（节奏不引入时序断言） | `ontology_catalog` 11 例 | `crates/control/tests/ontology_catalog.rs` |
| 同流同游标观看者共享单次轮询且帧一致 | `viewers_of_one_stream_and_cursor_share_a_single_poll` | `crates/control/src/api/stream/fanout/tests.rs` |
| 游标分叉分组轮询、追平后合并 | `diverging_cursors_poll_separately_until_the_trailing_group_merges` | 同上 |
| 末位退订停止轮询器 | `last_viewer_detaching_stops_the_poller` | 同上 |
| 轮询进行中退订不再排下一轮 | `detaching_during_a_poll_does_not_schedule_another` | 同上 |
| 节奏保持 300ms 首轮 / 1s 空闲上限 | `poll_cadence_keeps_the_300ms_first_round_and_1s_idle_cap` | 同上 |
| e2e 双观看者单轮询器同尾帧 | `viewers_at_one_cursor_share_a_single_poller_and_the_same_tail` | `crates/control/tests/e2e/executions_streams.rs` |
| 分块流超限锁存 cap 错误 | `bounded_stream_forwards_chunks_then_latches_the_cap_error` | `crates/control/src/release/proxy.rs` |
| 大帧先切块再计数 | `large_frames_are_cut_into_chunks_before_counting` | 同上 |
| 小 body 原样转发（鉴权 + 声明长度） | `small_body_forwards_unchanged_with_auth_and_declared_length` | 同上 |
| 无长度声明响应流式透传（无 length 头） | `undeclared_response_streams_through_without_a_length_header` | 同上 |
| 无长度声明响应超限中途中止 | `undeclared_response_crossing_the_cap_aborts_mid_stream` | 同上 |
| 请求声明超限在转发前拒绝 | `declared_request_above_the_cap_is_refused_before_forwarding` | 同上 |
| 模型切换 queued 契约（运行中/放行后/下一轮/空闲） | `conversations/transcript.js`（switch 场景，ladder/compaction 回归） | `scripts/acceptance/conversations/transcript.js` |

## 测试清单（实跑，最终树合并验证）

- `cargo test -p opencoder-control --lib` → 189 passed / 0 failed
- `cargo test -p opencoder-control --test e2e -- executions_streams dag_step_events scheduler_metrics`
  → 15 passed；`--test ontology_catalog` 11、`--test release_handoff` 5、`--test release_signals` 2、
  `--test resource_service_native` 1，均 0 failed
- `cargo clippy -p opencoder-control --all-targets -- -D warnings` → 零警告；
  `cargo fmt -p opencoder-control --check` → 无漂移
- e2e `PLATFORM_BIN_DIR=<HEAD+dist 匹配的 debug 二进制> node scripts/acceptance/conversations/transcript.js`
  → PASS（ladder / switch / compaction；switch wire：首轮 `text_delta → model_switched → … → done`，
  次轮无 `model_switched`，`applied_receipts: 0`）

## 遗留与后续

- `release/proxy.rs` 796/800 行，贴近迭代文件上限；后续按 `proxy/{mod,tests}.rs` 拆分。
- H6/H7 维持建议项（`resource-profile.md` 对应条目）；`api/stream/fanout.rs` 的共享以
  「首屏状态透传 + 精确游标挂载」为前提，观看者首屏仍各取一页（设计使然）。
