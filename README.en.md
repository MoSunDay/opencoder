<p align="center">
  <img src="logo/logo.png" alt="OpenCoder" width="220" />
</p>

<h1 align="center">OpenCoder</h1>

<p align="center">
  A Rust-native coding agent built from scratch · CLI/TUI and node scheduling platform · swappable storage & LLM backends<br/>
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
  <a href="./README.md">简体中文</a> · <strong>English</strong>
</p>

---

> ## ⚠️ Risk Notice: This project trusts the model 100% and enforces NO permission checks
>
> **OpenCoder has no permission interception and no sandbox.** Once started, the model is granted **exactly the same** privileges as your OS user: it can read, write, modify, and delete any file reachable by your account, and execute any shell command (including `rm`, `git push --force`, writing to databases, network downloads, etc.) **without any secondary confirmation prompt.**
>
> In other words, **running OpenCoder is equivalent to handing full control of this machine to the model.**
>
> Before using it, please:
>
> - 📌 **Assess the risk first**: only use it if you accept that "the model may delete/overwrite any file and run any command."
> - 💾 **Back up important data**: back up or version-control the code, data, and configs you care about, and make sure the backup lives outside any directory this process can write to.
> - 🔐 **Isolate the environment**: run it inside a container, VM, or a dedicated low-privilege account. Never run it directly on a production server or in a working directory that holds sensitive credentials (API keys / private keys / DB connection strings).
> - 👀 **Stay attentive**: in headless `run` and `opencoder-server` modes commands execute automatically; keep the working directory and privilege scope within your control.
>
> **If you do not trust the model, please do not use this project without adequate backups and isolation.** The author is not liable for any data loss or damage caused by the model's behavior.

---

OpenCoder is a fully independent, Rust-native coding agent implemented from scratch. The `opencoder` binary provides an **interactive TUI**, **headless one-shot execution**, **managed tmux sessions**, and a **remote thin client**; `opencoder-server` provides the **Web/HTTP+SSE console** and Fleet control plane, `opencoder-agent` executes tasks on its node, and `opencoder-cli` handles remote management. All upper-layer logic depends on only two abstraction seams — `Arc<dyn Store>` and `Arc<dyn ChatStream>` — so both persistence (Turso) and the LLM backend (OpenAI-compatible) are swappable.

Execution is split by node: the Server owns scheduling and global definitions, while Agent/Worker execute DAG, TODO, Brain, Team, and other workloads on their node, with run details stored locally. See [Agent Platform](features/platform/agent-platform/index.md) for deployment, NFS resource sharing, and recovery semantics.

## ✨ Core Features

### 🧠 Coding agent & sessions
- **Multiple agents and model modes** — built-in `act` / `plan` / `explore` / `build`; Shared/Act/Plan model, generation-parameter, and context overrides, switchable via `--model` / `--agent` and named Envs.
- **Full toolchain** — bash / PowerShell (honoring explicit `timeout` without 130s truncation, plus `background: true` execution), ultra-minimal `bg` tool (`list`/`read`/`stop`, exposed only to primary agents and `build` subagents to minimize tool-schema tokens), file read/edit, directory listing, content search, background tasks, persistent SSH (tmux), image viewing, question tool, and multimodal image input.
- **Interactive TUI & Web `/bg` parity** — ratatui three-pane layout, Step ladder, subagent and background-shell folding/drill-down, `/bg` live paginated output viewer with two-click cancellation (both TUI and Web Drawer), message queue, steer/follow-up, Plan/Act switch (running background shells gate turn completion and mode/compact switches, and auto-fold above Compaction summaries with idempotent `bg(read)` continuation pointers), model/Env/CLI/Skill slash commands, clipboard, and hooks; with `opencoder_server.enabled` / `opencoder_server.url` configured, the TUI can also act as a remote thin client for Server tasks.
- **Multi-front-end runtime** — headless `opencoder run` streaming output, the `opencoder-server` Web console/SSE, remote thin client, and `opencoder ts` managed tmux sessions that survive SSH disconnects and reattach automatically.
- **Session lifecycle** — Turso persistence, cross-process resume/fork, asynchronous titles, `.opencoder` binary export/import with the full subagent tree, a single-source-of-truth event log with lossless replay, idle queue semantics, and a doom-loop guard.
- **Context governance** — token-estimate-driven auto-compaction (threshold, tail turns, and reserve are configurable); switching Plan → Act keeps only the final plan; compaction summaries replay as collapsible blocks.
- **Read-only gate** — `shellguard` classifies Bash/PowerShell write effects at the AST level; Plan and sidecar execution gates enforce Allow/Ask/Deny decisions.

