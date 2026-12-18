// conversations/bg_shell.js — Web /bg background-shell acceptance against a
// REAL opencoder-server + opencoder-agent node (scripted loopback LLM).
// Verifies end-to-end parity with TUI /bg & subagent lifecycles:
//   bgLifecycle      bash(background: true) -> status bar `后台 1` + inline card ->
//                    bare `/plan` blocked while running -> `/bg` drawer lists shell
//                    & loads paginated output -> two-click cancel stops shell &
//                    unblocks completion gate -> reopen restores persisted state;
//   bgCompactionFold pre-compaction bg shell folds under `bg shells (1)` above
//                    compaction block and expands on click;
//   bgMobile390      390x844 narrow viewport opens BgDrawer via `查看 /bg` with 0 overflow.
'use strict';
const { spawn, execFileSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const { chromium } = require('../../../crates/web/spa/node_modules/playwright-core');
const { openPage } = require('../harness/navigation.js');
const ui = require('./support');
const { createScriptedLlm } = require('./llmScript');
const args = process.argv.slice(2);
const option = (name) => { const at = args.indexOf(name); return at >= 0 ? args[at + 1] : undefined; };
const bin = path.resolve(process.env.PLATFORM_BIN_DIR || path.join(__dirname, '../../../target/debug'));
const root = option('--output') ? path.resolve(option('--output')) : fs.mkdtempSync(path.join(os.tmpdir(), 'opencoder-bg-shell-'));
if (option('--output')) fs.mkdirSync(root, { recursive: true, mode: 0o700 });
const gatesDir = `${root}-gates`;
fs.mkdirSync(gatesDir, { recursive: true, mode: 0o755 });
fs.chmodSync(gatesDir, 0o755);
for (const name of ['opencoder-server', 'opencoder-agent']) {
  assert(fs.existsSync(path.join(bin, name)), `missing binary ${name} in ${bin}`);
}
const token = crypto.randomBytes(24).toString('hex');
const children = []; const errors = []; const posts = [];
const report = { started: new Date().toISOString(), bin, root, gatesDir, scenarios: {} };
const save = () => fs.writeFileSync(path.join(root, 'result.json'), JSON.stringify(report, null, 2), { mode: 0o600 });
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
let base; let browser; let page; let llm; let timedOut = false;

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
  const logPath = path.join(root, `${name}-${children.length}.log`);
  const log = fs.openSync(logPath, 'w');
  const child = spawn(path.join(bin, name), argv, {
    cwd: workdir, stdio: ['ignore', log, log],
    env: { ...process.env, HOME: root, XDG_CONFIG_HOME: path.join(root, 'config'), XDG_DATA_HOME: path.join(root, 'data') },
  });
  fs.closeSync(log);
  child.on('error', (error) => errors.push(`${name}: ${error.message}`));
  child.logPath = logPath;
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
  const visit = (dir) => fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => (
    e.isDirectory() ? visit(path.join(dir, e.name)) : e.isFile() ? [path.join(dir, e.name)] : []
  ));
  for (const file of visit(dist).sort()) digest.update(fs.readFileSync(file));
  return digest.digest('hex');
}

function verifyBuild() {
  const build = JSON.parse(execFileSync(path.join(bin, 'opencoder-server'), ['--build-info'], { encoding: 'utf8' }));
  const agent = JSON.parse(execFileSync(path.join(bin, 'opencoder-agent'), ['--build-info'], { encoding: 'utf8' }));
  assert.equal(build.git_commit, agent.git_commit, 'server and agent builds differ');
  assert.notEqual(build.spa_sha256, 'unknown', 'binary built without OPENCODER_SPA_SHA256');
  assert.equal(build.spa_sha256, spaDigest(), 'server build does not match current SPA dist');
  report.build = build;
}
const sender = () => page.getByPlaceholder('输入提示词，Enter 发送，Shift+Enter 换行');
const busyMark = () => page.locator('.ant-sender-actions-btn-loading-button');
const bgBtn = () => page.locator('.oc-status-bg-btn');
const drawer = () => page.locator('.ant-drawer-content-wrapper:visible');

async function evidence(name) {
  await page.screenshot({ path: path.join(root, `${name}.png`) });
  fs.writeFileSync(path.join(root, `${name}.txt`), await page.locator('body').innerText());
}

async function settled(id) {
  await until(async () => ['idle', 'done'].includes((await ui.api(page, `/api/executions/${id}`)).body.execution.status), `session ${id} settles`, 45000);
}

