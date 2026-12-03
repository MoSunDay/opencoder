# Session：steer 优先于队列——每次提交至多吸收一条待处理输入

一句话：`run_loop` 的空闲边界（`idle_drain`）与 drain 模式预消费步
（`drain_mode_step`）在 pop 队列前先探测 pending steer；有 steer 时不再 pop 队列，
控制权交回循环顶的 `claim_steers` 单独提交——steer 与排队输入永不合并进同一个
provider 请求，且 steer 恒先于队列。

## 背景与缺陷

- 缺陷：一轮在途请求结束后到达空闲边界时，`idle_drain` 无条件 pop 一条排队输入并
  记成 User 消息、随即 `Continue` 回循环顶；若该轮进行中有 steer 被 admit（此刻才
  会被循环顶的 `claim_steers` 吸收），下一个 provider 请求就同时携带「刚 pop 的队列
  文本 + steer 文本」——两条待处理输入挤进一次提交。skip-LLM 链（连续裸控制命令后
  `idle_drain`）与 drain 模式 `drain_mode_step` 的 `Prompt → Proceed` 臂存在同样的洞。
- 期望语义（用户决策）：一次只能提交一条待处理输入；steer 优先级 > queue。多条
  steer 仍按既有批次语义在同一边界吸收（P1-3 / F2 不变）；队列仍严格一次 pop 一条。

## 改动

- `idle_drain`：入口先 `has_pending_steers` 探测，命中即返回
  `IdleAction::Continue`（队列行原地留 pending）。
- `drain_mode_step`：入口同样探测，命中返回 `ConsumeNext`（循环顶吸收 steer，
  `consume_streak` 由 steer 吸收路径复位，无热旋风险；claim 持续失败由既有
  `MAX_CONSUME_STREAK` 上限兜底）。
- `Empty` 臂内既有的 late-steer peek 与 late-queue pop 保持不变——它们闭合的是
  「探测之后、pop 之前」这个 admit 窗口，且顺序已是 steer 先于队列。
- 测试适配：`idle_drain` 入口探测使单个 run_loop pass 内的 steer 轮询由 2 变 3
  （claim_steers + 入口探测 + Empty 臂 late peek）。`steer_reabsorb.rs` 的
  `DelayedSteerStore` 隐藏预算 `HIDE_UNTIL` 2→3，使 P1-4 外层 re-check 门依然
  精确作用于「内层全部盲区之后」的窗口；steer 吸收语义（SteerConsumed、promote、
  follow-up turn、无 strand）在新旧两态下等价，仅吸收时机内移。
- 边界顺序不变式：steer 命中时后台停驻检查（`WaitBackground`）顺延到 steer 轮
  之后；`bg_wait` 的 250ms 轮询（steer/队列命中即 `Redrain`）保证停驻不被错过。
- 消费时序（修复后）：请求 N = steer（单独）→ 其轮结束后边界 pop 队列 → 请求
  N+1 = 队列项（单独）。跨面契约不变：admit 幂等、409 冲突、SteerConsumed /
  队列折叠事件逐条不重不漏。

## 影响面

- `crates/session/src/runner/drain.rs`（两处入口探测 + 注释）；TUI / Web / CLI
  的队列与 steer 面板、admitter actor、store 契约零改动——前端本来就是逐条
  admit，语义收敛发生在 runner 消费点，所有前端自动一致。
- 每个空闲边界多一次 `pending_inputs(Steer)` 只读探测（本地库索引读），无新增写路径。

## 测试覆盖（功能 → 测试名）

