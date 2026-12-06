Commit: 252dbae7765eff92e864d0ab05fe85cb572e7d14

# server 资源画像

`opencoder-server` 的常驻资源实测、负载路径热点与后续建议。结论：**常驻内存小且稳定，无泄漏迹象**；
风险集中在「按请求分配」的负载路径与可观测性缺口。本文只描述平台自身资源行为，不含任何部署实例的业务信息。

## 测量方法与实测画像

### 方法

- **RSS / 峰值**：`ps -o pid,rss,vsz,nlwp,etimes,time -p <pid>` 采样正在运行的 release 实例；
  峰值取 `/proc/<pid>/status` 的 `VmHWM`（内核记录的 Resident Set High Water Mark，只增不减）。
  RSS 与 HWM 的差值即「曾出现又已释放的瞬时占用」，是判断缓冲型分配的关键。
- **线程 / FD**：`/proc/<pid>/status` 的 `Threads`；`ls /proc/<pid>/fd | wc -l`（含监听 socket、节点 channel、
  每个在途请求各一条连接）。
- **CPU**：`ps -o %cpu` 是**生命周期平均**（进程启动至今的累计 CPU / 运行时长），适合看趋势不适合看瞬时；
  空闲占比用 `top` / `pidstat 1` 在无请求窗口采样。
- **节点侧**：节点入口由 systemd cgroup 托管，取该 cgroup 的 `memory.current` 与 `cpu.stat` 的
  `usage_usec` 增量，避免把子进程（容器、执行会话）混入入口进程。
- 采样口径统一为 release 二进制（非 debug 构建），同一份数据目录、同类节点规模下横向比较。

### 实测画像

| 实例 | 运行时长 | RSS | 峰值（VmHWM） | 线程 | FD | 生命周期平均 CPU | 空闲 CPU |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 长驻实例（Web 关闭） | 4d20h | 22.6 MB | 25.7 MB | 23 | 31 | ~0.09% | 0% |
| 舰队实例（`-v` 调试日志） | 7h06m | 24.0 MB | 34.9 MB | 23 | 32 | ~0.09% | 0% |
| 验收实例（Web 开启） | 4d20h | 21.4 MB | 26.7 MB | 23 | 30 | ~0.09% | 0% |
| 节点入口（cgroup） | 8d+ | 11–12.6 MB | — | 15 | — | 0% | 0% |

读法：

- 三种运行形态（关 Web / 开 Web / 调试日志）RSS 落在 21–24 MB，峰值 / 常驻比 ≤1.5，说明**没有随时间爬升的驻留**。
- 4 天 20 小时的长驻实例与 7 小时实例的 RSS 差异 <2 MB，运行时长不是内存变量。
- 线程数 23、FD 30 出头且与运行时长无关，连接与任务都是「用完即还」。
- 生命周期平均 CPU ~0.09%、空闲 0%：后台周期任务（见下）落在测量噪声以下。

## 热点清单

文件行号为本文提交时的实现；`crates/control/` 前缀省略。

