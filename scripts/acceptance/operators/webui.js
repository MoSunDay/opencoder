// scripts/acceptance/operators/webui.js — 真实 opencoder-server + opencoder-agent +
// Playwright (Chromium) 桌面端 (1440x900) 与移动端 (390x844) 全链路 Operator 验收脚本（纯函数无 class）。
// 覆盖：/admin#operators 列表/内置 root 保护/审计抽屉 + /agent#chat 选择器切换/root 警告/
// 会话隔离/提交/删除 + 390px 移动端零溢出/底部快捷设置切号/全屏任务抽屉。
const { spawn, execFileSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const { chromium } = require('../../../crates/web/spa/node_modules/playwright-core');
const { createScriptedLlm } = require('../conversations/llmScript');

const args = process.argv.slice(2);
const option = (k) => { const i = args.indexOf(k); return i >= 0 ? args[i + 1] : undefined; };
const bin = path.resolve(process.env.PLATFORM_BIN_DIR || path.join(__dirname, '../../../target/debug'));
const outDir = option('--output') ? path.resolve(option('--output')) : fs.mkdtempSync(path.join(os.tmpdir(), 'opencoder-op-webui-'));
fs.mkdirSync(outDir, { recursive: true, mode: 0o700 });
const gatesDir = `${outDir}-gates`;
fs.mkdirSync(gatesDir, { recursive: true, mode: 0o755 });

const tag = crypto.randomBytes(4).toString('hex');
const aliceUser = `op-ui-a-${tag}`;
const bobUser = `op-ui-b-${tag}`;
const cgroupDir = `/sys/fs/cgroup/opencoder-ui-${tag}`;
const pinDir = `/sys/fs/bpf/opencoder-ui-${tag}`;
const token = crypto.randomBytes(24).toString('hex');
const children = [];
const errors = [];
const report = { started: new Date().toISOString(), outDir, scenarios: {} };
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
const save = () => fs.writeFileSync(path.join(outDir, 'result.json'), JSON.stringify(report, null, 2));

async function until(fn, label, timeout = 30000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    if (await fn()) return;
    await pause(120);
  }
  throw new Error(`timeout: ${label}`);
}

function spawnBin(name, argv, cwd, extraEnv = {}) {
  const logPath = path.join(outDir, `${name}-${children.length}.log`);
  const fd = fs.openSync(logPath, 'w');
  const child = spawn(path.join(bin, name), argv, {
    cwd,
    stdio: ['ignore', fd, fd],
    env: {
      ...process.env,
      HOME: outDir,
      XDG_CONFIG_HOME: path.join(outDir, 'config'),
      XDG_DATA_HOME: path.join(outDir, 'data'),
      ...extraEnv,
    },
  });
  fs.closeSync(fd);
  child.logPath = logPath;
  children.push(child);
  return child;
}

async function stopChild(child) {
  if (!child || child.exitCode !== null || child.signalCode) return;
  child.kill('SIGTERM');
  const end = Date.now() + 15000;
  while (child.exitCode === null && child.signalCode === null && Date.now() < end) await pause(100);
  if (child.exitCode === null && !child.signalCode) child.kill('SIGKILL');
}

function cleanupHostArtifacts() {
  for (const user of [aliceUser, bobUser]) {
    try { execFileSync('userdel', ['-r', user], { stdio: 'ignore' }); } catch {}
    try { fs.rmSync(`/home/${user}`, { recursive: true, force: true }); } catch {}
  }
  try {
    if (fs.existsSync(pinDir)) {
      for (const f of fs.readdirSync(pinDir)) fs.rmSync(path.join(pinDir, f), { force: true });
      fs.rmdirSync(pinDir);
    }
  } catch {}
  try { if (fs.existsSync(cgroupDir)) fs.rmdirSync(cgroupDir); } catch {}
}

