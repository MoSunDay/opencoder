[feature] control Phase 3 资源优化：目录同步退避 + SSE 单飞扇出 + 代理流式转发（附 transcript 验收契约对齐；T7 追加 H6 节点内存上报 + 内存感知调度）

一句话：落实 server 资源评审（55c86807d，`agents/platform/server/resource-profile.md`）Phase 3 建议
中的三项负载路径优化——能力目录同步空闲退避（H4）、SSE 同游标观看者共享单次轮询（H5）、发布代理
64 KiB 分块流式转发（H2）；并把会话验收脚本 `transcript.js` 的模型切换场景对齐 2e1a6c7e1 起的
queued 契约。全部定向测试与验收通过，同步/转发/SSE 的既有不变量逐项保留。

## 背景

- 资源评审把 H2/H4/H5 列为 P3 热点并给出建议值；本次按建议值实施，H6（节点内存上报 +
  内存感知调度）由同日 T7 追加落地（见下文「T7 追加」一节），H7（systemd 资源上限）仍为建议项。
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
- H7 维持建议项（`resource-profile.md` 对应条目；H6 已由 T7 追加落地，见下节）；`api/stream/fanout.rs` 的共享以
  「首屏状态透传 + 精确游标挂载」为前提，观看者首屏仍各取一页（设计使然）。

## T7 追加：H6 节点内存上报 + 内存感知调度（2026-12-06）

一句话：节点心跳新增 `memory_capacity_bytes` / `memory_available_bytes`（cgroup 优先、host 兜底，未知为
`None`），调度改为 CPU 0.7 / 内存 0.3 加权负载选点，并以执行定义声明的 `memory_estimate_bytes` 作为硬约束；
协议版本 10 → 11。**加权策略与硬性内存约束是用户于 2026-12-06 批准的资源评审 H6 建议（`agents/platform/server/resource-profile.md`）**，
`rules/06-brain-scheduling-contract.md` 选点条文据此更新，其余不变量（准入 / 在线 / 就绪 / pin 不改派 / 预留计数）未动。

### 行为与实现

- 协议（`crates/core/src/fleet/protocol.rs`）：`PROTOCOL_VERSION` 10 → 11；`NodeSnapshot` 新增
  `#[serde(default)] memory_capacity_bytes: Option<u64>` 与 `memory_available_bytes: Option<u64>`。`None` 表示未知
  （旧协议节点 / 探测失败），绝不表示 0；旧节点心跳缺省反序列化为 `None`，仍被接受。
- 探测（新增 `crates/node/src/fleet/memory.rs`，纯函数 + 一次 `probe()`）：`/proc/meminfo` 的 `MemTotal` / `MemAvailable`
  与 cgroup v2（叶及祖先中最紧的有限 `memory.max` + 最近可读 `memory.current`）或 v1（`memory.limit_in_bytes` /
  `memory.usage_in_bytes`，PAGE_COUNTER_MAX 量级视为无限）合成：容量取有限 cgroup 上限，否则 host 总量；可用取
  cgroup 余量与 host 可用的较小值并封顶于容量；两侧都无可用来源则整体 `None`。
- 上报：`crates/agent/src/host/service.rs` 与 `crates/worker/src/service.rs` 的 `snapshot()` 每条心跳探测一次并原样写入，
  探测失败两字段保持 `None`；hub 原样保存到 `NodeView`（真实 WS 注册 + 心跳 e2e 覆盖）。
- 调度（`crates/core/src/fleet/scheduling.rs`）：`memory_load`（未上报双字段或容量 0 → `None`）、
  `score = 0.7 × CPU 负载 + 0.3 × 内存负载`（内存未知时退化为纯 CPU 负载，不把未知当 0 压力）、
  `memory_fits`（定义声明预估且节点上报可用内存低于预估 → 排除；任一侧缺省则不约束）。`eligible` / `select_node` /
  `select_queue_node`（含满载排队阶段）全部接入；排序仍为 分数 → CPU 容量 → 节点 ID，pin 节点内存不足时返回 `None`。
