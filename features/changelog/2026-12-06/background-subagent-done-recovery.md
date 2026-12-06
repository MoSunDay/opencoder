# 后台子代理结果按 call_id 记账 + `Done` 未抵达时从任务行回收

一句话：`BackgroundHub` 的待投递判定从 `spawned − delivered` 计数改为按 `call_id` 的集合
（`spawn_started(id)` / `mark_delivered(id)` / `pending_ids()` / `is_pending(id)` /
`parked_ids()`），`bg_wait` 的 250ms 轮询把仍在集合里的 id 与 store 的 `subagent_tasks`
对账：已终态（`Completed` / `Failed` / `Cancelled`）且超过宽限（1s）仍没有 `Incoming::Done`
的结果从库行重建并走正常 `inject`；迟到/重复的 `Done` 因 id 已不在待投递集合而被丢弃，
不会二次注入。

## 背景

- 旧判定只靠计数：`spawned − delivered` 无法回答"哪些结果还没到"。任一 `Done`
  未抵达父循环（任务被运行时丢弃、panic 在 join 路径、陈旧 run 的通道关闭等），run 就
  永久停在 `Status("waiting for N background subagent(s)")`，而任务行与 UI 行早已终态。
- `mark_delivered()` 不核对 id：一条重复 `Done` 会把计数减到负值饱和，既可能让 run 提前
  结束（少等结果），也可能把同一结果注入两次。
- 被串行投递暂存（stash）的结果库行同样是终态：回收若不显式排除，会把已在手的结果
  再造一份。

## 行为（不变量）

- I1 全部结果注入后才发 `Done`（不变）：回收结果仍走 `bg_wait::inject`（合成 user 通知 +
  `Status("background subagent … finished")` + `maybe_compact`），不绕过串行投递，每轮仍
  至多注入一条。
- I2 待投递集合按 `call_id` 记账：`spawn_started(id)` 登记、`mark_delivered(id)` 退休；
  `mark_delivered` 对未知 id 是 no-op（不会下溢）。`has_pending()` 语义不变（集合非空），
  drain/steer 的后台门与 `BackgroundGuard` 关闭通道兜底全部不变。
- I3 回收只针对"仍 pending、未 stash、库行终态、且终态持续 ≥ `RECOVER_GRACE`(1s)"的 id，
  每次 poll 至多返回一条，按 `started_at`（再按 id）升序，即按启动顺序回收。
- I4 `is_error` 按 **status** 判定而非 `ok`：`CANCEL` SQL 无状态守卫且不触碰 `result`，
  超时覆盖路径可能留下 `Cancelled` 行却带子代理自报文本；`status != Completed` ⇒ 错误，
  `result == None` ⇒ `(cancelled)` 占位。
- I5 重复守卫：`deliver_pending`（暂存弹出 + 通道接收）与 `wait` 的 `rx.recv()` 臂都先查
  `is_pending(id)`；已投递/已回收/从未派发的 `Done` 直接丢弃（不注入、不入 stash）。

## 实现

- `crates/session/src/runner/bg.rs`：`BackgroundHub` 的 `spawned`/`delivered` 原子计数换成
  `pending: Mutex<HashSet<String>>`；新增 `pending_ids()`（排序）、`is_pending(id)`、
  `parked_ids()`（stash 中的 id，供回收排除）；`begin_run` 清空集合与 stash。
- `crates/session/src/runner/bg_recover.rs`（新增，纯函数）：`is_terminal`、`done_from_row`
  （status ⇒ `is_error`、`result` 缺失 ⇒ `(cancelled)`、`name` 取存储别名、`persisted` =
  父工具集放行 `task_result` 且行有文本）、`recover_due(session, seen, grace)`（元数据轮询
  `list_subagent_task_meta` 只读 `NULL result`，命中后再 `get_subagent_task_in_parent` 取全文
  并二次校验终态；`seen` 是跨 poll 的 per-id 宽限时钟，离开 pending 或不再终态即剪除）。