### 🧩 Models & extensions
- **OpenAI-compatible dual protocol** — Chat Completions and the [Responses API](features/interaction/responses/index.md); streaming reasoning, tool calls, MCP, images, subagents, and session recovery, with pre-stream retries and SSE overflow protection.
- **Provider configuration** — `{provider}/{model}`, provider-level base_url/headers/temperature, `{ENV_VAR}` credential indirection, small model, and context window; requests omit temperature by default.
- **MCP / custom CLI / skills** — `mcp.json` registers MCP servers; TUI `/cli` registers external CLIs; built-in task-plan, do-and-done, review, submit, summary, say-and-replay, and other skills support scoping and `@` mentions.
- **Agent Harness** — `--wrap` selects the opencoder/codex external executor with environment passthrough, resource snapshots, and session continuation.
- **Hooks** — `turn_done` / `question` event commands in `~/.opencoder/hooks.json`, bounded per command and non-fatal on failure.

### 🌐 Multi-node Fleet
- **Server control plane** — `opencoder-server`: Web console, auth and users/tokens, global definitions, execution index, scheduling, resource admission, cron, drain, and smooth release; see [Agent Platform](features/platform/agent-platform/index.md).
- **Node execution plane** — `opencoder-agent`: stable Host + versioned Runtime, Bearer WS registration/heartbeat, capability declaration, execution journal, and result uplink; run details stay on the node.
- **Scheduling and recovery** — admission and capability checks, node selection, resource requests, capacity health, result lookup by execution ID, interrupt/recovery, and smooth-release signals.
- **Web console** — chat with SSE replay, all executions, schedules, DAG canvas, Brain run history, projects/tags, TODOs, Teams, Agent chat and configuration, five Ontology pages, nodes, and user permissions.
- **Management CLI** — `opencoder-cli` covers health/ready/drain, exec, session, nodes, dag, todo, project, brain, ontology, teams, agents, schedule, storage, and raw; one JSON document on stdout with stable exit codes.

### 🔀 Orchestration & workflows
- **DAG** — define dependency graphs via canvas/JSON/API; one container per run with a read-only NFS source workspace and a node-local write layer; native/Agent steps, dynamic nodes, concurrency limits, a binary version pool, artifacts, SSE replay, cancellation, and recovery; see [DAG workflows](features/platform/dag/index.md).
- **Brain** — a versioned capability library with vector search; milestone plans, layer barriers, intra-layer parallelism, whole-layer assessment, rework budgets, node selection, human guidance, and run history; see [Brain scheduling](features/platform/brain/index.md).
- **Team** — a captain plans while members only produce answer/alignment; the runtime advances team topics and fans out messages.
- **Versioned agents** — reference cards plus prompts/skills/tools/memory version pools, pointer rollback, and read-only NFS export.
- **Cron schedules** — `schedules.json` definitions and fire history trigger existing executions.

