// conversations/gates.js — Web session-gate acceptance against a REAL
// opencoder-server + opencoder-agent node (scripted loopback LLM,
// llmScript.js). The browser mirror of the TUI contracts the SPA suites pin
// (crates/tui/src/{key_handler,clear_confirm,worker}.rs → the chat console):
//   busy-switch  a run held on a tool refuses the bare `/plan` switch
//                client-side: the shared busy flash shows, the draft stays,
//                no admission POST (worker.rs::gate_switch parity);
//   idle-clear   an idle act session refuses the clear fold — the flash
//                shows, the draft stays, nothing arms (clear_confirm.rs
//                gate: plan-mode affordance only);
//   armed-fold   on plan the text arms the 5s countdown (composer
//                swallowed) — Esc 回撤 restores the draft verbatim, re-arming
//                and waiting out the window fires the fold by itself: the
//                POST carries the bare command, the bar retires and the
//                toolbar chip converges to act.
// Bootstrap, evidence layout and cleanup mirror transcript.js.
// Usage: PLATFORM_BIN_DIR=<dir with opencoder-server + opencoder-agent> \
//   [CHROME_PATH=<chrome>] node scripts/acceptance/conversations/gates.js \
//   [--output NEW_DIR]
const { spawn, execFileSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const { chromium } = require('../../../crates/web/spa/node_modules/playwright-core');
const ui = require('./support');
const { createScriptedLlm } = require('./llmScript');

const args = process.argv.slice(2);
const option = (name) => { const at = args.indexOf(name); return at >= 0 ? args[at + 1] : undefined; };
const bin = path.resolve(process.env.PLATFORM_BIN_DIR || path.join(__dirname, '../../../target/debug'));
const root = option('--output') ? path.resolve(option('--output')) : fs.mkdtempSync(path.join(os.tmpdir(), 'opencoder-gates-'));
if (option('--output')) fs.mkdirSync(root, { mode: 0o700 });
// Gate files the node's unprivileged bash workload must see: a 0o755 sibling
// of the 0o700 evidence root (never inside it).
const gatesDir = `${root}-gates`;
fs.mkdirSync(gatesDir, { mode: 0o755 });
fs.chmodSync(gatesDir, 0o755);
for (const name of ['opencoder-server', 'opencoder-agent']) assert(fs.existsSync(path.join(bin, name)), `missing binary ${name} in ${bin}`);
const token = crypto.randomBytes(24).toString('hex');
const children = [];
const errors = [];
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
  const log = fs.openSync(path.join(root, `${name}-${children.length}.log`), 'w');
  const child = spawn(path.join(bin, name), argv, { cwd: workdir, stdio: ['ignore', log, log], env: {
    ...process.env, HOME: root, XDG_CONFIG_HOME: path.join(root, 'config'), XDG_DATA_HOME: path.join(root, 'data'),
  } });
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
// SPA digest: sha256 over every dist file in sorted relative-path order — the
// same definition scripts/platform/release/build.sh injects into the binary.
function spaDigest() {
  const dist = path.join(__dirname, '../../../crates/web/spa/dist');
  const digest = crypto.createHash('sha256');
  const visit = (dir) => fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => e.isDirectory() ? visit(path.join(dir, e.name)) : e.isFile() ? [path.join(dir, e.name)] : []);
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

const sender = () => page.getByPlaceholder('输入提示词，Enter 发送，Shift+Enter 换行');
const busyMark = () => page.locator('.ant-sender-actions-btn-loading-button');
const clearBar = () => page.locator('[aria-label="clear-confirm"]');
const agentChip = () => page.locator('.ant-segmented[aria-label="agent 切换"] .ant-segmented-item-selected');
// Every admission-side POST the page makes, with its body — the refusal
// scenarios assert the list does NOT grow.
const posts = [];
const release = (name) => fs.writeFileSync(path.join(gatesDir, name), '');
async function evidence(name) {
  await page.screenshot({ path: path.join(root, `${name}.png`) });
  fs.writeFileSync(path.join(root, `${name}.txt`), await page.locator('body').innerText());
}
async function settled(id) {
  await until(async () => ['idle', 'done'].includes((await ui.api(page, `/api/executions/${id}`)).body.execution.status), `session ${id} settles`);
}

async function busySwitch() {
  await ui.enter(page, base, 'operator', 'node-a');
  const receipt = await ui.send(page, 'e2e-ladder-hold');
  const id = receipt.body.id;
  await busyMark().waitFor();
  const mark = posts.length;
  // Bare /plan while the drain holds: refused client-side (never queued).
  await sender().fill('/plan');
  await sender().press('Enter');
  await page.getByText('任务运行中不可切换状态').waitFor();
  await until(async () => (await sender().inputValue()) === '/plan', 'blocked draft kept');
  await pause(800);
  assert.equal(posts.length, mark, 'the refusal admits nothing');
  assert.equal((await ui.api(page, `/api/sessions/${id}/inputs?delivery=steer`)).body.inputs.length, 0, 'no pending steer row');
  await evidence('gates-1-busy-switch-refused');
  // Settle the held run (round-2 Say streams behind a named gate).
  release('release-1');
  release('release-2');
  await llm.reached('ladder:say');
  llm.release('ladder:say');
  await settled(id);
  report.scenarios.busySwitch = { session: id, admittedWhileBlocked: posts.length - mark };
  return id;
}

async function idleClearMode(id) {
  // Re-enter the node first: the sidebar rows were snapshotted when
  // busySwitch entered, before this session existed. Reopen the settled
  // session: idle, act. The fold is refused with the fixed mode flash; the
  // draft stays for a plan-mode retry.
  await ui.enter(page, base, 'operator', 'node-a');
  await ui.reopen(page, 'node-a', 'operator', id);
  await until(async () => (await agentChip().textContent()) === 'act', 'reopened session shows act');
  const mark = posts.length;
  await sender().fill('/act_clear_context');
  await sender().press('Enter');
  await page.getByText('清空上下文仅 plan 模式空闲时可用').waitFor();
  await until(async () => (await sender().inputValue()) === '/act_clear_context', 'refused draft kept');
  await pause(800);
  assert.equal(posts.length, mark, 'the mode refusal never POSTs');
  assert.equal(await clearBar().count(), 0, 'no countdown bar arms');
  await evidence('gates-2-idle-clear-mode-refused');
  report.scenarios.idleClearMode = { session: id, postsWhileIdleAct: posts.length - mark };
}

async function armedFold(id) {
  // Idle plan arms the countdown: banner up, composer swallowed.
  await page.locator('.ant-segmented[aria-label="agent 切换"]').getByText('plan', { exact: true }).click();
  await until(async () => (await agentChip().textContent()) === 'plan', 'chip plan');
  await sender().fill('/act_clear_context');
  await sender().press('Enter');
  await clearBar().waitFor();
  assert((await clearBar().innerText()).includes('之后仅保留计划并执行'), 'countdown banner shows');
  await until(async () => (await sender().inputValue()) === '', 'arming swallows the draft');
  await evidence('gates-3a-armed');
  // Esc 回撤: the swallowed draft comes back verbatim, nothing fires.
  await sender().press('Escape');
  await clearBar().waitFor({ state: 'hidden' });
  await until(async () => (await sender().inputValue()) === '/act_clear_context', 'Esc restores the draft');
  await evidence('gates-3b-cancelled');
  // Re-arm and wait out the window: the fold fires by itself with the BARE
  // command text, the bar retires and the chip converges to act.
  await sender().fill('/act_clear_context');
  await sender().press('Enter');
  await clearBar().waitFor();
  const mark = posts.length;
  await until(async () => posts.slice(mark).some((p) => p.path.endsWith(`/sessions/${id}/prompt`)
    && JSON.parse(p.body || '{}').prompt === '/act_clear_context'), 'expiry fires the fold POST', 15000);
  await clearBar().waitFor({ state: 'hidden' });
  await until(async () => (await agentChip().textContent()) === 'act', 'fold converges the chip to act');
  await evidence('gates-3c-fired-fold');
  await settled(id);
  report.scenarios.armedFold = { session: id, foldPosts: posts.slice(mark).map((p) => p.path) };
}

async function main() {
  verifyBuild();
  llm = createScriptedLlm({ gatesDir });
  const llmBase = await llm.listen();
  const key = () => crypto.randomBytes(12).toString('hex');
  const dirs = ['server', 'node-a'].map((name) => {
    const dir = path.join(root, name);
    fs.mkdirSync(dir);
    fs.writeFileSync(path.join(dir, 'opencoder.json'), JSON.stringify({
      providers: { fixture: { base_url: llmBase, api_key: key() }, alt: { base_url: llmBase, api_key: key(), model: 'alt-model' } },
      model: 'fixture/model', cache_salt: false,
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
  page.on('console', (message) => { if (message.type() === 'error') console.error('browser:', message.text()); });
  page.on('response', async (response) => {
    if (!response.url().includes('/api/') || response.status() < 400) return;
    errors.push(`${response.status()} ${response.url()} ${await response.text()}`);
  });
  page.on('request', (request) => {
    if (request.method() !== 'POST') return;
    const route = new URL(request.url()).pathname;
    if (/\/api\/sessions\/[^/]+\/(prompt|agent|inputs|compact|steer)$/.test(route)) {
      posts.push({ path: route, body: request.postData() });
    }
  });
  await page.addInitScript((value) => localStorage.setItem('oc_token', value), token);
  await page.goto(base, { waitUntil: 'networkidle' });
  await page.getByText('node-a', { exact: true }).waitFor();
  await until(async () => (await ui.api(page, '/api/nodes')).body.nodes.filter((n) => n.online && n.snapshot.ready).length === 1, 'node registered');
  const id = await busySwitch();
  await idleClearMode(id);
  await armedFold(id);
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
  console.error(error); process.exitCode = 1; report.result = 'FAIL'; report.error = String(error && error.stack || error);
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