async function apiReq(base, method, route, body) {
  const res = await fetch(`${base}${route}`, {
    method,
    headers: {
      authorization: `Bearer ${token}`,
      ...(body !== undefined ? { 'content-type': 'application/json' } : {}),
    },
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  let parsed = null;
  try { parsed = JSON.parse(text); } catch { parsed = text; }
  return { status: res.status, body: parsed };
}

async function selectOperator(page, labelFragment) {
  const select = page.locator('.ant-select').filter({ has: page.getByRole('combobox', { name: '选择 Operator' }) }).first();
  await select.click();
  const opt = page.locator('.oc-chat-operator-dropdown .ant-select-item-option').filter({ hasText: labelFragment }).first();
  await opt.waitFor({ state: 'visible', timeout: 10000 });
  await opt.click();
  await pause(300);
}

async function sendPromptAndWait(page, text) {
  const box = page.locator('.ant-sender textarea').first();
  await box.waitFor({ state: 'visible' });
  await box.fill(text);
  await box.press('Enter');
  await page.locator('.ant-bubble-list').getByText('e2e-unscripted-answer').first().waitFor({ timeout: 25000 });
  await page.locator('.ant-sender-actions-btn-loading-button').waitFor({ state: 'hidden', timeout: 15000 }).catch(() => {});
  await pause(350);
}

async function runDesktopChecks(browser, base, nodeId, aliceOp, bobOp) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(25000);
  page.on('pageerror', (e) => errors.push(`desktop pageerror: ${e.message}`));
  page.on('console', (m) => { if (m.type() === 'error') errors.push(`desktop console: ${m.text()}`); });
  await page.addInitScript((tok) => localStorage.setItem('oc_token', tok), token);

  // 1. /admin#operators panel verification (root protected, custom listed, audit drawer live eBPF).
  await page.goto(`${base}/admin#operators`, { waitUntil: 'networkidle' });
  await page.getByText('内置不可删').first().waitFor();
  await page.getByText(aliceUser).first().waitFor();
  await page.getByText(bobUser).first().waitFor();
  const rootRow = page.locator('tr', { hasText: '内置不可删' }).first();
  assert.equal(await rootRow.getByRole('button', { name: '编辑' }).count(), 0, 'root must not show Edit');
  assert.equal(await rootRow.getByRole('button', { name: '删除' }).count(), 0, 'root must not show Delete');

  const aliceRow = page.locator('tr', { hasText: aliceUser }).first();
  await aliceRow.getByRole('button', { name: '审计' }).click();
  await page.getByText(`eBPF 隔离状态与审计`).waitFor();
  await page.getByText('ebpf-co-re-aya').waitFor();
  await page.screenshot({ path: path.join(outDir, 'desktop-admin-operators.png') });
  await page.keyboard.press('Escape');
  await pause(250);
  report.scenarios.adminOperators = { passed: true };

  // 2. /agent#chat desktop: root warning, alice/bob isolation, submit & delete session.
  await page.goto(`${base}/agent#chat`, { waitUntil: 'networkidle' });
  await page.locator('.ant-sender textarea').waitFor({ state: 'visible' });

  await selectOperator(page, 'root');
  await page.locator('.oc-chat-welcome-root-warn[role="alert"]').waitFor({ state: 'visible' });
  await page.screenshot({ path: path.join(outDir, 'desktop-chat-root-warning.png') });

  await selectOperator(page, aliceUser);
  await until(async () => (await page.locator('.oc-chat-welcome-root-warn').count()) === 0, 'root warn cleared');
  assert(page.url().includes(`operator=${encodeURIComponent(aliceOp.id)}`), `URL missing alice operator: ${page.url()}`);
  await page.getByText(`/home/${aliceUser}`).first().waitFor();
  await sendPromptAndWait(page, 'hello from alice operator');
  await until(async () => (await page.locator('.oc-chat-sidebar .ant-conversations-item').count()) === 1, 'alice has 1 dialog');
  await page.screenshot({ path: path.join(outDir, 'desktop-chat-alice-session.png') });

  // Switch to bob: alice's session must NOT appear in bob's sidebar!
  await selectOperator(page, bobUser);
  await until(async () => (await page.locator('.oc-chat-sidebar .ant-conversations-item').count()) === 0, 'bob isolated from alice dialogs');
  await sendPromptAndWait(page, 'hello from bob operator');
  await until(async () => (await page.locator('.oc-chat-sidebar .ant-conversations-item').count()) === 1, 'bob has 1 dialog');

  // Switch back to alice and delete alice's session via UI.
  await selectOperator(page, aliceUser);
  await until(async () => (await page.locator('.oc-chat-sidebar .ant-conversations-item').count()) === 1, 'alice dialog restored');
  const item = page.locator('.oc-chat-sidebar .ant-conversations-item').first();
  await item.hover();
  const moreBtn = item.locator('.ant-conversations-item-menu-icon, button[aria-label*="操作"], .anticon-ellipsis').first();
  await moreBtn.click({ force: true });
  await page.getByRole('menuitem', { name: /删除/ }).click();
  await page.locator('.ant-modal-confirm-btns button.ant-btn-dangerous, .ant-modal-footer button.ant-btn-dangerous').last().click();
  await until(async () => (await page.locator('.oc-chat-sidebar .ant-conversations-item').count()) === 0, 'alice dialog deleted');
  report.scenarios.desktopChat = { passed: true, nodeId, aliceId: aliceOp.id, bobId: bobOp.id };
  await page.close();
}

async function runMobileChecks(browser, base, aliceOp) {
  const page = await browser.newPage({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
    deviceScaleFactor: 2,
  });
  page.setDefaultTimeout(25000);
  page.on('pageerror', (e) => errors.push(`mobile pageerror: ${e.message}`));
  page.on('console', (m) => { if (m.type() === 'error') errors.push(`mobile console: ${m.text()}`); });
  await page.addInitScript((tok) => localStorage.setItem('oc_token', tok), token);

  await page.goto(`${base}/agent#chat?operator=${encodeURIComponent(aliceOp.id)}`, { waitUntil: 'networkidle' });
  await page.locator('.ant-sender textarea').waitFor({ state: 'visible' });
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  assert(overflow <= 1, `mobile horizontal overflow: ${overflow}px`);

  // Open mobile quick settings sheet, switch to root, verify warning + fullscreen keeps 会话 drawer.
  await page.getByRole('button', { name: '会话快捷设置' }).click();
  await page.getByText('Operator 与模式设置').waitFor({ state: 'visible' });
  await selectOperator(page, 'root');
  await page.keyboard.press('Escape');
  await pause(250);
  await page.locator('.oc-chat-welcome-root-warn[role="alert"]').waitFor({ state: 'visible' });

  await page.getByRole('button', { name: '全屏显示' }).click();
  await until(async () => page.url().includes('fullscreen=1'), 'mobile fullscreen url synced');
  await page.getByRole('button', { name: /会话/ }).first().waitFor({ state: 'visible' });
  await page.screenshot({ path: path.join(outDir, 'mobile-chat-fullscreen-root.png') });
  report.scenarios.mobileChat = { passed: true, overflowPx: overflow };
  await page.close();
}

async function main() {
  fs.mkdirSync(cgroupDir, { recursive: true });
  const llm = createScriptedLlm({ gatesDir });
  const llmBase = await llm.listen();

  const serverDir = path.join(outDir, 'server');
  const nodeDir = path.join(outDir, 'node');
  fs.mkdirSync(serverDir, { recursive: true });
  fs.mkdirSync(nodeDir, { recursive: true });
  const cfg = JSON.stringify({
    providers: { fixture: { base_url: llmBase, api_key: crypto.randomBytes(12).toString('hex') } },
    model: 'fixture/model',
    cache_salt: false,
  });
  fs.writeFileSync(path.join(serverDir, 'opencoder.json'), cfg, { mode: 0o600 });
  fs.writeFileSync(path.join(nodeDir, 'opencoder.json'), cfg, { mode: 0o600 });

  let base = '';
  let browser = null;
  try {
    const server = spawnBin('opencoder-server', ['--workdir', serverDir, '--port', '0', '--token', token], serverDir);
    await until(() => {
      if (server.exitCode !== null) throw new Error(`server exited: ${fs.readFileSync(server.logPath, 'utf8')}`);
      const m = fs.readFileSync(server.logPath, 'utf8').match(/listening on (http:\/\/127\.0\.0\.1:\d+)/);
      if (m) { base = m[1]; return true; }
      return false;
    }, 'server listening');

    spawnBin(
      'opencoder-agent',
      ['--remote', base, '--token', token, '--name', 'node-ui', '--workdir', nodeDir, '--data-dir', path.join(nodeDir, 'state')],
      nodeDir,
      { OPENCODER_EBPF_CGROUP_PATH: cgroupDir, OPENCODER_EBPF_PIN_DIR: pinDir },
    );

    let nodeId = '';
    await until(async () => {
      const r = await apiReq(base, 'GET', '/api/nodes');
      const found = (r.body?.nodes || []).find((n) => n.name === 'node-ui' && n.online && n.snapshot?.ready);
      if (found) { nodeId = found.id; return true; }
      return false;
    }, 'node-ui ready');

    const a = await apiReq(base, 'POST', `/api/nodes/${nodeId}/operators`, {
      name: aliceUser,
      linux_username: aliceUser,
      egress_policy: { mode: 'deny_all' },
    });
    assert.equal(a.status, 200, `create alice failed: ${JSON.stringify(a)}`);
    const b = await apiReq(base, 'POST', `/api/nodes/${nodeId}/operators`, {
      name: bobUser,
      linux_username: bobUser,
      egress_policy: {
        mode: 'enforced',
        l4: { cidrs: ['192.0.2.0/24'], ports: [{ start: 443, end: 443 }], proto: 'tcp', allow_dns: true, block_private_ssrf: true, block_quic: true },
        l7: [{ hosts: ['api.example.com'], methods: ['GET'], path_prefixes: ['/v1/'], protocols: ['http1', 'http2'], tls_mode: 'sni_only' }],
      },
    });
    assert.equal(b.status, 200, `create bob failed: ${JSON.stringify(b)}`);

    browser = await chromium.launch({
      executablePath: process.env.CHROME_PATH || '/usr/bin/google-chrome',
      args: ['--no-sandbox', '--disable-dev-shm-usage'],
    });
    await runDesktopChecks(browser, base, nodeId, a.body, b.body);
    await runMobileChecks(browser, base, a.body);

    assert.equal(errors.length, 0, `browser errors:\n${errors.join('\n')}`);
    report.passed = true;
    save();
    console.log('OPERATORS_WEBUI_ACCEPTANCE_PASS', outDir);

    // Cleanly delete custom operators through real API before teardown.
    await apiReq(base, 'DELETE', `/api/nodes/${nodeId}/operators/${a.body.id}?purge_home=true`);
    await apiReq(base, 'DELETE', `/api/nodes/${nodeId}/operators/${b.body.id}?purge_home=true`);
  } finally {
    if (browser) await browser.close().catch(() => {});
    for (const c of children) await stopChild(c).catch(() => {});
    await llm.close().catch(() => {});
    cleanupHostArtifacts();
  }
}

main().catch((e) => {
  report.passed = false;
  report.error = String(e?.stack || e);
  save();
  console.error(e);
  process.exit(1);
});
