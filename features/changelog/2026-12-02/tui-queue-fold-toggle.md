# TUI 队列面板折叠：body 块左下 `> [tok cost N]` / `▸ [tok cost N]` 角标一键收起 queued/steer 面板

一句话：ratatui TUI 的 body 块底边左下角 `[tok cost N]` 标题在有待处理输入（steer + queue）且非 plan
模式时前置一个折叠标记——`╰ > [tok cost N] ···╯` 面板展开态、`╰ ▸ [tok cost N] ···╯` 收起态（dim warn，
与 live 区 / subagent 分组头同款 `LIVE_ROW_OPEN_PREFIX` / `GROUP_ROW_CLOSED_PREFIX`）；点击标记一次切换
新的顶层 `ChatView::queue_collapsed`（默认展开），收起时 queued/steer 面板高度为 0（行与行按钮消失、该行
归还 body），待处理数归零时自动复位为展开；终端过窄时整个左下标签连同标记一起省略且不登记点击目标。

## 背景与决策

- 需求：queued/steer 面板（body 与 composer 之间，最多 3 行）在长会话里持续占用正文高度，用户希望像
  live 区 / subagent 分组头那样有一个 `> ` → `▸ ` 的折叠手段。
- 落点：面板本身没有独立标题行，body 块底边左下的 `[tok cost]` 角标是面板正上方最近的稳定锚点，
  标记放在它前面（` > ` 占 3 列，紧随左下角 `╰`）。
- 决策：
  - 折叠是**顶层视图**状态 `ChatView::queue_collapsed`（紧邻 `subagents_collapsed`，默认 `false` 展开）。
    面板是 live UI 而非转录内容，所以**不**经 `collapse_view` 作用到聚焦的 subagent 子视图（子视图聚焦时
    点击标记只翻顶层标记），也**不**加入 Ctrl+L `collapse_all_collapsible`。
  - 标记只在 `pending = steer + queue > 0` 且 plan 模式关闭时绘制
    （`queue_fold = (!plan_active && pending > 0).then_some(queue_collapsed)`），两种折叠状态都登记同一个
    3 列命中矩形，收起后不会丢失展开入口。
  - 待处理数归零时 `app_display::rearm_queue_fold` 把标记复位为展开：下一条到达的输入永远直接可见，
    不会藏在陈旧的收起状态后面；复用 `steer_queue_sources` 的聚焦语义（聚焦 running subagent 时按子视图
    的 steer 列表计数，done 子视图回退父列表）。该函数只写这一个标记，每帧在 `compute_display` 之前调用。
  - 过窄丢弃：新增单一决策函数 `theme::tok_label_fits(area_w, tokens_total, with_glyph)`，标签（含标记）
    放不下时整个左下标签连同标记一起省略、不登记命中；「裸标签放得下但标记 + 标签放不下」的宽度同样
    整体丢弃而不是只去标记（`[tok cost 0]` 口径：28 / 29 列丢弃、30 列放下）。

## 行为与实现

- `crates/tui/src/chat_types.rs`：`ChatView::queue_collapsed: bool`（紧邻 `subagents_collapsed`，
  `Default` = `false` 展开）。
- `crates/tui/src/chat.rs`：`toggle_queue_panel()`（紧邻 `toggle_subagents`）翻转该标记；
  `collapse_all_collapsible` 不触及它。
- `crates/tui/src/theme.rs`：`rounded_block_line_tok(.., queue_fold: Option<bool>)`——`Some(collapsed)`
  在 tok 标签前绘制标记（`>` / `▸`，`warn_color` + `DIM`）加一个空格；新增常量 `TOK_LABEL_RIGHT_RESERVE`（12）
  与辅助函数 `tok_label_text` / `tok_label_avail` / `tok_label_width`，以及
  `pub(crate) tok_label_fits(area_w, tokens_total, with_glyph)` 作为「过窄 → 整体丢弃」的唯一决策
  （`rounded_block_line_tok` 丢弃标签与 `render_body` 登记命中共用同一判定）。
- `crates/tui/src/render_hits.rs`：`MouseHits::queue_toggle_btn: Option<Rect>`——底边上覆盖 ` > ` 的 3 列矩形
  `(area.x + 1, area.bottom() - 1, 3, 1)`，两种折叠状态都登记，仅在该帧确实绘制了标记时为 `Some`。
