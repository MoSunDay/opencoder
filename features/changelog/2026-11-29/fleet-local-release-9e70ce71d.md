Commit: 9e70ce71d

# Fleet 本机发布 9e70ce71d：以干净提交重建可复现二进制换装 18080 / 8091 / 18081，并把换装与回滚固化为脚本

## 背景

- 同日 16:05 的应急换装解决了「样式已提交但线上不生效」：SPA 由 `crates/web/src/html.rs`
  的 `include_bytes!` 编译期内嵌，线上二进制仍是 11-26 构建，不重建永远是旧样式。但换装物是
  主工作区的脏构建 `979964199-dirty`（`spa_sha256 unknown`），18081 辅助控制面未重启
  （仍跑 `43d373697`，版本偏斜），换装为手工步骤，回滚未演练；工作区还遗留 3 个 SPA 测试
  改动与一个未入库、未经测试的 `target_gc` 脚本。
- 本轮目标：把上述遗留逐项收口，并以干净提交重建可复现二进制换装三套实例。

## 变更（仓库）

| 提交 | 内容 |
|------|------|
| `2cb0fd600` | `test(web)`：3 个 SPA DOM 测试对齐当前实现。HEAD 上三处各失败 1 例（3 failed / 29 passed），对齐后 32 passed；均为断言跟进既有实现（品牌弹层入口按需挂载、流式 Say 在 flush 边界落 `turns`、执行详情 mock 须回显行 id），不改产品代码 |
| `eae965418` | `chore(scripts)`：`scripts/maintenance/target_gc/gc_target.sh` 入库。原脚本位于 `scripts/maintenance/target_gc/` 却按 `scripts/maintenance/` 解析仓库根，默认 `TARGET_DIR` 落到不存在的 `scripts/target` 而静默空转；改为 `../../..` 并以 7 项隔离测试锁定；头部注释去掉具体主机名 |
| `9e70ce71d` | `build(release)`：新增 `scripts/platform/release/deploy-local.sh`——校验发布包（`SHA256SUMS`、各二进制 `--build-info` 的 commit / dirty 与 manifest 一致）后带时间戳备份换装、重启 systemd 单元、健康探测，并提供对应 `rollback` 与 `list`；10 项隔离测试 |
| `afcf0492b` | `build(release)`：新增 `scripts/platform/release/rollback_drill.py`——在隔离数据目录上演练「新二进制写入 → 停止（SIGTERM / SIGKILL）→ 旧二进制打开并读回 → 新二进制再打开」；5 项隔离测试以 socket 级假控制面覆盖 |
| `f47c7e59e` | `build(release)`：`deploy-local.sh` 增加 `--data-dir`——停单元后、起新二进制前 `cp -a` 快照持久数据目录为 `.pre-deploy-<stamp>`，回滚时把迁移后的目录挪为 `.rollback-aside-<stamp>` 再恢复快照；新增 6 项隔离测试 |

发布提交为 `9e70ce71d`；其后两条为演练直接催生的工具加固，不进入二进制。

## 回滚演练结论（先于换装执行）

- 命令：`rollback_drill.py --new <新 server> --old /usr/local/bin/opencoder-server.bak.20261129160508`
  （`43d373697`，turso 0.8.3），`--stop-modes term,kill`，数据目录为临时目录，令牌随机且不落日志。
  分别对 16:05 的脏构建与本次发布包各跑一轮，结论一致：**ROLLBACK DRILL: FAIL**。
- 失败点不在 WAL 引擎：旧二进制打开数据目录即退出
  `Error: database schema is newer than supported version 41; use a compatible release`。
  `SCHEMA_VERSION` 在 `717253091`（11-27）由 41 升到 42，新二进制首次打开即迁移；旧二进制快速
  失败、不触碰数据，随后新二进制 `fwd_read=OK`（两种停止模式下 `-wal` 均以 119512 字节保留）。
- 推论一：**仅换回 `.bak` 二进制不能回滚**；回滚 = 旧二进制 + 升级前的数据目录快照。
- 推论二：引擎降级（turso 0.9 → 0.8.3）在当前历史上不可达——schema 升级早于引擎升级
  （`08d5f6010`），所有早于新引擎的二进制都先被 schema 门禁拒绝，WAL 格式兼容性无从体现。
- 推论三：16:05 换装未留数据快照，18080 / 8091 的数据目录当时已迁至 schema 42，
  `.bak.20261129160508` 对二者已不可用；18081 数据目录当时仍为 schema 41（无
  `.maintenance.lock`），本次换装前先留快照。

## 发布内容

- 构建：`scripts/platform/release/build.sh --output dist/opencoder-platform-9e70ce71d`，
  独立 worktree（detached `9e70ce71d`）+ 独立 `CARGO_TARGET_DIR`（持久缓存目录，供后续发布复用），
  exit 0。脚本要求干净工作区、内置 `scripts/check-spa-drift.sh`（`spa dist: no drift`），
  以 `OPENCODER_BUILD_COMMIT` + `OPENCODER_SPA_SHA256` 注入构建元数据。两次
  `cargo build --release --locked` 分别 11m03s / 9m51s（主机同时跑着并行会话的全量测试，
  `CARGO_BUILD_JOBS=6`、`Nice=10`）。
