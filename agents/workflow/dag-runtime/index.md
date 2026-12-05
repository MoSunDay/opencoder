Commit: dd29777bef5c1929a88752702460d21a4955a25b

# dag-runtime 模块

节点侧 DAG 调度与执行。一次运行归属一个节点、一个沙箱容器（`dag.sandbox` 选 `runc` 或原生 clone3 后端，缺省 `runc`），
共享一个运行级写时复制工作区；Server 不链接此运行时。

## 索引
- [runtime.rs](../../../crates/dag-runtime/src/runtime.rs) — 单次认领运行的整体调度循环
- [runtime/scheduler.rs](../../../crates/dag-runtime/src/runtime/scheduler.rs) — 共享运行并发额度的调度器，轮转逻辑节点
- [runtime/input.rs](../../../crates/dag-runtime/src/runtime/input.rs) — 启动容器前冻结完整运行输入
- [runtime/dynamic.rs](../../../crates/dag-runtime/src/runtime/dynamic.rs) — 动态组展开与恢复
- [runtime/managed/](../../../crates/dag-runtime/src/runtime/managed/mod.rs) — 未终态操作保留不计入依赖终态表
- [control/](../../../crates/dag-runtime/src/control/mod.rs) — 节点本地命令邮箱；仅调度器写步骤状态
- [resources.rs](../../../crates/dag-runtime/src/resources.rs) — 运行资源固定（`frozen_resources`）
- [layout.rs](../../../crates/dag-runtime/src/layout.rs) — 单行 re-export（`pub use opencoder_dag::layout::run_parent`），实现锚点在
  [dag 模块](../dag/index.md)
- [sandbox/run/](../../../crates/dag-runtime/src/sandbox/run/mod.rs) — 容器装配（`prepare`）：运行级 overlay 工作区（`dag.workspace_dir`
  只读下层 → `<run>/workspace`，写层 `upper`/`work`，`mounts.rs` 的 `overlay`）、运行器目录校验、宿主只读映射（`host.rs`、`config.rs`）；
  runc 后端的根 tmpfs 由 `launch.rs` 在 `runc run` 子进程的私有挂载命名空间先挂到锚点再 exec（bundle 不含目标 `/` 的挂载）
- [sandbox/host.rs](../../../crates/dag-runtime/src/sandbox/host.rs) — 宿主映射：运行目录内空锚点 `bundle/root` 上的只读 tmpfs `/`，
  宿主 `/usr /etc /bin /sbin /lib /lib64` 与运行器目录（`RUNNERS_MOUNT` = `/run/opencoder/bin`）只读绑定其上
- [sandbox/supervisor.rs](../../../crates/dag-runtime/src/sandbox/supervisor.rs) — 步骤进程树监督
- [sandbox/runc/](../../../crates/dag-runtime/src/sandbox/runc/cleanup.rs) — 容器删除回收与 init 退出核对
- [sandbox/clone3/](../../../crates/dag-runtime/src/sandbox/clone3/mod.rs) — 原生 clone3 后端：`dag.sandbox` 选择与进程身份（`mod.rs`）、
  启动器 `launch`（`launcher.rs`、`launch.rs`）、步骤中继 `exec`（`exec.rs`）、挂载 / 降权 / 进程规格（`mounts.rs`、`privilege.rs`、`process.rs`）
- [sandbox/codex/](../../../crates/dag-runtime/src/sandbox/codex/mod.rs) — Codex 启动契约：`broker.rs`、`startup.rs`（托管启动清单从宿主
  `/usr/share/opencoder/codex-startup.json` 读取）
- [exec/](../../../crates/dag-runtime/src/exec/mod.rs) — 步骤执行器与共享管线（`StepCtx`、native、agent_runc 等）
- [step_io.rs](../../../crates/dag-runtime/src/step_io.rs) — 从运行循环提取的单步产物落盘
- [step_log.rs](../../../crates/dag-runtime/src/step_log.rs)、[dag_events.rs](../../../crates/dag-runtime/src/dag_events.rs) — 步骤输出落库与运行事件
- [exec/runc_events.rs](../../../crates/dag-runtime/src/exec/runc_events.rs) — 容器 Agent 事件导入子会话
- [exec/native/artifacts.rs](../../../crates/dag-runtime/src/exec/native/artifacts.rs) — 声明驱动的任务产物归档

## 运行器镜像
沙箱 `/` 不复制 rootfs 镜像：步骤直接使用宿主的 `python3`、`git`、`rg` 与 coreutils；镜像只需 `usr/bin/` 下的三个运行器
（`dag-runner`、`agent-step-runner`、`agent-session-runner`），不含 Python、工具、ldd 库镜像、Codex 或托管启动。
运行器目录取 `dag.runners_dir`，回退 `<dag.rootfs_dir>/usr/bin`（`host.rs` 的 `runners_dir`）；Agent 步骤的 Codex 须安装在
宿主映射路径（`/usr/...`）或运行器目录（`/run/opencoder/bin/...`）。
- [prepare-dag-rootfs.sh](../../../scripts/prepare-dag-rootfs.sh) — 运行器镜像制备：构建并拷贝三个运行器到 `<out>/usr/bin`（即 `dag.runners_dir`）
- [tests/](../../../crates/dag-runtime/tests/sandbox_environment.rs) — 沙箱、preflight 与 run_loop 集成测试
- [runc_scheduling/main.py](../../../scripts/acceptance/runc_scheduling/main.py) — 两节点验收（`DAG_TEST_SANDBOX` 钉 `runc` / `clone3` 后端）

## 测试环境操作序
跑原生 e2e 前先 `scripts/prepare-dag-rootfs.sh target/<profile>/dag-rootfs` 重建运行器镜像，再 `cargo build --workspace --bins` 刷新
workspace 可执行文件——夹具按 build-info 比对并拒绝陈旧镜像或陈旧 sibling 可执行文件（fail-fast 提示见
`dag-runtime/tests/support/container.rs` 与 worker `tests/support/mod.rs`）。后端由 `DAG_TEST_SANDBOX=runc|auto|clone3` 选择（缺省 `runc`）；
断言 clone3 形态的夹具（如 bundle 首挂载为 tmpfs `/`）须以 `auto`（内核/euid 支持时解析 clone3）或 `clone3` 运行。

## 相关
- [执行约定](../../../rules/04-dag-execution-contract.md)、[DAG 能力](../../../features/platform/dag/index.md)
- [dag](../dag/index.md)（[动态步骤](../../../crates/dag/src/dynamic.rs)）、[dag-binary](../dag-binary/index.md)、[worker](../../execution/worker/index.md)
- 历史：[沙箱宿主映射收尾](../../../features/changelog/2026-11-25/dag-sandbox-host-mapping.md)、
  [runc 根 tmpfs 改由启动挂载命名空间挂载](../../../features/changelog/2026-11-29/brain-e2e-runc-root-tmpfs.md)