- 入口（`crates/control/src/api/executions/submit.rs`）：`memory_estimate_bytes(definition)` 读取执行定义同名字段——
  缺省或 `null` → 无约束；非负整数按字节原样转发；其他值 400（`definition memory_estimate_bytes must be a non-negative integer`），
  在任何选点之前拒绝。compat sessions 入口不声明预估（`None`）。
- 兼容：`NodeLoad`（`crates/node/src/fleet/client/skip.rs`，只决定清单是否再发布）不新增字段——完整 `NodeSnapshot`
  随每帧 `NodeFrame::Snapshot` 传输。Ontology 目录只登记 API 路径、不登记执行定义输入，故无同步改动。

### 与设计稿的差异（按实际语义落地）

- 设计稿测试 (2)「未知内存与 0 压力并列」与其自身公式（`None => cpu`）矛盾；实现严格按公式，测试写成
  `unknown_memory_is_compared_on_cpu_alone_not_as_zero_pressure`（与「内存负载 == CPU 负载」的节点并列）。
- `memory.rs` 额外暴露纯函数 `combine(cgroup, host)` 以便单测合成规则；agent / worker 另加「逐条心跳携带探测对」测试。
- 宿主机可用内存随活动波动，心跳相关测试只断言字段存在性与上下界，不对两次探测做相等比较。

### 同步的规则与文档

- `rules/06-brain-scheduling-contract.md`：选点策略条文、代码入口 `[节点内存探测]`、测试表新行
- `agents/platform/server/resource-profile.md`（H6 / P3 / 建议 2 标记已修复）、`agents/platform/node/index.md`（memory.rs 入口）、
  `agents/platform/control/index.md`（`memory_estimate_bytes`）、`repo-memory.md`（node 条目）

## 测试覆盖（T7）

| 功能 | 测试名 | 文件 |
|------|--------|------|
| meminfo 解析为 `(容量, 可用)` 字节对 | `meminfo_pairs_total_with_available_in_bytes` | `crates/node/src/fleet/memory.rs` |
| cgroup 上限丢弃 `max` / `0` / v1 无限量级 | `cgroup_limits_drop_unlimited_and_empty_values` | 同上 |
| 余量饱和 + cgroup 优先、host 兜底的合成规则 | `remaining_saturates_and_combine_prefers_the_cgroup_limit` | 同上 |
| procfs 主机探测得到可用对且不越过 host 可用 | `probe_reports_a_usable_pair_on_procfs_hosts` | 同上 |
| 内存负载需双字段且容量为正 | `memory_load_requires_both_fields_and_a_positive_capacity` | `crates/core/src/fleet/scheduling.rs` |
| CPU 负载相同时低内存压力胜出 | `lower_memory_pressure_wins_at_equal_cpu_load` | 同上 |
| 未知内存仅按 CPU 比较、不当作 0 压力 | `unknown_memory_is_compared_on_cpu_alone_not_as_zero_pressure` | 同上 |
| 内存预估为硬约束（pin 不改派、缺省不约束） | `memory_estimate_is_a_hard_constraint` | 同上 |
| 满载排队阶段排除内存不足节点 | `queue_fallback_excludes_insufficient_memory` | 同上 |
| agent 心跳逐条携带探测对、存储基线保持未知 | `host::tests::heartbeat::heartbeat_snapshot_carries_the_probed_memory_pair_per_report` | `crates/agent/src/host/tests/heartbeat.rs` |
| worker 心跳携带探测对 | `service::tests::heartbeat_snapshot_carries_the_probed_memory_pair` | `crates/worker/src/service.rs` |
| 缺省 / `null` 预估 = 无约束 | `absent_or_null_estimate_declares_no_memory_constraint` | `crates/control/src/api/executions/submit.rs` |
| 整数预估按字节转发到选点 | `integer_estimate_is_forwarded_in_bytes` | 同上 |
| 非法预估在任何选点之前 400 | `malformed_estimate_is_a_400_before_any_selection` | 同上 |
| e2e 心跳内存字段原样抵达 hub 并驱动选点 | `heartbeat_memory_fields_reach_the_hub_unchanged` | `crates/control/tests/node_memory_snapshot.rs` |
| e2e 无内存读数的快照仍被接受且不约束选点 | `snapshots_without_memory_readings_are_still_accepted` | 同上 |