async function enterChat(nodeName) {
  await page.goto(base, { waitUntil: 'networkidle' });
  await openPage(page, 'Agent');
  const node = await ui.ready(page, nodeName);
  await sender().waitFor();
  await page.waitForFunction(() => !document.querySelector('.ant-sender textarea')?.disabled);
  const dialogsRes = await ui.api(page, `/api/nodes/${node.id}/dialogs?kind=operator`);
  assert.equal(dialogsRes.status, 200, 'dialogs API failed');
  page.conversationRows = dialogsRes.body.dialogs || [];
  await page.waitForFunction((n) => document.querySelectorAll('.oc-chat-sidebar .ant-conversations-item').length === n, page.conversationRows.length);
  return node;
}

async function bgLifecycle() {
  await enterChat('node-a');
  const id = (await ui.send(page, 'e2e-bg-shell')).body.id;
  // 1. Running background shell surfaces in status bar & inline transcript, holding completion gate.
  await page.locator('.oc-status-bg-btn[data-bg-running="1"]').waitFor();
  assert((await bgBtn().innerText()).includes('后台 1'), 'status bar shows running bg capsule');
  await page.locator('.oc-bg-inline-card[data-bg-status="running"]').waitFor();
  await busyMark().waitFor();
  // 2. Bare /plan while running is blocked client-side with zero admission POST.
  const mark = posts.length;
  await sender().fill('/plan');
  await sender().press('Enter');
  await page.getByText('任务运行中不可切换状态').waitFor();
  await until(async () => (await sender().inputValue()) === '/plan', 'blocked /plan draft preserved');
  await pause(500);
  assert.equal(posts.length, mark, 'busy /plan refusal must admit nothing');
  await evidence('bg-1-running-and-gate-refused');
  // 3. /bg opens drawer, lists running shell, and loads paginated output.
  await sender().fill('/bg');
  await sender().press('Enter');
  await drawer().waitFor();
  await until(async () => (await drawer().innerText()).includes('后台 Shell（1 · 1 运行中）'), 'drawer title shows 1 running');
  const card = drawer().locator('.oc-bg-shell-card').first();
  await card.waitFor();
  const bgId = await card.getAttribute('data-bg-id');
  assert(bgId && (await card.innerText()).includes('运行中'), 'running card has data-bg-id');
  await card.getByRole('button', { name: '查看输出' }).click();
  const outputPanel = drawer().locator(`[data-bg-output="${bgId}"]`);
  await outputPanel.waitFor();
  await until(async () => {
    const t = await outputPanel.innerText();
    return t.includes('bg-line-1') && t.includes('bg-line-2');
  }, 'paginated output shows bg-line-1 and bg-line-2');
  await evidence('bg-2-drawer-output');
  // 4. Two-click cancel: first click arms confirmation; second click calls POST .../cancel.
  let cancelPosts = 0;
  const onCancelReq = (req) => {
    if (req.method() === 'POST' && new URL(req.url()).pathname === `/api/sessions/${id}/bg/${bgId}/cancel`) cancelPosts += 1;
  };
  page.on('request', onCancelReq);
  await card.getByRole('button', { name: /^终\s*止$/ }).click();
  const confirmBtn = card.getByRole('button', { name: '再次点击确认终止' });
  await confirmBtn.waitFor();
  await pause(250);
  assert.equal(cancelPosts, 0, 'first cancel click must only arm confirmation');
  const cancelResPromise = page.waitForResponse((r) => (
    r.request().method() === 'POST' && new URL(r.url()).pathname === `/api/sessions/${id}/bg/${bgId}/cancel`
  ));
  await confirmBtn.click();
  assert.equal((await cancelResPromise).status(), 200, 'cancel POST must return 200');
  page.off('request', onCancelReq);
  await until(async () => (await card.innerText()).includes('已终止'), 'card transitions to cancelled');
  await evidence('bg-3-cancelled');
  await drawer().locator('.ant-drawer-close').click();
  await drawer().waitFor({ state: 'hidden' });
  // 5. Completion gate unblocks and session settles cleanly after cancel.
  await settled(id);
  await page.locator('.oc-status-bg-btn[data-bg-running="0"]').waitFor();
  await until(async () => (await page.locator('body').innerText()).includes('e2e-bg-settled'), 'post-cancel delivery settled');
  // 6. Reload/reopen restores persisted bg shell and output.
  const node = await enterChat('node-a');
  await ui.reopen(page, node, 'operator', id);
  await page.locator('.oc-status-bg-btn[data-bg-running="0"]').waitFor();
  assert((await bgBtn().innerText()).includes('后台 1'), 'reopened session restores bg count');
  await page.locator('.oc-bg-inline-card[data-bg-status="cancelled"]').waitFor();
  await bgBtn().click();
  await drawer().waitFor();
  const reopenedCard = drawer().locator(`[data-bg-id="${bgId}"]`);
  await reopenedCard.waitFor();
  assert((await reopenedCard.innerText()).includes('已终止'), 'reopened drawer keeps cancelled status');
  await reopenedCard.getByRole('button', { name: '查看输出' }).click();
  await until(async () => (await drawer().locator(`[data-bg-output="${bgId}"]`).innerText()).includes('bg-line-1'), 'reopened output readable');
  await evidence('bg-4-reopened-persisted');
  await drawer().locator('.ant-drawer-close').click();
  await drawer().waitFor({ state: 'hidden' });
  report.scenarios.bgLifecycle = { session: id, bgId, cancelPosts, admittedWhileBlocked: posts.length - mark };
  return id;
}

