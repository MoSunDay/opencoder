# Fleet 发布 bf64838bf：三节点换装 node02 / node04 / node05（客户端 + 平台面）

## 背景

- 应用户要求完成最新主线的发布并发布到 node02、node04、node05 三台节点。基线为主分支
  HEAD `bf64838bf`（与 origin/main 一致），工作区干净；相对上一包 `89a823ec0` 的区间无
  `crates/database` 与 `crates/core/src/fleet` 改动 → `protocol_version` / `brain_schema_version` /
  `data_format`（10 / 7 / 12）不变，仅 `spa_sha256` 更新，二进制级回滚有效。
- 发布范围按节点：node04（本机平台面：18080 server + node02/node04 两 agent 单元 + 客户端
  `opencoder` + `opencoder-cli`）；node02、node05（仅客户端 `opencoder`；node05 另含 m 用户级
  副本 `/home/m/.local/bin/opencoder`）。18080 / 8091 / 18081 三套本机**实例**中仅 18080 属于
  node04 平台面换装范围；8091（验收控制面）与 18081（独立租户实例）不在本次三节点清单内，
  保持 `89a823ec0`。

## 构建

- worktree `/root/opencoder/.git/rel-bf64838bf`（`git worktree add --detach`，SPA `node_modules`
  符号链接指向主工作区，porcelain 为空）；承载 `systemd-run` 瞬态单元 `oc-rel-bf64838bf`
  （显式 HOME / PATH，`CARGO_TARGET_DIR=/root/.cache/opencoder-release-target` 复用缓存，
  `CARGO_BUILD_JOBS=6`、`Nice=10`，日志 `/tmp/oc-rel-bf64838bf.log`）。
- 首次 exit 127（瞬态单元 PATH 缺 cargo，SPA 漂移门禁已过）；补 `/root/.cargo/bin` 后复跑
  一次通过：exit 0，10:51:19–11:11，墙钟约 20 分钟。产物复制保留到
  `/root/opencoder/dist/opencoder-platform-bf64838bf/`，构建日志留档
  `dist/release-build-bf64838bf.log`；构建 worktree 已移除（主线提交无需分支挂靠）。
- 核验：`sha256sum -c SHA256SUMS` 8/8 通过；`manifest.json` `commit=bf64838bf9ada…`、
  `spa_sha256=555ce7cdd9916bad…`、`protocol_version=10`、`brain_schema_version=7`、
  `data_format=12`——除 `spa_sha256` 外与上一包 `89a823ec0` 相同；7 个二进制 `--build-info`
  一致（`0.1.1 (bf64838bf)`、`git_dirty:false`）；客户端二进制 SHA256
  `fb976d16d89f2f5c…`（41796992 字节）。

## 换装记录（stamp `20261206111200`）

- node04（本机）：`deploy-local.sh deploy --stamp 20261206111200
  --binaries opencoder-server --binaries opencoder-agent --binaries opencoder
  --dest-dir /usr/local/bin --unit opencoder-server.service --unit opencoder-agent@node02.service
  --unit opencoder-agent@node04.service --data-dir <18080 数据目录>
  --probe http://127.0.0.1:18080/api/health --token-file <18080 token 文件>`，exit 0：
  三二进制带时间戳备份换装、停三单元、数据目录快照、重启三单元、探测 1 次通过。
  `opencoder-cli` 走同 stamp 的独立原子换装（原路径为 versioned 布局符号链接，
  `deploy-local.sh` 不支持，故 `cp -a` 备份符号链接 → `.new` 预检 → 原子 `mv` 落平文件）。
- node02：scp 客户端至 `.new.<stamp>` → 节点侧 SHA256 校验 → `.new` 上 `--version`/`--help`
  预检 → `cp -p` 生成 `.bak.<stamp>` → 原子 `mv` 落位（避免运行中进程 ETXTBSY）。
- node05：同上换系统副本；另对 `/home/m/.local/bin/opencoder` 同 `.new` 流程并
  `chown m:m` / `chmod 755` 后原子落位。

## 验证

| 项目 | 方式 | 结果 |
|------|------|------|
| 发布包 | `build.sh` exit 0；`sha256sum -c` 8/8；7 个 `--build-info` 一致非 dirty；保留副本复检通过 | 环境 |
| node04 二进制 | 四二进制 `--version` 均 `0.1.1 (bf64838bf)`；`opencoder` / `opencoder-cli` SHA256 与包内一致 | 环境 |
| 18080 探测 | `deploy-local.sh` bearer 探测 1 次通过；`/api/health` `ok:true` | 环境 |
| 节点注册 | `nodes list`：node02 / node04 online、idle、ready、version 0.1.1、proto 10 | 环境 |
| 静态资源 | `/static/app.js` 与发布提交 dist 逐字节一致（SHA256 相同） | 环境 |
| 日志观察 | 10 轮 × 10s：health 200、双节点 online/idle、新增 panic/ERROR 0、三单元 NRestarts=0 | 环境 |
| node02 | 落位前后 `--version`、SHA256 与源产物一致、`.new` 无残留、`.bak` 就位 | 环境 |
| node05 | 系统副本同上；用户副本 `m:m 755`、SHA256 一致；`su -l m` 登录 shell 解析 `/usr/local/bin`（zsh 登录 PATH 不含 `~/.local/bin`，两副本同为 bf64838bf，行为一致） | 环境 |

- Clippy：不适用（发布未修改代码）。
- 测试范围：构建校验、三节点换装与线上验证 + 10 轮观察；未运行全量测试。

## Impact Surface

- node04：18080 运行二进制（`89a823ec0` → `bf64838bf`）、双 agent 单元（`43d373697` →
  `bf64838bf`）、客户端（`5deb5014a-dirty` → `bf64838bf`）、`opencoder-cli`（`0.1.0 (a46fff84)`
  → `0.1.1 (bf64838bf)`，versioned 布局退役为备份符号链接）；一个数据目录快照；一条部署记录
  `/usr/local/bin/.opencoder-local-deploy-20261206111200.json`。
- node02 / node05：客户端 `764414252` → `bf64838bf`；node05 用户级副本同版。
- 回滚点：node04 `deploy-local.sh rollback --stamp 20261206111200`（三二进制 `.bak` + 数据目录
  快照，cli 手工回 `opencoder-cli.bak.20261206111200` 符号链接）；node02 / node05
  `opencoder.bak.20261206111200`（node05 含用户副本 `.bak`），均为原子文件替换。
- 仓库：本记录、`repo-memory.md` 发布索引一行；无代码变更。单元文件、workdir、token 文件均未动。

## Related Docs

- [Fleet 本机发布 89a823ec0](../2026-12-01/fleet-local-release-89a823ec0.md)
- [opencoder 客户端发布 41bb34f14-dirty（node02/node05）](../2026-11-25/opencoder-client-deploy-41bb34f14.md)
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
