Commit: b5385a8a9

# Fleet 本机发布 b5385a8a9：主题回滚提交重建换装 18080 / 8091 / 18081，线上恢复原版浅色外观

## 背景

- 服务端 Web 控制台主题改动已整体回滚（见
  [server-web-theme-rollback.md](server-web-theme-rollback.md)）：线上三实例此前跑 `5acdbc6d0`（含浅色 /
  深色双主题），需以回滚提交重建发布包换装，使线上恢复原版单套浅色 antd 主题 + 原始 `app.css`。
- 发布基线 = HEAD `b5385a8a9`（而非只含回滚的热修包）：相对线上 `5acdbc6d0` 的区间为
  `5acdbc6d0..b5385a8a9` 共 13 个提交（93 个 `.rs`：转录 TUI 对齐 e2e 与 store 快照折叠修复
  `764414252`、审计清单落地 `615534996`、转录渲染对齐 `26130483e`、README 对齐 `452b278c5`、
  dag-runtime runc 兼容 `b4af2a1fa`、TUI 启动硬上界 `2a3b3d991`、Ontology 渐进加载 `905d66b64`、
  DAG E2E 错误消息 `c15e2c706`、brain 验收跟随改版 `e8fec25fb`、brain-e2e 失败摘要 `6cf66f4c2`、
  全量回归收口 `d74b6ff4a`、上一轮发布记录 `1af5b47f5`、主题回滚 `b5385a8a9`），保留这些已提交能力。
- 区间内 `SCHEMA_VERSION` 仍为 42（`part_1.rs`），`migrations.rs` 仅注释文案变化，无迁移逻辑变化；
  三个数据目录换装前后 `*.engine.json` 均为 `{"engine":"turso","format":1}`——**允许仅换回二进制的
  回滚路径**。

## 构建

- 主工作区存在并行会话的活跃未提交改动（doom-loop / TUI 等一批 `.rs` 与文档，含 `repo-memory.md`），
  `build.sh` 要求 `git status --porcelain` 为空，故以独立 worktree 构建：
  `git worktree add --detach /root/opencoder/.git/rel-b5385a8a9 b5385a8a9`；SPA `node_modules` 以符号
  链接指向主工作区（gitignored，不污染干净检查）。worktree 状态干净。
- 承载：`systemd-run` 瞬态单元 `oc-rel-b5385a8a9`（`WorkingDirectory` 为 worktree，显式传入 `HOME` /
  `PATH`，`CARGO_TARGET_DIR=/root/.cache/opencoder-release-target` 复用外部依赖缓存，
  `CARGO_BUILD_JOBS=6`、`Nice=10`，日志 append `/tmp/oc-rel-b5385a8a9.log`）。主机同时有并行会话活动，
  本轮未受影响。
- 一次通过：exit 0，20:45:45–20:57:08，墙钟约 11 分 23 秒（上轮「首次 exit 3 复跑」现象未复现）。
  产物 `/root/opencoder/.git/rel-b5385a8a9/dist/opencoder-platform-b5385a8a9/`，构建后已复制保留到
  `/root/opencoder/dist/opencoder-platform-b5385a8a9/`。
- 核验：`sha256sum -c SHA256SUMS` 8/8 通过；`manifest.json` `commit=b5385a8a9c19bd09…`、
  `spa_sha256=6fa36b53c0c3323…`（与主工作区 `crates/web/spa/dist` 逐文件摘要一致）、
  `protocol_version=10`、`brain_schema_version=7`、`data_format=12`——与上一包 `5acdbc6d0` 完全相同
  （节点 `opencoder-agent` 不换装的兼容前提）；7 个二进制 `--build-info` 一致
  （`0.1.1 (b5385a8a9)`、`git_dirty:false`）；`bin/opencoder-server` SHA256 前 16 位
  `a1b4c3e1eb3eb8b3`。

## 换装记录（stamp `20261201205811`）

- 换装前检查：三实例 `/api/health` 均为 `0.1.1 (5acdbc6d0)` / protocol 10；18080 执行 4 条、8091
  0 条、18081 33 条，全部终态（无运行中执行）；18080 两节点 idle / 在线。两套 systemd 单元先
  `--dry-run` 核对 stop → 快照 → 换装 → start → 探测计划，再以同一 `--stamp` 执行。