| # | 位置 | 机制 | 为什么要紧 |
| --- | --- | --- | --- |
| H1 | `release/proxy.rs:28`、`release/relay.rs:69`（原按请求构建，**已修复**；共享客户端见 `release/http.rs`） | 每个请求 `reqwest::Client::builder().build()`：一个 Client 独占连接池与 TLS 上下文，按请求构建等于每次重付分配成本、且永不复用连接 | 高频小请求下放大分配与握手；也掩盖了超时/池参数的真实生效范围 |
| H2 | `release/proxy.rs:74-124`（逐块计数流）、`159-197`（请求：声明长度预检 + 二进制流式 / JSON 16 KiB 缓冲）、`199-256`（响应：声明长度预检 + 流式回传）、`359`（`status()` 响应 16 MiB，需整体解析 JSON 故仍收集）（**已修复**） | 原实现把请求体、响应体整体读进 `Vec<u8>` 再转发，只有「上限」没有「流式」；现按 64 KiB 块转发并逐块累计计数：声明长度 > 48 MiB 在转发前拒绝，未声明长度的传输越过上限即中止 | 修复前并发 N 个大导出 → 峰值 ≈ N×48 MiB；修复后每个传输只占传输窗口（hyper 读缓冲 + 最多 16 个 64 KiB 待写块，约 1–2 MiB 量级），不随响应大小增长 |
| H3 | `api/scheduler_metrics.rs:132-170` | `/metrics` 与 `/api/metrics/scheduler` 每次抓取重算全量快照：`list_schedules` + **每条定义**一次 `last_schedule_run`（N+1）+ `fleet.index` + `hub.views` + 准入快照 + 活跃执行计数 | 抓取频率 × 定义数线性放大；抓取间隔接近调度扫描周期（15s）时两者会叠加 |
| H4 | `ontology_catalog/sync.rs:26`、`31-65`；`scheduler.rs:40`、`42-92`；`transport/reconcile.rs:17`、`22`、`38` | 空闲 CPU 三个来源：能力目录同步 30s（连续 memo 命中 120s→240s→300s 封顶，变更通知立即回 30s，10 分钟强制 heal）；调度扫描 15s 且逐定义查询；预留对账 60s、单页最多 10000 行 | 实测空闲 0%，即当前在噪声以下；定义数或 Pending 行数上千后才可见 |
| H5 | `api/stream.rs:66-157`（原每观看者轮询，**已修复**；共享轮询见 `api/stream/fanout.rs:138`、`180`） | 原实现每个观看者独立向节点发 RPC 轮询，本地队列排空后 300ms 起、连续空页退到 1s；现按「流 + 轮询游标」分组，组内一个轮询器取页后广播，观看者各自保留首页、游标与帧/关闭语义 | 修复前观看者数 × 轮询频率 = 节点侧 RPC 速率，同实例多观看者重复拉同一页；修复后同组每轮 1 次，节奏（300ms 首轮 / 1s 空闲上限）不变 |
| H6 | `api/process_metrics.rs`（**已补**）；`crates/core/src/fleet/protocol.rs`、`crates/node/src/fleet/memory.rs`（**已补**内存字段与探测）；`crates/core/src/fleet/scheduling.rs`（**已改为**内存感知选点） | 可观测性缺口：此前无进程 CPU/RSS 序列；心跳快照只有 `cpu_capacity`，无内存字段；调度负载只按 CPU 容量归一 | 内存受限的节点此前在调度眼里与内存空闲的节点等价（现按 CPU 0.7 / 内存 0.3 加权负载选点，并以「可用内存 < 定义预估」硬性排除）；Server 自身此前只有外部 `ps` 可看（`/metrics` 已补进程序列） |
| H7 | `deploy/systemd/opencoder-server.service` | 部署缺口：此前无 `LimitNOFILE`（**已补** `1048576`，与节点单元对齐）；`MemoryMax` / `CPUQuota` 未设 | 默认 1024 软限在大舰队 + 每请求一条连接下可触及；无 cgroup 上限意味着异常缓冲会与同机其他单元抢内存 |

## 风险分级

分级口径：P2 = 现有部署形态下可被触发的容量/可观测性缺口，应排进近期迭代；
P3 = 需要协议、数据模型或转发路径改造，随大版本规划。已修复项标注「本次」。

