// scripts/acceptance/operators/chatFlows.js — /agent#chat 桌面与移动端 Operator 选择持久化、隔离与真实工具执行 E2E（纯函数无 class）。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const pause = (ms) => new Promise((r) => setTimeout(r, ms));

async function until(fn, label, timeout = 25000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    if (await fn()) return;
    await pause(120);
  }
  throw new Error(`timeout: ${label}`);
}

async function selectOperator(page, labelFragment) {
  const select = page.locator('.ant-select').filter({ has: page.getByRole('combobox', { name: '选择 Operator' }) }).first();
  await select.click();
  const opt = page.locator('.oc-chat-operator-dropdown .ant-select-item-option').filter({ hasText: labelFragment }).first();
  await opt.waitFor({ state: 'visible', timeout: 10000 });
  await opt.click();
  await pause(300);
}

async function sendPromptExpect(page, text, expectedSubstr) {
  const box = page.locator('.ant-sender textarea').first();
  await box.waitFor({ state: 'visible' });
  await box.fill(text);
  await box.press('Enter');
  await page.locator('.ant-bubble-list').getByText(expectedSubstr).first().waitFor({ timeout: 25000 });
  await page.locator('.ant-sender-actions-btn-loading-button').waitFor({ state: 'hidden', timeout: 15000 }).catch(() => {});
  await pause(350);
}

