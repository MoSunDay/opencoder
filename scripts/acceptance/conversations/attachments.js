// conversations/attachments.js — Web image-attachment acceptance against a
// REAL opencoder-server + opencoder-agent node (scripted loopback LLM,
// llmScript.js). Pins the browser side of the attachment contract the Rust
// suites pin on the server (crates/web/src/api_images.rs):
//   picker     the paperclip picker reads a PNG into a data-URI thumbnail
//              (.oc-chat-attachment), no network at all;
//   image-only an EMPTY composer + one image submits through Enter (Sender
//              refuses empty text, the wrapper dispatches instead): the
//              create POST carries `prompt: ''` and `images[0]` as a
//              `data:image/png;base64,` URI, the run replays the user turn
//              with an `img.oc-chat-image` and the scripted reply lands;
//   text+image a second turn on the SAME session posts prompt + images
//              through /api/sessions/:id/prompt and the strip clears only
//              after the admission succeeded.
// Bootstrap, evidence layout and cleanup mirror gates.js.
// Usage: PLATFORM_BIN_DIR=<dir with opencoder-server + opencoder-agent> \
//   [CHROME_PATH=<chrome>] node scripts/acceptance/conversations/attachments.js \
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
const root = option('--output') ? path.resolve(option('--output')) : fs.mkdtempSync(path.join(os.tmpdir(), 'opencoder-attachments-'));
if (option('--output')) fs.mkdirSync(root, { mode: 0o700 });
const token = crypto.randomBytes(24).toString('hex');
const children = [];
const errors = [];
const report = { started: new Date().toISOString(), bin, root, scenarios: {} };
const save = () => fs.writeFileSync(path.join(root, 'result.json'), JSON.stringify(report, null, 2), { mode: 0o600 });
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
let base; let browser; let page; let llm; let timedOut = false;

// A valid 1x1 transparent PNG (server checks the magic bytes, the browser
// decodes it for the thumbnail).
const PIXEL_PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==', 'base64');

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
const fileInput = () => page.getByTestId('attach-image-input');
const thumbs = () => page.locator('.oc-chat-attachment');
const transcriptImages = () => page.locator('img.oc-chat-image');
const posts = [];
async function evidence(name) {
  await page.screenshot({ path: path.join(root, `${name}.png`) });
  fs.writeFileSync(path.join(root, `${name}.txt`), await page.locator('body').innerText());
}
async function settled(id) {
  await until(async () => ['idle', 'done'].includes((await ui.api(page, `/api/executions/${id}`)).body.execution.status), `session ${id} settles`);
}
async function pickImage(name = 'pixel.png') {
  await fileInput().setInputFiles({ name, mimeType: 'image/png', buffer: PIXEL_PNG });
  await until(async () => (await thumbs().count()) === 1, 'the picked image shows as a thumbnail');
  const src = await thumbs().locator('img').getAttribute('src');
  assert(src.startsWith('data:image/png;base64,'), `thumbnail is not a data URI: ${src}`);
}

async function pickerScenario() {
  await ui.enter(page, base, 'operator', 'node-a');
  await pickImage();
  await evidence('attachments-1-picker');
  report.scenarios.picker = { thumbnails: await thumbs().count() };
}

async function imageOnlyScenario() {
  const mark = posts.length;
  const responsePromise = page.waitForResponse((r) => new URL(r.url()).pathname === '/api/sessions' && r.request().method() === 'POST');
  await sender().press('Enter');
  const response = await responsePromise;
  const body = response.request().postDataJSON();
  assert(response.ok(), `create rejected: ${response.status()} ${await response.text()}`);
  assert.equal(body.prompt, '', 'an image-only draft posts an empty prompt');
  assert.equal(body.images.length, 1, 'the create body carries exactly one image');
  assert(body.images[0].startsWith('data:image/png;base64,'), `image is not a PNG data URI: ${String(body.images[0]).slice(0, 40)}`);
  const id = (await response.json()).id;
  assert(id, 'create response carries the session id');
  await until(async () => (await transcriptImages().count()) >= 1, 'the user turn renders the image');
  assert.equal(await transcriptImages().first().getAttribute('alt'), '[image]');
  await until(async () => (await page.locator('.ant-bubble-start').allTextContents()).some((t) => t.includes('e2e-unscripted-answer')), 'scripted reply lands', 120000);
  await settled(id);
  await until(async () => (await thumbs().count()) === 0, 'the strip clears after the admission');
  await evidence('attachments-2-image-only');
  report.scenarios.imageOnly = { session: id, posts: posts.slice(mark).map((p) => p.path), imagePrefix: body.images[0].slice(0, 22) };
  return id;
}

async function textWithImageScenario(id) {
  const mark = posts.length;
  await pickImage('second.png');
  const receipt = await ui.send(page, '第二轮 e2e-attachments', id);
  assert.equal(receipt.request.images.length, 1, 'the prompt POST carries the image');
  assert.equal(receipt.request.prompt, '第二轮 e2e-attachments');
  await until(async () => (await transcriptImages().count()) >= 2, 'the second turn renders its image');
  // The prompt relay replies with the node's admission receipt (no id); the
  // execution id is the one this same session was created with.
  await settled(id);
  await until(async () => (await thumbs().count()) === 0, 'the strip clears after the admission');
  await evidence('attachments-3-text-with-image');
  report.scenarios.textWithImage = { session: id, posts: posts.slice(mark).map((p) => p.path) };
}

async function main() {
  verifyBuild();
  llm = createScriptedLlm({ gatesDir: root });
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
    if (/\/api\/sessions(\/[^/]+\/(prompt|steer))?$/.test(route)) {
      posts.push({ path: route, body: request.postData() });
    }
  });
  await page.addInitScript((value) => localStorage.setItem('oc_token', value), token);
  await page.goto(base, { waitUntil: 'networkidle' });
  await page.getByText('node-a', { exact: true }).waitFor();
  await until(async () => (await ui.api(page, '/api/nodes')).body.nodes.filter((n) => n.online && n.snapshot.ready).length === 1, 'node registered');
  await pickerScenario();
  const id = await imageOnlyScenario();
  await textWithImageScenario(id);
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
  clearTimeout(deadline);
});