- `crates/tui/src/render.rs`：`render()` 新增 `queue_collapsed` 参数（紧随 `queue_items`）；
  `queue_h = 0` 当 `plan_active || queue_collapsed`（面板行、行按钮消失，`queue_panel` 命中清空，该行归还
  body）；`queue_fold` 按上文规则计算并透传 `render_body`；每帧开头的命中清理与 `clear_chat_hits`
  （全屏接管帧）都重置 `queue_toggle_btn`；`render_body` 仅在
  `queue_fold.is_some() && tok_label_fits(area.width, tokens_total, true)` 时登记命中。
- `crates/tui/src/frame.rs`：`render_frame` 透传 `queue_collapsed`。
- `crates/tui/src/app.rs`：传入顶层 `chat.queue_collapsed`，并在 `app_loop::compute_display` 之前调用
  `app_display::rearm_queue_fold(&mut chat, subagent_focus, &queue_items)`。
- `crates/tui/src/app_mouse.rs`：`top_btn` 判定之后、队列行按钮循环之前判定 `queue_toggle_btn`：命中 →
  `chat.toggle_queue_panel()` 并返回 `MouseOutcome::None`，scroll / follow / `queue_scroll` 不动
  （标记位于 body 底边、也在 `hits.body` 内，必须先于 body 内的其它判定）。
- `crates/tui/src/app_display.rs`：纯函数 `rearm_queue_fold` + 3 个内联单测。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 展开态：面板区域与行可见、`> [tok cost 0]` 绘制在 body 底边、命中矩形 `(1, body.bottom()-1, 3, 1)` | `expanded_panel_shows_rows_and_open_glyph` | `crates/tui/src/render_tests/queue_fold.rs` |
| 收起态：无面板区域 / 无行按钮 / 行文本消失，`▸ [tok cost 0]` 仍可达，body 高度比展开多 1，命中矩形随底边下移 | `collapsed_panel_hides_rows_but_keeps_fold_glyph_reachable` | `crates/tui/src/render_tests/queue_fold.rs` |
| 无待处理（标记即使陈旧为 true）或 plan 模式：无面板、无标记、无命中 | `no_pending_or_plan_mode_hides_glyph_and_panel` | `crates/tui/src/render_tests/queue_fold.rs` |
| `Some(false)`：`╰ > [tok cost 0]`、3 列命中矩形、标记格 warn + DIM | `queue_fold_glyph_expanded_before_tok_label_with_hit_rect` | `crates/tui/src/render_tests/tok_cost.rs` |
| `Some(true)`：标记换为 `▸`，命中矩形不变 | `queue_fold_glyph_folded_marker_same_rect` | `crates/tui/src/render_tests/tok_cost.rs` |
| `None`：不画标记、不登记命中，标签保持原有形态 | `queue_fold_absent_registers_no_hit_rect` | `crates/tui/src/render_tests/tok_cost.rs` |
| 过窄：28 / 29 列裸标签放得下但「标记 + 标签」整体丢弃且 `queue_toggle_btn == None`，30 列放下；copy 模式不画不登记 | `queue_fold_dropped_with_label_when_too_narrow_or_in_copy_mode` | `crates/tui/src/render_tests/tok_cost.rs` |
| 全屏接管帧经 `clear_chat_hits` 清空折叠命中 | `fullscreen_frame_clears_the_queue_fold_hit` | `crates/tui/src/render_clear_tests.rs` |
| 点击标记只翻顶层标记、再点展开、矩形外 1 列不触发、无命中不触发；scroll / follow / queue_scroll 不动、返回 `MouseOutcome::None` | `fold_glyph_click_toggles_only_the_top_level_flag` | `crates/tui/src/app_helpers_tests/queue_fold_click_tests.rs` |
| 聚焦 subagent 时点击标记翻顶层标记、子视图 `queue_collapsed` 不动 | `fold_glyph_click_never_flips_a_focused_subagent_view` | `crates/tui/src/app_helpers_tests/queue_fold_click_tests.rs` |
| 归零复位：无待处理 → 展开；有 steer / queue 项保持用户选择；展开态保持 | `rearm_resets_fold_to_expanded_when_nothing_pending` / `rearm_keeps_user_fold_while_items_pending` | `crates/tui/src/app_display.rs` |
| 复位跟随聚焦作用域：running 子视图无 steer 时复位、子视图有 steer 时保持、done 子视图回退父列表 | `rearm_follows_the_focused_subagent_scope` | `crates/tui/src/app_display.rs` |
| 端到端：真实 store 持久化 → resume 镜像 → 整帧渲染（glyph 绘制列与命中矩形对齐、面板行可见）→ 真鼠标点击折叠 → 新入队保持折叠 → drain 归零按 app.rs 调用序复位展开、已消费行不回 store 恢复 | `resumed_rows_paint_open_glyph_click_folds_and_frame_follows` / `arrivals_hold_fold_drain_rearms_via_app_call_shape` | `crates/tui/src/queue_fold_e2e_tests.rs`（挂 `crate::app::app_display::queue_fold_e2e`） |
| 既有 `render()` / `render_body()` 调用点机械追加 `queue_collapsed` 参数、`MouseHits` 字面量补 `queue_toggle_btn: None` | — | `render_tests/{arrow_click,body,chips,composer,cursor_popup,live,subagent_cancel_btn,subagent_group,timer}.rs`、`render_clear_tests.rs`、`app_helpers_tests/{mouse_tests,mouse_helpers}.rs` |

