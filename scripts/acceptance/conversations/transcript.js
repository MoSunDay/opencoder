// conversations/transcript.js — Web transcript rendering acceptance against a
// REAL opencoder-server + opencoder-agent node whose model is the scripted
// loopback LLM (llmScript.js). Mirrors the TUI lifecycle pinned in
// features/changelog/2026-11-30/spa-tui-render-parity.md and checks every
// intermediate state IN THE BROWSER while the model is held at a gate:
//   ladder      first in-flight step → no `N Steps` row, live region only;
//               one settled step → `1 Step` + live region; first non-blank Say
//               chunk → ladder + region retire, raw Say streams; done →
//               `2 Steps` + Say, drill-down to Step(1)/Step(2).
//   switch      model switch mid-run → QUEUED for the next request (200
//               {ok, model, queued:true}): the modal closes by itself, the
//               notice says 模型将在下一次请求生效, the turn and the typed draft
//               carry on and nothing is announced yet. Once the in-flight
//               request completes, the runner's boundary applies the pick
//               BEFORE `done`: durable `model_switched` (bare id, no marker);
//               the next turn's request runs on the new model. The live-only
//               `model_override_applied` receipt (toast 模型已生效) is NOT on
//               this feed: a node-owned session's stream is the platform's
//               poll of persisted pages, with no live channel. An idle pick
//               applies at once (200, notice 模型已切换). No `model → X` marker
//               ever lands.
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
// A follow-up turn cannot be recorded that way: opened while the execution is
// idle, the page poll behind the stream reports `finished` at once and the
// recorder only ever sees `stream_end`. Read the turn's rows back instead
// through the same paged read (`/api/executions/:id/events-page`, the
// source of that stream) after the cursor, until a page reports no more.
async function rowsAfter(id, after) {
  const rows = [];
  for (;;) {
    const reply = await ui.api(page, `/api/executions/${id}/events-page?after=${after}`);
    assert.equal(reply.status, 200, `events-page after ${after}: ${reply.status} ${JSON.stringify(reply.body)}`);
    rows.push(...reply.body.events);
    if (!reply.body.more) return rows;
    after = rows[rows.length - 1].seq;
  }
}
// Every failed /api/ response is an acceptance failure: no scenario provokes
// a refused request any more (a mid-run model pick is queued, not refused).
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
// Confirm a pick inside the toolbar modal; resolves to the POST /model response.
async function pickModel(modal, id, value = 'alt/alt-model') {
  await modal.getByText(value, { exact: true }).click();
  const [response] = await Promise.all([
    page.waitForResponse((r) => r.url().endsWith(`/api/sessions/${id}/model`) && r.request().method() === 'POST'),
    modal.getByRole('button', { name: /^确\s*定$/ }).click(),
  ]);
  return response;
}
const frameData = (row) => JSON.parse(row.data || '{}');
const lastOf = (kinds, kind) => kinds.lastIndexOf(kind);
// The run must look untouched right after the pick: execution still running,
// one user echo (no transcript reset), stop button in the composer, draft intact.
async function assertRunUndisturbed(id, draft) {
  const status = (await ui.api(page, `/api/executions/${id}`)).body.execution.status;
  assert(!['idle', 'done'].includes(status), `the turn keeps running: ${status}`);
  assert.equal(await list().locator('.ant-bubble-end').count(), 1, 'the user echo is still one bubble (no transcript reset)');
  await page.locator('.ant-sender-actions-btn-loading-button').waitFor();
  assert.equal(await sender().inputValue(), draft, 'the typed draft survives the pick');
  return status;
}

