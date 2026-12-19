# Fleet 与多节点发布（7a145de12）

一句话：从干净提交 `7a145de12` 构建可追溯发布包（7 个二进制 + `manifest.json` + `SHA256SUMS`），原子换装至 `node04`（控制面 + 双 Agent + CLI/Client）、`node03`、`node02` 与 `node05`（本机工作站）；无代码变更。

## 构建

- 提交：`7a145de12df80dca8c897c52de57e706e6e62251`（`git_dirty: false`，`main` 干净工作树）。
- 命令：`CARGO_TARGET_DIR=/root/.cache/opencoder-release-target CARGO_BUILD_JOBS=6 scripts/platform/release/build.sh`（墙钟约 17 分钟，含 `scripts/check-spa-drift.sh` 零漂移校验）。
- 产物：`/root/opencoder/dist/opencoder-platform-7a145de12/`；`sha256sum -c SHA256SUMS` 8/8 通过；`protocol_version=11`、`brain_schema_version=7`、`data_format=12`、`spa_sha256=7b39a25f…`。
- 关键二进制摘要：
  - `opencoder`：`306738bb72aff94e…`（43,894,928 字节）
  - `opencoder-cli`：`72641056c28340f7…`（29,139,040 字节）
  - `opencoder-server`：`fdd46341626d624f…`（53,006,320 字节）
  - `opencoder-agent`：`42db366a7a4ee81a…`（65,626,016 字节）

## 换装记录（stamp `20261219212153`）

- **node04**（本机控制面）：执行 `deploy-local.sh deploy` 带时间戳备份换装 `opencoder` / `opencoder-cli` / `opencoder-server` / `opencoder-agent`，停止三单元（`opencoder-server.service`、`opencoder-agent@node04.service`、`opencoder-agent@node02.service`）、快照数据目录（`.pre-deploy-20261219212153`）、重启三单元并通过 `/api/health` Bearer 探测；部署记录落盘 `/usr/local/bin/.opencoder-local-deploy-20261219212153.json`。
- **node03**：`opencoder`、`opencoder-cli` 经 `.new.20261219212153` → SHA256 校验 → `--version`/`--help` 预检 → `.bak.20261219212153` 备份 → 原子 `mv -f` 落位（`6f76a188a` → `7a145de12`）。
- **node02**：同流程换装 `opencoder`（`bf64838bf` → `7a145de12`）并首次安装 `opencoder-cli`（`7a145de12`）。
- **node05**：同流程换装 `/usr/local/bin/opencoder`、`/usr/local/bin/opencoder-cli` 与 `/home/m/.local/bin/opencoder`（`m:m 0755`，`d919d06df` → `7a145de12`）。

## 验证

| 项目 | 方式 | 结果 |
|------|------|------|
| 发布包 | `build.sh` exit 0；`sha256sum -c SHA256SUMS` 8/8；`--build-info` `git_dirty:false` | 通过 |
| node04 服务与节点 | `/api/health` `ok:true` (`0.1.1 (7a145de12)`)；`node02`/`node04` 均 `online=True`、`proto=11`、`active_runs=0`；三单元 `active`、`NRestarts=0`、无新增 error 日志 | 通过 |
| 静态资源 | `GET /static/app.js` SHA256 与 `crates/web/spa/dist/static/app.js` 逐字节一致 | 通过 |
| node03 / node02 / node05 | 节点侧 SHA256 与包一致，`--version` 均为 `0.1.1 (7a145de12)`，`su -l m` 登录 shell 命中新版，无 `.new` 残留 | 通过 |

- Clippy：不适用（本记录无代码变更；`7a145de12` 发布前已完成 9 crate Clippy 零警告与定向回归）。
- 测试范围：发布包完整性核验、四节点原子换装与健康/静态资源验证；未运行全量测试。

## Impact Surface

- 回滚点：node04 执行 `deploy-local.sh rollback --stamp 20261219212153`；node03 / node02 / node05 对应 `.bak.20261219212153`（node02 `opencoder-cli` 为首次安装，回滚即删除）。
- 仓库：本记录与 `AGENTS.md` 发布索引一行；无代码变更。
