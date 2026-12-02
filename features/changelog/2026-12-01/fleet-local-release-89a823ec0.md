Commit: 89a823ec0

# Fleet 本机发布 89a823ec0：SPA 列表页去表格上方文案热修换装 18080 / 8091 / 18081（基于 b5385a8a9 的热修基线）

## 背景

- 第二轮线上 UI 目视修正（上一轮
  [fleet-local-release-b5385a8a9.md](fleet-local-release-b5385a8a9.md) 之后的纯 SPA 热修）：去掉
  Ontology 四页表格上方文案（全部实体 / 实体类型 / 关系类型 / 全部保鲜策略及同页最近运行 /
  待评审候选 / 评审记录，工具条与抽屉小节标题保留）、实体页与数据保鲜页 tabs 对齐图谱页样式
  （`.ontology-tabs`）、删除 Tag 页与 Brain 运行历史说明文案。改动与验证见
  [spa-strip-table-copy-unify-ontology-tabs.md](spa-strip-table-copy-unify-ontology-tabs.md)。
- **发布基线特殊**：修复提交 `d53d3f17f` 在主工作区（main HEAD 之后）无法构建——main 自并行
  会话提交 `4028bce03` 起干净构建必失败（`crates/session/src/runner/mod.rs:22` 写入
  `pub(crate) mod bg;` 但 `bg.rs` 未提交，`error[E0583]`；主工作区仅因该文件处于未跟踪状态碰巧
  能编）。故发布基线 = 已部署 `b5385a8a9` + cherry-pick `d53d3f17f` → 新提交 `89a823ec0`
  （在 worktree `/root/opencoder/.git/rel-d53d3f17f` 制成），分支
  `release-hotfix-spa-copy-strip` 挂靠保活；相对 `b5385a8a9` 的区间为纯 SPA 13 文件（+55/−17），
  无任何 `.rs` / schema / 引擎变化 → **二进制级回滚有效**。SPA dist 在两基线间仅本修复差异
  （app.js `e4f4caae8024770b…` / app.css `6b8c44bc6982d52b…` / index.html `6b144618fdffa7bc…`）。

## 构建

- worktree `/root/opencoder/.git/rel-d53d3f17f`（HEAD=`89a823ec0`，cherry-pick 后 porcelain 为空，
  SPA `node_modules` 符号链接指向主工作区）；承载 `systemd-run` 瞬态单元 `oc-rel-89a823ec0`
  （显式 HOME / PATH，`CARGO_TARGET_DIR=/root/.cache/opencoder-release-target` 复用缓存，
  `CARGO_BUILD_JOBS=6`、`Nice=10`，日志 `/tmp/oc-rel-89a823ec0.log`）。
- 一次通过：exit 0，21:34:56–21:47，墙钟约 12.5 分钟。产物
  `/root/opencoder/.git/rel-d53d3f17f/dist/opencoder-platform-89a823ec0/`，已复制保留到
  `/root/opencoder/dist/opencoder-platform-89a823ec0/`。
- 核验：`sha256sum -c SHA256SUMS` 8/8 通过；`manifest.json` `commit=89a823ec0867…`、
  `spa_sha256=15e16fd1b5780833…`（新值，对应本修复后的 SPA dist）、`protocol_version=10`、
  `brain_schema_version=7`、`data_format=12`——除 `spa_sha256` 外与上一包 `b5385a8a9` 相同（节点
  `opencoder-agent` 不换装的兼容前提）；7 个二进制 `--build-info` 一致（`0.1.1 (89a823ec0)`、
  `git_dirty:false`）；`bin/opencoder-server` SHA256 前 16 位 `9a85e5caeff294f7`。

## 换装记录（stamp `20261201214941`）

- 换装前检查：三实例 `/api/health` 均为 `0.1.1 (b5385a8a9)` / protocol 10；18080 执行 4 条全终态
  （interrupted 3 / error 1，无运行中）；18080 两节点 online / idle（0 run / 0 loop / 0 pending）。
  两套 systemd 单元先 `--dry-run` ×2 核对 stop → 快照 → 换装 → start → 探测计划，再以同一
  `--stamp` 执行。
- 18080（`opencoder-server.service`，`/usr/local/bin/opencoder-server`）：
  `deploy-local.sh deploy --stamp 20261201214941 --binaries opencoder-server --dest-dir /usr/local/bin
  --unit opencoder-server.service --data-dir <18080 数据目录>
  --probe http://127.0.0.1:18080/api/health --token-file <18080 token 文件>`，exit 0。
  备份 `/usr/local/bin/opencoder-server.bak.20261201214941`（`b5385a8a9`）、数据快照
  `server-v2.pre-deploy-20261201214941`（452K）、记录 `/usr/local/bin/.opencoder-local-deploy-20261201214941.json`；
  首次探测连接拒绝、重试即 OK（21:50:00 起，journal）。