### 📋 Workbench & knowledge
- **Project workbench** — Project → Initiative → TODO hierarchy, boards, tags, execution links, live result sync, progress/overview, comments, and task files; see [Project workbench](features/platform/project/index.md).
- **TODO workflows** — `WorkflowSpec` validation, lossless JSON/Markdown directory import/export, an independent Primary Session per TODO, parent dispatch/acceptance/review, rerun on a chosen node, and interrupt/resume; see [TODO workbench](features/platform/todos/index.md).
- **Ontology** — capability catalog, data spaces, entity types/attributes/actions/entities/relations/facets/directories, soft delete, graph queries, text versions, freshness reviews, and Brain synchronization; see [Ontology](features/platform/ontology/index.md).
- **Windows** — native TUI and Operator nodes on Windows 11 x64 (PowerShell 7.4+), no WSL required; see [Windows support](features/platform/windows/index.md).

### ⚙️ Engineering quality
- **Single persistence seam** — `Store` trait + Turso WAL; multi-process concurrent reads/writes with bounded busy retries and maintenance leases.
- **Testability** — `ChatStream` + `MockChatClient` enable zero-token deterministic tests; deterministic tests and real-model e2e are layered.
- **High performance** — ~6 ms cold start; Turso WAL appends 1k messages in 30 ms; threshold contracts live in [store_perf.rs](crates/store/tests/store_perf.rs).

## 🚀 Quick Start

Native Windows 11 x64 support covers the TUI and operator node with stable PowerShell 7.4 or newer in the 7.x series. See [Windows installation and scope](features/platform/windows/index.md).

### Installation

Build from source (requires a Rust toolchain):

```bash
git clone https://github.com/MoSunDay/opencoder.git
cd opencoder
# Linux: full workspace; binaries opencoder / opencoder-server / opencoder-agent / opencoder-cli
cargo build --release --workspace
# macOS: supported subset only; produces opencoder / opencoder-cli / opencoder-server (server is build-only and cannot start on macOS)
cargo build --release -p opencoder -p opencoder-cli -p opencoder-server
```

Platform prerequisites (building from source):

- **Linux**: `cargo build --release --workspace` works out of the box with the full feature set (including the `opencoder-agent` node).
- **macOS**: build with `cargo build --release -p opencoder -p opencoder-cli -p opencoder-server`; `opencoder` (CLI/TUI) builds and runs; `opencoder-server` builds but runs on Linux only (on macOS it reports the platform as unsupported — Linux required — and exits); the storage engine is pure Rust and needs no libclang or cmake. On macOS, session child processes run as direct children (no Linux pidfd supervision), and the `opencoder-agent` node (runc sandbox, process supervision) is likewise Linux-only.

Or run the install script from inside a repository checkout (it locates the repo root via `BASH_SOURCE`, so it must run inside a checkout and does not support `curl | bash`):

```bash
scripts/install.sh
```

The source install script builds and atomically installs only the main `opencoder` binary (default `/usr/local/bin/opencoder`); for the full Fleet binary set, build with `cargo build --release --workspace` on Linux, or install a platform bundle below.

