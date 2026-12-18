<p align="center">
  <img src="logo/logo.png" alt="OpenCoder" width="220" />
</p>

<h1 align="center">OpenCoder</h1>

<p align="center">
  从零实现的 Rust 原生编码代理 · CLI/TUI 与节点调度平台 · 可替换的存储与 LLM 后端<br/>
  A high-performance, minimal coding agent written in Rust.
</p>

<p align="center">
  <img alt="version" src="https://img.shields.io/badge/version-0.1.1-blue" />
  <img alt="rust" src="https://img.shields.io/badge/Rust-2021-orange?logo=rust" />
  <img alt="license" src="https://img.shields.io/badge/license-MIT-green" />
  <img alt="platform" src="https://img.shields.io/badge/platform-linux%20%7C%20macos%20%7C%20windows-lightgrey" />
  <img alt="status" src="https://img.shields.io/badge/status-active%20development-yellow" />
</p>

<p align="center">
  <strong>简体中文</strong> · <a href="./README.en.md">English</a>
</p>

---

> ## ⚠️ 风险提示：本项目 100% 信任模型，不做任何权限拦截
>
> **OpenCoder 没有任何权限拦截或沙箱机制。** 一旦启动，模型将被授予与当前操作系统用户**完全等价**的权限：它可以直接读写、修改、删除你账户下可达的任意文件，也可以执行任意 shell 命令（包括 `rm`、`git push --force`、写数据库、联网下载等），**且不会弹出二次确认**。
>
> 换句话说，**你运行 OpenCoder，等于把这台机器的全部权限交给了模型。**
>
> 在使用前，请务必：
>
> - 📌 **先衡量风险**：仅在你愿意承担「模型可能误删/改写任意文件、执行任意命令」的前提下使用；
> - 💾 **做好重要数据备份**：对你关心的代码、数据、配置提前备份或纳入版本控制，并确认备份不在此进程可写的目录内；
> - 🔐 **隔离运行环境**：建议在容器、虚拟机或专用低权限账户中运行，切勿直接在生产服务器、含敏感凭证（API Key / 私钥 / 数据库连接串）的工作目录上运行；
> - 👀 **全程留意**：headless `run` 与 `opencoder-server` 模式下命令会自动执行，请确保工作目录与权限范围在你可控之内。
>
> **如果你不信任模型，请不要在没有充分备份和隔离的情况下使用本项目。** 作者不对因模型行为造成的任何数据丢失或损害承担责任。

---

OpenCoder 是一个完全独立、从零实现的 Rust 原生编码代理。`opencoder` 提供 **交互式 TUI**、**无头一次性运行**、**tmux 受管会话** 与 **远程瘦客户端** 等运行形态；`opencoder-server` 提供 **Web/HTTP+SSE 控制台** 与 Fleet 控制面，`opencoder-agent` 在所属节点执行任务，`opencoder-cli` 负责远程管理。上层逻辑只依赖两个抽象口子 —— `Arc<dyn Store>` 与 `Arc<dyn ChatStream>` —— 因此持久化层（Turso）与 LLM 后端（OpenAI 兼容）均可替换。

执行按节点拆分：Server 管理调度与全局定义，Agent/Worker 在所属节点执行 DAG、TODO、Brain、Team 等任务，运行明细保存在节点。部署、NFS 资源共享与恢复语义见 [Agent 调度平台](features/platform/agent-platform/index.md)。

## ✨ 核心功能

