// scripts/acceptance/operators/webui.js — 真实 opencoder-server + opencoder-agent +
// Playwright (Chromium) 端到端全功能验收编排器（纯函数无 class）：
//   1. /admin#operators UI 抽屉完整 CRUD（root 保护、创建含 POSIX ACL + eBPF L4/L7、热更新、审计抽屉、purge_home 删除）；
//   2. /agent#chat 桌面端（实时可见、F5/跨页/新标签页持久化、真实 bash 验 Linux UID + ACL 读写 + /root 阻断、会话隔离与删除）；
//   3. /agent#chat 移动端 390×844（零横向溢出、快捷抽屉切号与刷新持久化、root 警示、全屏任务抽屉）。
const { spawn, execFileSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const { chromium } = require('../../../crates/web/spa/node_modules/playwright-core');
const { createOperatorTestLlm } = require('./devLlm');
const { runAdminOperatorUiCreateAndEdit, runAdminOperatorUiDeleteWithPurge } = require('./adminFlows');
const { runDesktopChatE2e, runMobileChatE2e } = require('./chatFlows');

const args = process.argv.slice(2);
const option = (k) => { const i = args.indexOf(k); return i >= 0 ? args[i + 1] : undefined; };
const bin = path.resolve(process.env.PLATFORM_BIN_DIR || path.join(__dirname, '../../../target/debug'));
const outDir = option('--output') ? path.resolve(option('--output')) : fs.mkdtempSync(path.join(os.tmpdir(), 'opencoder-op-e2e-'));
fs.mkdirSync(outDir, { recursive: true, mode: 0o700 });

const tag = crypto.randomBytes(3).toString('hex');
const devName = `dev-e2e-${tag}`;
const bobName = `bob-e2e-${tag}`;
const dataDir = `/tmp/opencoder-e2e-data-${tag}`;
const cgroupDir = `/sys/fs/cgroup/opencoder-ui-${tag}`;
const pinDir = `/sys/fs/bpf/opencoder-ui-${tag}`;
const token = crypto.randomBytes(24).toString('hex');
const children = [];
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
  for (const user of [devName, bobName]) {
    try { execFileSync('userdel', ['-r', user], { stdio: 'ignore' }); } catch {}
    try { fs.rmSync(`/home/${user}`, { recursive: true, force: true }); } catch {}
  }
  try { fs.rmSync(dataDir, { recursive: true, force: true }); } catch {}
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

async function main() {
  fs.mkdirSync(cgroupDir, { recursive: true });
  fs.mkdirSync(dataDir, { recursive: true, mode: 0o700 });
  fs.chmodSync(dataDir, 0o700);

  const llm = createOperatorTestLlm();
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
      ['--remote', base, '--token', token, '--name', 'node-e2e', '--workdir', nodeDir, '--data-dir', path.join(nodeDir, 'state')],
      nodeDir,
      { OPENCODER_EBPF_CGROUP_PATH: cgroupDir, OPENCODER_EBPF_PIN_DIR: pinDir },
    );

    let nodeId = '';
    await until(async () => {
      const r = await apiReq(base, 'GET', '/api/nodes');
      const found = (r.body?.nodes || []).find((n) => n.name === 'node-e2e' && n.online && n.snapshot?.ready);
      if (found) { nodeId = found.id; return true; }
      return false;
    }, 'node-e2e ready');

    // Provision sibling bob via API to test cross-operator chat isolation.
    const bobRes = await apiReq(base, 'POST', `/api/nodes/${nodeId}/operators`, {
      name: bobName,
      linux_username: bobName,
      egress_policy: { mode: 'deny_all' },
    });
    assert.equal(bobRes.status, 200, `create bob failed: ${JSON.stringify(bobRes)}`);

    browser = await chromium.launch({
      executablePath: process.env.CHROME_PATH || '/usr/bin/google-chrome',
      args: ['--no-sandbox', '--disable-dev-shm-usage'],
    });
    const desktopCtx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await desktopCtx.addInitScript((tok) => localStorage.setItem('oc_token', tok), token);
    const adminPage = await desktopCtx.newPage();
    adminPage.setDefaultTimeout(25000);
    adminPage.e2eBase = base;

    report.scenarios.adminCreateEditAudit = await runAdminOperatorUiCreateAndEdit(adminPage, { opName: devName, dataDir, outDir });
    report.scenarios.desktopChatAndPersistence = await runDesktopChatE2e(desktopCtx, { base, devName, bobName, dataDir, outDir });
    report.scenarios.mobileChatAndPersistence = await runMobileChatE2e(browser, { base, token, devName, outDir });
    report.scenarios.adminDeletePurge = await runAdminOperatorUiDeleteWithPurge(adminPage, { opName: devName });

    await desktopCtx.close();
    await apiReq(base, 'DELETE', `/api/nodes/${nodeId}/operators/${bobRes.body.id}?purge_home=true`);

    report.passed = true;
    save();
    console.log('OPERATORS_FULL_E2E_PASS', outDir);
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