Prebuilt platform bundles (Linux x86_64 / macOS aarch64, each with `manifest.json` and `SHA256SUMS`)
are published on [GitHub Releases](https://github.com/MoSunDay/opencoder/releases); install an extracted
bundle with `scripts/install.sh --bundle <dir> --dest-dir /usr/local/bin`.
The Linux bundle carries the full Fleet set (`opencoder` / `opencoder-server` / `opencoder-agent` / `opencoder-cli`);
the `opencoder-server` inside the macOS bundle is only a build artifact and cannot start there (Linux only).

The Linux bundle is built on ubuntu-24.04 (glibc 2.39); its binaries have been verified to start on a glibc 2.35 host
(`--version` / `--build-info`; a `GLIBC_2.39` weak version warning is printed at startup). Older glibc versions are unverified.

### Configuration

On the first interactive launch, OpenCoder creates `~/.opencoder/config.json` and opens an in-TUI model setup form when the effective configuration is not yet usable. After the provider, model, endpoint, and API key pass local validation, the same TUI continues directly to the task composer. Existing usable project or environment configuration is honored without prompting.

TUI event commands can live in `~/.opencoder/hooks.json`: `turn_done` fires at the end of the final turn, and `question` fires while the question tool waits for an answer. Each event accepts an array of command strings executed with `sh -c`; a command waits at most 3 seconds and failures do not affect the session. For example, show a notice in an inactive terminator-rust tab:

```json
{
  "turn_done": ["if [ -n \"${TERMINATOR_PANE_ID:-}\" ]; then \"${TERMINATOR_CTL:-terminator-ctl}\" notice; fi"],
  "question": ["if [ -n \"${TERMINATOR_PANE_ID:-}\" ]; then \"${TERMINATOR_CTL:-terminator-ctl}\" notice; fi"]
}
```

Place an `opencoder.json` in the project root or `~/.opencoder/` (env vars and CLI flags take higher precedence):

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

`model` uses the format `"{provider}/{model_id}"`; the provider name matches a key in the `providers` map (falls back to the default `provider` if unmatched). `api_key` and header `value` support `{ENV_VAR}` indirection.

All requests omit `temperature` by default (the server applies a model default, which also works with models that only accept a fixed temperature). An optional provider-level `temperature` forces a fixed sampling temperature for every call through that provider (pin `0` for reproducible output).

To use GPT-5/6, set `"protocol": "responses"` in the corresponding provider and fill in the model ID supplied by the endpoint. Legacy configs without a protocol use `chat_completions`. The two protocols can be mixed; both support streaming reasoning, tools/MCP, images, subagents, and session recovery. Examples and acceptance scope: [Responses API](features/interaction/responses/index.md).

### Common run modes

```bash
# 1) Interactive TUI
opencoder

# 2) Headless one-shot run, output to stdout
opencoder run "Implement an LRU cache in Rust with tests"

# 3) Start the Fleet server and connect an execution node from another machine
opencoder-server --host 0.0.0.0 --port 8080 --token-file /secure/path/token
opencoder-agent --remote http://SERVER:8080 --name worker-1 --token-file /secure/path/token

# 4) Run the TUI in tmux: sessions survive SSH disconnects and reattach on reconnect
opencoder ts            # Create a managed tmux session
opencoder ts -l         # List managed sessions (tmux name + task info)
opencoder ts -r <id>    # Resume a specific session
```

If tmux is not installed yet, run `opencoder install-tools` before using `opencoder ts` for the first time.

After the server starts, open `http://localhost:8080` for the Web console. The legacy `opencoder daemon --server/--client` entry only prints a migration pointer to the standalone binaries and exits.

## 🧱 Architecture

OpenCoder is a Cargo workspace with layered dependencies. Its crates are grouped by responsibility:

| Area | Crates | Responsibility |
| --- | --- | --- |
| Foundation | `core`, `llm`, `database`, `store`, `event`, `shellguard` | Shared types & Config, OpenAI-compatible client, embedded Turso engine, `Store` trait, event bus/ledger, shell write-effect classifier |
| Runtime & frontends | `session`, `tui`, `web`, `local` | Session runtime, ratatui TUI, axum HTTP/SSE + React SPA, CLI/headless |
| Platform | `control`, `server`, `node`, `worker`, `agent`, `ctl` | Fleet control plane, server/node binaries, node connection, workload adapters, management CLI |
| Orchestration | `brain`, `team`, `dag`, `dag-binary`, `dag-runtime` | Capability scheduling, team fan-out, DAG domain/binary pool/node runtime |
| Workbench | `todos`, `project`, `agents`, `ontology` | TODO workflows, project board, versioned agents/NFS, Ontology |

**Key abstractions:**

- **`Store` trait** (`crates/store/src/store.rs`) — unified CRUD for sessions, events, subagent tasks, and workbench domain tables; the only seam for swapping persistence.
- **`ChatStream` trait** (`crates/llm/src/stream.rs`) — implemented by both `ChatClient` (real) and `MockChatClient`, enabling zero-token deterministic testing of the session runtime.
- **drain semantics** (`crates/session/src/runner/mod.rs::run_loop`) — promotes steer at every turn boundary; when idle it consumes exactly one queued item; a doom-loop guard (`DOOM_THRESHOLD=30`) trips on consecutive identical tool calls.

## 📖 Command Reference

```
opencoder [OPTIONS] [PROMPT]...        # Default: enter the TUI
opencoder run <PROMPT>                  # Headless one-shot run
opencoder tui                           # Explicitly launch the TUI
opencoder ts [-l|-r <ID>|-c|-d <ID>]    # Managed tmux TUI (survives SSH disconnects)
opencoder-server ...                    # Fleet server + Web console
opencoder-agent ...                     # Standalone execution node
opencoder daemon ...                    # Legacy entry: print migration hint and exit
opencoder-cli <domain> ...              # Fleet management CLI
opencoder config [show|set <model>]     # Inspect/set merged config
opencoder models                        # List known models
opencoder session <list|show|delete|export|import>
opencoder todos <validate|run|resume|show|events|list|interrupt>
opencoder update                        # Self-update
opencoder install-tools                 # Install optional deps such as tmux

opencoder-cli domains:
  health | ready | time | drain | exec | session | nodes | dag | todo |
  project | brain | ontology | teams | agents | schedule | storage | raw

Global options:
      --workdir <PATH>         Working directory
      --prompt-file <PATH>     Custom role prompt (full file text); a bash+subagent preamble is appended
      --model <PROVIDER/MODEL> Process-wide model override
      --agent <NAME>           Built-in agent: act / plan / explore / build
      --image <PATH>           Attach an image (repeatable)
      --wrap <HARNESS>         Use the opencoder / codex external harness
      --cmd <TEXT>             Submit a request and exit after streaming
      --envs KEY=VALUE         Harness environment variable (repeatable)
      --build-info             Print version / commit / protocol info
  -s, --session <ID>           Resume a specific session
      --continue               Resume the most recent session in the current workdir
      --fork                   Copy before resuming; the original session is left unchanged
      --verbose                Verbose logging
```

The Fleet management CLI reads `~/.config/opencoder/ctl.json` by default (`opencoder/ctl.json` under `XDG_CONFIG_HOME` when set); `--client-config <PATH>` selects another file. For example:

```json
{
  "server": "http://127.0.0.1:8080",
  "token_file": "credentials/admin.text"
}
```

Relative `token_file` paths resolve from the config file directory. With this file, `opencoder-cli health` needs no repeated address or token. Precedence is CLI flags, environment variables, then the config file; an existing admin token keeps admin privileges. Never commit credential files or local connection configs to Git.

## ⚡ Performance

| Metric | Measured (`0.1.0` baseline) | Target |
| --- | --- | --- |
| Cold start (`--help`) | **~6 ms** | < 50 ms |
| Binary size | **11.1 MiB** | — |
| Append 1000 messages (transaction) | 30.5 ms → **0.031 ms/msg** | < 2 ms/msg |
| Load 1000 messages | **2.4 ms** | < 50 ms |
| List 200 sessions | **0.95 ms** | < 100 ms |
| Full deterministic test suite | **~3 s / 1076 tests** | — |

See [`store_perf.rs`](crates/store/tests/store_perf.rs) for details.

> Note: the performance figures above and the opencoder measurements in the comparison below were sampled from the `0.1.0` baseline (2026-07-19); `0.1.1` has not been re-sampled, so no new measurements are given here.

## 📊 Comparison with opencode

OpenCoder and [sst/opencode](https://github.com/sst/opencode) (a TypeScript / Node SEA implementation) target the same "coding agent" use case, but their runtime baseline overhead differs significantly. The table below is a **measured runtime-baseline comparison** (not an end-to-end task benchmark), reproducible on the same machine under the same load.

**Test environment:** Intel Xeon E5-2673 v3 @ 2.40GHz · 24 cores · Ubuntu 22.04 (Linux 6.8) · 2026-07-19

**Methodology:** workload = `--help` (the minimal workload, reflecting the runtime's own overhead and excluding LLM RTT); peak memory via *Maximum resident set size* from `/usr/bin/time -v`; 5 samples each, median reported.

| Metric | opencode `1.17.8` | opencoder `0.1.0` (baseline) | Difference |
| --- | --- | --- | --- |
| Runtime | Node SEA (V8, single executable app) | Rust-native single binary | — |
| Binary size | **159 MiB** (166,885,504 B) | **11.1 MiB** (11,644,304 B) | opencode is **14.3×** larger |
| Cold-start peak RSS | **~197 MiB** (195–199 MB) | **~5.4 MiB** (5.2–5.6 MB) | opencode is **35×** higher |
| Cold-start time | **~0.78 s** | **~6 ms** | opencode is **~125×** slower |
| Cold-start token overhead | **~13k tok** | **~0.4k tok** | opencode **~32×** higher |
| Protocol | OpenAI-compatible + ACP + MCP | OpenAI-compatible (Chat Completions + Responses) + subagents + MCP | — |
| Session storage | SQLite (WAL) + Drizzle ORM | Turso (pure-Rust SQLite-compatible, WAL) + hand-written `Store` trait | Both SQLite-family; see [storage comparison](#-storage) below |

> **Cold-start token overhead** methodology: take each agent's first request body sent to the LLM, count tokens in the `system` message + the `tools` array (the fixed first-turn cost, incurred before any user input) with the `cl100k_base` BPE. Measured independently from the other `--help` runtime-baseline rows above. This is a fixed cost re-paid on every conversation turn.

### 🗄️ Storage

Both are **SQLite under the hood**, persisting as standard `.db` + `.db-wal` (WAL mode; the shared-memory index is `.db-shm` for opencode and `.db-tshm` for opencoder/Turso); the differences are at the driver layer and table model:

| Dimension | opencode `1.17.8` | opencoder `0.1.1` |
| --- | --- | --- |
| Database | SQLite (embedded in bun) | Turso `0.9.0-pre.2` (pure-Rust SQLite-compatible engine) |
| Access layer | Drizzle ORM (JS, runtime migrations via `migration` table) | Hand-written SQL + `Store` trait (`crates/store/src/store.rs`) |
| Driver language | JS/V8 ↔ SQLite C ABI | Pure Rust, in-process (no C ABI, no FFI) |
| WAL PRAGMA | `journal_mode=WAL`, `synchronous=NORMAL`, `busy_timeout=5000`, `cache_size=-64000`, `foreign_keys=ON` | `journal_mode=WAL` (multi-process shared WAL: any number of opencoder processes may write one database) |
| Tables (core) | `session` / `message` / `step` / `agent` / `tool_use` / `snapshot` / `checkpoint` / `event` / `subagent` | `sessions` / `messages` / `session_inputs` / `session_events` / `subagent_tasks` / `schema_version` |
| Migration | Drizzle migration (runtime diff against `migration` table + `meta/_journal.json`) | Single `schema_version` value + idempotent `CREATE TABLE IF NOT EXISTS` |
| DB file naming | `opencode.db` (varies by channel, e.g. `opencode-dev.db`) | Determined by workdir (one DB per workdir) |

> Ontology uses a separate SQLite backend (`ontology.db`, embedded Turso engine), kept apart from the main store file.
>
> Both share the same reader-side WAL concurrency (reads never block writes, writes never block reads). On the write side opencode is many readers / one writer, while opencoder lets any number of processes write the same database: the engine's WAL writer lock serializes transactions and a colliding `BEGIN IMMEDIATE` retries on busy. Only two kinds of operation take the file exclusively for a moment: the first open of a database file (writers arriving meanwhile wait for it), and offline maintenance — `storage checkpoint --writers-stopped` (TRUNCATE) and `storage serve --writable` — which excludes writers through the `<db>.maintenance.lock` lease and fails fast with "writers still active" while any writer is alive. Storage throughput differences mainly come from the driver layer — opencode goes through Drizzle ORM + V8 cross-language hops, while opencoder runs the pure-Rust database engine in-process with no ORM translation layer.

> Note: end-to-end task performance is LLM-dominated (first-token latency is the provider RTT); under the same model both projects are essentially neck-and-neck in actual task throughput. The comparison above isolates the **runtime baseline** — the cost the runtime itself imposes regardless of the LLM.


---

## 🧪 Development & Testing

This project strictly follows the development rules under [`rules/`](rules/): every feature must have corresponding tests; each change runs only the targeted tests matching its scope, and the changelog carries a test manifest; a full regression runs only when explicitly requested.

```bash
# Targeted test example: run only the crate / case touched by this change (placeholder)
cargo test -p <crate> <test_name>

# Full regression: unit + integration tests (deterministic, zero network; only when explicitly requested)
cargo test --workspace

# Real-model end-to-end contract tests (~3–5 min, requires an API key)
scripts/e2e-glm.sh

# Run one layer only (--only cli|web); E21 todos contracts run with cli/full mode, while the key-free E20 config
# scenarios run in EVERY mode (the e2e entry point still requires a configured key)
scripts/e2e-glm.sh --only cli
```

The todos domain suite matrix (validate diagnostics / runtime event catalog / interrupt-resume / web lifecycle) is documented in
[`features/changelog/2026-09-16/todos-e2e-scenarios.md`](features/changelog/2026-09-16/todos-e2e-scenarios.md);
see [`rules/03-test-pyramid.md`](rules/03-test-pyramid.md) for the test-layering spec.

## 📁 Project Structure

```
opencoder/
├── crates/
│   ├── core/          # Shared types & Config
│   ├── llm/           # OpenAI-compatible client + ChatStream
│   ├── database/      # Embedded Turso engine, WAL, busy retries
│   ├── store/         # Store trait + Turso implementation
│   ├── event/         # Event bus/ledger infrastructure
│   ├── shellguard/    # Shell write-effect classifier
│   ├── session/       # Session runtime core
│   ├── tui/           # ratatui interactive UI
│   ├── web/           # axum HTTP/SSE + React SPA
│   ├── local/         # opencoder CLI & headless runtime
│   ├── control/       # Fleet control plane
│   ├── server/        # opencoder-server binary
│   ├── node/          # Node connection & uplink
│   ├── worker/        # Node execution adapters & workloads
│   ├── agent/         # opencoder-agent binary
│   ├── ctl/           # opencoder-cli
│   ├── brain/         # Capability library & layered scheduling
│   ├── team/          # Team fan-out runtime
│   ├── dag/           # DAG domain & wire protocol
│   ├── dag-binary/    # Immutable binary version pool
│   ├── dag-runtime/   # Node-side DAG runtime & sandbox
│   ├── todos/         # TODO workflow runtime
│   ├── project/       # Project & board domain
│   ├── agents/        # Versioned agents + NFS export
│   └── ontology/      # Ontology data, catalog & freshness
├── agents/            # Per-module domain cards & code indexes
├── features/          # Capability map + date-archived changelogs
├── rules/             # Development rules (testing / regression / layering)
├── scripts/           # Install, e2e, acceptance & maintenance scripts
├── skills/            # Optional management skills
├── logo/              # Project logo
└── src/main.rs        # opencoder binary entry point
```

## 🙏 Acknowledgements

Thanks to the following open-source projects:

- [ripgrep](https://github.com/BurntSushi/ripgrep) — content search backend in notepad (falls back to `grep -rn` when unavailable)
- [tmux](https://github.com/tmux/tmux) — managed sessions for `opencoder ts` (sessions survive SSH disconnects and reattach on reconnect)

Both are independent external projects: opencoder only invokes them at runtime and does not bundle or redistribute them.

## 📄 License

[MIT](LICENSE)