- 定向回归（实跑，fmt 后最终树）：
  - `cargo test -p opencoder-core --lib fleet::scheduling` → 8 passed / 0 failed（5 新 + 3 既有不变量）
  - `cargo test -p opencoder-node --lib fleet::memory` → 4 passed；`--lib fleet::client` → 20 passed / 1 ignored（既有）
  - `cargo test -p opencoder-agent heartbeat` → 1 passed；`cargo test -p opencoder-worker --lib heartbeat_snapshot` → 1 passed
  - `cargo test -p opencoder-control --lib api::executions` → 16 passed；`--lib transport::hub::tests` → 11 passed（既有）
  - `cargo test -p opencoder-control --test node_memory_snapshot` → 2 passed
- Clippy：`cargo clippy -p opencoder-core -p opencoder-node -p opencoder-control -p opencoder-agent -p opencoder-worker --all-targets -- -D warnings` → 零警告；
  同五 crate `cargo fmt --check -p <crate>` → 无漂移
- 测试范围：本次修改及其直接影响的链路（协议字面量、调度、心跳、提交入口、hub 测试夹具）；未运行全量测试。
  `cargo check --workspace --exclude opencoder-web --all-targets` 通过；`opencoder-web` 当时因并行会话未完成的
  `crates/web/tests/prompt_image_validation.rs` 编译失败，不在本次范围。

### 收尾：定义预估在 Team / 已保存 DAG 定义上的传递（评审 P2/P4）

一句话：评审发现 `memory_estimate_bytes` 只在内联 DAG 信封 `{spec, …}` 下生效——Team 定义在 `catalog::resolve` 重序列化时丢键、
`save_team` 存储时同样丢键，已保存 DAG 定义由 `save_dag` 重建信封永远存不进该键。本节补齐传递链，硬约束对所有定义形态一致。

- Team：`TeamDefinition` 新增类型化 `#[serde(default, skip_serializing_if = "Option::is_none")] memory_estimate_bytes: Option<u64>`
  （`crates/core/src/fleet/protocol.rs`），`POST /api/teams` 存储与解析重序列化天然保留；非整数由类型化提取器拒绝（422）。
- DAG：预估是信封元数据而非 `DagSpec` 字段（spec 仍 `deny_unknown_fields`，裸 spec 携带该键仍 400）：`save_dag` 从请求体顶层读取
  并由 `dag_definition` 写入信封（未声明则不写，旧信封形状不变）；新增纯函数 `dag_unchanged` 判定「无变化保存」——spec、预估与两个
  时间戳都相同才直接返回已存定义，仅改预估（含清空）视为编辑，`created_at` 保留、`updated_at` 前移。
- 复用 `executions::memory_estimate_bytes` 提取器（`executions/mod.rs` 以 `pub(crate) use` 重导出），保存与受理两处的 400 语义一致。
- 文档：`agents/platform/control/index.md` 补两种定义形态、503 受理结果；`repo-memory.md` 控制面条目记录选点契约。

| 功能 | 测试名 | 文件 |
| --- | --- | --- |
| DAG 信封仅在声明时携带预估；无变化判定含预估（新设 / 清空均为编辑）；仅改预估保留创建时间 | `api::catalog::tests::dag_envelope_carries_the_estimate_only_when_declared` | `crates/control/src/api/catalog.rs` |
| e2e DAG 预估持久化、相同保存为无操作、仅改预估前移更新时间、非法值 400 且存储不变 | `teams_dag_defs::dag::dag_save_persists_the_memory_estimate_as_envelope_metadata` | `crates/control/tests/e2e/teams_dag_defs/dag.rs` |
| e2e Team 预估经存储与解析重序列化到达节点 pinned 定义；非整数 422 | `teams_dag_defs::teams::team_memory_estimate_survives_save_and_reaches_the_pinned_definition` | `crates/control/tests/e2e/teams_dag_defs/teams.rs` |