### 🧠 编码代理与会话
- **多 Agent 与模型模式** — 内置 `act` / `plan` / `explore` / `build`；Shared/Act/Plan 三套模型、生成参数与上下文覆盖，`--model` / `--agent` 和命名 Env 均可切换。
- **完整工具链** — bash / PowerShell（支持显式 `timeout` 生效与无 130s 静默截断，以及 `background: true` 后台运行）、极简后台管理工具 `bg`（`list`/`read`/`stop`，仅向主 Agent 与 `build` 子代理开放以最小化 Schema Token 消耗）、文件读取与编辑、目录浏览、内容搜索、后台任务、持久 SSH（tmux）、图片查看、提问工具与多模态图片输入（TUI 粘贴本地图片路径或图片 URL，Web 会话用 📎 附加图片）。
- **交互式 TUI 与 Web `/bg` 对齐** — ratatui 三区布局、Step 阶梯、subagent 与后台 Shell 折叠/下钻、`/bg` 查看当前会话后台 Shell 实时分页输出与双击确认终止、消息队列、steer/followup、Plan/Act 切换（后台 Shell 未结束前拒绝裸切模式与提前完成任务，Compaction 压缩块上方历史 `/bg` 块默认折叠并附带 `bg(read)` 幂等续读指针）、模型/Env/CLI/Skill 斜杠命令、剪贴板与 hooks；配置 `opencoder_server.enabled` / `opencoder_server.url` 后，TUI 也可作为 Server 任务的远程瘦客户端。
- **多端运行** — `opencoder run` 无头流式输出、`opencoder-server` 的 Web 控制台/SSE、远程瘦客户端，以及 `opencoder ts` 的 tmux 受管会话（SSH 断线后自动 reattach）。
- **会话生命周期** — Turso 持久化、跨进程 resume/fork、异步标题、`.opencoder` 二进制导出/导入（含完整 subagent 树）、事件单一真相源与无损回放、idle 队列与 doom-loop 守卫。
- **上下文治理** — token 估算驱动的自动压缩（阈值、尾部轮次、保留量可配）；Plan 切 Act 只保留最终计划；压缩摘要可折叠回放。
- **只读安全门** — `shellguard` 以 AST 分类 Bash/PowerShell 的写效应，Plan 与 sidecar 执行门按 Allow/Ask/Deny 拦截写操作。

### 🧩 模型与扩展
- **OpenAI 兼容双协议** — Chat Completions 与 [Responses API](features/interaction/responses/index.md)；支持流式推理、工具调用、MCP、图片、子代理与会话恢复，内置 pre-stream 重试与 SSE 溢出防护。
- **Provider 配置** — `{provider}/{model}`、provider 级 base_url/headers/temperature、`{ENV_VAR}` 凭证间接引用、small model 与上下文窗口；请求默认不发送 temperature。
- **MCP / 自定义 CLI / Skill** — `mcp.json` 注册 MCP server，TUI `/cli` 注册外部 CLI；内置 task-plan、do-and-done、review、submit、summary、say-and-replay 等技能，支持技能作用域与 `@` 提及。
- **Agent Harness** — `--wrap` 选择 opencoder/codex 外部执行器，支持环境透传、资源快照与续会话。
- **Hooks** — `~/.opencoder/hooks.json` 的 `turn_done` / `question` 事件命令，单条命令有界等待且失败不影响会话。

### 🌐 多节点 Fleet
- **Server 控制面** — `opencoder-server`：Web 控制台、认证与用户/Token、全局定义、执行索引、调度、资源准入、cron、drain 与平滑发布；细节见 [Agent 调度平台](features/platform/agent-platform/index.md)。
- **节点执行面** — `opencoder-agent`：稳定 Host + 版本化 Runtime、Bearer WS 注册/心跳、能力声明、执行日志与结果回传；运行明细保存在节点。
- **调度与恢复** — 执行准入与能力校验、节点选择、资源请求、容量健康、按执行 ID 查询结果、中断/恢复与平滑发布信号。
- **Web 控制台** — 会话聊天与 SSE 回放（支持 📎 图片附件：选择 / 粘贴 / 拖拽，纯图片可直接发送）、全部执行、定时任务、DAG 画布、Brain 运行历史、项目/Tag、TODO、Team、Agent 会话与配置、Ontology 五页、节点与用户权限。
- **管理 CLI** — `opencoder-cli` 覆盖 health/ready/drain、exec、session、nodes、dag、todo、project、brain、ontology、teams、agents、schedule、storage 与 raw；stdout 单 JSON、稳定退出码。

### 🔀 编排与工作流
- **DAG** — 画布/JSON/API 定义依赖图；单次运行单容器，只读 NFS 源工作区 + 节点本地写层；原生/Agent 步骤、动态节点、并发上限、二进制版本池、任务产物、SSE 回放、取消与恢复；见 [DAG 工作流](features/platform/dag/index.md)。
- **Brain** — 版本化能力库与向量检索；里程碑计划、层屏障、层内并行、整层评估、返工预算、节点选择、人工引导与运行历史；见 [Brain 调度](features/platform/brain/index.md)。
- **Team** — captain 负责规划，成员只产出 answer/alignment；按主题推进团队目录并扇出消息。
- **版本化 Agent** — 引用卡 + prompts/skills/tools/memory 版本池，指针回滚，NFS 只读导出。
- **Cron 调度** — `schedules.json` 定义与触发历史，按计划触发既有执行。