- 定向回归（TUI，实际执行结果）：
  `cargo test -p opencoder-tui --lib tok_cost` → 26 passed / 0 failed；
  `cargo test -p opencoder-tui --lib queue_fold` → 10 passed / 0 failed；
  `cargo test -p opencoder-tui --lib queue_panel` → 27 passed / 0 failed；
  `cargo test -p opencoder-tui --lib app_display` → 11 passed / 0 failed；
  `cargo test -p opencoder-tui --lib clear_tests` → 5 passed / 0 failed；
  `cargo test -p opencoder-tui --lib queue_fold_e2e` → 2 passed / 0 failed（src 层 e2e）；
  `cargo test -p opencoder-tui --test resume_queue_display --test queue_admit_offloop
  --test queued_skill_drain --test tok_cost_replay` → 3 / 1 / 1 / 8 passed / 0 failed
  （排队与 tok cost 直接链路的集成 e2e）。
- Clippy：`cargo clippy -p opencoder-tui --all-targets --no-deps -- -D warnings` → opencoder-tui 零警告。
  如实说明：同一命令去掉 `--no-deps` 会报 2 个既有 unused-import 警告（`TaskOutcome`、`expand_tabs`），
  来自工作区里无关的在途 `crates/session` 改动，不属于本变更、未触碰。
- `cargo check -p opencoder-tui --all-targets` → 通过。
- 测试范围：本次修改及其直接影响链路；未运行全量 Rust 测试、SPA 测试与 UI 验收。

## 行数 gate

- 新增文件（≤ 400）：`crates/tui/src/render_tests/queue_fold.rs` 186、
  `crates/tui/src/app_helpers_tests/queue_fold_click_tests.rs` 127、
  `crates/tui/src/queue_fold_e2e_tests.rs` 336
  （分别在 `render_tests/mod.rs` / `app_helpers_tests/mod.rs` / `app_display.rs` 登记）。
- 迭代文件（≤ 800）：`app.rs` 800、`chat.rs` 789、`app_helpers_tests/mod.rs` 754、`render.rs` 724、
  `theme.rs` 647、`render_clear_tests.rs` 528、`chat_types.rs` 488、`app_display.rs` 475、
  `tok_cost.rs` 410、`render_hits.rs` 408、`mouse_tests.rs` 342、`app_mouse.rs` 330、`frame.rs` 150。

## Impact Surface

- TUI：有待处理输入且非 plan 模式时，body 块底边左下角标变为 `╰ > [tok cost N] ···╯`（展开）/
  `╰ ▸ [tok cost N] ···╯`（收起，dim warn）；点击标记切换 queued/steer 面板的显示，收起时面板行与
  行按钮消失、该行归还 body；待处理数归零后自动回到展开；终端过窄（`[tok cost 0]` 口径 < 30 列）时
  整个左下标签连同标记省略且不可点击。Ctrl+L 不收起该面板。
- 未改 API / CLI / 依赖 / Ontology 目录；Web 不涉及。

## Related Docs

- [2026-11-27 subagent-fold-toggle.md](../2026-11-27/subagent-fold-toggle.md)（subagent 分组头折叠：同为
  `> `/`▸ ` 标记，但属转录的视图级状态、经 `collapse_view`、Ctrl+L 收起；本面板折叠为顶层 live UI，两者刻意不同）
- [agents/frontend/tui/index.md](../../../agents/frontend/tui/index.md)（`toggle_queue_panel` 契约已同步）
