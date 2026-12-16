# 移除可选 computer-use CLI

一句话：删除仓库内的可选 `opencoder-computer`（Cua 桌面操作）Python CLI 及其注册示例、模块卡与索引引用；该工具从不参与 Rust 编译，7 个发布二进制大小逐字节不变。

## 背景与结论

- `tools/computer-use` 是通过 `uv tool install` 独立安装的外部 Python CLI（依赖 Cua Agent / Computer Server 与 torch 等运行时），Rust 侧只保留 `/cli` 注册说明与示例 `cli.json`；workspace 没有对应 crate、Cargo 依赖或编译期嵌入。
- 删除前后对 7 个发布二进制逐一对比：`stat` 与 `size`（text/data/bss）全部一致，差值 0 B。因此「删除该工具可大幅缩小 Rust 二进制」的前提不成立；若目标是缩小其安装体积，应停止安装该 Python 工具（torch 等依赖链不在仓库产物内）。
- 历史记录（`features/changelog/`、`skills/memory-snapshots/`）保留原样，作为时间线事实。

## 行为与实现

- 删除 `tools/computer-use/`（28 个文件，约 179 KB）：README、`pyproject.toml`、`opencoder_computer` 包、Windows ops 脚本、示例配置与 pytest。
- 删除 `agents/execution/computer-use/index.md`、`features/interaction/computer-use/index.md` 两张模块卡。
- 删除 `crates/core/tests/computer_cli_registration.rs`（唯一引用示例 `cli.json` 的测试）。
- 更新 `README.md` / `README.en.md`（各 3 处）、`AGENTS.md`、`features/index.md` 与 `crates/core/src/tool.rs` 的 proxy 注释；`.gitignore` 的外部参考仓注释去掉 cua。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 移除后 core 编译与单测 | `cargo test -p opencoder-core --lib`（381 passed / 0 failed） | `crates/core` |
| 格式与 Clippy | `cargo fmt --all -- --check`；`cargo clippy -p opencoder-core --all-targets -- -D warnings` | 全仓 |
| 残留引用检查 | `git grep -i "computer-use\|opencoder-computer\|cua"`（排除历史 changelog / 冻结快照 / SPA 产物） | 零命中 |
| 发布二进制大小 | 删除前后各构建 7 个 release 二进制并逐一 `stat`/`size` | 见下表 |

### 发布二进制大小对比（字节，删除前 → 删除后）

| 二进制 | 删除前 | 删除后 | 差值 |
|--------|--------|--------|------|
| opencoder | 43,029,400 | 43,029,400 | 0 |
| opencoder-cli | 28,757,704 | 28,757,704 | 0 |
| opencoder-server | 52,220,672 | 52,220,672 | 0 |
| opencoder-agent | 64,533,720 | 64,533,720 | 0 |
| dag-runner | 1,420,352 | 1,420,352 | 0 |
| agent-step-runner | 32,371,568 | 32,371,568 | 0 |
| agent-session-runner | 32,195,024 | 32,195,024 | 0 |
| **合计** | **254,528,440** | **254,528,440** | **0** |

- 定向回归：`cargo test -p opencoder-core --lib` → 381 passed / 0 failed。
- Clippy：`cargo clippy -p opencoder-core --all-targets -- -D warnings` → 零警告；`cargo fmt --all -- --check` → 通过。
- 测试范围：删除项的直接链路（core 编译/单测、格式与 Clippy、全仓残留引用、7 个 release 二进制大小）；未运行全量测试。
