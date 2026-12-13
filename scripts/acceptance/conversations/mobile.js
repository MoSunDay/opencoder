// conversations/mobile.js — 多机型移动端真机模拟全链路验收套件（真实 opencoder-server +
// opencoder-agent + 脚本化回环 LLM，无 class）：
//   1. 多视口矩阵（375×667 SE / 390×844 / 412×915 / 390×460 软键盘）：顶栏 ≤52px、
//      0 横向溢出、触屏热区 ≥40–44px、平台头自动隐藏；
//   2. 唯一在线节点自动绑定 + 左侧抽屉（切换页面/会话列表）+ Enter 换行不误发 +
//      刷新草稿恢复 + 点发送闭环 + 新建对话与抽屉重开；
//   3. 触屏快捷动作条与 Bottom Sheet（/config、$mobile-demo、@plan↔@act、ModelModal 搜索切换）；
//   4. >4 MiB 大图客户端自适应压缩上传 + 转录回放 + 全屏 Lightbox 预览；
//   5. 队列新增/重排/删除/立即吸收、QuestionModal 底部 Sheet、SubagentViewModal 全屏 Steering；
//   6. 断网/切后台远端完工后切回前台自动补齐快照与收敛状态；
//   7. 844×390 横屏与 768+/1280×800 桌面端零回归 + 767px 无缝切回。
// Usage: PLATFORM_BIN_DIR=<dir with opencoder-server + opencoder-agent> \
//   [CHROME_PATH=<chrome>] node scripts/acceptance/conversations/mobile.js [--output NEW_DIR]
const { spawn, execFileSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const { chromium } = require('../../../crates/web/spa/node_modules/playwright-core');
const ui = require('./support');
const { createScriptedLlm } = require('./llmScript');
const { VIEWPORTS, runViewportMatrix, runDesktopAndLandscapeRegression } = require('./mobile/viewportMatrix');
const {
  verifyDrawerAndAutoNode,
  verifyDraftEnterNewlineAndSend,
  verifyQuickBarSheetsAndModel,
  verifyLargeImageUploadAndLightbox,
} = require('./mobile/composerFlows');
const {
  verifyQueueLifecycle,
  verifyQuestionBottomSheet,
  verifySubagentFullscreenSteer,
  verifyOfflineAndBackgroundResume,
} = require('./mobile/interactiveFlows');

const args = process.argv.slice(2);
const option = (name) => { const at = args.indexOf(name); return at >= 0 ? args[at + 1] : undefined; };
const bin = path.resolve(process.env.PLATFORM_BIN_DIR || path.join(__dirname, '../../../target/debug'));
const root = option('--output') ? path.resolve(option('--output')) : fs.mkdtempSync(path.join(os.tmpdir(), 'opencoder-mobile-'));
if (option('--output')) fs.mkdirSync(root, { mode: 0o700 });
const gatesDir = `${root}-gates`;
fs.mkdirSync(gatesDir, { mode: 0o755 });
fs.chmodSync(gatesDir, 0o755);
for (const name of ['opencoder-server', 'opencoder-agent']) {
  assert(fs.existsSync(path.join(bin, name)), `missing binary ${name} in ${bin}`);
}

const token = crypto.randomBytes(24).toString('hex');
const children = [];
const errors = [];
const report = { started: new Date().toISOString(), bin, root, scenarios: {} };
const save = () => fs.writeFileSync(path.join(root, 'result.json'), JSON.stringify(report, null, 2), { mode: 0o600 });
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
let base; let browser; let page; let llm; let timedOut = false; let allowOffline = false;

async function until(check, label, timeout = 30000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (timedOut) throw new Error('acceptance exceeded its time budget');
    if (await check()) return;
    await pause(100);
  }
  throw new Error(`timeout: ${label}`);
}

function start(name, argv, workdir) {
  const log = fs.openSync(path.join(root, `${name}-${children.length}.log`), 'w');
  const child = spawn(path.join(bin, name), argv, {
    cwd: workdir,
    stdio: ['ignore', log, log],
    env: {
      ...process.env,
      HOME: root,
      XDG_CONFIG_HOME: path.join(root, 'config'),
      XDG_DATA_HOME: path.join(root, 'data'),
    },
  });
  fs.closeSync(log);
  child.on('error', (error) => errors.push(`${name}: ${error.message}`));
  child.logPath = path.join(root, `${name}-${children.length}.log`);
  children.push(child);
  return child;
}

async function stop(child) {
  if (child.exitCode !== null || child.signalCode) return;
  child.kill('SIGTERM');
  const end = Date.now() + 30000;
  while (child.exitCode === null && child.signalCode === null && Date.now() < end) await pause(100);
  if (child.exitCode === null && !child.signalCode) child.kill('SIGKILL');
}

function spaDigest() {
  const dist = path.join(__dirname, '../../../crates/web/spa/dist');
  const digest = crypto.createHash('sha256');
  const visit = (dir) => fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? visit(path.join(dir, e.name)) : e.isFile() ? [path.join(dir, e.name)] : []));
  for (const file of visit(dist).sort()) digest.update(fs.readFileSync(file));
  return digest.digest('hex');
}

function verifyBuild() {
  const build = JSON.parse(execFileSync(path.join(bin, 'opencoder-server'), ['--build-info'], { encoding: 'utf8' }));
  const agent = JSON.parse(execFileSync(path.join(bin, 'opencoder-agent'), ['--build-info'], { encoding: 'utf8' }));
  assert.equal(build.git_commit, agent.git_commit, 'server and agent builds differ');
  assert.notEqual(build.spa_sha256, 'unknown', 'binary built without OPENCODER_SPA_SHA256 — build like scripts/platform/release/build.sh');
  assert.equal(build.spa_sha256, spaDigest(), 'Server build does not match the current SPA dist');
  report.build = build;
}

