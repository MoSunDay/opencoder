# runc 沙箱根 tmpfs 改由启动挂载命名空间挂载

## 范围与原因

`brain-e2e` 的 `project` 阶段在 CI（GitHub 托管 `ubuntu-latest`，2026-11 起切换到 Ubuntu 26.04，自带 runc 1.4+）上稳定失败于 `dag_executor_runs_inline_spec_and_writes_artifacts`；`c15e2c706` 带上的运行时错误为 `runc run failed: unable to start container process: error during container init: error mounting "tmpfs" to rootfs at "/": create mountpoint for / mount: mountpoint "<run>/bundle/root" is on the top of rootfs`。新版 runc（libpathrs 版 `createOpenMountpoint`，opencontainers/runc#5070）拒绝任何目标为 rootfs 自身的挂载，而 bundle 一直把 tmpfs `/` 作为第一条 OCI 挂载盖在空锚点 `bundle/root` 上；本机 runc 1.1.12 没有该检查，所以从未复现。

## 实现

- `crates/dag-runtime/src/sandbox/host.rs`：tmpfs `/` 的选项收敛为 `ROOT_TMPFS_OPTIONS` 与 `root_tmpfs()`；`mounts()` 只产出宿主只读绑定。
- `crates/dag-runtime/src/sandbox/run/config.rs`：`render` 接收后端。clone3 bundle 仍把 tmpfs `/` 放在第一条（启动器在自己的挂载命名空间内应用）；runc bundle 不再包含该条目。
- `crates/dag-runtime/src/sandbox/run/launch.rs`（新）：`runc run` 子进程在 fork 与 exec 之间（`Command::pre_exec`）`unshare(CLONE_NEWNS)`、把挂载设为私有、再把同一 tmpfs 挂到锚点上；runc 以该 tmpfs 为 rootfs（自绑定、`root.readonly` 封根不变）。命名空间随 `runc run` 退出消失，容器持有自己的副本；宿主锚点保持为空，节点挂载表不出现任何沙箱挂载——规则 04 §19 的约定不变，只是 runc 后端的实现方式改变。失败的步骤先写入 `private/start.log` 再把 errno 交还，`start_runc` 的失败消息同时带上日志与 spawn 错误。
- `crates/dag-runtime/src/sandbox/run/mod.rs`：`start_runc` 安装上述 setup；`prepare` 把后端传给 `render`。

## 测试覆盖

| 功能 | 测试或入口 | 文件 |
| --- | --- | --- |
| runc bundle 不含目标 `/` 的挂载，其余条目与 clone3 bundle 完全一致 | `runc_bundle_leaves_the_tmpfs_root_to_the_launch_namespace` | `crates/dag-runtime/src/sandbox/run/config_tests.rs` |
| 启动 setup 的 tmpfs 参数与 bundle 条目同源；失败步骤写 stderr 并返回 errno | `tmpfs_options_match_the_bundle_entry`、`step_names_a_failed_step_on_stderr` | `crates/dag-runtime/src/sandbox/run/launch.rs` |
| 沙箱运行期间宿主锚点为空且无挂载；清理后节点挂载表不含运行目录 | `sandbox_environment.rs`（真实 runc 沙箱，runc 1.1.12 与 1.4.4） | `crates/dag-runtime/tests/sandbox_environment.rs` |
| CI 复现用例 | `dag_executor_runs_inline_spec_and_writes_artifacts`（`brain.py project`） | `crates/project/tests/executor_team_dag_brain.rs` |

## 验证

- 复现：以 runc 1.4.4 对「tmpfs `/` 为首条挂载」的旧 bundle 直接 `runc run`，得到与 CI 注解完全相同的 `mountpoint … is on the top of rootfs` 错误；本机 runc 1.1.12 对同一 bundle 正常启动。
- `cargo test -p opencoder-dag-runtime --lib sandbox::`：49 passed（含新增 3 例）。
- `cargo test -p opencoder-dag-runtime --test sandbox_environment`（真实沙箱）：runc 1.1.12 / 1.4.4 / 1.6.0 各 2 passed，`DAG_TEST_SANDBOX=clone3` 2 passed。
- `python3 scripts/ci/brain.py`：`project` 在 runc 1.1.12 / 1.4.4 / 1.6.0 下各 54 passed；`restart` 在 runc 1.1.12 与 1.6.0 下各 2 passed；`browser` 1 passed。
- `cargo fmt --all -- --check`、`cargo clippy -p opencoder-dag-runtime --lib --tests` 通过。
- 未运行全量测试；`milestone`、`scheduler` 阶段不涉及沙箱，本次未运行。