- 8091（`opencoder-server-acceptance.service`，直接运行 `target/release/` 下二进制）：同 stamp、
  `--dest-dir /root/opencoder/target/release --data-dir <8091 数据目录>
  --probe http://127.0.0.1:8091/api/health --token-file <8091 token 文件>`，exit 0。
  备份 `opencoder-server.bak.20261201214941`（`b5385a8a9`）、快照（351K）、记录
  `/root/opencoder/target/release/.opencoder-local-deploy-20261201214941.json`；首次探测连接拒绝、
  重试即 OK（21:50:06 起）。
- 18081（瞬态单元，二进制路径与 18080 同为 `/usr/local/bin/opencoder-server`，已随 18080 换装）：
  `systemctl stop` → `cp -a` 数据目录为 `<数据目录>.pre-deploy-20261201214941`（430K，owner 保持，
  停机后拷贝保证一致）→ 以原属性 `systemd-run` 重建：User/Group、
  `EnvironmentFile`、`HOME`、`WorkingDirectory`（均取自停机前 `systemctl show` 捕获）、
  `Restart=on-failure` / `RestartSec=3s`、`CollectMode=inactive`、同一条 ExecStart（`--token` 仍为
  `${OPENCODER_SERVER_TOKEN}` 由单元环境展开）。21:50:18 起 active（pid 819226，
  `/proc/<pid>/exe` → `/usr/local/bin/opencoder-server` 新 inode），带 token 探测 OK。
- 换装后核验：三实例 `/api/health` 的 `commit` 均为 `0.1.1 (89a823ec0)` / protocol 10；两处安装
  文件 SHA256 与包内一致（`9a85e5caeff294f7`）；18080 的 4 条执行换装后仍可见；两节点 online /
  idle（protocol 10）；三单元 journal 自 21:49 起 grep `error|panic` 命中 0。
- 未换装：`/usr/local/bin/opencoder`（TUI）、`opencoder-cli`、两节点的 `opencoder-agent`
  （protocol 10 与新 server 兼容，重连正常）、`dag-runner` 等其余包内二进制。

## 线上验证

- 15 分钟线上观察（规则 05）：21:53:28–22:09:05 共 **18 轮**三实例 `/api/health` 探测全绿
  （`ok:true` 且 commit 均为 `0.1.1 (89a823ec0)`）；期间 5 / 10 / 15 分钟节点复核两节点均
  online / idle；三单元 `NRestarts=0`、`ActiveEnterTimestamp` 无变化（21:50:00 / 21:50:06 /
  21:50:18）；journal `error|panic` 全程 0。
- 静态资源：18080 / 8091 的 `static/app.js`（`e4f4caae8024770b…`）、`static/app.css`
  （`6b8c44bc6982d52b…`）、`index.html`（`6b144618fdffa7bc…`）与提交内 `crates/web/spa/dist`
  逐字节一致；18081 `--web false` 静态页 404 属预期。
- 真实浏览器取证（playwright-core，1280×900，GET 只读；草稿脚本
  `/tmp/uitest/theme-rollback/copystrip-shot.js`，不入库）：Ontology 实体 / 实体类型 / 关系类型 /
  数据保鲜 + Tag + 大脑调度共 6 页截图（`/tmp/uitest/theme-rollback/live2-18080-1280-*.png`）与
  文本断言——被移除文案在页面不再出现（「全部实体」仅剩类型筛选 placeholder「全部实体类型」，
  属保留工具条；「全局 Tag 在所有项目…」「按创建时间倒序」均消失），实体页与数据保鲜页
  `.ontology-tabs` 节点存在（tabs 样式对齐图谱页），6 页 console / page error 与 4xx/5xx 均为 0。

## 回滚预案

- 二进制级回滚有效（`b5385a8a9` → `89a823ec0` 无 schema / 引擎变化）：把
  `/usr/local/bin/opencoder-server.bak.20261201214941` 与
  `/root/opencoder/target/release/opencoder-server.bak.20261201214941` 复制回安装路径并重启两单元；
  18081 停瞬态单元 → 同法换回 → 以原属性 `systemd-run` 重建。