| 级别 | 项 | 说明 |
| --- | --- | --- |
| P2 | H1 每请求建客户端 | 已修复（本次）：`release/http.rs` 提供两个进程级共享客户端，`AppState.http` 注入，proxy/relay 不再自行构建 |
| P2 | H6 无进程资源序列 | 已补（本次）：`/metrics` 增加 `process_resident_memory_bytes`、`process_cpu_seconds_total` |
| P2 | H7 无 `LimitNOFILE` | 已补（本次）：`LimitNOFILE=1048576`；`MemoryMax`/`CPUQuota` 仍只在本文给建议值 |
| P2 | H3 抓取重算全量快照 | 未修：定义数 ≤ 数百时开销可忽略；定义上千或抓取间隔 <15s 时需要缓存/合并 |
| P3 | H2 代理整体缓冲 | 已修复（本次）：请求/响应体改为 64 KiB 分块流式转发并逐块计数；48 MiB `Content-Length` 预检保留，未声明长度的传输越过上限即中止；`status()` 需整体解析 JSON，仍在 16 MiB 内收集 |
| P3 | H5 SSE 每观看者轮询 | 已修复（本次）：按「流 + 轮询游标」分组共享单轮询并广播（`api/stream/fanout.rs`），末位观看者离开即停轮询；每观看者仍自取首页，落后观看者按有界队列脱离并以 `reconnect` 续接 |
| P3 | H6 心跳无内存字段 / 调度不看内存 | 已修复（本次）：`PROTOCOL_VERSION` 10→11，心跳快照新增可选 `memory_capacity_bytes` / `memory_available_bytes`（节点按 cgroup 限额、否则宿主 procfs 探测，失败保持 `None`），旧节点缺省 `None` 不参与内存约束；选点改为 CPU 0.7 / 内存 0.3 加权负载，定义可声明 `memory_estimate_bytes` 作为硬性约束 |
| P3 | H4 空闲周期任务 | 已修复（本次）：能力目录同步在连续 memo 命中后按 120s→240s→300s 退避，任何变更通知立即恢复 30s，600s 强制 heal 窗口不变；调度扫描与预留对账节奏未改 |

## 容量与监控建议

### 已可采集的序列

`GET /metrics`（沿用既有 metrics 凭据，`text/plain; version=0.0.4`）新增两条，无标签、低基数：

| 序列 | 类型 | 来源 | 说明 |
| --- | --- | --- | --- |
| `process_resident_memory_bytes` | gauge | `/proc/self/statm` 第二个字段 × 页大小 | 常驻内存，与 `ps` 的 RSS 同口径 |
| `process_cpu_seconds_total` | counter | `/proc/self/stat` 的 `utime+stime`，按 `CLK_TCK` 折算 | 用户态 + 内核态累计 CPU 秒 |

实现要点：

- 解析是纯函数（`resident_bytes` / `cpu_seconds`），输入为 `&str` 采样，便于用固定样本测试；
  `stat` 的 comm 字段可含空格与括号，因此从最后一个 `)` 之后重新计位。
- 采样仅在 Linux 生效：非 Linux、文件不可读或样本畸形时返回 `None`，抓取照常 200，只是不带 `process_*` 系列。
- 页大小与 `CLK_TCK` 经 `sysconf` 读取而非硬编码，避免 16 KiB / 64 KiB 页机型上的成倍偏差。
- 该端点未新增路由、未改鉴权与 JSON 形状，能力目录登记不变（见当日 changelog 的核验记录）。

### 建议阈值（建议值，需按机型校准）

| 指标 | 建议告警 | 依据 |
| --- | --- | --- |
| `process_resident_memory_bytes` | > 512 MB 持续 10 min | 实测基线 21–24 MB，留 ~20× 余量覆盖 48 MiB 缓冲并发 |
| 峰值/常驻比（`VmHWM` / RSS） | > 4 且 RSS 同步抬升 | 峰值抬高而常驻不动是缓冲型分配的正常形态；两者同升才是驻留增长 |
| `rate(process_cpu_seconds_total[5m])` | > 0.5 core 持续 10 min | 基线 ~0.001 core，周期任务不应持续占核 |
| FD 数 | > 65536 | 软限 1048576 的 6%，超过说明连接未释放 |
| 线程数 | > 128 | 基线 23，线程翻倍通常是阻塞型任务堆积 |