async function runDesktopChatE2e(ctx, { base, devName, bobName, dataDir, outDir }) {
  const page = await ctx.newPage();
  page.setDefaultTimeout(25000);
  const errors = [];
  page.on('pageerror', (e) => errors.push(`desktop pageerror: ${e.message}`));
  page.on('console', (m) => { if (m.type() === 'error') errors.push(`desktop console: ${m.text()}`); });

  await page.goto(`${base}/agent#chat`, { waitUntil: 'networkidle' });
  await page.locator('.ant-sender textarea').waitFor({ state: 'visible' });

  // 0. Layout checks:
  //    - Zero top bar inside .oc-chat-main; Operator selector & fullscreen live in .oc-chat-sidebar;
  //    - Zero redundant act/plan Segmented button.
  assert.equal(await page.locator('.oc-chat-main .oc-chat-toolbar').count(), 0, 'main pane must not render a top toolbar');
  assert.equal(await page.locator('.ant-segmented[aria-label="agent 切换"]').count(), 0, 'act/plan Segmented must be removed');
  await page.locator('.oc-chat-sidebar .oc-chat-sidebar-operator [aria-label="选择 Operator"]').waitFor({ state: 'visible' });
  await page.locator('.oc-chat-sidebar [aria-label="全屏显示"]').waitFor({ state: 'visible' });

  // 1. Root warning & fresh TUI thr/ctx status bar check.
  await selectOperator(page, 'root');
  await page.locator('.oc-chat-welcome-root-warn[role="alert"]').waitFor({ state: 'visible' });
  await until(async () => {
    const st = await page.locator('.oc-chat-status-bar').first().innerText().catch(() => '');
    return st.includes('thr') && st.includes('0%') && /ctx \(—\/[0-9.]+[kmbt]?\)/.test(st);
  }, 'bottom status bar shows TUI thr 0% ctx (—/<limit>)');
  await page.screenshot({ path: path.join(outDir, 'e2e-desktop-root-warn.png') });

  // 2. Select newly UI-created devName -> verify root warning clears, /home/<devName> shown, persistence holds!
  await selectOperator(page, devName);
  await until(async () => (await page.locator('.oc-chat-welcome-root-warn').count()) === 0, 'root warn cleared');
  await page.getByText(`/home/${devName}`).first().waitFor();
  const storedId = await page.evaluate(() => localStorage.getItem('oc_chat_operator'));
  assert(storedId && storedId.startsWith('op-'), `expected persisted operator id, got: ${storedId}`);
  assert(page.url().includes(`operator=${encodeURIComponent(storedId)}`), `URL missing operator param: ${page.url()}`);

  // Persistence Check A: Hard reload (F5).
  await page.reload({ waitUntil: 'networkidle' });
  await until(async () => (await page.locator('.oc-op-trigger-text').first().innerText().catch(() => '')).includes(devName), 'persisted after F5');

  // Persistence Check B: Navigate to /project then return to bare /agent#chat (no ?operator=).
  await page.goto(`${base}/project`, { waitUntil: 'networkidle' });
  await page.goto(`${base}/agent#chat`, { waitUntil: 'networkidle' });
  await until(async () => (await page.locator('.oc-op-trigger-text').first().innerText().catch(() => '')).includes(devName), 'persisted across /project -> bare /agent#chat');

  // Persistence Check C: Brand-new tab at bare /agent#chat in same browser context.
  const tab2 = await ctx.newPage();
  await tab2.goto(`${base}/agent#chat`, { waitUntil: 'networkidle' });
  await until(async () => (await tab2.locator('.oc-op-trigger-text').first().innerText().catch(() => '')).includes(devName), 'persisted in new tab');
  await tab2.close();

  // 3. Real bash tool execution through Chat UI under devName:
  //    proves Linux UID == devName, POSIX ACL rw on dataDir succeeds, /root denied!
  const probeFile = path.join(dataDir, 'from-chat-dev.txt');
  const bashCmd = `WHO=$(id -un); printf 'dev_acl_ok' > '${probeFile}' && W=ok || W=fail; ls /root >/dev/null 2>&1 && R=leak || R=denied; printf 'WHO=%s W=%s R=%s' "$WHO" "$W" "$R"`;
  await sendPromptExpect(page, `RUN_BASH:${bashCmd}`, `WHO=${devName} W=ok R=denied`);
  assert.equal(fs.readFileSync(probeFile, 'utf8'), 'dev_acl_ok');
  await until(async () => (await page.locator('.oc-chat-sidebar .ant-conversations-item').count()) === 1, 'dev has 1 dialog');
  // Latest-round-only TUI parity: 2-round bash run returned 18 then 16 tokens -> ctx shows (16/128k), NOT summed 34!
  await until(async () => {
    const st = await page.locator('.oc-chat-status-bar').first().innerText().catch(() => '');
    return st.includes('ctx (16/128k)');
  }, 'bottom status bar shows latest-round ctx (16/128k)');
  // TUI transcript bottom info bar shows lifetime [tok cost 0.001m] (18+16 = 34 tokens floored at 0.001m).
  await until(async () => {
    const ft = await page.locator('.oc-tui-transcript-footer').first().innerText().catch(() => '');
    return ft.includes('[tok cost 0.001m]');
  }, 'transcript footer bar shows [tok cost 0.001m]');
  // TUI function call format: collapsed call row displays executed bash command inline; clicking reveals ONLY result.
  await page.locator('.oc-tui-say-header').first().click();
  await page.locator('.oc-tui-step-row').first().click();
  await page.locator('.oc-tui-calls-header').first().click();
  const toolSummary = await page.locator('.oc-tui-tool-summary').first().innerText();
  assert(toolSummary.includes('id -un'), `expected inline bash command in function call header, got: ${toolSummary}`);
  await page.locator('.oc-tui-tool-name').first().click();
  const toolOut = await page.locator('.oc-tui-tool-output').first().innerText();
  assert(toolOut.includes(`WHO=${devName} W=ok R=denied`), `expected tool output on click, got: ${toolOut}`);
  await page.screenshot({ path: path.join(outDir, 'e2e-desktop-dev-acl-bash.png') });

  // 3b. Double Shift+Tab in plan mode skips 5s countdown and executes immediately (TUI BackTab parity).
  const box = page.locator('.ant-sender textarea').first();
  await box.click();
  await page.keyboard.press('Control+t');
  await until(async () => (await page.locator('.oc-tui-mode-chip').first().innerText().catch(() => '')) === '[plan]', 'switched to plan via Ctrl+T');
  const t0 = Date.now();
  await page.keyboard.press('Shift+Tab');
  const confirmBar = page.locator('[aria-label="clear-confirm"]');
  await confirmBar.waitFor({ state: 'visible', timeout: 5000 });
  assert((await confirmBar.innerText()).includes('Shift+Tab 立即执行'), 'clear confirm bar must advertise Shift+Tab');
  const promptReq = page.waitForRequest((req) => req.method() === 'POST' && req.url().endsWith('/prompt') && (req.postData() || '').includes('/act_clear_context'), { timeout: 3000 });
  await page.keyboard.press('Shift+Tab');
  await promptReq;
  await confirmBar.waitFor({ state: 'hidden', timeout: 3000 });
  const elapsedMs = Date.now() - t0;
  assert(elapsedMs < 4500, `double Shift+Tab must skip 5s countdown, took ${elapsedMs}ms`);
  await until(async () => (await page.locator('.oc-tui-mode-chip').first().innerText().catch(() => '')) === '[act]', 'agent switched plan -> act after double Shift+Tab');
  await page.locator('.ant-sender-actions-btn-loading-button').waitFor({ state: 'hidden', timeout: 15000 }).catch(() => {});
  await pause(250);

  // 4. Switch to bob: dev's dialog must NOT leak; bob creates own dialog.
  await selectOperator(page, bobName);
  await until(async () => (await page.locator('.oc-chat-sidebar .ant-conversations-item').count()) === 0, 'bob isolated from dev');
  await sendPromptExpect(page, 'hello bob isolated', 'E2E_CHAT_OK:hello bob isolated');
  await until(async () => (await page.locator('.oc-chat-sidebar .ant-conversations-item').count()) === 1, 'bob has 1 dialog');

  // 5. Switch back to devName and delete its dialog cleanly via UI hover menu + confirm modal.
  await selectOperator(page, devName);
  await until(async () => (await page.locator('.oc-chat-sidebar .ant-conversations-item').count()) === 1, 'dev dialog restored');
  const item = page.locator('.oc-chat-sidebar .ant-conversations-item').first();
  await item.hover();
  await item.locator('.ant-conversations-item-menu-icon, button[aria-label*="操作"], .anticon-ellipsis').first().click({ force: true });
  await page.getByRole('menuitem', { name: /删除/ }).click();
  await page.locator('.ant-modal-confirm-btns button.ant-btn-dangerous, .ant-modal-footer button.ant-btn-dangerous').last().click();
  await until(async () => (await page.locator('.oc-chat-sidebar .ant-conversations-item').count()) === 0, 'dev dialog deleted');

  await page.close();
  assert.equal(errors.length, 0, errors.join('\n'));
  return { passed: true, persistedOperatorId: storedId, bashAclProof: `WHO=${devName} W=ok R=denied` };
}

