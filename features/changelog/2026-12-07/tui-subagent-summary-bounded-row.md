# TUI：subagent 卡片 summary 恒为单行有界（回放行与实时行同形）

一句话：`ChatBlock::Subagent::summary` 无论来自实时 `SubagentEnd` 还是回放重建的持久化
`result`，都在入口处经 `subagent_summary_preview` 单行化并截断到 `SUBAGENT_SUMMARY_COLS`
（120 显示列）；store 仍保留全文，`[→ view]` 子视图与模型侧 `task_result` 读回不受影响。

## 背景

- 实时行的 summary 由 session 生成：`(N tool calls) + 结果前 120 字符`，天然一行。
- 回放行（启动 resume、`/task` → Resume 切换、压缩落地后的 mid-run 重建）都经
  `build_subagent_block`（本提交位于 `session_ui/replay.rs`，并行的卡片并发重建重构将其移至
  `session_ui/subagent_blocks.rs`，改动随之保留），其 summary 原本是**完整持久化 result**
  （可多行、数 KB）：`chat_flatten.rs` 把它原样塞进一个 Span → 行超长；内嵌 `\n` 还让
  `collect_headers` / `line_accounting` 的「1 行」账目失真。
- Compaction 上方的 run 虽默认折叠为 `▸ subagents`，点开后同样是这些超长行。

## 行为（不变量）

- I1 `chat_types::SUBAGENT_SUMMARY_COLS = 120`：与 session 实时预览 120 字符、SPA
  `SUMMARY_MAX = 120` 对齐，是卡片 summary 的唯一列预算。
- I2 `chat_helpers::subagent_summary_preview` = `short(s, SUBAGENT_SUMMARY_COLS)`：单行化
  （`\n` → 空格、去 `\r`）+ 显示宽度截断 + 省略号，CJK 安全。
- I3 四条产出 summary 的路径同用 I2：实时 `chat.rs::mark_subagent_done`（实时预览本身
  也可能含换行）、`build_subagent_block` 的 Completed / Failed 分支（完整 result）；
  `(cancelled)` / `(interrupted)` 标记不变。resume / `/task` 切换（`replay_into_chat_with`）
  与 store-aware 重建共用 `build_subagent_block`，自然覆盖。
- I4 行恒为 1 行，`flatten_with` / `collect_headers` / `line_accounting` 三个镜像无需改动。
- 回放行不加 `(N tool calls)` 前缀：它由 session 实时生成，回放侧没有可靠的工具调用计数，
  且会破坏现有 `summary == "found 5 TODOs"` 断言；「同形」按**单行、有界**落地。
- UI 副本截断、DB 全文不变——沿用 2026-12-02 的长度策略。

## 改动

- `crates/tui/src/chat_types.rs`：新增 `SUBAGENT_SUMMARY_COLS`。
- `crates/tui/src/chat_helpers.rs`：新增 `subagent_summary_preview`。
- `crates/tui/src/chat.rs`：`mark_subagent_done` 改用 `subagent_summary_preview`；
  `pub(crate)` 重导出供 `session_ui` 使用。
- `crates/tui/src/session_ui/replay.rs`：`build_subagent_block` 的 `summary` 改用
  `subagent_summary_preview`（替换原 `sanitize_multiline`）；并行重构移至
  `session_ui/subagent_blocks.rs` 后同一行保留。
- `agents/frontend/tui/index.md`：`session_ui/replay.rs` 条目补说明。

## 功能 → 测试名

| 功能 | 测试 | 位置 |
|---|---|---|
| 回放卡片：多行 / 500 字符 result（Completed 与 Failed）→ 无换行、宽 ≤ 120、带省略号、保留头部 | `replayed_subagent_summary_is_one_bounded_line` | `crates/tui/src/session_ui/subagent_block_tests.rs` |
| 实时 `SubagentEnd` 含换行 → 卡片 summary 单行，flatten 仅「分组头 + 1 行」，账目对齐 | `subagent_end_with_newlines_stays_one_row` | `crates/tui/src/chat_tests/subagent_fold.rs` |
| `replay_into_chat` 入口：长多行 result 记录的 summary 有界 | `replay_bounds_a_long_multiline_result_to_one_summary_row` | `crates/tui/tests/subagent_replay.rs` |
| store-aware 重建：摘要上方失联卡片的 summary 单行有界 | `compacting_store_rebuild_bounds_the_detached_card_summary` | `crates/tui/src/session_ui/reset_fold_tests.rs` |

## 实际执行结果

两轮定向验证，均为本改动及其直接影响链路；未运行全量测试。

**1. 工作区（并行重构可编译后，最终基线）**——卡片构建器已在 `session_ui/subagent_blocks.rs`：

| 命令 | 结果 |
|---|---|
| `cargo clippy -p opencoder-tui --all-targets -- -D warnings` | Finished，零警告 |
| `cargo test -p opencoder-tui --lib subagent_block_tests` | 7 passed / 0 failed |
| `cargo test -p opencoder-tui --lib subagent_fold` | 14 passed / 0 failed |
| `cargo test -p opencoder-tui --test subagent_replay` | 6 passed / 0 failed |
| `cargo test -p opencoder-tui --lib reset_fold_tests` | 11 passed / 0 failed |
| `cargo test -p opencoder-tui --lib subagent`（含既有卡片 summary 断言的 `subagent_tests`） | 143 passed / 0 failed |

**2. 隔离 worktree（`HEAD` `1f993dda2` + 同一份改动）**——首轮验证时工作区的
`opencoder-tui` 因并行重构进行中无法编译（`rebuild_after_reset` 已移除但仍被重导出、
`app_task` 编辑中），故在 `HEAD` 的临时 `git worktree` 上叠加同一份改动验证
（`build_subagent_block` 在 `HEAD` 位于 `session_ui/replay.rs`，函数体相同）；上表前五条
命令结果一致，worktree 与构建产物已清理。

- 首轮 `reset_fold_tests` 10 passed / 1 failed：新增用例把任务行直接建成 Completed，
  `create_subagent_task` 只持久化创建字段、终态行不再被完成写覆盖，`result` 为空；改为真实
  时序（Running 创建 → `complete_subagent_task` 写入长结果）后通过。
- 未执行：手动 TUI 验收（`/task` → Resume、压缩后点开 `▸ subagents`）。