### 📋 工作台与知识
- **项目工作台** — 项目 → 专项 → TODO 层级、看板、Tag、执行关联、实时结果同步、进度/概述、评论与任务文件；见 [项目工作台](features/platform/project/index.md)。
- **TODO 工作流** — `WorkflowSpec` 校验、JSON/Markdown 目录无损导入导出、每个 TODO 独立 Primary Session、父流程派发/验收/Review、指定节点重跑、中断恢复；见 [TODO 工作台](features/platform/todos/index.md)。
- **Ontology** — 能力目录、数据空间、实体类型/属性/Action/实体/关系/切面/目录、软删除、图谱查询、正文版本、数据保鲜评审与 Brain 同步；见 [Ontology](features/platform/ontology/index.md)。
- **Windows** — Windows 11 x64 原生 TUI 与 Operator 节点（PowerShell 7.4+），无需 WSL；见 [Windows 支持](features/platform/windows/index.md)。

### ⚙️ 工程质量
- **单一持久化接缝** — `Store` trait + Turso WAL；支持多进程并发读写，写路径有界 busy 重试与维护租约。
- **可测试性** — `ChatStream` + `MockChatClient` 支持零 token 确定性测试；确定性测试与真实模型 e2e 分层。
- **高性能** — 冷启动 ~6 ms；Turso WAL 千条消息追加 30 ms；阈值契约见 [store_perf.rs](crates/store/tests/store_perf.rs)。

## 🚀 快速开始

Windows 11 x64 支持原生 TUI 和 operator 节点，使用稳定版 PowerShell 7.4 及以上（7.x）。安装、构建与支持范围见 [Windows 使用说明](features/platform/windows/index.md)。

### 安装

从源码构建（需要 Rust 工具链）：

```bash
git clone https://github.com/MoSunDay/opencoder.git
cd opencoder
# Linux：全量 workspace，产物 opencoder / opencoder-server / opencoder-agent / opencoder-cli
cargo build --release --workspace
# macOS：只构建支持 macOS 的子集，产物 opencoder / opencoder-cli / opencoder-server（server 仅构建，不能在 macOS 上启动）
cargo build --release -p opencoder -p opencoder-cli -p opencoder-server
```

平台前置（源码构建）：

- **Linux**：直接 `cargo build --release --workspace`，全量功能可用（含 `opencoder-agent` 节点）。
- **macOS**：用 `cargo build --release -p opencoder -p opencoder-cli -p opencoder-server` 构建，可构建并使用 `opencoder`（CLI/TUI）；`opencoder-server` 可以构建，但只能在 Linux 上运行（在 macOS 上启动会报告「平台不受支持，需要 Linux」并退出）；存储引擎为纯 Rust 实现，无需 libclang 或 cmake。macOS 上会话子进程以直接子进程方式运行（无 Linux pidfd 进程监管），`opencoder-agent` 节点（runc 沙箱、进程监管）同样仅支持 Linux。

或在仓库检出目录内运行安装脚本（脚本通过 `BASH_SOURCE` 定位仓库根目录，必须在 checkout 内执行，不支持 `curl | bash` 直接拉取运行）：

```bash
scripts/install.sh
```

源码安装脚本只构建并原子安装主 `opencoder` 二进制（默认 `/usr/local/bin/opencoder`）；需要 Fleet 全组件时，在 Linux 上用 `cargo build --release --workspace` 构建，或安装下方的平台包。