async function evidence(name) {
  await page.screenshot({ path: path.join(root, `${name}.png`) });
  fs.writeFileSync(path.join(root, `${name}.txt`), await page.locator('body').innerText());
}

async function main() {
  verifyBuild();
  llm = createScriptedLlm({ gatesDir });
  const llmBase = await llm.listen();
  const key = () => crypto.randomBytes(12).toString('hex');

  // Seed a fixture global skill so mobile $ skill picker has a deterministic target.
  const skillDir = path.join(root, '.opencoder', 'skills', 'mobile-demo');
  fs.mkdirSync(skillDir, { recursive: true });
  fs.writeFileSync(path.join(skillDir, 'SKILL.md'), '---\nname: mobile-demo\ndescription: Mobile E2E fixture skill\n---\nAlways reply concisely.\n');

  const dirs = ['server', 'node-a'].map((name) => {
    const dir = path.join(root, name);
    fs.mkdirSync(dir);
    fs.writeFileSync(path.join(dir, 'opencoder.json'), JSON.stringify({
      providers: {
        fixture: { base_url: llmBase, api_key: key() },
        alt: { base_url: llmBase, api_key: key(), model: 'alt-model' },
      },
      model: 'fixture/model',
      cache_salt: false,
    }), { mode: 0o600 });
    fs.writeFileSync(path.join(dir, 'README.md'), '# mobile e2e workspace\n');
    return dir;
  });

  const server = start('opencoder-server', ['--workdir', dirs[0], '--port', '0', '--token', token], dirs[0]);
  await until(() => {
    if (server.exitCode !== null) throw new Error(`server exited: ${fs.readFileSync(server.logPath, 'utf8')}`);
    const match = fs.readFileSync(server.logPath, 'utf8').match(/listening on (http:\/\/127\.0\.0\.1:\d+)/);
    if (match) { base = match[1]; return true; }
    return false;
  }, 'server listening');

  start('opencoder-agent', ['--remote', base, '--token', token, '--name', 'node-a', '--workdir', dirs[1], '--data-dir', path.join(dirs[1], 'state')], dirs[1]);

  browser = await chromium.launch({
    executablePath: process.env.CHROME_PATH || chromium.executablePath(),
    args: ['--no-sandbox', '--disable-dev-shm-usage'],
  });
  page = await browser.newPage({
    viewport: { width: VIEWPORTS.iphone14.width, height: VIEWPORTS.iphone14.height },
    isMobile: true,
    hasTouch: true,
    deviceScaleFactor: 2,
  });
  page.setDefaultTimeout(45000);
  page.setDefaultNavigationTimeout(20000);
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => { if (message.type() === 'error') console.error('browser:', message.text()); });
  page.on('response', async (response) => {
    if (allowOffline || !response.url().includes('/api/') || response.status() < 400) return;
    errors.push(`${response.status()} ${response.url()} ${await response.text()}`);
  });
  await page.addInitScript((value) => localStorage.setItem('oc_token', value), token);

  await page.goto(`${base}/agent#chat`, { waitUntil: 'networkidle' });
  await ui.ready(page, 'node-a');

  report.scenarios.drawerAutoNode = await verifyDrawerAndAutoNode(page, evidence);
  report.scenarios.viewports = await runViewportMatrix(page, evidence);
  const sent = await verifyDraftEnterNewlineAndSend(page, base, evidence);
  report.scenarios.sendDraftReopen = sent;
  report.scenarios.quickSheetsAndModel = await verifyQuickBarSheetsAndModel(page, evidence);
  report.scenarios.largeImageUpload = await verifyLargeImageUploadAndLightbox(page, root, sent.sessionId, evidence);
  report.scenarios.queueLifecycle = await verifyQueueLifecycle(page, llm, evidence);
  report.scenarios.questionSheet = await verifyQuestionBottomSheet(page, evidence);
  report.scenarios.subagentSteer = await verifySubagentFullscreenSteer(page, llm, evidence);
  report.scenarios.offlineResume = await verifyOfflineAndBackgroundResume(page, llm, { base, token, setAllowOffline: (v) => { allowOffline = v; } }, evidence);
  report.scenarios.desktopAndLandscape = await runDesktopAndLandscapeRegression(page, evidence);

  assert.deepEqual(errors, [], 'browser errors / failed API responses');
  report.llmRequests = llm.requests;
  report.result = 'PASS';
  console.log(JSON.stringify({ result: 'PASS', scenarios: Object.keys(report.scenarios), artifacts: root }));
}

const deadline = setTimeout(() => {
  timedOut = true; process.exitCode = 1;
  console.error(`acceptance exceeded 300s: ${root}`);
  for (const child of children) child.kill('SIGTERM');
  if (browser) browser.close().catch(console.error);
}, 300000);

main().catch(async (error) => {
  console.error(error); process.exitCode = 1; report.result = 'FAIL'; report.error = String((error && error.stack) || error);
  if (llm) report.llmRequests = llm.requests;
  if (page) {
    await page.screenshot({ path: path.join(root, 'failure.png') }).catch(() => {});
    fs.writeFileSync(path.join(root, 'failure.txt'), await page.locator('body').innerText().catch(() => ''));
  }
  console.error(`artifacts: ${root}`);
}).finally(async () => {
  save();
  if (browser) await browser.close();
  for (const child of children.reverse()) await stop(child);
  if (llm) await llm.close();
  fs.rmSync(gatesDir, { recursive: true, force: true });
  clearTimeout(deadline);
});
