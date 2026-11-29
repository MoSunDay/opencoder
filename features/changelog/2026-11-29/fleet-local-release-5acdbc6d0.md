Commit: 5acdbc6d0

# Fleet 本机发布 5acdbc6d0：以干净提交重建换装 18080 / 8091 / 18081，SPA 主题双模式线上生效

## 背景

- 主题双模式（`a5ce639ef` + 收尾 `5acdbc6d0`）已提交并评审为可上线：SPA 由 `crates/web/src/html.rs`
  的 `include_bytes!` 编译期内嵌，线上三实例仍跑 `9e70ce71d`（只有深色），不重建 server 二进制
  新主题不会生效。
- 本轮目标：以干净提交 `5acdbc6d0` 重建发布包，换装 18080 / 8091 / 18081，并用真实浏览器确认
  浅色 / 深色切换在线上生效。无代码改动。

## 构建

- 入口提交 `5acdbc6d0`。相对线上 `9e70ce71d` 的差异：`a5ce639ef`、`5acdbc6d0`（SPA 主题：`dist/` +
  SPA 源码 + 测试 + 记录）以及 `afcf0492b`、`f47c7e59e`、`7fddb55c3`（发布工具与记录，不进入二进制）；
  区间内**无任何 `.rs` 改动**，因此本次换装无 schema / 引擎迁移。
- 主工作区有并行会话的未提交改动，`build.sh` 要求 `git status --porcelain` 为空，故以独立 worktree
  构建：`git worktree add --detach .git/rel-5acdbc6d0 5acdbc6d0`；SPA `node_modules` 以符号链接指向
  主工作区（`check-spa-drift.sh` 复制 SPA 到临时目录重建，存在 `node_modules` 即链接、否则 `npm ci`；
  `node_modules/` 在 `crates/web/spa/.gitignore` 中，不影响干净检查）。
- 承载：`systemd-run` 瞬态单元 `oc-rel-5acdbc6d0`（`WorkingDirectory` 为 worktree，显式传入 `HOME` /
  `PATH`，`CARGO_TARGET_DIR=/root/.cache/opencoder-release-target` 复用上一轮的外部依赖缓存，
  `CARGO_BUILD_JOBS=6`、`Nice=10`，日志 append 到 `/tmp/oc-rel-5acdbc6d0.log`）。主机同时跑着并行会话
  的测试（load 16–32 / 16 核），本轮未被中断。
- 首次启动在 `build.sh` 的干净检查处退出（exit 3，`requires a clean git worktree and index`）；随后在
  同一单元环境内复查 `git status --porcelain --untracked-files=normal` 为空，第二次启动通过并完成构建。
  原因未定位（怀疑并行会话同时操作共享 `.git` 造成的瞬时状态），列入遗留。
- `spa dist: no drift`；两次 `cargo build --release --locked` 6m43s / 3m53s。未完全命中缓存：发布
  worktree 路径与上一轮不同（`/tmp/oc-release-<commit>` → `.git/rel-<commit>`），cargo 对路径依赖的
  fingerprint 含源码路径，工作区 crate 全部重编，仅外部依赖复用。
- 元数据：7 个二进制 `--build-info` 一致：`0.1.1 (5acdbc6d0)`、`git_dirty:false`、protocol 10、
  data_format 12/12、`spa_sha256 81cc42980c443c91…`（上一轮 `7c72c271…`）。
- 发布包：`dist/opencoder-platform-5acdbc6d0/`（`bin/` 7 个二进制 + `manifest.json` + `SHA256SUMS`）；
  `sha256sum -c SHA256SUMS` 8 项通过；server 内嵌主题标记：`oc_theme_mode` ×3、`#f6f8fa` ×4、
  `--oc-veil` ×4、`#0969da` ×2、`#0d1117` ×2。
- 产物 SHA256 前 16 位：

| 二进制 | SHA256 前 16 位 | 大小 |
|--------|-----------------|------|
| opencoder-server | `8f5c1865e6fbf8b9` | 47 MB |
| opencoder-agent | `b77a00ebd5aaf84a` | 56 MB |
| opencoder | `87fb8e80b3a170cc` | 39 MB |
| opencoder-cli | `4b172c79c52cac46` | 26 MB |
| agent-session-runner | `c9fd2bee7129f78d` | 30 MB |
| agent-step-runner | `8405cea64e0844f1` | 30 MB |
| dag-runner | `109c45690403ec59` | 1 MB |

## 换装记录（stamp `20261129200616`）

