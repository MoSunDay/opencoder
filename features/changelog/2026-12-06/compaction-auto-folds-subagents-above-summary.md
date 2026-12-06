# 压缩后 Compaction 上方的 subagent 分组默认收起

一句话：压缩落地（live `Compaction` 事件终态或任一 compacting 重建）后，位于
最新 `Compaction` 块**上方**的 subagent 分组默认收起为 `▸ subagents` 头行，
其后（摘要之下、包括压缩后新起的 run）的分组保持展开；用户点击分组头的显式
选择清除该默认折叠。

## 背景

- subagent 分组披露原本只有视图级 `ChatView::subagents_collapsed` 一个开关：
  要么全展开、要么全收起。压缩把历史折叠进摘要后，摘要上方的历史卡片（失联
  记录 / 携带卡片）仍按用户此前未折叠的选择整段展开，压住了压缩后的新转录；
  而若简单地置 `subagents_collapsed = true`，压缩之后新起的子代理 run（新分组）
  也会跟着收起，运行态不可见。
- 因此需要「按组生效、可被显式选择覆盖」的默认折叠，而不是再翻一次全局开关。

## 行为（不变量）

- I1 压缩落地（`compaction_block.rs::finalize_compaction` 三个分支：流式终态 /
  孪生去重 / 新建块）即武装 `ChatView::subagents_auto_folded`。
- I2 渲染期解析覆盖范围：仅「块序号 < 最新 `Compaction` 块序号」的分组收起
  （`subagent_run_auto_collapsed`；无 `Compaction` 块则折叠不覆盖任何分组），
  摘要之下的分组与其后新起的 run 一律保持展开；行隐藏时行级点击目标同步消失。
- I3 compacting 回放 / 重建四条路径同用 I1/I2：resume 与 `/task` 切换
  （`replay::replay_into_chat`，武装点在其内层 `replay_into_chat_inner`）、
  store-aware `replay::rebuild_after_reset`（复用内层武装）、store-free
  `reset_fold::rebuild_view_from_messages`、remote 内联（走后者）——摘要上方的
  失联记录 / 携带卡片默认收起，保留 tail 下的卡片不收。
- I4 分组头点击（`toggle_subagents`）翻转 `subagents_collapsed` 的同时清除
  `subagents_auto_folded`——显式选择永远压过默认折叠，第二次点击能把摘要上方
  的分组重新展开；Ctrl+L 语义不变（置折叠侧，不清默认折叠）。
- I5 顺序契约不变：`[失联子代理记录, Compaction, 保留 tail, 继续的 run]`；行
  计账三镜像（`flatten_with` / `collect_headers` / `line_accounting` 断言）同
  步更新，保持对齐。

## 实现

- `chat_types.rs`：`ChatView` 新增 `subagents_auto_folded: bool`（默认 false，
  不随重建携带——compacting 重建后按 I3 重新武装）；`Subagent` 变体与
  `SubagentHeader` 文档同步。
- `compaction_block.rs`：`collapse_subagents_above_compaction`（武装标记）、
  `subagent_auto_fold_boundary`（最新 `Compaction` 块序号）、
  `subagent_run_auto_collapsed`（分组级判定）；`finalize_compaction` 改为单出口
  并在末尾武装。
- `chat.rs`：`toggle_subagents` 清除标记；`collapse_all_collapsible` 不变。
- `chat_flatten.rs` / `chat_headers.rs` / `chat_tests/line_accounting.rs`：
  三个镜像走均在 run 首块读一次 `subagent_run_auto_collapsed` 并贯穿整段 run，
  分组头字形与行级 skip / 计账按 `subagents_collapsed || run_auto_fold` 判定。
- `session_ui/replay.rs` / `session_ui/reset_fold.rs`：compacting 分支调
  `collapse_subagents_above_compaction`（clear-context 不武装）。武装点收敛在
  `replay_into_chat_inner` 尾部（resume、`/task` 切换与 `rebuild_after_reset`
  一处共享，后者不再重复武装）；store-free 折叠在 `rebuild_view_from_messages`
  末尾自武装。

## 功能 → 测试名

| 功能 | 测试 | 位置 |
|---|---|---|
| 压缩武装默认折叠、上方 run 收起、行目标消失、账目对齐 | `compaction_auto_folds_the_run_above_the_summary_but_not_later_runs` | `crates/tui/src/chat_tests/subagent_fold.rs` |
| 摘要后新 run 展开渲染、仅它暴露行目标 | 同上（后半段断言） | 同上 |
| 分组头点击清除默认折叠，二次点击全量展开 | `group_header_click_clears_the_compaction_auto_fold` | 同上 |
| 嵌套 compacting 重建：摘要上方携带卡片收起、行隐藏 | `compacting_nested_reset_auto_folds_the_cards_above_the_summary` | `crates/tui/src/session_ui/reset_fold_tests.rs` |
| 嵌套 compacting 重建：保留 tail 下卡片保持展开 | `compacting_nested_reset_keeps_cards_under_the_retained_tail_expanded` | 同上 |
| store-aware 重建：失联记录置摘要上方且默认收起 | `compacting_store_rebuild_auto_folds_detached_records_above_the_summary` | 同上 |
| resume 回放入口：同一压缩转录同样武装（与 mid-run 重建一致） | `resume_replay_auto_folds_detached_records_above_the_summary` | 同上 |
