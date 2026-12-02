# worker 原生停止测试改为双后端感知的拆解断言

一句话：`operations::admission::tests::stop_signal::native_cancel_reaps_runc_and_descendants_without_model_calls`
在 `DAG_TEST_SANDBOX=clone3` 下的失败根因更正为「末尾断言硬编码 runc 产物 `runc-state`」（clone3 后端不创建该目录，
`mod.rs` 仅 `Backend::Runc` 分支创建）；取消本身**收敛正常**（收敛后内核随 PID namespace init 之死收割全部
namespace 成员，含夹具 fork 的 `pause` 孙进程）。测试改为：进程树全收割作为两后端共同断言，`runc-state`
清空断言按 `container.json` 的实际 `backend` 字段分支。

## 背景与更正

- `064f7781f` 提交信息记录的已知问题「clone3 下 cancel 不收敛（30s 超时）」经本轮取证**不成立**：
  实测该测试在 clone3 下 0.9-3.2s 内即收敛到 `ExecutionStatus::Cancelled`，此前 panic 行号（:170）
  实为收敛断言之后的 `read_dir(runc-state)` ENOENT。
- 收敛语义：取消令牌触发后，step relay 以 SIGTERM/SIGKILL 终止直接步骤进程；容器清理时
  `Launcher::stop` 关租约 → launcher 对 init SIGKILL → 内核对 PID namespace 全体成员发 SIGKILL
  （含 orphan 孙进程）→ launcher reap 后退出 → unmount 成功（无 mount 占用即证无存活成员）。
  与 rules/04「取消终止该步骤进程树」一致，clone3 实现无需改动。

## 行为与实现

- `crates/worker/src/operations/admission/tests/stop_signal.rs`：
  - 收敛后新增进程探针：遍历 `/proc/*/comm` 断言名为 `hold` 的夹具进程（父步骤 + fork 的
    `pause` 孙进程）10s 内全部退出——两后端共同不变量，runc 路径同样受益（此前该断言仅隐含于
    `runc-state` 清空）。
  - `runc-state` 清空断言改读 `run/container.json` 的 `backend` 字段，仅 `runc` 时执行；clone3
    后端的拆解证据由探针 + 状态收敛（`cleanup()` unmount 成功）承载。

## 测试覆盖

| 功能 | 测试名 | 文件 |
|------|--------|------|
| 取消收割整棵步骤进程树（含 fork 孙进程） | `native_cancel_reaps_runc_and_descendants_without_model_calls` | `crates/worker/src/operations/admission/tests/stop_signal.rs` |

- 定向回归（`cargo test -p opencoder-worker --lib operations::admission::tests::stop_signal:: -- --test-threads=1`）：
  - `DAG_TEST_SANDBOX=clone3`：1 passed / 0 failed（0.93s）
  - `DAG_TEST_SANDBOX=auto`（本机解析 clone3）：1 passed / 0 failed（3.18s）
  - 默认 runc：2 passed / 0 failed（1.77s）
  - 复跑后无残留 `hold` 进程（`pgrep -x hold` 空）。
- Clippy：`cargo clippy -p opencoder-worker --all-targets` 零警告；`cargo fmt --check` 零差异。
- 测试范围：本次修改及其直接影响的停止链路（clone3 exec/launch 取消路径经上表三模式覆盖）；
  未运行全量测试。