- 定向回归（实跑，fmt 后最终树）：`cargo test -p opencoder-core --lib fleet::` → 26 passed；`cargo test -p opencoder-control --lib api::catalog` → 1 passed、
  `--lib api::executions` → 16 passed；`cargo test -p opencoder-control --test e2e teams_dag_defs` → 12 passed（2 新 + 10 既有）；
  评审 P4 补跑的四个仅字面量改动的夹具二进制 `--test admission` 4 / `--test node_keepalive` 12 / `--test node_tls` 1 / `--test release_handoff` 5 全部通过。
- Clippy：`cargo clippy -p opencoder-core -p opencoder-control --all-targets -- -D warnings` → 零警告；两 crate `cargo fmt --check` → 无漂移。
- 测试范围：定义保存 / 解析 / 受理链路与上述夹具二进制；未运行全量测试。评审 P3（内存约束无预留记账、父级 cgroup 更紧限额时可用量可能高估）
  仍为待办，不随本节关闭。

### 收尾（二）：预估传递边界用例 + 文档精度（评审 P4）

一句话：上一节评审的四个 P4 收口——DAG 信封「省略即清空」此前只有实现没有用例，Team 内联 `input.definition` 与 Todos 内联
`input.spec` 两条传递路径同样缺用例，文档把 400/422 混写为 400；另把静态核查确认的 SPA 保存缺口记录为 web 待办。本节无实现改动。

- DAG：省略预估的再次保存清空存储值（信封记录最新声明，不与历史声明合并），`created_at` 保留、`updated_at` 前移；
  清空后的重复保存为无操作（缺省与缺省相等）。
- Team：内联 `input.definition` 走与存储目标相同的类型化路径，预估经成员能力快照冻结的重序列化到达节点 pinned 定义。
- Todos：`resolve` 对 `input.spec` 仅解码校验不重写，顶层 `memory_estimate_bytes` 原样到达节点 pinned 定义。
- 文档：`agents/platform/control/index.md` 精确为「DAG 信封非法值 400 / Team 类型化 422」，补三种定义形态与 SPA 缺口说明。
- web 待办（本轮不改，`crates/web` 由并行会话在途修改）：`crates/web/spa/src/dag/defsTab.jsx` 的保存仅提交 `{ spec }`，
  按「省略即清空」语义会清空已声明的预估；修复需在保存信封中回传当前预估。

| 功能 | 测试名 | 文件 |
| --- | --- | --- |
| e2e DAG 省略预估即清空（创建时间保留、更新时间前移）；清空后的重复保存为无操作 | `teams_dag_defs::dag::dag_save_persists_the_memory_estimate_as_envelope_metadata`（扩展） | `crates/control/tests/e2e/teams_dag_defs/dag.rs` |
| e2e Team 内联 `input.definition` 的预估到达节点 pinned 定义 | `teams_dag_defs::teams::team_memory_estimate_survives_save_and_reaches_the_pinned_definition`（扩展） | `crates/control/tests/e2e/teams_dag_defs/teams.rs` |
| e2e Todos 内联 `input.spec` 顶层预估原样到达节点 pinned 定义 | `executions_submit::inline_todos_spec_keeps_the_memory_estimate_on_the_pinned_definition` | `crates/control/tests/e2e/executions_submit.rs` |

- 定向回归（实跑）：`cargo test -p opencoder-control --test e2e -- teams_dag_defs executions_submit` → 18 passed
  （12 + 6，含 1 新增与 2 扩展）。
- Clippy：`cargo clippy -p opencoder-control --all-targets -- -D warnings` → 零警告；`cargo fmt --check -p opencoder-control` → 无漂移。
- 测试范围：三个 e2e 用例所在的两组模块；未运行全量测试。评审 P3（内存约束无预留记账、父级 cgroup 更紧限额时可用量可能高估）
  仍为待办，不随本节关闭。