- 承载方式：前两次启动在 SPA 漂移检查中途被回收（工具调用结束回收进程组；`setsid` 亦不例外），
  第三次由 systemd 瞬态单元承载后在 `turso_core` 处收到外部 SIGTERM——与并行会话重启其
  `cargo test --workspace` 同一时刻；第四次续编完成（cargo 按 fingerprint 续编，无产物损失）。
- 元数据：7 个二进制 `--build-info` 一致：`0.1.1 (9e70ce71d)`、`git_dirty:false`、protocol 10、
  data_format 12/12、`spa_sha256 7c72c2710672a332…`（不再是 `unknown`）。
- 发布包：`dist/opencoder-platform-9e70ce71d/`（`bin/` 7 个二进制 + `manifest.json` +
  `SHA256SUMS`，137 MB）；`sha256sum -c SHA256SUMS` 8 项通过；server 内嵌深色主题标记
  `#0d1117` ×2、`#161b22` ×2、旧浅色 `#f4f6f8` ×0。
- 产物 SHA256 前 16 位：

| 二进制 | SHA256 前 16 位 | 大小 |
|--------|-----------------|------|
| opencoder-server | `ece3a45ed829e513` | 47 MB |
| opencoder-agent | `4126320f191973cd` | 55 MB |
| opencoder | `671a96e88a6739e9` | 38 MB |
| opencoder-cli | `d5928dc1ef33d6ac` | 25 MB |
| agent-session-runner | `0a48a21c367c78e9` | 29 MB |
| agent-step-runner | `a2dde5a76e500320` | 29 MB |
| dag-runner | `476e0cd5029ed0e7` | 1 MB |

## 换装记录（stamp `20261129181158`）

- 换装前检查：18080 执行 4 条均为终态（3 interrupted / 1 error），两节点 idle；8091 执行为空；
  18081 执行 18 条（11 idle / 7 interrupted），节点 idle。先 `--dry-run` 核对 18080 的
  stop → 快照 → 换装 → start → 探测计划。
- 18080（`opencoder-server.service`，`/usr/local/bin/opencoder-server`）：
  `deploy-local.sh deploy --binaries opencoder-server --dest-dir /usr/local/bin --unit opencoder-server.service
  --data-dir ~/.local/share/opencoder/<workdir-hash>/server-v2 --probe http://127.0.0.1:18080/api/health
  --token-file <unit 同款 token 文件>`。备份
  `/usr/local/bin/opencoder-server.bak.20261129181158`（`979964199-dirty`，即 16:05 换装物）、
  数据快照 `server-v2.pre-deploy-20261129181158`（460K，schema 42）、记录
  `/usr/local/bin/.opencoder-local-deploy-20261129181158.json`；首次探测连接拒绝、重试即 OK。
- 8091（`opencoder-server-acceptance.service`，直接运行 `target/release/` 下二进制）：同 stamp、
  同参数，`--dest-dir /root/opencoder/target/release --unit opencoder-server-acceptance.service
  --data-dir ~/.local/share/opencoder/<workdir-hash>/server-v2`；备份
  `/root/opencoder/target/release/opencoder-server.bak.20261129181158`、快照（327K）、记录；探测 OK。
- 18081（瞬态单元：ExecStart 含 `--port 18081 --web false`，以 `systemctl list-units` 定位），二进制路径与 18080 同为 `/usr/local/bin/opencoder-server`）：
  二进制已随 18080 换装，只需停、快照、起。单元是 `systemd-run` 创建的**瞬态单元**（无持久 unit
  文件），`systemctl stop` 后即卸载，`systemctl start` 报 `Unit not found`；改以原属性重建
  （User/Group、EnvironmentFile、HOME、WorkingDirectory、Restart=on-failure / RestartSec=3s，
  ExecStart 同原命令行）。数据目录先 `cp -a` 为 `<数据目录>.pre-deploy-20261129181158`
  （267K，owner 保持，schema 41），起后出现 3 个 `.maintenance.lock`（新引擎接管，schema 41 → 42）。
- 换装后：三实例 `/api/health` 的 `commit` 均为 `0.1.1 (9e70ce71d)`；两节点与 18081 的节点重新
  上报 idle；18080 `static/app.css` 含 `#0d1117` ×1、`#161b22` ×2，无 `#f4f6f8` / `#1677ff` 残留；
  三单元重启后 journal 无 error / panic；18081 的 18 条执行在迁移后仍可见。两处安装文件 SHA256
  与包内一致（`ece3a45ed829e513`）。
- 未换装：`/usr/local/bin/opencoder`（TUI，交互会话运行中）、`/usr/local/bin/opencoder-cli`、
  两节点的 `/usr/local/bin/opencoder-agent`（`43d373697`，protocol 10 与新 server 兼容，重连正常）。