### 采样建议

- 抓取间隔 15–30s：与调度扫描（15s）、目录同步（30s）同量级即可，更密只会放大 H3。
- 常态保留 7 天、分辨率 30s；发布窗口提到 10s 以对比换装前后的 RSS 斜率。
- 节点侧继续用 cgroup 口径（`memory.current` + `cpu.stat`），不要把容器与执行会话算进入口进程。

## Phase 3 建议（未实施）

以下均为**建议值**，不是当前默认值；落地前需按实际机型、舰队规模与并发校准。

1. **代理流式转发**（H2，**已修复**）：请求/响应体改为 64 KiB 分块转发并逐块累计计数（纯函数 `counted` + 流适配器 `capped_chunks`），保留 48 MiB 作为
   `Content-Length` 预检上限（声明长度超限在转发前拒绝，保护后端不被无限响应拖死）；未声明长度的传输在越过上限的那一块中止（请求侧映射为 400、响应侧关闭连接而非静默截断）。
   单个并发下载的瞬时占用从 48 MiB 降为传输窗口：hyper 自适应读缓冲（策略上限 417 KiB）+ 最多 16 个 64 KiB 待写块，约 1–2 MiB 量级；`status()` 因需整体解析 JSON 仍按 16 MiB 收集。
2. **节点内存上报 + 内存感知调度**（H6，**已修复**）：`NodeSnapshot` 增加 `memory_capacity_bytes` / `memory_available_bytes`
   （协议版本 10→11）；节点每次上报前按 cgroup v2/v1 限额、否则宿主 `/proc/meminfo` 探测（纯解析 + 探测见
   `crates/node/src/fleet/memory.rs`），失败保持 `None`。旧节点缺省 `None` → 不参与内存约束而不是判为 0；负载权重
   CPU 0.7 / 内存 0.3，未上报内存的节点仅按 CPU 负载比较；定义声明 `memory_estimate_bytes` 时「可用内存 < 定义预估」
   为硬性 `eligible` 条件（指定节点不足同样不受理、不改派）。
3. **SSE 扇出批处理**（H5，**已修复**）：同一实例 + 游标的多个观看者共享一次轮询页（单飞 + 广播），轮询次数从
   观看者数降到 1；分组键是 `(StreamKey, 游标)`——流标识加轮询器当前游标，页推进即改键，落到别组游标即合并，
   观看者只在游标完全一致时入组，因此不丢不重；300ms 首轮与 1s 空闲上限的节奏不变量保持不变。
4. **能力目录同步节奏**（H4，**已修复**）：memo 命中后的空闲等待由固定 120s 改为按连续命中次数退避
   120s → 240s → 300s（上限），任何变更通知立即恢复 30s，变更条目、TTL 到期的 heal 周期与错误同样保持 30s；
   节奏决策是 `ontology_catalog/sync.rs` 的纯函数 `next_interval` / `advance_hits`，600s 强制 heal 窗口保持不变。
5. **systemd 资源上限**（H7）：建议 `MemoryMax=1G`、`MemoryHigh=768M`（先回收再限流，避免直接 OOM kill）、
   `CPUQuota=200%`（允许抓取与扫描突发，不长期挤占同机代理）。`LimitNOFILE=1048576` 已写入单元，
   其余三项按机型评估后再落。
6. **其余按请求构建的 loopback 客户端**：发布信号投递（`release/signals.rs`，目标固定为 loopback host 服务，
   **已修复**）改为复用 `release/http.rs` 的共享 `internal` 客户端（`AppState.http.internal` 经参数注入，
   不再在调用点构建），15s 总超时改由 `RequestBuilder::timeout` 按请求施加、语义不变。资源提供方调用允许
   非 loopback 的 https 端点，代理与重定向策略不同，仍需单独评估后再考虑合并（未改）。

[server 模块](index.md) · [control 模块](../control/index.md) · [节点模块](../node/index.md)
