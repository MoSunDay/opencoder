# node04 (:8091) 可复现构建发布、移动端实机验收与回滚确认（06-4）

## 发布包与部署信息
- **发布提交**：`91871bfbe14bff49ec9d872017989f9f37792a5f`（`git_dirty: false`，`version: 0.1.1 (91871bfbe)`）
- **发布包路径**：`/root/opencoder/dist/opencoder-platform-91871bfbe`（经 `scripts/platform/release/build.sh` 生成，含 `manifest.json` 与 `SHA256SUMS` 校验通过）
- **SPA 摘要 (`spa_sha256`)**：`ff57ae7c12e983d20f75c685b7a8b04eebfe4b4afad88a4e56ae11c33ffce49e`（`scripts/check-spa-drift.sh` 零漂移通过）
- **部署 Stamp**：`20261212235610`（记录文件 `/usr/local/bin/.opencoder-local-deploy-20261212235610.json`）
- **换装二进制**：`/usr/local/bin/{opencoder,opencoder-cli,opencoder-agent,opencoder-server}`（旧版本均已备份至 `*.bak.20261212235610`）
- **重启服务**：`opencoder-server.service`、`opencoder-agent@node02.service`、`opencoder-agent@node04.service`（全部 `active`）
- **部署前数据快照**：`/root/.local/share/opencoder/6f0f04fa0d80be99/server-v2.pre-deploy-20261212235610`

## 线上探活与实机模拟验收（`http://192.168.31.159:8091`）
- **HTTP 探活与安全校验**：
  - `GET /`：200 OK，含 `viewport-fit=cover` 与 `manifest.webmanifest` 链接。
  - `GET /static/manifest.webmanifest`：200 OK，`Content-Type: application/manifest+json`，`display: standalone`，`start_url: /?page=chat&new=1`。
  - `GET /api/auth/status`：200 OK `{"enabled":false}`；`GET /api/nodes`：`node02` 与 `node04` 双节点均 `online / idle`。
  - `GET /api/workspace/files?node_id=<node04>`、`GET /api/config/envs?node_id=<node04>`：200 OK（Control→Worker 中继正常）。
  - `GET /api/workspace/file?node_id=<node04>&path=../etc/passwd`：**400 `{"error":"invalid workspace file path"}`**（路径越界严格拦截）。
- **生产实时移动端浏览器验收（Chromium iPhone Safari 触屏模拟，证据目录 `/tmp/opencoder-prod-verify-91871bfbe/`）**：
  - 全 6 组视口零横向溢出：`375×667`（顶栏 50px）、`390×844`（顶栏 50px）、`412×915`（顶栏 50px）、`390×460` 软键盘（顶栏 50px）、`844×390` 横屏、`1280×800` 桌面零回归。
  - 交互全通（零浏览器错误、零 API 4xx/5xx）：左侧抽屉含「切换页面」与节点切换 `node04`、快捷设置 Bottom Sheet、移动端 Enter 换行不误发、`/config` 与 `/env` 抽屉、`/skill` 与 `/mcp` 扩展抽屉、「沉淀为项目 TODO」Sheet，以及 4.1 MiB 大图客户端自动压缩至 287 KiB + 全屏 Lightbox 预览。
  - 完整端到端提需求闭环（含队列/提问/子代理/断网重连）同步由 06-1 真实 Chromium + 脚本化 LLM 全链路套件（`mobile.js`，10/10 场景 PASS）覆盖；欢迎用户在物理手机打开 `http://192.168.31.159:8091/`（或添加到主屏幕 PWA 模式）直接体验。

## 回滚演练与一键回滚点确认
- **自动化回滚演练测试**：`pytest -q scripts/platform/release/test_rollback_drill.py scripts/platform/release/test_deploy_local.py` → **21 passed in 5.64s**。
- **本次发布回滚 Dry-Run**：`scripts/platform/release/deploy-local.sh rollback --stamp 20261212235610 --dest-dir /usr/local/bin --dry-run` → 成功解析全部 3 个 systemd unit、4 份 `.bak.20261212235610` 二进制与 `server-v2.pre-deploy-20261212235610` 数据快照。
- **一键回滚命令**：
  ```sh
  /root/opencoder/scripts/platform/release/deploy-local.sh rollback \
    --stamp 20261212235610 \
    --dest-dir /usr/local/bin \
    --unit opencoder-server.service \
    --unit opencoder-agent@node02.service \
    --unit opencoder-agent@node04.service \
    --probe http://127.0.0.1:8091/ \
    --probe http://127.0.0.1:8091/static/manifest.webmanifest \
    --probe http://127.0.0.1:8091/api/auth/status \
    --probe http://127.0.0.1:8091/api/nodes
  ```