- 换装前检查（`/api/executions`、`/api/nodes`，bearer 来自各实例 token 文件）：18080 执行 4 条均为终态
  （3 interrupted / 1 error），两节点 idle / 在线；8091 执行为空；18081 执行 18 条（11 idle / 7
  interrupted），节点 idle / 在线；三实例均无非终态执行。两套 systemd 单元先 `--dry-run` 核对
  stop → 快照 → 换装 → start → 探测计划，再以同一 `--stamp` 执行。
- 18080（`opencoder-server.service`，`/usr/local/bin/opencoder-server`）：
  `deploy-local.sh deploy --stamp 20261129200616 --binaries opencoder-server --dest-dir /usr/local/bin
  --unit opencoder-server.service --data-dir <数据目录> --probe http://127.0.0.1:18080/api/health
  --token-file <unit 同款 token 文件>`，exit 0。备份
  `/usr/local/bin/opencoder-server.bak.20261129200616`（`9e70ce71d`）、数据快照
  `server-v2.pre-deploy-20261129200616`（460K）、记录 `/usr/local/bin/.opencoder-local-deploy-20261129200616.json`；
  首次探测连接拒绝、重试即 OK（20:06:18 起）。
- 8091（`opencoder-server-acceptance.service`，直接运行 `target/release/` 下二进制）：同 stamp、同参数，
  `--dest-dir /root/opencoder/target/release`；备份
  `/root/opencoder/target/release/opencoder-server.bak.20261129200616`、快照（363K）、记录；首次探测连接拒绝、
  重试即 OK（20:06:27 起）。
- 18081（瞬态单元 `systemd-run` 创建、无持久 unit 文件；二进制路径与 18080 同为 `/usr/local/bin/opencoder-server`，
  已随 18080 换装）：`systemctl stop` → `cp -a` 数据目录为 `.pre-deploy-20261129200616`（owner 保持，
  2.3M，停机后拷贝以保证一致）→ 以原属性 `systemd-run` 重建：User / Group、EnvironmentFile、HOME、
  WorkingDirectory、Restart=on-failure / RestartSec=3s、CollectMode=inactive、同一条 ExecStart（`--token`
  仍为 `${…}` 由单元环境展开）。新旧瞬态 unit 文件逐行比对仅 `Environment=` 行顺序不同。起后探测 OK
  （20:06:53 起）。
- 换装后：三实例 `/api/health` 的 `commit` 均为 `0.1.1 (5acdbc6d0)`；两处安装文件 SHA256 与包内一致
  （`8f5c1865e6fbf8b9`），18081 进程 `/proc/<pid>/exe` 指向新 inode（非 deleted）；两节点与 18081 的节点
  重新上报 idle（protocol 10）；18080 的 4 条、18081 的 18 条执行在换装后仍可见；三单元重启后 journal
  无 error / panic。
- 未换装：`/usr/local/bin/opencoder`（TUI，交互会话运行中）、`opencoder-cli`、两节点的 `opencoder-agent`
  （`43d373697`，protocol 10 与新 server 兼容，重连正常）。

## 线上验证

- 静态资源：18080 / 8091 的 `static/app.css`、`static/app.js` 与提交的 `crates/web/spa/dist/static/`
  逐字节一致（SHA256 前 16 位 `c1df85ba4917c15e` / `524ca3d5e239778d`）；`app.css` 含 `#f6f8fa` ×2、
  `#0d1117` ×1、`--oc-veil` ×4、`#0969da` ×1、`data-theme` ×1，无旧浅色 `#f4f6f8`；`/` 返回的
  `index.html` 含首帧预绘脚本（`oc_theme_mode` ×2、`data-theme` ×2）。
- 真实浏览器（Chrome headless，1280 宽，seed `oc_token` / `oc_base` 后访问 18080）：
  - 清空存储首次访问：`<html data-theme="light">`、`color-scheme: light`、画布 `#f6f8fa`、头部 `#ffffff`、
    文字 `#1f2328`、`--oc-border #d0d7de`、`--oc-veil rgba(31,35,40,.08)`、`--oc-primary #0969da`；
    头部按钮可见，`aria-label="切换到深色主题"`、`aria-pressed="false"`。
  - 点击切换：`data-theme="dark"`、`color-scheme: dark`、画布 `#0d1117`、头部 `#161b22`、文字 `#e6edf3`、
    `--oc-border #30363d`、`--oc-veil rgba(1,4,9,.6)`、`--oc-primary #58a6ff`；`localStorage.oc_theme_mode`
    为 `"dark"`，按钮 `aria-label="切换到浅色主题"`、`aria-pressed="true"`。
  - 刷新：仍为深色（预绘脚本生效）；再点击：回到浅色，刷新后仍为浅色。
  - 全程无页面异常、无 HTTP ≥ 400 响应；截图 `/tmp/uitest/theme/live-18080-{light,dark}-1280.png`。
