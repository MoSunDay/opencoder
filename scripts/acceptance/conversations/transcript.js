// conversations/transcript.js — Web transcript rendering acceptance against a
// REAL opencoder-server + opencoder-agent node whose model is the scripted
// loopback LLM (llmScript.js). Mirrors the TUI lifecycle pinned in
// features/changelog/2026-11-30/spa-tui-render-parity.md and checks every
// intermediate state IN THE BROWSER while the model is held at a gate:
//   ladder      first in-flight step → no `N Steps` row, live region only;
//               one settled step → `1 Step` + live region; first non-blank Say
//               chunk → ladder + region retire, raw Say streams; done →
//               `2 Steps` + Say, drill-down to Step(1)/Step(2).
//   switch      model switch mid-run → refused (409) with a notice, no marker
//               in the transcript; idle switch → next turn on the new model
//               with a `model_switched` frame.
//   compaction  summary streams as ONE expanded 📝 Compaction block, then the
//               store-snapshot rebuild folds it to a collapsed `📝 Compaction
//               (N lines)` above the continued run (summarized head gone).
// Wire ground truth: every turn records GET /api/sessions/:id/events until
// `stream_end` (sse.js); every GET /api/sessions/:id snapshot the page rebuilds
// from is kept in result.json (`snapshots`: shape + session-row compaction
// metadata). The text Say carries >= DELTA_BYTES of 1-char deltas before its
// gate because the node persists deltas in batches (llmScript.js).
// Usage: PLATFORM_BIN_DIR=<dir with opencoder-server + opencoder-agent> \
//   [CHROME_PATH=<chrome>] node scripts/acceptance/conversations/transcript.js \
//   [--output NEW_DIR] [--headed]
// Prerequisites: binaries built from the current checkout the way
// scripts/platform/release/build.sh does (OPENCODER_BUILD_COMMIT +
// OPENCODER_SPA_SHA256) — verified against --build-info and the dist tree.
// Gate files live in a 0o755 SIBLING of the 0o700 evidence root: the node's
// bash tool runs as an unprivileged uid and must traverse the directory.
// Only temporary state: isolated HOME/config/data, random token, port 0.
const { spawn, execFileSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const { chromium } = require('../../../crates/web/spa/node_modules/playwright-core');
const ui = require('./support');
const { createScriptedLlm } = require('./llmScript');
const { recordEvents } = require('./sse');

const args = process.argv.slice(2);
const option = (name) => { const at = args.indexOf(name); return at >= 0 ? args[at + 1] : undefined; };
const bin = path.resolve(process.env.PLATFORM_BIN_DIR || path.join(__dirname, '../../../target/debug'));
const root = option('--output') ? path.resolve(option('--output')) : fs.mkdtempSync(path.join(os.tmpdir(), 'opencoder-transcript-'));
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
let base; let browser; let page; let llm; let timedOut = false; let wire = null;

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
  while (child.exitCode === null && !child.signalCode && Date.now() < end) await pause(100);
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

const list = () => page.locator('.ant-bubble-list');
const sender = () => page.getByPlaceholder('输入提示词，Enter 发送，Shift+Enter 换行');
// Collapse header label: `N Step(s)` + optional `: say preview` / running|error tag
// (tag text is glued to the count, so match on the prefix).
const stepRowPattern = (n) => new RegExp(`^${n} Steps?(?=$|:|running|error)`);
const stepsRow = (count) => list().getByText(count === undefined ? stepRowPattern('\\d+') : stepRowPattern(count));
const live = () => page.locator('[data-turn-live-toggle]');
const liveBody = () => page.locator('[data-turn-live-body]');
const rawSay = () => page.locator('[data-turn-streaming-say]');
const block = () => page.locator('[data-compaction-block]');
const blockBody = () => page.locator('[data-compaction-body]');
const transcriptBox = () => page.locator('.ant-bubble-list').locator('xpath=ancestor::div[contains(@style,"overflow: auto")][1]');
async function evidence(name) {
  const text = await transcriptBox().innerText();
  fs.writeFileSync(path.join(root, `${name}.html`), await transcriptBox().innerHTML());
  fs.writeFileSync(path.join(root, `${name}.txt`), text);
  await page.screenshot({ path: path.join(root, `${name}.png`) });
  return text;
}
async function settled(id) {
  await until(async () => ['idle', 'done'].includes((await ui.api(page, `/api/executions/${id}`)).body.execution.status), `session ${id} settles`);
}
async function send(text, followUp) {
  await sender().fill(text);
  const route = followUp ? `/api/sessions/${followUp}/prompt` : '/api/sessions';
  const accepted = page.waitForResponse((r) => r.url().endsWith(route) && r.request().method() === 'POST');
  await page.locator('.ant-sender button:has(.anticon-arrow-up)').click();
  const response = await accepted;
  assert(response.ok(), `POST ${route}: ${response.status()} ${await response.text()}`);
  return followUp || (await response.json()).id;
}
const release = (name) => fs.writeFileSync(path.join(gatesDir, name), '');
function tally(kinds) {
  return kinds.reduce((acc, kind) => ({ ...acc, [kind]: (acc[kind] || 0) + 1 }), {});
}
// Wire ground truth for ONE turn: the SSE stream ends (`stream_end`) once the
// execution finishes, so a follow-up turn gets its own recorder resuming
// after the last seen seq.
const lastSeq = (rec) => rec.events.reduce((max, row) => Math.max(max, row.seq || 0), 0);
async function wireTurn(id, after = 0) {
  return wire = await recordEvents({ base, token, sessionId: id, after });
}
// API failures a scenario provokes on purpose (the refused mid-run pick).
const expectedApi = [];
// Every `GET /api/sessions/:id` snapshot the SPA rebuilds from (transcript_reset,
// done), kept as evidence: shape only (seq / role / synthetic / text head) plus
// the compaction metadata the server keeps on the session row.
const snapshots = [];
const startedAt = Date.now();
function watchSnapshots() {
  page.on('response', (response) => {
    if (!/\/api\/sessions\/[^/?]+$/.test(response.url()) || response.request().method() !== 'GET') return;
    snapshots.push(response.json().then((j) => ({
      at_ms: Date.now() - startedAt, id: j.id, draining: j.draining,
      summary_seq: j.meta && j.meta.summary_seq, summary: j.meta && j.meta.summary,
      messages: (j.messages || []).map((m) => ({ seq: m.seq, role: m.role, synthetic: !!m.synthetic, head: ((m.blocks || []).map((b) => (b && b.text) || '').join('')).slice(0, 40) })),
    })).catch((error) => ({ at_ms: Date.now() - startedAt, error: error.message })));
  });
}

async function ladder() {
  await ui.enter(page, base, 'operator', 'node-a');
  const id = await send('e2e-ladder');
  const events = await wireTurn(id);
  // 1. first in-flight step: the live region is the only surface (chat_steps.rs::settled_steps)
  await live().waitFor();
  assert.equal(await stepsRow().count(), 0, 'first in-flight step must render no `N Steps` row');
  assert((await liveBody().innerText()).includes('bash'), 'live region shows the running bash call');
  assert.equal(await rawSay().count(), 0);
  assert.equal(await list().locator('.ant-bubble-end').count(), 1, 'the user echo is one bubble');
  await evidence('ladder-1-first-step-in-flight');
  // 2. step 1 settled, step 2 in flight: folded `1 Step` + live region
  release('release-1');
  await stepsRow(1).waitFor();
  await live().waitFor();
  await evidence('ladder-2-one-settled');
  release('release-2');
  await llm.reached('ladder:say');
  // 3. the Say becomes visible (first persisted text batch, see llmScript.js)
  //    → ladder + region retire, only the raw Say streams (chat_flatten.rs)
  await rawSay().waitFor();
  await until(async () => (await stepsRow().count()) === 0 && (await live().count()) === 0, 'ladder and region retire on Say');
  assert((await rawSay().innerText()).includes('e2e-say-part-1'));
  await evidence('ladder-3-say-retires-ladder');
  llm.release('ladder:say');
  await settled(id);
  // 4. sealed sub-turn returns as `2 Steps` + its Say
  await stepsRow(2).waitFor();
  await until(async () => (await rawSay().count()) === 0 && (await live().count()) === 0, 'streaming surfaces clear');
  const sealed = await evidence('ladder-4-sealed');
  assert.equal(sealed.split('e2e-say-part-3').length - 1, 1, 'complete Say landed once');
  assert(sealed.includes('e2e-say-part-1') && sealed.includes('e2e-say-part-2'), 'complete Say landed');
  await stepsRow(2).click();
  await list().getByText(/^Step\(1\)$/).waitFor();
  await list().getByText(/^Step\(2\)$/).waitFor();
  await evidence('ladder-5-drilldown');
  await events.pump;
  const counts = tally(events.kinds());
  assert.equal(counts.tool_start, 2); assert.equal(counts.tool_end, 2);
  assert(counts.text_delta >= 3, 'Say streamed as deltas'); assert.equal(counts.done, 1);
  report.scenarios.ladder = { session: id, events: counts };
}

async function openModelModal() {
  await page.getByRole('button', { name: /^模\s*型$/ }).click(); // antd spaces 2-char CJK buttons
  const modal = page.locator('.ant-modal').filter({ hasText: '切换模型' });
  await modal.getByText('alt/alt-model', { exact: true }).waitFor();
  return modal;
}
async function pickModel(modal, id) {
  await modal.getByText('alt/alt-model', { exact: true }).click();
  const [response] = await Promise.all([
    page.waitForResponse((r) => r.url().endsWith(`/api/sessions/${id}/model`) && r.request().method() === 'POST'),
    modal.getByRole('button', { name: /^确\s*定$/ }).click(),
  ]);
  return response;
}

async function switchModel() {
  await ui.enter(page, base, 'operator', 'node-a');
  const id = await send('e2e-switch-first');
  const first = await wireTurn(id);
  await llm.reached('switch:round');
  // 1. a pick while the turn runs is refused (409) and surfaces as a notice
  expectedApi.push({ status: 409, suffix: `/api/sessions/${id}/model` });
  const modal = await openModelModal();
  fs.writeFileSync(path.join(root, 'switch-0-modal.html'), await modal.innerHTML());
  assert.equal((await pickModel(modal, id)).status(), 409, 'switch while running is refused');
  await page.getByText(/切换模型失败/).waitFor();
  await evidence('switch-1-refused-while-running');
  await page.keyboard.press('Escape');
  await modal.waitFor({ state: 'hidden' });
  llm.release('switch:round');
  await settled(id);
  await first.pump;
  // 2. idle pick through the toolbar modal
  const response = await pickModel(await openModelModal(), id);
  assert(response.ok(), `model switch: ${response.status()} ${await response.text()}`);
  await page.getByText('模型已切换: alt/alt-model').waitFor();
  // 3. the next turn runs on the new model; the transcript shows no marker
  const second = await wireTurn(id, lastSeq(first));
  await send('e2e-switch-second', id);
  await settled(id);
  const text = await evidence('switch-2-sealed');
  assert(text.includes('e2e-switch-first-answer') && text.includes('e2e-switch-second-answer'), 'both turns landed');
  assert(!/(model|agent) →/.test(text), 'no model/agent switch marker in the transcript');
  await second.pump;
  // the wire carries the bare model id (provider prefix stripped)
  const models = llm.requests.filter((r) => r.kind === 'switch').map((r) => r.model);
  assert.equal(models[0], 'model');
  assert.equal(models.at(-1), 'alt-model', `turn after the switch uses the new model: ${models}`);
  report.scenarios.switch = { session: id, models, events: tally(second.kinds()) };
}

async function compaction() {
  await ui.enter(page, base, 'operator', 'node-a');
  const id = await send('e2e-compaction');
  const events = await wireTurn(id);
  // 1. round 1: Say + tool call; the round reports a usage over the budget
  await live().waitFor();
  await until(async () => (await transcriptBox().innerText()).includes('e2e-before-compaction'), 'Say before the compaction lands');
  assert.equal(await block().count(), 0);
  await evidence('compaction-1-before');
  release('release-compaction');
  // 2. round 2 crosses the budget: the summary streams as ONE expanded block
  await llm.reached('compaction:summary');
  await block().waitFor();
  assert.equal(await block().count(), 1, 'ONE streaming compaction block');
  assert.equal(await blockBody().count(), 1, 'streaming block is expanded');
  assert((await blockBody().innerText()).includes('e2e-summary-line-1'), 'summary chunks append to the open block');
  await evidence('compaction-2-streaming');
  llm.release('compaction:summary');
  await settled(id);
  // snapshot rebuild (transcript_reset) folds it: collapsed, summarized head dropped
  await block().getByText(/^📝 Compaction \(\d+ lines\)$/).waitFor();
  assert.equal(await block().count(), 1, 'no replay twin after the rebuild');
  assert.equal(await blockBody().count(), 0, 'folded block is collapsed');
  const folded = await evidence('compaction-3-folded');
  assert(!folded.includes('e2e-before-compaction'), 'summarized head dropped');
  assert(folded.includes('e2e-after-compaction'), 'continued run below the block');
  assert(folded.indexOf('📝 Compaction') < folded.indexOf('e2e-after-compaction'));
  await block().getByText(/^📝 Compaction/).click();
  await blockBody().waitFor();
  assert((await blockBody().innerText()).includes('e2e-summary-line-3'), 'complete summary body');
  await evidence('compaction-4-expanded');
  await events.pump;
  const counts = tally(events.kinds());
  assert(counts.compaction_delta >= 2); assert.equal(counts.compaction, 1); assert(counts.transcript_reset >= 1);
  report.scenarios.compaction = { session: id, events: counts };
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
  watchSnapshots();
  page.on('console', (message) => { if (message.type() === 'error') console.error('browser:', message.text()); });
  page.on('response', async (response) => {
    if (!response.url().includes('/api/') || response.status() < 400) return;
    if (expectedApi.some((e) => e.status === response.status() && response.url().endsWith(e.suffix))) return;
    errors.push(`${response.status()} ${response.url()} ${await response.text()}`);
  });
  await page.addInitScript((value) => localStorage.setItem('oc_token', value), token);
  await page.goto(base, { waitUntil: 'networkidle' });
  await page.getByText('node-a', { exact: true }).waitFor();
  await until(async () => (await ui.api(page, '/api/nodes')).body.nodes.filter((n) => n.online && n.snapshot.ready).length === 1, 'node registered');
  await ladder();
  await switchModel();
  await compaction();
  assert.deepEqual(errors, [], 'browser errors / failed API responses');
  report.llmRequests = llm.requests;
  report.snapshots = await Promise.all(snapshots);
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
  report.snapshots = await Promise.all(snapshots);
  if (page) { await page.screenshot({ path: path.join(root, 'failure.png') }).catch(() => {}); fs.writeFileSync(path.join(root, 'failure.txt'), await page.locator('body').innerText().catch(() => '')); fs.writeFileSync(path.join(root, 'failure.html'), await transcriptBox().innerHTML().catch(() => '')); } if (wire) fs.writeFileSync(path.join(root, 'failure-events.json'), JSON.stringify(wire.events, null, 1));
  console.error(`artifacts: ${root}`);
}).finally(async () => {
  save();
  if (browser) await browser.close();
  for (const child of children.reverse()) await stop(child);
  if (llm) await llm.close();
  fs.rmSync(gatesDir, { recursive: true, force: true });
  clearTimeout(deadline);
});