- 18080（`opencoder-server.service`，`/usr/local/bin/opencoder-server`）：
  `deploy-local.sh deploy --stamp 20261201205811 --binaries opencoder-server --dest-dir /usr/local/bin
  --unit opencoder-server.service --data-dir /root/.local/share/opencoder/41f4b558559c2238/server-v2
  --probe http://127.0.0.1:18080/api/health --token-file /root/.opencoder/fleet-18080.token`，exit 0。
  备份 `/usr/local/bin/opencoder-server.bak.20261201205811`（`5acdbc6d0`）、数据快照
  `server-v2.pre-deploy-20261201205811`（448K）、记录 `/usr/local/bin/.opencoder-local-deploy-20261201205811.json`；
  首次探测连接拒绝、重试即 OK（20:58:18 起，journal）。
- 8091（`opencoder-server-acceptance.service`，直接运行 `target/release/` 下二进制）：同 stamp、同参数，
  `--dest-dir /root/opencoder/target/release --data-dir /root/.local/share/opencoder/6f0f04fa0d80be99/server-v2
  --probe http://127.0.0.1:8091/api/health --token-file /root/.opencoder/server-acceptance/server.token`，
  exit 0。备份 `opencoder-server.bak.20261201205811`（`5acdbc6d0`）、快照（355K）、记录
  `/root/opencoder/target/release/.opencoder-local-deploy-20261201205811.json`；首次探测连接拒绝、
  重试即 OK（20:58:23 起）。
- 18081（瞬态单元 `oc-cg-server.service`，二进制路径与 18080 同为 `/usr/local/bin/opencoder-server`，
  已随 18080 换装）：`systemctl stop` → `cp -a` 数据目录为
  `/data2/cg-llm/.local/share/opencoder-cg-server.pre-deploy-20261201205811`（430K，owner `oc-cg` 保持，
  停机后拷贝以保证一致）→ 以原属性 `systemd-run` 重建：User/Group=`oc-cg`、
  `EnvironmentFile=/data2/cg-llm/token.env`、`HOME=/data2/cg-llm`、`WorkingDirectory=/data2/cg-llm`、
  `Restart=on-failure` / `RestartSec=3s`、`CollectMode=inactive`、同一条 ExecStart（`--token` 仍为
  `${OPENCODER_SERVER_TOKEN}` 由单元环境展开）。20:58:38 起监听，探测 OK。挂靠它的节点 `cg-llm`
  断连后自动重连并上报 idle（protocol 10）。
- 换装后：三实例 `/api/health` 的 `commit` 均为 `0.1.1 (b5385a8a9)`；两处安装文件 SHA256 与包内一致
  （`a1b4c3e1eb3eb8b3`），18081 进程 `/proc/555973/exe` 指向新 inode；18080 的 4 条执行换装后仍可见；
  两节点与 cg-llm 重新上报 idle；三单元 journal 无 error / panic。
- 未换装：`/usr/local/bin/opencoder`（TUI）、`opencoder-cli`、两节点的 `opencoder-agent`（protocol 10
  与新 server 兼容，重连正常）、`dag-runner` 等其余包内二进制（未安装为常驻服务）。

## 线上验证

- 15 分钟线上观察（规则 05）：21:00:09–21:13:52 共 15 轮三实例 `/api/health` 探测 **15/15 OK**
  （`ok:true` 且 commit 含 `b5385a8a9`）；三单元 journal 自 20:58 起 grep `error|panic|FATAL` 命中 0；
  三单元 `systemctl is-active` 均 active。
- 静态资源：18080 / 8091 的 `static/app.css`（`3dbdc172e9824041…`）、`static/app.js`
  （`4d419e7e27d99482…`）与提交 `dist/` 逐字节一致；`/` 的 `index.html`（`6b144618fdffa7bc…`）与提交
  dist 一致；`app.css` 首部为 `:root{--oc-primary: #1677ff…`，`/` 与 `app.css` 不含 `data-theme` /
  `--oc-veil` / `oc_theme_mode`，无内联首帧预绘脚本。18081 以 `--web false` 启动，本就不提供静态页
  （`/` 与 `static/app.css` 返回 404 为预期行为），其健康与 API 正常。
- 真实浏览器（1280×900，GET-only，token 仅内存）：18080 的会话转录页（chat，气泡转录渲染）、执行
  详情 Drawer（hash 深链）、Brain 调度页、Ontology 图谱页（29 个图节点）、Tag 页截图共 5 张
  （`/tmp/uitest/theme-rollback/live-18080-1280-*.png`）；全部 0 console error、0 pageerror、
  0 个 HTTP ≥ 400；header `#ffffff` / body `#f4f6f8`，无暗色残留。终验以实例目视为准。