- `deploy-local.sh rollback --stamp 20261201214941 …`（两单元同上参数）会额外把数据目录挪为
  `.rollback-aside-20261201214941` 并恢复 `.pre-deploy-20261201214941` 快照——**会丢弃换装后的
  执行记录**，仅在确需回到换装时刻数据状态时使用；18081 数据快照仅在需要时恢复。

## 收尾（记录提交后）

- 18081 token 收敛（本轮遗留可选项落地）：`ExecStart` 的 `--token ${OPENCODER_SERVER_TOKEN}` 改为
  `--token-file <18081 token 文件>`（600 属主，由同目录既有单元环境文件生成，内容不落记录），进程参数不再暴露 token 明文，与 18080 / 8091 的
  `--token-file` 形态一致；其余单元属性不变，`EnvironmentFile` 属性刻意保留（如需回退 `--token`
  形态可直接重建）。重建后 active、带 token 探测 `0.1.1 (89a823ec0)` / protocol 10、挂靠节点自动重连并 idle、journal 0 error/panic。回滚预案中 18081 的「按原属性重建」自此指
  token-file 形态。token 轮换需同步单元环境文件与 token 文件两处（或确认无回退需求后移除
  `EnvironmentFile` 属性）。

## 遗留

- **main 自 `4028bce03` 干净构建必失败**（并行会话提交引用未入库的 `bg.rs`）——修复归属该并行
  会话；本热修提交 `89a823ec0` 不在 main 历史，靠分支 `release-hotfix-spa-copy-strip` 保活，待
  main 可构建后由该会话把 `d53d3f17f` 内容并入其自身历史即可消解。
- 主工作区仍有并行会话的活跃未提交改动（tui / session / scripts 及未跟踪 `bg.rs` 等）——本轮
  发布基线以 worktree 干净状态保证；并行改动不在本次发布内容中。
- 发布 worktree `/root/opencoder/.git/rel-d53d3f17f` 已移除（分支 `release-hotfix-spa-copy-strip` 保活）。
- 未换装 TUI / CLI / 节点 agent（见上）。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 修复提交内容 | 定向 Vitest 4 files 20 passed、`typecheck:ontology`、spa dist 无漂移、四宽响应式门禁 4/4 PASS（1920/1280/768/390，17/17 页无溢出）——修复提交时已跑，本轮未重复 | `/tmp/uitest/theme-rollback/responsive2-*/receipt.json`；详见 [spa-strip-table-copy-unify-ontology-tabs.md](spa-strip-table-copy-unify-ontology-tabs.md) |
| 发布包构建 | `build.sh` exit 0；`sha256sum -c SHA256SUMS` 8 通过；7 个 `--build-info` 一致且非 dirty | 环境（无自动化测试） |
| 换装 | `deploy-local.sh deploy --dry-run` ×2 ×2 计划核对；`deploy` ×2 exit 0（备份 / 快照 / 重启 / 探测各 1 次）；18081 瞬态单元按原属性重建 | 环境 |
| 线上验证 | 三实例 `/api/health` commit；静态资源与提交 dist 逐字节一致；6 页截图 + 文案断言 + `.ontology-tabs` 存在性；18 轮探测 + journal 无 error/panic + 无重启 | 环境（草稿脚本 `/tmp/uitest/theme-rollback/copystrip-shot.js`，不入库） |

- Clippy：不适用（发布未修改 `.rs` 代码）。
- 测试范围：构建校验、换装与三实例线上验证 + 6 页取证 + 18 轮观察；修复本体的定向测试见修复
  记录，本轮未重复运行；未运行全量测试。

## Impact Surface

- 18080 / 8091 / 18081 三套本机实例的运行二进制（`b5385a8a9` → `89a823ec0`），无 schema / 引擎
  变化；两个二进制备份（18081 与 18080 共用 `/usr/local/bin` 路径）、三个数据目录快照、两条部署
  记录；18081 瞬态单元按原属性重建。
- 仓库：分支 `release-hotfix-spa-copy-strip`（挂靠 `89a823ec0` = `b5385a8a9` + SPA 修复，无新
  代码）、本记录、`repo-memory.md` 发布索引一行；无代码变更。
- 单元文件、workdir、token 文件均未变；节点与 TUI / CLI 未动。

## Related Docs

- [SPA 列表页去表格上方文案 + Ontology tabs 对齐图谱样式](spa-strip-table-copy-unify-ontology-tabs.md)
- [Fleet 本机发布 b5385a8a9](fleet-local-release-b5385a8a9.md)
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
