# DAG 执行器 E2E 失败带上运行时错误文本

## 范围与原因

`brain-e2e` 的 `project` 阶段在 CI（GitHub 托管 `ubuntu-latest`）上稳定失败于 `dag_executor_runs_inline_spec_and_writes_artifacts`，注解里的 panic 消息只有 run 行的 `DAG 终态 error：… - run: unknown`。DAG 运行时的真实错误（`run_finished` 事件的 `error`、容器 `private/start.log`）只落在以 run id 为 session 的事件表与随测试销毁的临时目录里，run 行看不到；本机在 tmpfs `/tmp`、私有挂载/PID 命名空间、`env -i`、2 vCPU 等模拟下均通过，无法从远端结果定位宿主差异。

## 实现

- `crates/project/tests/executor_team_dag_brain.rs`：新增 `failure_details()`——读取宿主 session 上带 `error` 的事件（`run_finished` / 步骤事件）与 `<run>/private/start.log`（最多 8 KiB）；`wait_run_done()` 增加-store 参数，超时断言带上该文本；`dag_executor_runs_inline_spec_and_writes_artifacts` 的终态断言消息同样附带。只改断言消息，不改任何判定或运行方式。

## 测试覆盖

| 功能 | 测试或入口 | 文件 |
| --- | --- | --- |
| 终态断言消息附带 `run_finished` 错误与 `start.log` | `dag_executor_runs_inline_spec_and_writes_artifacts`（本机以 `runc` 包装脚本令 `run` 失败复现：消息含 `DAG container preparation failed: DAG container failed: …`） | `crates/project/tests/executor_team_dag_brain.rs` |
| 超时断言消息附带同一诊断 | `wait_run_done` | `crates/project/tests/executor_team_dag_brain.rs` |

## 验证

- `python3 scripts/ci/brain.py --output /tmp/brain-e2e project`：本机 54 passed；`cargo fmt --all -- --check` 通过。
- 未运行全量测试。