预编译平台包（Linux x86_64 / macOS aarch64，含 `manifest.json` 与 `SHA256SUMS`）见
[GitHub Releases](https://github.com/MoSunDay/opencoder/releases)；解包后可用
`scripts/install.sh --bundle <解包目录> --dest-dir /usr/local/bin` 安装。
Linux 包含 Fleet 全组件（`opencoder` / `opencoder-server` / `opencoder-agent` / `opencoder-cli`）；
macOS 包内的 `opencoder-server` 仅是随包构建的产物，无法在 macOS 上启动（仅 Linux 可运行）。

Linux 包在 ubuntu-24.04（glibc 2.39）上构建，已在 glibc 2.35 主机上验证二进制可启动
（`--version` / `--build-info`；启动时有 `GLIBC_2.39` weak version 警告）；更低的 glibc 版本未验证。

### 配置

首次交互式启动时，OpenCoder 会创建 `~/.opencoder/config.json`；若合并后的配置尚不可用，会在 TUI 内引导填写第一个模型。provider、model、端点和 API key 通过本地校验后，将在同一个 TUI 中直接进入任务输入界面；已有可用的项目配置或环境变量配置则不会重复提示。

TUI 事件命令可写在 `~/.opencoder/hooks.json`：`turn_done` 在最终回合结束时触发，`question` 在提问工具等待回答时触发。每个事件接受命令字符串数组，使用 `sh -c` 执行，单条命令最多等待 3 秒；命令失败不影响会话。例如在 terminator-rust 的非活动 tab 上显示提示：

```json
{
  "turn_done": ["if [ -n \"${TERMINATOR_PANE_ID:-}\" ]; then \"${TERMINATOR_CTL:-terminator-ctl}\" notice; fi"],
  "question": ["if [ -n \"${TERMINATOR_PANE_ID:-}\" ]; then \"${TERMINATOR_CTL:-terminator-ctl}\" notice; fi"]
}
```

在项目根目录或 `~/.opencoder/` 放置 `opencoder.json`（环境变量与 CLI flag 优先级更高）：

```jsonc
{
  "model": "openai/glm-4.6",
  "small_model": "openai/glm-4.5-air",
  "context_limit": 128000,
  "max_tokens": 8000,
  "reasoning_effort": "medium",
  "compaction": { "auto": true, "context_threshold": 100000 },
  "providers": {
    "deepseek": {
      "base_url": "https://api.deepseek.com/v1",
      "api_key": "{DEEPSEEK_API_KEY}",
      "model": "deepseek-chat",
      "headers": [{ "name": "X-Region", "value": "eu" }],
      "temperature": 0.0
    }
  }
}
```

`model` 格式为 `"{provider}/{model_id}"`，provider 名匹配 `providers` map 的 key（未匹配则回退到默认 `provider`）。`api_key` / header `value` 支持 `{ENV_VAR}` 环境变量间接引用。

所有请求默认不发送 `temperature`（由服务端按模型套用默认值，兼容仅接受固定温度的模型）。provider 可选 `temperature` 字段可强制该 provider 全部调用使用固定采样温度（如追求可复现输出时钉 `0`）。

接入 GPT-5/6 时，在对应 provider 中设置 `"protocol": "responses"`，并填写服务端提供的模型 ID。未设置协议的旧配置默认使用 `chat_completions`。两种协议可以混用，支持流式推理、工具/MCP、图片、子代理和会话恢复。配置示例与验收范围见 [Responses API](features/interaction/responses/index.md)。

### 常用运行方式

```bash
# 1) 交互式 TUI
opencoder

# 2) 无头一次性运行，输出到 stdout
opencoder run "用 Rust 实现一个 LRU cache 并写测试"

# 3) 启动 Fleet 服务端，并在另一台机器接入执行节点
opencoder-server --host 0.0.0.0 --port 8080 --token-file /secure/path/token
opencoder-agent --remote http://SERVER:8080 --name worker-1 --token-file /secure/path/token

# 4) 在 tmux 里跑 TUI：SSH 断线后会话存活，重连后 opencoder ts 自动 reattach
opencoder ts            # 新建受管 tmux 会话
opencoder ts -l         # 列出受管会话（tmux 名 + 任务信息）
opencoder ts -r <id>    # 恢复指定会话
```

首次使用 `opencoder ts` 前若没有 tmux，可先运行 `opencoder install-tools` 安装。

启动 Server 后，浏览器访问 `http://localhost:8080` 即可使用 Web 控制台。`opencoder daemon --server/--client` 是已迁移的旧入口，只会打印指向独立二进制的迁移指引并退出。

## 🧱 架构

OpenCoder 是一个依赖分层的 Cargo workspace。主要 crate 按职责分组：

| 领域 | Crates | 职责 |
| --- | --- | --- |
| 基础 | `core`, `llm`, `database`, `store`, `event`, `shellguard` | 共享类型与 Config、OpenAI 兼容客户端、内嵌 Turso 引擎、`Store` trait、事件总线/账本、Shell 写效应分类 |
| 运行时与前端 | `session`, `tui`, `web`, `local` | 会话运行时、ratatui TUI、axum HTTP/SSE + React SPA、CLI/headless |
| 平台 | `control`, `server`, `node`, `worker`, `agent`, `ctl` | Fleet 控制面、服务端/节点二进制、节点接入、workload 适配、管理 CLI |
| 编排 | `brain`, `team`, `dag`, `dag-binary`, `dag-runtime` | 能力调度、Team 扇出、DAG 域/二进制版本池/节点运行时 |
| 工作台 | `todos`, `project`, `agents`, `ontology` | TODO 工作流、项目看板、版本化 Agent/NFS、Ontology |

**关键抽象：**

- **`Store` trait**（`crates/store/src/store.rs`）— 会话、事件、子代理任务及各工作台域表的统一 CRUD，切换存储实现的唯一接缝。
- **`ChatStream` trait**（`crates/llm/src/stream.rs`）— `ChatClient` 与 `MockChatClient` 共同实现，使 session 运行时可零 token 确定性测试。
- **drain 语义**（`crates/session/src/runner/mod.rs::run_loop`）— 每个 turn 边界提升 steer；idle 时消费恰好一条 queue；doom-loop 守卫（`DOOM_THRESHOLD=30`）熔断连续相同的工具调用。

## 📖 命令参考

```
opencoder [OPTIONS] [PROMPT]...        # 默认进入 TUI
opencoder run <PROMPT>                  # 无头一次性运行
opencoder tui                           # 显式启动 TUI
opencoder ts [-l|-r <ID>|-c|-d <ID>]    # tmux 受管 TUI（SSH 断线存活）
opencoder-server ...                    # Fleet 服务端 + Web 控制台
opencoder-agent ...                     # 独立执行节点
opencoder daemon ...                    # 旧入口：打印迁移指引后退出
opencoder-cli <domain> ...              # Fleet 管理 CLI
opencoder config [show|set <model>]     # 查看/设置合并配置
opencoder models                        # 列出已知模型
opencoder session <list|show|delete|export|import>
opencoder todos <validate|run|resume|show|events|list|interrupt>
opencoder update                        # 自更新
opencoder install-tools                 # 安装 tmux 等可选依赖

opencoder-cli 域：
  health | ready | time | drain | exec | session | nodes | dag | todo |
  project | brain | ontology | teams | agents | schedule | storage | raw

全局选项：
      --workdir <PATH>         工作目录
      --prompt-file <PATH>     自定义角色提示词（文件全文），末尾自动追加 bash+subagent 前言
      --model <PROVIDER/MODEL> 进程级模型覆盖
      --agent <NAME>           内置 Agent：act / plan / explore / build
      --image <PATH>           附加图片（可重复）
      --wrap <HARNESS>         使用 opencoder / codex 外部执行器
      --cmd <TEXT>             提交需求并在流式输出后退出
      --envs KEY=VALUE         Harness 环境变量（可重复）
      --build-info             打印版本 / commit / 协议信息
  -s, --session <ID>           恢复指定会话
      --continue               恢复当前 workdir 最近会话
      --fork                   恢复前复制，原会话保持不变
      --verbose                详细日志
```

Fleet 管理 CLI 默认读取 `~/.config/opencoder/ctl.json`（设置 `XDG_CONFIG_HOME` 时使用其中的 `opencoder/ctl.json`），也可通过 `--client-config <PATH>` 指定文件。例如：

```json
{
  "server": "http://127.0.0.1:8080",
  "token_file": "credentials/admin.text"
}
```

`token_file` 的相对路径以配置文件目录为准。配置后可直接运行 `opencoder-cli health`，无需重复传地址和 Token。优先级为命令行参数、环境变量、配置文件；已有 admin Token 继续拥有管理员权限。凭据文件和本机连接配置不要提交到 Git。

## ⚡ 性能

| 指标 | 实测（`0.1.0` 基线） | 目标 |
| --- | --- | --- |
| 冷启动（`--help`） | **~6 ms** | < 50 ms |
| 二进制大小 | **11.1 MiB** | — |
| 追加 1000 条消息（事务） | 30.5 ms → **0.031 ms/条** | < 2 ms/条 |
| 加载 1000 条消息 | **2.4 ms** | < 50 ms |
| 列出 200 个 session | **0.95 ms** | < 100 ms |
| 全量确定性测试套件 | **~3 s / 1076 测试** | — |

详见 [`store_perf.rs`](crates/store/tests/store_perf.rs)。

> 注：以上性能数据与下方对比表中的 opencoder 测量值均采样自 `0.1.0` 基线（2026-07-19）；`0.1.1` 尚未重新采样，此处不提供新测量值。

## 📊 与 opencode 对比

OpenCoder 与 [sst/opencode](https://github.com/sst/opencode)（TypeScript / Node SEA 实现）面向同一类「编码代理」需求，但运行时基线开销差异显著。下表为**实测运行时基线对比**（非端到端任务跑分），同机同负载可复现。

**测试环境：** Intel Xeon E5-2673 v3 @ 2.40GHz · 24 核 · Ubuntu 22.04 (Linux 6.8) · 2026-07-19

**测量方法：** 负载 = `--help`（最小工作负载，反映运行时本身开销、排除 LLM RTT）；峰值内存用 `/usr/bin/time -v` 的 *Maximum resident set size*；各项取样 5 次取中位数。

| 指标 | opencode `1.17.8` | opencoder `0.1.0`（基线） | 差异 |
| --- | --- | --- | --- |
| 运行时 | Node SEA（V8，单可执行应用） | Rust 原生单二进制 | — |
| 二进制大小 | **159 MiB**（166,885,504 B） | **11.1 MiB**（11,644,304 B） | opencode 大 **14.3×** |
| 冷启动峰值 RSS | **~197 MiB**（195–199 MB） | **~5.4 MiB**（5.2–5.6 MB） | opencode 高 **35×** |
| 冷启动耗时 | **~0.78 s** | **~6 ms** | opencode 慢 **~125×** |
| 冷启 token 开销 | **~13 k tok** | **~0.4 k tok** | opencode 高 **~32×** |
| 协议 | OpenAI 兼容 + ACP + MCP | OpenAI 兼容（Chat Completions + Responses）+ 子代理 + MCP | — |
| 会话存储 | SQLite（WAL）+ Drizzle ORM | Turso（纯 Rust SQLite 兼容，WAL）+ 自写 `Store` trait | 同为 SQLite 系；见下方[存储对比](#-存储) |

> **冷启 token 开销**口径：取各 agent 首次发给 LLM 的请求体，计数其中的 `system` 消息 + `tools` 数组（首轮固定开销，发生在任何用户输入之前），用 `cl100k_base` BPE 计 token；与上表其余 `--help` 运行时基线指标独立测量。这一项是每一轮对话都会产生的固定成本。

### 🗄️ 存储

两者**底层都是 SQLite**，落盘均为标准 `.db` + `.db-wal`（WAL 模式；共享内存索引文件 opencode 为 `.db-shm`，opencoder/Turso 为 `.db-tshm`），差异在驱动层与表模型：

| 维度 | opencode `1.17.8` | opencoder `0.1.1` |
| --- | --- | --- |
| 数据库 | SQLite（bun 内嵌） | Turso `0.9.0-pre.2`（纯 Rust SQLite 兼容引擎） |
| 访问层 | Drizzle ORM（JS，运行时迁移 `migration` 表） | 手写 SQL + `Store` trait（`crates/store/src/store.rs`） |
| 驱动语言 | JS/V8 ↔ SQLite C ABI | 纯 Rust 进程内执行（无 C ABI、无 FFI） |
| WAL PRAGMA | `journal_mode=WAL`, `synchronous=NORMAL`, `busy_timeout=5000`, `cache_size=-64000`, `foreign_keys=ON` | `journal_mode=WAL`（多进程共享 WAL：任意多个 opencoder 进程可同时写同一个库） |
| 表（核心） | `session` / `message` / `step` / `agent` / `tool_use` / `snapshot` / `checkpoint` / `event` / `subagent` | `sessions` / `messages` / `session_inputs` / `session_events` / `subagent_tasks` / `schema_version` |
| 迁移 | Drizzle migration（运行时比对 `migration` 表 + `meta/_journal.json`） | `schema_version` 单值 + `CREATE TABLE IF NOT EXISTS` 幂等建表 |
| 库文件命名 | `opencode.db`（按 channel 可变，如 `opencode-dev.db`） | 由 workdir 决定（每 workdir 一个库） |

> Ontology 使用独立的 SQLite 后端（`ontology.db`，内嵌 turso 引擎），与主存储库文件分开。
>
> 两者的读侧 WAL 并发等价（读不阻塞写、写不阻塞读）；写侧 opencode 为多读一写，opencoder 允许多个进程同时写同一个库 —— 写事务由引擎的 WAL 写锁串行化，`BEGIN IMMEDIATE` 冲突时 busy 重试。只有两类操作会短暂独占库文件：库文件的首次打开（期间到达的其他写者等待其完成），以及离线维护 —— `storage checkpoint --writers-stopped`（TRUNCATE）与 `storage serve --writable`，它们通过 `<db>.maintenance.lock` 租约与写者互斥，仍有写者时立即报 "writers still active"。存储吞吐差异主要来自驱动层 —— opencode 经 Drizzle ORM + V8 跨语言，opencoder 在进程内直接运行纯 Rust 数据库引擎且无 ORM 转换层。

> 说明：端到端任务表现受 LLM 主导（首轮 token 延迟为 provider RTT），同一模型下两者任务能力等价；**差异集中在运行时基线** —— 内存占用、启动延迟、分发体积。对受约束环境（CI runner、容器、弱机）与多实例部署（按进程计的 RSS 直接决定并发密度），opencoder 的低开销优势可被直接摊销。


---

## 🧪 开发与测试

本项目强制遵循 [`rules/`](rules) 下的开发规则：每个功能必须有对应测试；每次改动只运行与其范围对应的定向测试，changelog 附测试清单；只有在明确要求时才执行全量回归。

```bash
# 定向测试示例：只跑本次改动涉及的 crate / 用例（占位，按实际改动替换）
cargo test -p <crate> <test_name>

# 全量回归：单元 + 集成测试（确定性，零网络；仅在明确要求时执行）
cargo test --workspace

# 真实模型端到端契约测试（~3–5 min，需 API key）
scripts/e2e-glm.sh

# 仅跑某一层（--only cli|web）；E21 todos 契约场景不调用模型，随 cli/全量模式一起执行；
# 无需 key 的 E20 config 场景在每种模式下都会执行（e2e 入口仍要求配置 key）
scripts/e2e-glm.sh --only cli
```

todos 领域套件矩阵（validate 诊断 / 运行时事件目录 / 中断恢复 / web 生命周期）见
[`features/changelog/2026-09-16/todos-e2e-scenarios.md`](features/changelog/2026-09-16/todos-e2e-scenarios.md)；测试分层规范见
[`rules/03-test-pyramid.md`](rules/03-test-pyramid.md)。

## 📁 项目结构

```
opencoder/
├── crates/
│   ├── core/          # 共享类型与 Config
│   ├── llm/           # OpenAI 兼容客户端 + ChatStream
│   ├── database/      # 内嵌 Turso 引擎、WAL 与 busy 重试
│   ├── store/         # Store trait + Turso 实现
│   ├── event/         # 事件总线/账本基建
│   ├── shellguard/    # Shell 写效应分类器
│   ├── session/       # 会话运行时核心
│   ├── tui/           # ratatui 交互界面
│   ├── web/           # axum HTTP/SSE + React SPA
│   ├── local/         # opencoder CLI 与 headless 运行时
│   ├── control/       # Fleet 控制面
│   ├── server/        # opencoder-server 二进制
│   ├── node/          # 节点接入与上行
│   ├── worker/        # 节点执行适配与 workload
│   ├── agent/         # opencoder-agent 二进制
│   ├── ctl/           # opencoder-cli
│   ├── brain/         # 能力库与分层调度
│   ├── team/          # Team 扇出运行时
│   ├── dag/           # DAG 域与线协议
│   ├── dag-binary/    # 不可变二进制版本池
│   ├── dag-runtime/   # 节点侧 DAG 运行时与沙箱
│   ├── todos/         # TODO 工作流运行时
│   ├── project/       # 项目与看板域
│   ├── agents/        # 版本化 Agent + NFS 导出
│   └── ontology/      # Ontology 数据、目录与数据保鲜
├── agents/            # 各模块域卡与代码索引
├── features/          # 能力地图 + 按日期归档的 changelog
├── rules/             # 开发规则（测试 / 回归 / 分层）
├── scripts/           # 安装、e2e、验收与维护脚本
├── skills/            # 可选管理技能
├── logo/              # 项目 Logo
└── src/main.rs        # opencoder 二进制入口
```

## 🙏 致谢

感谢以下开源项目的支持：

- [ripgrep](https://github.com/BurntSushi/ripgrep) — notepad 文件内容搜索后端（不可用时回退 `grep -rn`）
- [tmux](https://github.com/tmux/tmux) — `opencoder ts` 受管会话（SSH 断线后会话存活，重连自动 reattach）

两者均为独立的外部开源项目，opencoder 仅在使用时调用，不随二进制捆绑分发。

## 📄 License

[MIT](LICENSE)