| 功能 | 测试 | 位置 |
|------|------|------|
| 空闲边界：steer + 队列并存时不 pop 队列、不记队列 User 消息；steer 吸收后同一边界再 pop | `idle_drain_prefers_pending_steer_and_leaves_queue_pending` | `crates/session/src/runner/drain_tests.rs` |
| drain 模式预消费：steer 命中返回 `ConsumeNext`、队列行留 pending | `drain_mode_step_prefers_pending_steer_and_leaves_queue_pending` | 同上 |
| run 级：在途轮中 admit 的 steer 单独成轮，队列输入顺延到下一整轮，三次请求逐轮断言（请求 #1 显式提交 / #2 仅 steer / #3 队列项）+ 事件契约（SteerConsumed 先于 QueueConsumed、各恰好一次、终态 Done） | `mid_round_steer_submitted_alone_queued_followup_waits_next_turn` | 同上 |
| 组合序列：裸 `/act` steer + 队列并存——裸命令边界换 agent 后 `Done` 收束且不 pop 队列、零 LLM 调用；`reabsorb_tail` 再把队列行作为独立整轮消费（恰一次请求、裸命令不泄漏、SteerConsumed 先于 QueueConsumed、两段 run 各一个 Done） | `bare_command_steer_ends_run_queue_waits_for_reabsorb_tail` | 同上 |
| `queue_hang_then`（挂起后补发 `Completed`，支撑「在途 admit」确定性注入） | `queue_hang_then_holds_silent_replays_events_after_release` | `crates/llm/src/mock.rs` |
| 跨面回归：steer + queue 在途 admit → steer 单独成轮、队列单独跟进轮、逐条恰好一次 | `active_round_inputs_steer_queue_idempotent_and_promoted` | `tests/operator_e2e/active_inputs.rs` |
| 跨面回归（硬取消后空闲并存 + re-kick）：interrupt 折叠后 steer + queue 在无 run 活跃时落地 → steer 吸收在 run 入口边界单独成轮、队列单独跟进轮；幂等 re-kick 补启 run 不重复 admit、不触发 turn 中断；逐条恰好一次 + SSE 事件契约（steer_consumed 先于 queue_consumed、各恰好一次、终态 done） | `interrupt_then_idle_admitted_steer_queue_separate_rounds` | 同上 |

定向回归（最终树，HEAD `8bc6f3ac8` + 本 diff，主工作区）：`cargo test
-p opencoder-session --lib` 564 passed；`cargo test -p opencoder-llm --lib`
123 passed；`--test steer_reabsorb` passed；`--test operator_e2e active_`
2 passed；`cargo fmt --check`（本改动 6 个代码/测试文件）与 clippy
`-p opencoder-session -p opencoder-llm --all-targets -- -D warnings` 零警告。

完整 submit 门禁在隔离 worktree（HEAD `162bd2f05` + 仅本 diff，独立
`CARGO_TARGET_DIR`，重建三个 sibling bins 后）执行：

- `cargo clippy --workspace --all-targets -- -D warnings`：通过。
- `cargo test --workspace --no-fail-fast`：6685+ 通过；operator_e2e 14/14、
  brain_e2e、session/llm/store/project/worker 各 lib 全绿。
- 环境适配后复跑全绿的项：worker/dag-runtime/control 等沙箱套件依赖
  `scripts/prepare-dag-rootfs.sh` 镜像（每个 build-dir 一份，lib 测试还要
  OUT_DIR 路径）；补齐镜像后 project lib 33/33、worker lib 170/170、`brain_io` 13/13、
  `--test e2e`（control）262/262（需 `ulimit -n 4096`，1024 下多套件同跑会
  FD 耗尽——纯环境，非本改动）。
- 与本改动无关的三个非环境失败（均已在 HEAD 未含本 diff 的状态下复现）：
  ① `input_delivery_recovery::store_failure_leaves_queue_pending_unpromoted`
  （162bd2f05 起既有）；② `brain_layered_v4` schema 断言 42≠43（b091a6449
  把存储 schema 升到 v43 未同步该断言）；③ web `agent_resources::isolation`
  builtins 断言缺 `task_result`（b091a6449 新增该工具未同步断言）。
- `dag_e2e` 的 `clone3_agent::harness_agent_step_runs_the_runners_image_binary_
  inside_the_sandbox` 在本机确定性失败（OCI 首挂载 tmpfs-root 断言）。与本改动
  无代码路径交集（dag-runtime 及其夹具在两态间逐字节一致），且与
  b4af2a1fa（runc 1.4+ 根挂载策略）同域，判为环境/既有问题，留待
  dag-runtime 侧跟进。

修复判别力定位（诚实记录）：两个 e2e（既有 + 新增）在未修复的 worktree 上也
全过——web 路径 mid-run steer admit 会触发 `fire_turn_cancel`
（`crates/web/src/handle.rs`，session 侧接线在 `handle/drain.rs`），在途轮被
立即中止，合并窗口经 HTTP 不可达；run 入口 `claim_steers` 又先于
`drain_mode_step`。因此 e2e 的价值是覆盖此前无 e2e 的「硬取消后空闲 admit +
幂等 re-kick」入口路径与 SSE 线上事件契约（steer_consumed 先于
queue_consumed、各恰好一次、终态 done），不是修复判别器；真正的判别证据在
单元层——混合 worktree（新测试 + 旧 drain.rs）实测 3 败：
`mid_round_steer_submitted_alone_queued_followup_waits_next_turn`（exactly
three provider rounds, got 2）、`idle_drain_prefers_pending_steer_and_leaves_
queue_pending`、`drain_mode_step_prefers_pending_steer_and_leaves_queue_
pending`；带修复全过。