- 说明：线上数据面当前无 Compaction 块 / step 阶梯样本（执行均终态且无 tool_use 消息），对应渲染
  选择器断言计数为 0 属数据缺失而非渲染缺陷——该渲染逻辑已在 fixture 四宽门禁与离线 Vitest 中覆盖。

## 回滚预案

- 无 schema / 引擎变化（区间内 `SCHEMA_VERSION` 42 不变、`*.engine.json` 前后一致），因此
  **仅换回二进制即可回到 `5acdbc6d0`**：把 `/usr/local/bin/opencoder-server.bak.20261201205811` 与
  `/root/opencoder/target/release/opencoder-server.bak.20261201205811` 复制回安装路径并重启两单元；
  18081 停瞬态单元 → 同法换回 → 以原属性 `systemd-run` 重建。
- `deploy-local.sh rollback --stamp 20261201205811 …`（两单元同上参数）会额外把数据目录挪为
  `.rollback-aside-20261201205811` 并恢复 `.pre-deploy-20261201205811` 快照——**会丢弃换装后的执行
  记录**，仅在确需回到换装时刻数据状态时使用；18081 数据快照仅在需要时恢复。

## 遗留

- 主工作区在提交 `b5385a8a9` 后仍有并行会话的活跃未提交改动（doom-loop / TUI clear 等及其
  changelog、`repo-memory.md`）——「提交后 porcelain 为空」在本机多会话并行的常态下不可达，本轮
  发布基线以 worktree 内干净状态保证；并行改动不在本次发布内容中。
- 未换装 TUI / CLI / 节点 agent（见上）。
- 首次探测连接拒绝（两持久单元重启窗口）由 `deploy-local.sh` 重试覆盖，属预期。
- 上一轮遗留的「固定发布 worktree 路径以复用 cargo fingerprint」未做（本轮仍约 11 分钟）。
- 会话转录页的 Compaction / step 阶梯线上样本缺失（见「线上验证」说明）；如需线上目视该能力，
  待有含工具调用的会话后再验。

## 测试覆盖

| 功能 | 测试名 / 命令 | 文件 |
|------|---------------|------|
| 主题回滚提交内容 | 四宽响应式门禁 4/4 PASS（1920 / 1280 / 768 / 390，exit 0、17/17 页、无溢出） | `/tmp/uitest/theme-rollback/responsive-*/receipt.json`（`scripts/acceptance/spa_responsive.js`） |
| 发布包构建 | `build.sh` exit 0；`spa dist: no drift`；`sha256sum -c SHA256SUMS` 8 通过；7 个 `--build-info` 一致且非 dirty | 环境（无自动化测试） |
| 换装 | `deploy-local.sh deploy --dry-run` ×2 计划核对；`deploy` ×2 exit 0（备份 / 快照 / 重启 / 探测各 1 次）；18081 瞬态单元按原属性重建 | 环境 |
| 线上验证 | 三实例 `/api/health` commit；静态资源与提交 dist 逐字节一致；15/15 探测 + journal 无 error/panic；真实浏览器 5 页截图无异常 | 环境（草稿脚本 `/tmp/uitest/theme-rollback/live-shot.js`，不入库） |

- 发布内容（回滚本体）的定向 Vitest / tsc / cargo html:: 结果见
  [server-web-theme-rollback.md](server-web-theme-rollback.md) 测试覆盖，本轮未重复运行。
- Clippy：不适用（发布未修改代码）。
- 测试范围：四宽门禁、构建校验、换装与三实例线上验证；未运行全量测试。

## Impact Surface

- 18080 / 8091 / 18081 三套本机实例的运行二进制（`5acdbc6d0` → `b5385a8a9`），无 schema / 引擎变化；
  两个二进制备份（18081 与 18080 共用 `/usr/local/bin` 路径）、三个数据目录快照、两条部署记录；
  18081 瞬态单元按原属性重建。
- 仓库：`b5385a8a9`（主题回滚，50 文件）、本记录、`server-web-theme-rollback.md` 验证段补记与本机
  发布指针、`repo-memory.md` 发布索引一行；无代码变更。
- 单元文件、workdir、token 文件均未变；节点与 TUI / CLI 未动。

## Related Docs

- [服务端 Web 控制台回滚主题改动](server-web-theme-rollback.md)
- [Fleet 本机发布 5acdbc6d0](../2026-11-29/fleet-local-release-5acdbc6d0.md)
- [rules/02-regression-gate.md](../../../rules/02-regression-gate.md)
