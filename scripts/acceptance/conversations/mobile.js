// conversations/mobile.js — chat page on a phone-class viewport against a
// REAL opencoder-server + opencoder-agent node (scripted loopback LLM,
// llmScript.js). Baseline 390x844, touch emulation (`isMobile` + `hasTouch`
// → `(pointer: coarse)`, the same flags as spa_responsive.js):
//   shell    no inline session list; a「会话 N」trigger instead; no
//            horizontal overflow at document / layout level; the composer
//            sits inside the viewport under the transcript; the trigger and
//            the send button are >= 40 CSS px tall;
//   toolbar  once a node is selected, every session control (模型 /
//            启动配置 / 排队) is a >= 40 CSS px target and the composer
//            still fits;
//   drawer   the trigger opens a LEFT drawer (role=dialog) of
//            min(86vw, 340px) × 100dvh with zero body padding, holding the
//            same `.oc-chat-sidebar` (node picker + session list) the
//            desktop shell inlines; picking the node loads its history;
//   send     drawer closed → the composer sends one prompt end to end and
//            the scripted reply renders in the transcript;
//   reopen   the trigger now reads「会话 1」; picking that session closes
//            the drawer, the snapshot loads and the reply is still there;
//   desktop  a live resize to 768px brings the inline sidebar back (no
//            trigger, no drawer) and 767px returns to the trigger shell.
// Bootstrap, evidence layout and cleanup mirror gates.js.
// Usage: PLATFORM_BIN_DIR=<dir with opencoder-server + opencoder-agent> \
//   [CHROME_PATH=<chrome>] node scripts/acceptance/conversations/mobile.js \
//   [--output NEW_DIR]
const { spawn, execFileSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const { chromium } = require('../../../crates/web/spa/node_modules/playwright-core');
const ui = require('./support');
const { openPage } = require('../harness/navigation');
const { createScriptedLlm } = require('./llmScript');

const PHONE = { width: 390, height: 844 };
const DESKTOP_MIN = 768;
const TOUCH_TARGET = 40;
const ANSWER = 'e2e-unscripted-answer';
const args = process.argv.slice(2);
const option = (name) => { const at = args.indexOf(name); return at >= 0 ? args[at + 1] : undefined; };
const bin = path.resolve(process.env.PLATFORM_BIN_DIR || path.join(__dirname, '../../../target/debug'));
const root = option('--output') ? path.resolve(option('--output')) : fs.mkdtempSync(path.join(os.tmpdir(), 'opencoder-mobile-'));
if (option('--output')) fs.mkdirSync(root, { mode: 0o700 });
// Gate files the node's unprivileged bash workload must see: a 0o755 sibling
// of the 0o700 evidence root (never inside it). This script holds no gate,
// but the scripted LLM keeps the directory contract uniform.
const gatesDir = `${root}-gates`;
fs.mkdirSync(gatesDir, { mode: 0o755 });
fs.chmodSync(gatesDir, 0o755);
for (const name of ['opencoder-server', 'opencoder-agent']) assert(fs.existsSync(path.join(bin, name)), `missing binary ${name} in ${bin}`);
const token = crypto.randomBytes(24).toString('hex');
const children = [];
const errors = [];
const report = { started: new Date().toISOString(), bin, root, scenarios: {} };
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
const trigger = () => page.locator('.oc-chat-sidebar-trigger');
const dialog = () => page.getByRole('dialog');
const inlineSidebar = '.oc-chat-layout > .oc-chat-sidebar';
async function evidence(name) {
  await page.screenshot({ path: path.join(root, `${name}.png`) });
  fs.writeFileSync(path.join(root, `${name}.txt`), await page.locator('body').innerText());
}
async function openDrawer() {
  await trigger().click();
  await dialog().waitFor({ state: 'visible' });
  return dialog();
}
async function closeDrawer() {
  // The close button's accessible name is locale-bound (zh-CN: 关闭): by class.
  await dialog().locator('.ant-drawer-close').click();
  await dialog().waitFor({ state: 'detached' });
}
/// Layout facts of the chat page, measured in the page (CSS px).
function measure() {
  return page.evaluate(({ touchTarget }) => {
    const shown = (el) => !!el && el.getClientRects().length > 0;
    const rect = (el) => {
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { top: r.top, bottom: r.bottom, left: r.left, right: r.right, width: r.width, height: r.height };
    };
    const sized = (selector) => [...document.querySelectorAll(selector)].filter(shown)
      .map((el) => ({ label: el.getAttribute('aria-label') || el.textContent.trim(), ...rect(el) }));
    const layout = document.querySelector('.oc-chat-layout');
    return {
      innerWidth, innerHeight, coarse: matchMedia('(pointer: coarse)').matches,
      scrollWidth: document.documentElement.scrollWidth,
      layout: layout && { scrollWidth: layout.scrollWidth, clientWidth: layout.clientWidth, ...rect(layout) },
      transcript: rect(document.querySelector('.oc-chat-transcript')),
      sender: rect(document.querySelector('.ant-sender')),
      inlineSidebar: shown(document.querySelector('.oc-chat-layout > .oc-chat-sidebar')),
      trigger: rect(document.querySelector('.oc-chat-sidebar-trigger')),
      triggerText: document.querySelector('.oc-chat-sidebar-trigger')?.textContent.trim() ?? null,
      toolbarButtons: sized('.oc-chat-toolbar .ant-btn'),
      send: rect(document.querySelector('.oc-chat-send-btn')),
      queue: sized('.oc-chat-queue-btn'),
      drawer: rect(document.querySelector('.oc-chat-drawer .ant-drawer-content-wrapper')),
      drawerBodyPadding: document.querySelector('.oc-chat-drawer .ant-drawer-body') ? getComputedStyle(document.querySelector('.oc-chat-drawer .ant-drawer-body')).paddingTop : null,
      rows: document.querySelectorAll('.oc-chat-sidebar .ant-conversations-item').length,
      touchTarget,
    };
  }, { touchTarget: TOUCH_TARGET });
}
const fits = (r, m) => r && r.top >= -1 && r.left >= -1 && r.right <= m.innerWidth + 1 && r.bottom <= m.innerHeight + 1;
const tall = (list, m) => list.every((b) => b.height >= m.touchTarget - 0.5);

// support.js enter() drives the inline node picker; on a phone that picker
// only lives inside the drawer, so the same steps run through the trigger.
async function openChat(mode, nodeName) {
  await page.goto(base, { waitUntil: 'networkidle' });
  await openPage(page, 'Agent');
  await page.getByText(mode === 'agent' ? 'Agent 模式' : 'Operator 模式', { exact: true }).click();
  const node = await ui.ready(page, nodeName);
  assert(node.kinds.includes(mode), `node does not support ${mode}`);
  return node;
}
async function enterMobile(mode, nodeName) {
  const node = await openChat(mode, nodeName);
  const drawer = await openDrawer();
  const combo = drawer.getByRole('combobox', { name: '执行节点', exact: true });
  await combo.click(); await combo.fill(nodeName);
  const option = page.locator('.ant-select-item-option').filter({
    has: page.locator('.ant-select-item-option-content').getByText(nodeName, { exact: true }),
  });
  assert(await option.evaluate(el => el.getAttribute('aria-disabled') !== 'true'
    && !el.classList.contains('ant-select-item-option-disabled')), 'node option disabled');
  const history = page.waitForResponse(r => {
    const url = new URL(r.url());
    return url.pathname === `/api/nodes/${node.id}/dialogs` && url.searchParams.get('kind') === mode;
  }, { timeout: 60000 }).catch(error => ({ error }));
  await option.click();
  await page.waitForFunction(() => !document.querySelector('.ant-sender textarea')?.disabled);
  const response = await history;
  if (response.error) throw response.error;
  assert(response.ok(), 'history load failed');
  const rows = (await response.json()).dialogs;
  await page.waitForFunction(count => document.querySelectorAll('.oc-chat-sidebar .ant-conversations-item').length === count, rows.length);
  console.log('UI NODE SELECTED (drawer)', mode, nodeName, rows.length, 'conversations');
  return { node, rows };
}

async function shell() {
  await openChat('operator', 'node-a');
  await trigger().waitFor({ state: 'visible' });
  const m = await measure();
  assert.equal(m.innerWidth, PHONE.width); assert.equal(m.innerHeight, PHONE.height);
  assert.equal(m.coarse, true, 'touch emulation did not yield (pointer: coarse)');
  assert.equal(m.inlineSidebar, false, 'the inline session list must not render on a phone');
  assert(m.scrollWidth <= m.innerWidth, `document overflows horizontally: ${m.scrollWidth} > ${m.innerWidth}`);
  assert(m.layout.scrollWidth <= m.layout.clientWidth + 1, `chat layout overflows horizontally: ${m.layout.scrollWidth} > ${m.layout.clientWidth}`);
  assert(fits(m.layout, m) && fits(m.sender, m), `layout/composer outside the viewport: ${JSON.stringify({ layout: m.layout, sender: m.sender })}`);
  assert(m.transcript.bottom <= m.sender.top + 1, 'the transcript must end above the composer');
  assert(m.triggerText === '会话 0', `trigger text: ${m.triggerText}`);
  assert(m.trigger.height >= m.touchTarget - 0.5, `trigger below 40px: ${JSON.stringify(m.trigger)}`);
  assert(fits(m.send, m) && m.send.height >= m.touchTarget - 0.5 && m.send.width >= m.touchTarget - 0.5, `send button below 40x40: ${JSON.stringify(m.send)}`);
  assert.equal(m.drawer, null, 'no drawer before the trigger is used');
  report.scenarios.shell = m;
  await evidence('mobile-1-shell');
}

// The session controls (模型 / 启动配置 / 排队) only render once a node is
// selected: every one of them is a >= 40px target under (pointer: coarse).
async function toolbar() {
  const m = await measure();
  assert(m.toolbarButtons.length >= 2 && tall(m.toolbarButtons, m), `toolbar buttons below 40px: ${JSON.stringify(m.toolbarButtons)}`);
  assert(m.queue.length >= 1 && tall(m.queue, m), `queue button below 40px: ${JSON.stringify(m.queue)}`);
  assert(fits(m.sender, m), 'the composer left the viewport once the controls rendered');
  report.scenarios.toolbar = { toolbarButtons: m.toolbarButtons, queue: m.queue, sender: m.sender };
  await evidence('mobile-3-toolbar');
}

async function drawer() {
  const { rows } = await enterMobile('operator', 'node-a');
  const m = await measure();
  const expectedWidth = Math.min(340, 0.86 * m.innerWidth);
  assert(m.drawer, 'the drawer wrapper did not render');
  assert(Math.abs(m.drawer.width - expectedWidth) <= 1, `drawer width ${m.drawer.width} != min(86vw, 340px) = ${expectedWidth}`);
  assert(Math.abs(m.drawer.height - m.innerHeight) <= 1 && m.drawer.top >= -1, `drawer must span 100dvh: ${JSON.stringify(m.drawer)}`);
  assert(m.drawer.left >= -1 && m.drawer.left <= 1, `left drawer must hug the left edge: ${m.drawer.left}`);
  assert.equal(m.drawerBodyPadding, '0px', `drawer body padding: ${m.drawerBodyPadding}`);
  assert.equal(m.rows, rows.length, `session rows inside the drawer: ${m.rows} != ${rows.length}`);
  assert.equal(await dialog().locator('.oc-chat-sidebar').count(), 1, 'the drawer must hold the .oc-chat-sidebar');
  report.scenarios.drawer = { rows: rows.length, drawer: m.drawer, drawerBodyPadding: m.drawerBodyPadding };
  await evidence('mobile-2-drawer');
  await closeDrawer();
  assert.equal(await page.locator('.oc-chat-drawer').count(), 0, 'destroyOnHidden must remove the closed drawer');
}

async function send() {
  const receipt = await ui.send(page, 'e2e-mobile-prompt');
  const id = receipt.body.id;
  const answered = await ui.answer(page, id, ANSWER);
  const m = await measure();
  assert(fits(m.sender, m), 'the composer left the viewport while answering');
  assert.equal(await page.locator('.oc-chat-layout > .oc-chat-sidebar').count(), 0, 'the inline list came back on a phone');
  report.scenarios.send = { session: id, receipt, status: answered.status, visible_reply: answered.visible_reply, sender: m.sender };
  await evidence('mobile-4-answer');
  return id;
}

async function reopen(id) {
  await until(async () => (await trigger().textContent()).trim() === '会话 1', 'the trigger reflects the new session', 15000);
  await openDrawer();
  await page.waitForFunction(() => document.querySelectorAll('.oc-chat-sidebar .ant-conversations-item').length === 1);
  const loaded = page.waitForResponse(r => new URL(r.url()).pathname === `/api/sessions/${id}` && r.request().method() === 'GET', { timeout: 60000 });
  await dialog().locator('.oc-chat-sidebar .ant-conversations-item').first().click();
  await dialog().waitFor({ state: 'detached' });
  const response = await loaded;
  assert(response.ok(), 'reopening the session through the drawer failed');
  await page.locator('.ant-bubble-start').filter({ hasText: ANSWER }).first().waitFor({ state: 'visible' });
  const text = await page.locator('.ant-bubble-start').allTextContents();
  assert(text.some(t => t.includes(ANSWER)), 'the reply is gone after reopening');
  assert.equal(await page.locator('.oc-chat-layout > .oc-chat-sidebar').count(), 0, 'picking a session must not inline the list');
  report.scenarios.reopen = { session: id, snapshot: response.status(), trigger: (await trigger().textContent()).trim() };
  await evidence('mobile-5-reopen');
}

async function desktop() {
  await page.setViewportSize({ width: DESKTOP_MIN, height: 900 });
  await page.locator(inlineSidebar).waitFor({ state: 'visible' });
  const wide = await measure();
  assert.equal(wide.innerWidth, DESKTOP_MIN);
  assert.equal(wide.trigger, null, 'the trigger must not render at 768px');
  assert.equal(wide.inlineSidebar, true);
  assert.equal(wide.rows, 1, 'the inline list must carry the session');
  assert(fits(wide.sender, wide), 'composer outside the viewport at 768px');
  report.scenarios.desktop = { innerWidth: wide.innerWidth, sender: wide.sender, rows: wide.rows, toolbarButtons: wide.toolbarButtons };
  await evidence('mobile-6-desktop-768');
  await page.setViewportSize({ width: DESKTOP_MIN - 1, height: 900 });
  await trigger().waitFor({ state: 'visible' });
  const edge = await measure();
  assert.equal(edge.innerWidth, DESKTOP_MIN - 1);
  assert.equal(edge.inlineSidebar, false, '767px is still the phone shell');
  assert.equal(await page.locator('.oc-chat-drawer').count(), 0, 'no drawer may linger after the swap');
  report.scenarios.desktop.edge = { innerWidth: edge.innerWidth, triggerText: edge.triggerText };
  await evidence('mobile-7-edge-767');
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
  page = await browser.newPage({ viewport: PHONE, isMobile: true, hasTouch: true, deviceScaleFactor: 2 });
  page.setDefaultTimeout(45000);
  page.setDefaultNavigationTimeout(20000);
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => { if (message.type() === 'error') console.error('browser:', message.text()); });
  page.on('response', async (response) => {
    if (!response.url().includes('/api/') || response.status() < 400) return;
    errors.push(`${response.status()} ${response.url()} ${await response.text()}`);
  });
  await page.addInitScript((value) => localStorage.setItem('oc_token', value), token);
  await shell();
  await drawer();
  await toolbar();
  const id = await send();
  await reopen(id);
  await desktop();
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