async function bgCompactionFold() {
  await enterChat('node-a');
  const id = (await ui.send(page, 'e2e-bg-compact')).body.id;
  await llm.reached('compaction:summary');
  await pause(200);
  llm.release('compaction:summary');
  await settled(id);
  const foldGroup = page.locator('[data-bg-shell-fold-group]').first();
  await foldGroup.waitFor();
  assert((await foldGroup.innerText()).includes('bg shells (1)'), 'pre-compaction bg shell folds under collapsed header');
  assert.equal(await foldGroup.locator('.oc-bg-inline-card').count(), 0, 'folded history bg shell starts collapsed');
  await evidence('bg-5-compaction-folded');
  await foldGroup.locator('.ant-collapse-header').click();
  const foldedCard = foldGroup.locator('.oc-bg-inline-card').first();
  await foldedCard.waitFor();
  assert((await foldedCard.innerText()).includes('bg-compact-pre-1'), 'expanding fold reveals pre-compaction bg shell');
  await evidence('bg-6-compaction-expanded');
  report.scenarios.bgCompactionFold = { session: id, foldedCount: 1 };
}

async function bgMobile390() {
  await page.setViewportSize({ width: 390, height: 844 });
  await pause(300);
  const preMetrics = await page.evaluate(() => ({
    innerWidth: window.innerWidth,
    scrollWidth: document.documentElement.scrollWidth,
  }));
  assert(preMetrics.scrollWidth <= preMetrics.innerWidth + 1, `390px chat overflow: ${JSON.stringify(preMetrics)}`);
  await page.getByRole('button', { name: '查看 /bg' }).first().click();
  await drawer().waitFor();
  await pause(200);
  const metrics = await page.evaluate(() => ({
    innerWidth: window.innerWidth,
    scrollWidth: document.documentElement.scrollWidth,
    drawerRight: Math.round(document.querySelector('.ant-drawer-content-wrapper')?.getBoundingClientRect().right || 0),
  }));
  assert(metrics.scrollWidth <= metrics.innerWidth + 1, `390px drawer overflow: ${JSON.stringify(metrics)}`);
  assert(metrics.drawerRight <= metrics.innerWidth + 1, `drawer right overflow at 390px: ${JSON.stringify(metrics)}`);
  await evidence('bg-7-mobile-390');
  await drawer().locator('.ant-drawer-close').click();
  await drawer().waitFor({ state: 'hidden' });
  report.scenarios.bgMobile390 = metrics;
}

async function main() {
  verifyBuild();
  llm = createScriptedLlm({ gatesDir });
  const llmBase = await llm.listen();
  const key = () => crypto.randomBytes(12).toString('hex');
  const dirs = ['server', 'node-a'].map((name) => {
    const dir = path.join(root, name);
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'opencoder.json'), JSON.stringify({
      providers: { fixture: { base_url: llmBase, api_key: key() } }, model: 'fixture/model', cache_salt: false,
    }), { mode: 0o600 });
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
  browser = await chromium.launch({ executablePath: process.env.CHROME_PATH || chromium.executablePath(), args: ['--no-sandbox', '--disable-dev-shm-usage'] });
  page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
  page.setDefaultTimeout(45000);
  page.setDefaultNavigationTimeout(20000);
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => { if (message.type() === 'error') errors.push(`console.error: ${message.text()}`); });
  page.on('response', async (response) => {
    if (!response.url().includes('/api/') || response.status() < 400) return;
    errors.push(`${response.status()} ${response.url()} ${await response.text()}`);
  });
  page.on('request', (request) => {
    if (request.method() !== 'POST') return;
    const route = new URL(request.url()).pathname;
    if (/\/api\/sessions\/[^/]+\/(prompt|agent|inputs|compact|steer)$/.test(route)) posts.push({ path: route, body: request.postData() });
  });
  await page.addInitScript((value) => localStorage.setItem('oc_token', value), token);
  await page.goto(base, { waitUntil: 'networkidle' });
  await page.getByText('node-a', { exact: true }).waitFor();
  await until(async () => (await ui.api(page, '/api/nodes')).body.nodes.filter((n) => n.online && n.snapshot.ready).length === 1, 'node registered');
  await bgLifecycle();
  await bgCompactionFold();
  await bgMobile390();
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
