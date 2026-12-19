# opencoder 与 opencoder-cli 安装 node03（6f76a188a）

一句话：把主分支 HEAD `6f76a188a` 的干净构建产物 `opencoder`（客户端）与 `opencoder-cli`（管理 CLI，
`crates/ctl` 产出）发布到 node03 的 `/usr/local/bin`；`opencoder` 覆盖旧版 0.1.0（64ae88e8-dirty），
`opencoder-cli` 首次安装；无代码变更。

## 发布内容

- 目标：node03（hostname `m-96`，x86_64，glibc 2.35）`/usr/local/bin/opencoder` 与
  `/usr/local/bin/opencoder-cli`。该节点此前没有 `opencoder-cli`（PATH 与文件系统均无），属首次安装。
- 产物来源：主 worktree（porcelain 为空，HEAD `6f76a188a`）内执行
  `cargo build --release --locked -p opencoder -p opencoder-cli`，注入 `OPENCODER_BUILD_COMMIT` 与
  `OPENCODER_SPA_SHA256`（与 `scripts/platform/release/build.sh` 同参）；构建前
  `scripts/check-spa-drift.sh` 通过（no drift）。构建由 `systemd-run` 瞬态单元承载
  （`CARGO_BUILD_JOBS=6`、`Nice=10`），墙钟 5m52s。
- 产物核验：两者 `--build-info` 均为 `git_commit=6f76a188a…`、`git_dirty=false`、`protocol_version=11`、
  `data_format=12`、`spa_sha256=2c13f368…`（与 dist 摘要一致）；`--version` → `0.1.1 (6f76a188a)`。
- SHA256：`opencoder` = `bcece8306ae6c555…`（41192496 字节）；
  `opencoder-cli` = `8792432b343dd149…`（27394544 字节）。
- 命名说明：仓库管理 CLI 的二进制名是 `opencoder-cli`（`crates/ctl`），不存在 `opencoder-ctl` 产物，
  按规范名安装。

## 换装记录（stamp `20261218210213`）

- scp 至 `/usr/local/bin/.opencoder{,-cli}.new.20261218210213` → 节点侧 SHA256 校验 → `.new` 上
  `--version` / `--help` 预检（构建机与 node03 均为 glibc 2.35）→ `cp -p` 备份旧版
  `opencoder.bak.20261218210213` → 原子 `mv -f` 落位（避免运行中进程 ETXTBSY）；`opencoder-cli`
  首次安装无 `.bak`。

## 验证

| 项目 | 方式 | 结果 |
|------|------|------|
| 构建元数据 | `--build-info`：commit / `git_dirty:false` / protocol / SPA 摘要与预期一致 | 通过 |
| SPA 门禁 | `check-spa-drift.sh` → `spa dist: no drift` | 通过 |
| 传输完整性 | 节点侧 sha256 与源产物一致（两个二进制） | 通过 |
| 落位预检 | `.new` 上 `--version`、`--help`（两个二进制） | 通过 |
| 落位后 | `/usr/local/bin/{opencoder,opencoder-cli} --version` = `0.1.1 (6f76a188a)`；SHA256 一致；`.new` 无残留 | 通过 |
| 用户侧生效 | `su -l m` 登录 shell `command -v` 命中 `/usr/local/bin`，两者版本均为新版 | 通过 |
| 运行中会话 | 旧版 TUI 进程（PID 336431）不受原子替换影响，下次启动进入新版 | 通过 |

- Clippy：不适用（发布未修改代码）。
- 测试范围：产物元数据核验 + node03 换装与节点侧/用户侧验证；未运行代码测试（无代码变更）。

## Impact Surface

- node03：`/usr/local/bin/opencoder` 由 `0.1.0 (64ae88e8-dirty)` 升级为 `0.1.1 (6f76a188a)`；新增
  `/usr/local/bin/opencoder-cli`（`root:root 0755`，`0.1.1 (6f76a188a)`）；无 systemd 单元、无数据目录操作。
- 回滚点：`opencoder.bak.20261218210213`；`opencoder-cli` 首次安装，回滚即删除该文件。注意：客户端本地
  数据目录经新版 schema（data_format 12）迁移后，旧二进制会拒绝打开（仅换回二进制不能回滚已迁移数据目录）。
- 仓库：本记录、AGENTS.md 发布索引一行；无代码变更。

## Related Docs

- [opencoder-cli 安装 node05（fbb6c7982）](../2026-12-17/opencoder-cli-node05-install-fbb6c7982.md)
- [opencoder 客户端发布 41bb34f14-dirty（node02/node05）](../2026-11-25/opencoder-client-deploy-41bb34f14.md)
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