- `crates/session/src/runner/bg_wait.rs`：`wait` 委托新 `wait_with_grace(…, grace)`
  （默认 `RECOVER_GRACE`）；250ms `sleep` 分支先 `recover_due`，命中则 `mark_delivered` +
  `inject` 后返回 `Proceed`；两个 `Done` 接收点加重复守卫。
- 调用点：`execute.rs::background_dispatch` 以 `call_id` 登记；39 处测试调用点机械跟随。

## 边界（有意不变的部分）

- Step 0 的复现测试在 HEAD 上即通过：后台子代理 LLM 报错路径（子 run 返回 Err →
  `final_result_text` → `complete_subagent_task(ok=false)` → `Done`）并不会丢 `Done`，
  未暴露具体泄漏路径；按预案把回收保留为纵深防御，测试转为钉住"失败子代理必须被投递、
  run 必须结束"的契约。
- panic 路径信息保真：`force_cancel_subagent` 先写 `Cancelled` 再发
  `Done("subagent panicked: …")`；若该 DB 写慢于 1s 宽限，回收会用 `(cancelled)` 抢先，
  panic 细节丢失。宽限按"终态写入后紧随的 `Done` 发送必然先到"取值，留作已知边界。
- 无 store 的会话（纯内存 run）不参与回收：`recover_due` 直接返回 `None`。
- 回收只在停驻轮询里发生（每 250ms 一次元数据读，`parent_session_id` 索引），不改
  `deliver_pending` 的通道顺序与 stash FIFO。

## 功能 → 测试名

| 功能 | 测试 | 位置 |
|---|---|---|
| 按 id 记账：退休、未知 id 不下溢、排序输出、stash 暴露 | `pending_count_tracks_spawned_minus_delivered`、`begin_run_restarts_the_pending_accounting`、`stash_is_fifo_and_keeps_its_results_pending`、`session_state_owns_a_functional_background_hub`、`pending_ids_and_is_pending_follow_the_set`、`parked_ids_expose_the_stash` | `crates/session/src/runner/bg_tests.rs` |
| 重复 `Done` 丢弃（不注入、不入 stash） | `deliver_pending_drops_a_done_for_an_unknown_or_retired_id`、`wait_drops_a_late_done_for_an_already_recovered_id` | `crates/session/src/runner/bg_delivery_tests.rs`、`bg_wait_recover_tests.rs` |
| 回收：status ⇒ is_error、`(cancelled)` 占位、名称/指针 | `done_from_row_follows_status_not_the_ok_flag`、`is_terminal_covers_completed_failed_and_cancelled_only` | `crates/session/src/runner/bg_wait_recover_tests.rs` |
| 回收：宽限窗口、running 行不回收、stash 排除、每次一条按启动序 | `recover_due_waits_out_the_grace_window`、`recover_due_ignores_a_running_row`、`recover_due_skips_results_parked_in_the_stash`、`recover_due_returns_one_result_per_poll_in_launch_order`、`recover_due_without_a_store_returns_none` | `crates/session/src/runner/bg_wait_recover_tests.rs` |
| `wait` 端到端：终态行回收注入 / 暂存优先 / Cancelled 占位 | `wait_recovers_a_terminal_row_and_injects_it`、`wait_injects_a_parked_result_instead_of_recovering_its_row`、`wait_recovers_a_cancelled_row_as_a_placeholder` | `crates/session/src/runner/bg_wait_recover_tests.rs` |
| 失败后台子代理必须投递且 run 结束（契约钉） | `failed_background_child_is_delivered_and_the_run_ends`、`failed_background_child_reaches_the_parent_model` | `crates/session/tests/background_subagent_failure.rs` |
| 既有投递 / 取消 / 串行投递链路回归 | `background_subagent_delivery`（2）、`background_subagent_cancel`（3）、`serial_delivery`（2）、`bg_kill_all`（1）、runner 单测 153 例 | `crates/session/tests/`、`crates/session/src/runner/` |
