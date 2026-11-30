# README：双语核心能力总览与多二进制拓扑对齐

一句话：`README.md` / `README.en.md` 按章节逐行对齐重写，覆盖核心能力与当前多二进制拓扑
（`opencoder` / `opencoder-server` / `opencoder-agent` / `opencoder-cli`），并逐条修正审计发现的
文档事实错误；纯文档改动，不涉及代码。

## 背景与决策

- 旧 README 只描述单二进制形态，缺少 Fleet、DAG、Brain、TODO 工作台、Ontology、Windows 等
  已落地能力的总览；本次按「编码代理与会话 / 模型与扩展 / 多节点 Fleet / 编排与工作流 /
  工作台与知识 / 工程质量」分组给出能力地图，每组条目链接到 `features/` 下对应能力页。
- 双语结构对等：中英文版本保持相同行数、相同标题层级与位置、相同空行 / 围栏 / 表格 /
  引用块 / 列表布局，便于后续逐行同步审阅。
- 二进制角色按当前源码表述：`opencoder`（CLI/TUI/headless/tmux/瘦客户端）、`opencoder-server`
  （Web 控制台 + Fleet 控制面，运行时仅 Linux）、`opencoder-agent`（节点执行面，仅 Linux）、
  `opencoder-cli`（远程管理 CLI）。
- 审计发现的事实错误以源码为准逐条修正，不新增任何未测量数据。

## 改动清单（按章节）

- **安装 / 平台前置**：
  - 源码构建命令按平台拆分（后续修订）：发布 CI 在 macOS 上只构建
    `cargo build --release -p opencoder -p opencoder-cli -p opencoder-server`，且 `opencoder-agent` / DAG 运行时
    未做 macOS 适配，README 不再把 `cargo build --release --workspace` 写成 macOS / Windows 通用命令：Linux 保留
    全量 workspace（opencoder / opencoder-server / opencoder-agent / opencoder-cli），macOS 只构建
    opencoder / opencoder-cli / opencoder-server（server 仅构建）；agent 与全量 workspace 仅 Linux。
    安装脚本段的全组件构建相应改为「在 Linux 上用 ...」，平台包仍是另一选择。
  - macOS 范围改为「构建并运行 `opencoder`（CLI/TUI）；`opencoder-server` 可构建但仅 Linux 可运行，
    macOS 上启动会报告平台不受支持（需要 Linux）并退出；`opencoder-agent` 仍仅 Linux」
    （依据 `crates/server/src/main.rs` 的 `platform_supported` 门）。
  - 平台包段落补充：Linux 包含 Fleet 全组件；macOS 包内 `opencoder-server` 仅是随包构建的产物，
    无法在 macOS 上启动。
  - 移除失效的 `curl .../scripts/install.sh | bash` 示例（脚本通过 `BASH_SOURCE` 定位仓库根目录，
    必须在 checkout 内运行）；改为仓库根目录 `scripts/install.sh`，并说明只构建并原子安装主
    `opencoder` 二进制（默认 `/usr/local/bin/opencoder`）；保留 `cargo build --release --workspace`（仅 Linux）
    与平台包两条全组件路径。
- **配置**：`compaction.context_threshold` 为 u64 绝对 token 数，示例 `0.8` → `100000`
  （依据 `crates/core/src/config/runtime/compaction.rs`）。
- **核心功能 / 命令参考**：`--wrap` 取值 `opencode` / `codex` → `opencoder` / `codex`
  （Agent Harness 条目 + `--wrap` 全局选项说明，每文件 2 处；依据 `crates/core/src/harness/mod.rs`）。
- **命令参考**：全局选项 `-v, --verbose` → `--verbose`（CLI 无 `-v` 短别名；依据 `crates/local/src/lib.rs`）。
- **架构 / 关键抽象**：drain 语义路径 `crates/session/src/runner.rs::run_loop` →
  `crates/session/src/runner/mod.rs::run_loop`。
- **开发与测试**：删除「每轮迭代结束前跑全量回归」表述；改为「每个功能必须有测试、按改动范围跑定向
  测试、changelog 附测试清单、仅在明确要求时全量回归」；代码块新增定向测试占位示例，
  `cargo test --workspace` 标注为「仅在明确要求时执行」的全量回归；E20/E21 注释修正为
  「E21 todos 契约随 cli/全量模式执行，无需 key 的 E20 config 在每种模式下都执行（入口仍要求配置 key）」
  （依据 `scripts/e2e_glm.py`）。
- **存储对比**：补齐英文版缺失的「Ontology 使用独立 `ontology.db` SQLite 后端（内嵌 Turso 引擎）」说明。
- **性能 / 与 opencode 对比**：二进制大小统一为 11.1 MiB（原性能表 9.3 MB）；性能表头与对比表
  opencoder 列标注为 `0.1.0` 基线（测量日期 2026-07-19），并加注「0.1.1 尚未重新采样」。
- **英文版尾部**：移除 License 行后残留的多余 `](LICENSE)` 行。

## 测试覆盖

| 功能 | 测试或入口 | 文件 |
| --- | --- | --- |
| 双语 README 文档一致性检查 | 行数 / 标题层级与位置 / 空行、围栏、表格、引用块、列表布局逐行比对；相对链接与锚点解析；围栏内 JSON 示例解析；敏感信息扫描 | `README.md`、`README.en.md` |

- `git diff --check` 按本次改动范围（`README.md`、`README.en.md` 与新增的本 changelog）执行：clean
  （无尾随空白 / 混合缩进）。未按全局执行：共享工作树中其他并行改动当前存在全局 diff-check 失败项，
  与本次改动无关，不计入本条结论。
- `README.md` 与 `README.en.md` 均为 394 行；标题数（`##` 10 / `###` 10）与每个标题所在行号一致，
  空行、代码围栏、表格行、引用块、列表行的位置逐一相同。
- 每个文件 24 个链接：19 个相对文件链接全部存在，1 个页内锚点（`#-存储` / `#-storage`）可解析，
  4 个外链未联网核验。
- 每个文件 9 个围栏块（2 JSON + 1 JSONC 配置示例均可解析，4 bash，2 无语言文本块），无未闭合围栏。
- 敏感信息扫描（key / token / 私钥 / 连接串模式）无命中。
- 本次为纯文档改动，未运行项目构建或测试，也未运行 SPA 测试与全站 UI 验收。
- 源码核验期间曾尝试 `cargo check --workspace --target aarch64-apple-darwin`，因本环境缺少 macOS SDK 与
  交叉 C 编译器（`ring` crate 的 `cc` 调用失败）而失败；该检查不计为通过。

## 影响面

- 仅修改 `README.md`、`README.en.md` 并新增本 changelog；无代码、API、CLI、构建脚本或依赖变更。
- 无需更新 Ontology 登记（规则 09 不涉及）；不改变 DAG / Brain / 项目模块契约。
