# opencoder-cli 安装 node05（fbb6c7982）：首次落位 /usr/local/bin

一句话：把主分支 HEAD `fbb6c7982` 的干净构建产物 `opencoder-cli` 首次安装到 node05 的 `/usr/local/bin`，原子落位并完成节点侧与用户侧验证；无代码变更。

## 发布内容

- 目标：node05（hostname `m`，x86_64，glibc 2.39）`/usr/local/bin/opencoder-cli`。该节点此前没有
  `opencoder-cli`（PATH 与文件系统均无），属首次安装，无旧版备份。
- 产物来源：detached worktree `.git/rel-fbb6c7982`（porcelain 为空）内执行
  `cargo build --release --locked -p opencoder-cli`，注入 `OPENCODER_BUILD_COMMIT` 与
  `OPENCODER_SPA_SHA256`（与 `scripts/platform/release/build.sh` 同参）；构建前
  `scripts/check-spa-drift.sh` 通过（no drift）。构建由 `systemd-run` 瞬态单元承载
  （`CARGO_BUILD_JOBS=6`、`Nice=10`），墙钟 8m32s。
- 产物核验：`--build-info` → `git_commit=fbb6c7982…`、`git_dirty=false`、`protocol_version=11`、
  `spa_sha256=c4580a10…`（与 dist 摘要一致）；`--version` → `0.1.1 (fbb6c7982)`；
  SHA256 `f32ad92ab68e8ad5…`（27316880 字节）。

## 换装记录（stamp `20261217211948`）

- scp 至 `/usr/local/bin/.opencoder-cli.new.20261217211948` → 节点侧 SHA256 校验 → `.new` 上
  `--version` / `--help` 预检（同时覆盖 glibc 兼容：构建机 2.35 → node05 2.39）→
  首次安装无 `.bak` → 原子 `mv -f` 落位（避免运行中进程 ETXTBSY）。

## 验证

| 项目 | 方式 | 结果 |
|------|------|------|
| 构建元数据 | `--build-info`：commit / `git_dirty:false` / SPA 摘要与预期一致 | 通过 |
| SPA 门禁 | `check-spa-drift.sh` → `spa dist: no drift` | 通过 |
| 传输完整性 | 节点侧 sha256 与源产物一致 | 通过 |
| 落位预检 | `.new` 上 `--version`、`--help` | 通过 |
| 落位后 | `/usr/local/bin/opencoder-cli --version` = `0.1.1 (fbb6c7982)`；SHA256 一致；`.new` 无残留 | 通过 |
| 用户侧生效 | `su -l m` 登录 shell `command -v opencoder-cli` 命中 `/usr/local/bin`，版本为新版，`--help` 可用 | 通过 |

- Clippy：不适用（发布未修改代码）。
- 测试范围：产物元数据核验 + node05 换装与节点侧/用户侧验证；未运行代码测试（无代码变更）。

## Impact Surface

- node05：新增 `/usr/local/bin/opencoder-cli`（`root:root 0755`，`0.1.1 (fbb6c7982)`）；
  无 systemd 单元、无数据目录、未动 `opencoder` 客户端与其他二进制。
- 回滚点：首次安装无旧版；回滚即删除该文件。
- 仓库：本记录、AGENTS.md 发布索引一行；无代码变更。构建 worktree 已移除。

## Related Docs

- [Fleet 发布 bf64838bf](../2026-12-06/fleet-release-bf64838bf.md)
- [opencoder 客户端发布 41bb34f14-dirty（node02/node05）](../2026-11-25/opencoder-client-deploy-41bb34f14.md)
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