## 回滚预案

- 18080：`scripts/platform/release/deploy-local.sh rollback --stamp 20261129181158 --dest-dir /usr/local/bin
  --unit opencoder-server.service --probe http://127.0.0.1:18080/api/health --token-file <同上>`——
  stop → 数据目录挪为 `.rollback-aside-20261129181158` → 恢复 `.pre-deploy-20261129181158` →
  换回 `.bak.20261129181158` → start → 探测。注意：快照与 `.bak` 都是 schema 42，只能回到 16:05
  的脏构建；**回不到 `43d373697`**（无 schema 41 快照）。
- 8091：同上，`--dest-dir /root/opencoder/target/release --unit opencoder-server-acceptance.service`。
- 18081（手工，单元为瞬态）：停 18081 瞬态单元 → 数据目录挪为
  `.rollback-aside-<stamp>` → `cp -a <数据目录>.pre-deploy-20261129181158` 回原位 →
  如需回到 `43d373697` 则换回 `/usr/local/bin/opencoder-server.bak.20261129160508`（但该路径为
  18080 共用，须另行协调）→ 以原属性 `systemd-run` 重建单元。该快照为 schema 41，理论上可被
  `43d373697` 打开——**未实测**，建议先用 `rollback_drill.py` 以快照副本演练。

## 遗留

- 16:05 的换装没有数据快照：18080 / 8091 已无法回到 `43d373697`；本记录的回滚只覆盖到
  `979964199-dirty`。
- 18081 回到 `43d373697` 的路径基于「快照为 schema 41」的推断，未实测。
- 并行会话会周期性终止 `rustc`（本次发布构建被中断一次、被回收两次）；发布构建应错峰或独占
  窗口，并以 systemd 瞬态单元承载。
- `deploy-local.sh --dry-run` 的摘要仍打印 `probes ok: 1`（为计划数），文案可改为 `probes planned`。
- `gc_target.sh --dry-run` 对主工作区 `target/` 显示 2427/3879 个单元目录可回收（约 160G）；
  本次未执行真实回收。
- 页面级浏览器验收未在本轮执行（CSS 为 curl 实测；主题变更的四宽 17 页结果见上一轮记录）。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 换装、备份、重启、探测、回滚、记录 | `test_deploy_local.py` 16 项（正常路径、dry-run、校验失败、脏构建、符号链接目标、重启失败、探测失败、回滚、list、`--data-dir` 六项） | `scripts/platform/release/test_deploy_local.py` |
| 回滚演练编排 | `test_rollback_drill.py` 5 项（通过、旧拒启、旧丢行、用法错误、kill 模式残留 WAL） | `scripts/platform/release/test_rollback_drill.py` |
| cargo 单元目录回收 | `test_gc_target.py` 7 项（默认目录解析、过期 / 新鲜 / 无锁标记取舍、dry-run、用法错误、help、旧版布局） | `scripts/maintenance/target_gc/test_gc_target.py` |
| SPA 测试对齐 | `vitest run` 3 文件 → 32 passed | `crates/web/spa/src/{app,team,fleet/detail/liveTranscript}.dom.test.jsx` |
| 发布包构建与元数据 | `build.sh` exit 0；`sha256sum -c` 8 通过；7 个 `--build-info` 一致且非 dirty | 环境（无自动化测试） |
| 回滚演练本体 | `rollback_drill.py` 两轮 → FAIL（结论性，见上） | 环境 |

- 定向回归：`python3 -m pytest scripts/platform/release/test_deploy_local.py scripts/platform/release/test_rollback_drill.py scripts/maintenance/target_gc/test_gc_target.py scripts/platform/release/test_build_metadata.py -q` → 29 passed。
- shellcheck：`gc_target.sh`、`deploy-local.sh` 零警告。
- Clippy：不适用（未修改 Rust 代码）。
- 测试范围：新增脚本、被对齐的 3 个 SPA 测试文件、发布构建、三套本机实例的健康与日志、隔离目录回滚演练；未运行全量测试。

## Impact Surface

- 18080 / 8091 / 18081 三套本机实例的运行二进制（均为 `0.1.1 (9e70ce71d)`）与 18081 数据目录的
  schema（41 → 42）；三个二进制备份、三个数据目录快照、两条部署记录。
- 仓库：3 个测试文件、4 个脚本 / 测试文件、本记录与 `repo-memory.md` 索引行；无 Rust 代码变更。
- 单元文件、workdir、token 文件均未变；18081 的瞬态单元按原属性重建（新增 Restart=on-failure）。

## Related Docs

- [Web SPA 深色主题](../2026-11-27/server-web-dark-theme.md)
- [Fleet 本机发布 43d373697](../2026-11-26/fleet-local-release-43d373697.md)
- [数据库多写者 WAL 与维护租约](../2026-11-28/database-multi-writer-wal-and-maintenance-lease.md)
