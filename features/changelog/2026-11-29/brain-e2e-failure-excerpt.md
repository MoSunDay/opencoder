# Brain E2E 失败摘要保留 libtest panic 块

## 范围与原因

`brain-e2e` 的 `project` 阶段在 CI 上失败，但 `scripts/ci/brain.py::failure_excerpt` 只把 FATAL、浏览器原始错误、`[err]` 日志行和最后 10 行放进注解；libtest 的 panic 消息（含 `output_md` 错误链）位于 `---- <name> stdout ----` 块内、紧接 `stack backtrace:` 之前，被 backtrace 尾部淹没，注解里只剩栈帧。本机以 CI 驱动复现 `project` 阶段（`unshare` 私有挂载与 PID 命名空间、root 持有的 `TMPDIR`、`RUST_BACKTRACE=1`，另加 `RUST_TEST_THREADS=2`、`taskset -c 0,1` 模拟 2 vCPU、`env -i` 剥离环境）均通过，需要下一次远端运行的注解直接给出失败探针名。

## 实现

- `failure_excerpt()`：新增纯函数 `libtest_failures()`，提取每个 `---- <name> stdout ----` 块（到 `stack backtrace:` / `note: run with` / `failures:` 为止，最多 80 行）以及未被捕获的 `panicked at` 行及其消息行，排在 FATAL、浏览器原始错误之后、`[err]` 之前；优先块上限 3400 → 12000 字符，尾部 10 → 40 行。
- `report_failure()`：注解改经纯函数 `annotation()` 逐行转义并在 4000 字符内按整行截断；`$GITHUB_STEP_SUMMARY` 继续写入完整摘要。
- 不新增依赖；不改变任何测试的运行方式或判定。顺带修正 `brain_layered_v4.rs` 中一行被截断的注释，断言值不变（42）。

## 测试覆盖

| 功能 | 测试或入口 | 文件 |
| --- | --- | --- |
| libtest panic 块先于 backtrace 尾部，尾部保留结果行 | `test_libtest_panic_block_precedes_the_backtrace_tail` | `scripts/ci/test_brain.py` |
| 未捕获 panic 保留消息行 | `test_uncaptured_panic_keeps_its_message_line` | `scripts/ci/test_brain.py` |
| 注解按整行截断且不超上限 | `test_annotation_keeps_whole_lines_within_the_limit` | `scripts/ci/test_brain.py` |
| 失败报告同时写注解与步骤摘要 | `test_failure_report_bounds_the_annotation_and_summarizes_everything` | `scripts/ci/test_brain.py` |
| 浏览器 FATAL 在长 backtrace 后仍可见 | `test_browser_process_failure_survives_a_long_rust_backtrace` | `scripts/ci/test_brain.py` |
| v4 表不抬升 schema 水位 | `brain_v4_tables_do_not_increment_current_schema_version` | `crates/store/tests/brain_layered_v4.rs` |

## 验证

- `python3 -m unittest discover -s scripts/ci -p 'test_*.py'`：11 通过（原 7 + 新 4）；`node --test scripts/acceptance/brain/failure.test.js`：2 通过。
- `python3 scripts/ci/brain.py --output /tmp/brain-e2e prepare` 与 `project`：本机通过，`executor_team_dag_brain` 5 passed；同一测试二进制在 2 vCPU / 剥离环境模拟下 3 次均 5 passed。
- `cargo fmt --all -- --check` 在 HEAD 独立工作树通过；未运行全量测试。