async function runMobileChatE2e(browser, { base, token, devName, outDir }) {
  const ctx = await browser.newContext({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
    deviceScaleFactor: 2,
  });
  await ctx.addInitScript((tok) => localStorage.setItem('oc_token', tok), token);
  const page = await ctx.newPage();
  page.setDefaultTimeout(25000);
  const errors = [];
  page.on('pageerror', (e) => errors.push(`mobile pageerror: ${e.message}`));
  page.on('console', (m) => { if (m.type() === 'error') errors.push(`mobile console: ${m.text()}`); });

  await page.goto(`${base}/agent#chat`, { waitUntil: 'networkidle' });
  await page.locator('.ant-sender textarea').waitFor({ state: 'visible' });
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  assert(overflow <= 1, `mobile horizontal overflow: ${overflow}px`);

  // Pick devName via mobile quick settings sheet, then hard reload to verify mobile persistence!
  await page.getByRole('button', { name: '会话快捷设置' }).click();
  await page.getByText('Operator 与模式设置').waitFor({ state: 'visible' });
  await selectOperator(page, devName);
  await page.keyboard.press('Escape');
  await pause(250);
  await page.reload({ waitUntil: 'networkidle' });
  await until(async () => (await page.getByRole('button', { name: '会话快捷设置' }).innerText().catch(() => '')).includes(devName), 'mobile persisted devName after reload');

  // Switch to root and verify mobile root warning + fullscreen focus keeps 会话 drawer.
  await page.getByRole('button', { name: '会话快捷设置' }).click();
  await selectOperator(page, 'root');
  await page.keyboard.press('Escape');
  await pause(250);
  await page.locator('.oc-chat-welcome-root-warn[role="alert"]').waitFor({ state: 'visible' });
  await page.getByRole('button', { name: '全屏显示' }).click();
  await until(async () => page.url().includes('fullscreen=1'), 'mobile fullscreen synced');
  await page.getByRole('button', { name: /会话/ }).first().waitFor({ state: 'visible' });
  await page.screenshot({ path: path.join(outDir, 'e2e-mobile-fullscreen-root.png') });

  await ctx.close();
  assert.equal(errors.length, 0, errors.join('\n'));
  return { passed: true, overflowPx: overflow };
}

module.exports = { runDesktopChatE2e, runMobileChatE2e };