- 8091 的 `/` 与 `static/app.css` 可达（200）；其页面级浏览器验收未在本轮执行（资源与 18080 同字节）。

## 回滚预案

- 本次无 schema / 引擎迁移（区间内无 `.rs` 改动，快照与运行目录的 `*.engine.json` 相同），因此
  **仅换回 `.bak.20261129200616` 二进制并重启即可回到 `9e70ce71d`**。
- `deploy-local.sh rollback --stamp 20261129200616 --dest-dir /usr/local/bin --unit opencoder-server.service
  --probe http://127.0.0.1:18080/api/health --token-file <同上>` 会额外把数据目录挪为
  `.rollback-aside-20261129200616` 并恢复 `.pre-deploy-20261129200616` 快照——这会丢弃换装后产生的
  执行记录，只在确实需要回到换装时刻的数据状态时使用；8091 同法（`--dest-dir /root/opencoder/target/release
  --unit opencoder-server-acceptance.service`）。
- 18081：停瞬态单元 →（与 18080 共用的二进制路径如需换回 `.bak` 须另行协调）→ 以原属性 `systemd-run`
  重建；数据快照仅在需要时恢复。
- 回到 `43d373697` 及更早版本仍不可行（无 schema 41 快照，见上一轮记录）。

## 遗留

- 主题可选项 TODO 未做：对比度锁扩展到合成面；浅色 `--oc-text-tertiary` 在 layout 面对比度 2.85（可选调至 ≥ 3:1）。
- 未换装 TUI / CLI / 节点 agent（见上）。
- 首次构建启动在干净检查处瞬时失败、原因未定位；复跑即过。建议构建前在同一环境先打印 `git status --porcelain`。
- 发布 worktree 路径不固定导致工作区 crate 全量重编（本轮约 10.5 分钟）；建议固定一个发布 worktree 路径
  以复用 cargo fingerprint。
- 主工作区（含并行会话未提交改动）`headerContract` / `appNavigation` 两例失败与本次发布无关——干净
  worktree 上同一命令 22 文件 / 322 passed（见主题记录）。
- `deploy-local.sh --dry-run` 的摘要仍打印 `probes ok: 1`（为计划数），文案可改为 `probes planned`。
- 8091 页面级浏览器验收未在本轮执行；主题四宽双主题 16/16 的结果基于与线上同字节的 dist（见主题记录）。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 发布包构建 | `build.sh` exit 0；`spa dist: no drift`；`sha256sum -c SHA256SUMS` 8 通过；7 个 `--build-info` 一致且非 dirty | 环境（无自动化测试） |
| 换装 | `deploy-local.sh deploy --dry-run` ×2 计划核对；`deploy` ×2 exit 0（备份 / 快照 / 重启 / 探测各 1 次）；18081 瞬态单元手工重建并比对 unit 文件 | 环境 |
| 线上验证 | 三实例 `/api/health` commit；静态资源与提交 dist 逐字节一致；真实浏览器 18080 默认浅色 → 切换深色 → 刷新保持 → 切回浅色 | 环境（草稿脚本 `/tmp/uitest/theme/live-18080*.js`，不入库） |
| 发布内容（主题双模式） | 见 [spa-theme-mode-switch.md](spa-theme-mode-switch.md) 测试覆盖（干净 worktree 定向回归 22 文件 / 322 passed；`cargo test -p opencoder-web --lib html::` 5 passed） | — |

- 定向回归：本轮未修改代码，未运行测试套件；构建内置漂移检查与包校验如上。
- Clippy：不适用（未修改 Rust 代码）。
- 测试范围：构建、换装与三实例线上验证；未运行全量测试。

## Impact Surface

- 18080 / 8091 / 18081 三套本机实例的运行二进制（`9e70ce71d` → `5acdbc6d0`），无 schema / 引擎变化；
  三个二进制备份、三个数据目录快照、两条部署记录；18081 瞬态单元按原属性重建。
- 仓库：本记录、主题记录 Related Docs 一行、`repo-memory.md` 发布索引一句；无代码变更。
- 单元文件、workdir、token 文件均未变。

## Related Docs

- [SPA 浅色 / 深色主题可切换](spa-theme-mode-switch.md)
- [Fleet 本机发布 9e70ce71d](fleet-local-release-9e70ce71d.md)
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