async function switchModel() {
  await ui.enter(page, base, 'operator', 'node-a');
  const id = await send('e2e-switch-first');
  const first = await wireTurn(id);
  await llm.reached('switch:round');
  // 1. a pick while the turn runs is QUEUED for the next request (TUI /model
  //    parity, api_model.rs): 200 {ok, queued:true}, the modal closes by
  //    itself, the notice announces the deferral and the run is untouched —
  //    nothing announced on the wire, no marker in the transcript.
  const draft = 'e2e-switch-draft';
  await sender().fill(draft);
  const modal = await openModelModal();
  fs.writeFileSync(path.join(root, 'switch-0-modal.html'), await modal.innerHTML());
  const queued = await pickModel(modal, id);
  const queuedBody = await queued.json();
  assert.equal(queued.status(), 200, `switch while running is queued, not refused: ${queued.status()} ${JSON.stringify(queuedBody)}`);
  assert.deepEqual(queuedBody, { ok: true, model: 'alt/alt-model', queued: true }, 'queued pick receipt');
  await modal.waitFor({ state: 'hidden' });
  const notice = page.locator('.fleet-notice');
  await notice.getByText('模型将在下一次请求生效: alt/alt-model').waitFor();
  assert(!(await notice.innerText()).includes('模型已切换'), 'a queued pick is not announced as applied');
  const held = await assertRunUndisturbed(id, draft);
  assert(!first.kinds().includes('model_switched'), 'nothing announced while the request is in flight');
  const queuedText = await evidence('switch-1-queued-while-running');
  assert(!/(model|agent) →/.test(queuedText), 'no model/agent switch marker in the transcript');
  // 2. the held request completes: the runner's first drain point applies the
  //    pick (runner/mod.rs) BEFORE `done` and announces it through the one
  //    durable frame, `model_switched` (bare id). The receipt
  //    `model_override_applied` is live-only (is_ephemeral_frame, never
  //    persisted) and this topology carries NO live channel to the browser:
  //    a node-owned session's /api/sessions/:id/events is the platform's
  //    poll of persisted event pages (control/src/api/stream.rs →
  //    worker query::events → store.events_page), so the receipt — and the
  //    模型已生效 toast it drives (chat/modelNotice.js) — is observable only
  //    on a server-local drain feed, never here. The transcript just carries
  //    the answer: reduce.js folds `model_switched` without a marker, and the
  //    queued notice is neither replaced nor turned into a failure.
  llm.release('switch:round');
  await settled(id);
  await first.pump;
  const kinds = first.kinds();
  const at = lastOf(kinds, 'model_switched');
  assert(at >= 0, `the boundary announces the applied pick: ${kinds}`);
  assert.equal(kinds.filter((k) => k === 'model_switched').length, 1, 'announced exactly once');
  assert(at > lastOf(kinds, 'text_delta'), 'announced after the in-flight request completed');
  assert(kinds.includes('done') && at < lastOf(kinds, 'done'), 'announced before the terminal done frame');
  const announced = frameData(first.events[at]);
  assert.deepEqual(announced, { model: 'alt-model' }, 'the durable announcement carries the bare id');
  const receipts = first.events.filter((row) => row.event === 'model_override_applied');
  assert.deepEqual(receipts, [], 'the live-only receipt never lands on the persisted-page feed of a node-owned session');
  assert.equal(await notice.innerText(), '模型将在下一次请求生效: alt/alt-model', 'no applied / failed notice replaces the queued one');
  // The page's own feed is the same page poll: give it time to render the
  // sealed turn before the transcript is read.
  await until(async () => (await transcriptBox().innerText()).includes('e2e-switch-first-answer'), 'the held turn lands in the transcript');
  await page.locator('.ant-sender-actions-btn-loading-button').waitFor({ state: 'hidden' });
  const appliedText = await evidence('switch-2-applied-after-release');
  assert(appliedText.includes('e2e-switch-first-answer'), 'the held turn landed whole');
  assert(!appliedText.includes(draft), 'the draft was never sent');
  assert(!/(model|agent) →/.test(appliedText), 'no marker when the pick applies');
  // 3. the next turn runs on the new model; both answers, still no marker,
  //    and the pick is announced exactly once (not again at the next turn).
  await send('e2e-switch-second', id);
  await settled(id);
  await until(async () => (await transcriptBox().innerText()).includes('e2e-switch-second-answer'), 'the follow-up turn lands in the transcript');
  await page.locator('.ant-sender-actions-btn-loading-button').waitFor({ state: 'hidden' });
  const text = await evidence('switch-3-next-turn-sealed');
  assert(text.includes('e2e-switch-first-answer') && text.includes('e2e-switch-second-answer'), 'both turns landed');
  assert(!/(model|agent) →/.test(text), 'no model/agent switch marker in the transcript');
  const rows = await rowsAfter(id, lastSeq(first));
  const second = tally(rows.map((row) => row.kind));
  const secondText = rows.filter((row) => row.kind === 'text_delta').map((row) => row.data.text || '').join('');
  assert(secondText.includes('e2e-switch-second-answer'), `the follow-up turn's rows follow the cursor: ${JSON.stringify(rows)}`);
  assert.equal(second.done, 1, 'the follow-up turn sealed exactly once');
  assert(!rows.some((row) => row.kind === 'model_switched'), 'the queued pick is announced once, at its boundary');
  // the wire carries the bare model id (provider prefix stripped): each turn
  // ran on the model its own request was built with
  const requests = llm.requests.filter((r) => r.kind === 'switch');
  const modelOf = (turn) => { const r = requests.find((x) => x.turn === turn); return r && r.model; };
  assert.equal(modelOf('first'), 'model', `the held turn kept the model it started with: ${JSON.stringify(requests)}`);
  assert.equal(modelOf('second'), 'alt-model', `the turn after the switch uses the new model: ${JSON.stringify(requests)}`);
  // 4. an idle pick applies at once: 200 {ok, model} without `queued`, and the
  //    session row already carries it (api_model.rs idle path).
  const idleModal = await openModelModal();
  const idle = await pickModel(idleModal, id, 'fixture/model');
  assert(idle.ok(), `idle switch: ${idle.status()} ${await idle.text()}`);
  assert.deepEqual(await idle.json(), { ok: true, model: 'fixture/model' }, 'idle pick receipt (no queued flag)');
  await idleModal.waitFor({ state: 'hidden' });
  await page.getByText('模型已切换: fixture/model').waitFor();
  const snapshot = await ui.api(page, `/api/sessions/${id}`);
  assert.equal(snapshot.body.draining, false, 'the session is idle at the pick');
  assert.equal(snapshot.body.meta.model, 'fixture/model', 'the idle pick is persisted on the session row');
  report.scenarios.switch = {
    session: id, status_while_held: held, queued: queuedBody, announced, applied_receipts: receipts.length,
    models: requests.map((r) => r.model), events: { first: tally(kinds), second },
  };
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
  // snapshot rebuild (transcript_reset) folds it: collapsed, summarized head dropped.
  // The collapsed header can surface from the live fold (the `compaction` frame
  // seals the streaming block in place) BEFORE the snapshot rebuild lands, and
  // the transcript converges on the rebuilt turns only once that rebuild is
  // applied — so wait for it to settle (a twin that survives it still fails,
  // after the timeout).
  await block().getByText(/^📝 Compaction \(\d+ lines\)$/).waitFor();
  await until(async () => (await block().count()) === 1 && (await blockBody().count()) === 0, 'no replay twin after the rebuild');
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
