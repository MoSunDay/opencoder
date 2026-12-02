# TUI：running 态 subagent 行右缘 ` ✕ cancel ` 按钮，点击即硬取消该子代理

一句话：正文里每个**可见且 running** 的 subagent 行，在其右缘覆盖一个右对齐的 ` ✕ cancel `
按钮（warn 加粗，10 格宽，紧贴正文右缘）；鼠标点按钮 = 对该子代理
`opencoder_session::fire_child_cancel(&child_cancels, call_id)`（硬取消），按钮命中优先于同一行的
「进入子视图」整行目标，且不动滚动 / follow / focus；`SubagentEnd{cancelled}` 把块标记 done 后，
按钮随 running 判断自动消失。仅改 `crates/tui`，session / core / web 未动。

## 实现

- 渲染（`render_hits.rs` / `render.rs`）：`record_subagent_cancel_hits` 镜像 `record_subagent_hits`
  的行映射，只对 `done == false` 的行登记 `SubagentCancelBtn { call_id, rect }`
  （`rect = (inner.x + text_w - SUBAGENT_CANCEL_BTN_W, screen_y, 10, 1)`）；
  `render_body` 在 `f.render_widget(para)` 之后按同一组 rect 覆盖画 `SUBAGENT_CANCEL_BTN_LABEL`
  （`SUBAGENT_CANCEL_BTN_W` = 10，`SUBAGENT_CANCEL_MIN_TEXT_W` = 30：正文更窄时不画不记）。
  收起态（行不渲染）、滚出视口、done / cancelled 行均无按钮无 rect；copy 模式与全屏接管帧
  （`clear_chat_hits`）不保留 rect。
- 点击分发（`app_mouse.rs`）：`MouseOutcome` 新增 `CancelSubagent { call_id }`（去掉 `Copy`），
  cancel 命中循环插在整行 `subagent_btns` 循环之前，命中即返回；同行非按钮区域仍是进入子视图。
- 动作（`app_loop_actions.rs`）：新增统一分发 `after_mouse_outcome`：`SteerSubmit` → 原
  `steer_submit_after_mouse` 逻辑；`CancelSubagent` → `fire_child_cancel` 后设置 `mode_flash`
  （命中 `✕ cancelling subagent…` / 已结束 `subagent already finished`）。`app.rs` 的鼠标
  outcome 分支替换为该函数的一次调用（文件保持 ≤ 800 行）。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 标签显示宽度 = rect 宽度 | `label_display_width_equals_the_rect_width` | `crates/tui/src/render_tests/subagent_cancel_btn.rs` |
| running 行右对齐目标，done / cancelled 行无 | `running_row_gets_a_right_aligned_target_finished_and_cancelled_rows_none` | 同上 |
| 两个 running 行各自 call_id | `two_running_rows_carry_their_own_call_ids` | 同上 |
| 收起态 / 滚出视口 / 视口过短不记录 | `collapsed_group_and_rows_outside_the_viewport_record_nothing` | 同上 |
| 窄正文阈值 | `narrow_body_records_nothing_below_the_minimum_width` | 同上 |
| 整帧：标签逐格落在记录 rect 内 | `full_frame_paints_the_label_inside_the_recorded_rect` | 同上 |
| 整帧：子代理结束后旧目标不残留 | `full_frame_drops_the_target_once_the_child_finished` | 同上 |
| 整帧：窄宽度无按钮 | `full_frame_narrow_body_has_no_button` | 同上 |
| 点按钮 → `CancelSubagent{call_id}`，focus / scroll / follow 不变 | `cancel_button_click_returns_the_call_id_and_leaves_view_state_alone` | `crates/tui/src/app_helpers_tests/mouse_tests/subagent_cancel.rs` |
| 同行其它区域仍进入子视图 | `row_cells_outside_the_button_still_enter_the_subagent_view` | 同上 |
| 无按钮的行每个格子都进入子视图 | `row_without_a_button_enters_the_view_on_every_cell` | 同上 |
| 分发：只取消被点的子代理并 flash | `cancel_subagent_outcome_fires_only_the_clicked_child` | `crates/tui/src/app_loop_tests/subagent_cancel_mouse.rs` |
| 未知 call_id 仅 flash 不 panic | `cancel_subagent_outcome_for_an_unknown_child_only_flashes` | 同上 |
| `None` 无副作用 | `none_outcome_is_a_no_op` | 同上 |
| `SteerSubmit` 仍走原 steer 流程 | `steer_submit_outcome_still_runs_the_steer_flow` | 同上 |

- 定向回归（2026-12-01，本机）：
  - `cargo test -p opencoder-tui --lib render::tests::` → 115 passed / 0 failed（含 `subagent_cancel_btn` 8 例、`subagent_group` 3 例及 `render_body` 调用点所在的 body / live / timer / tok_cost）
  - `cargo test -p opencoder-tui --lib render::clear_tests` → 4 passed / 0 failed
  - `cargo test -p opencoder-tui --lib app_helpers::tests::mouse_tests` → 18 passed / 0 failed（含既有 `subagent_fold` 进入子视图回归）
  - `cargo test -p opencoder-tui --lib app::app_loop::tests` → 153 passed / 0 failed（含 `subagent_cancel_mouse` 4 例与既有 steer 点击回归）
  - `cargo test -p opencoder-tui --lib chat::` → 267 passed / 0 failed（含 `chat::subagent_tests`、`chat::tests::subagent_*`、`line_accounting`）
- Clippy：`cargo clippy -p opencoder-tui --all-targets` → 零警告
- 测试范围：本次修改及其直接影响的链路（render / 鼠标命中 / app_loop 分发 / 聊天视图与行数核算）；未运行全量测试。
