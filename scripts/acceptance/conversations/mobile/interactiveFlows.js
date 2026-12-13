// conversations/mobile/interactiveFlows.js — 队列重排/删/立即吸收、QuestionModal 底部 Sheet、SubagentViewModal 全屏 Steering 与断网/切后台自动恢复（纯函数，无 class）。
const assert = require('node:assert/strict');
const ui = require('../support');

async function startNewMobileSession(page, prompt) {
  const trigger = page.locator('.oc-chat-sidebar-trigger');
  await trigger.click();
  await page.locator('.oc-chat-drawer').waitFor({ state: 'visible' });
  const resetBtn = page.locator('.oc-chat-drawer .oc-chat-reset-draft-btn');
  if (await resetBtn.count()) {
    await resetBtn.click();
  } else {
    await page.keyboard.press('Escape');
  }
  await page.locator('.oc-chat-drawer').waitFor({ state: 'detached' });
  await page.waitForFunction(() => document.querySelectorAll('.ant-bubble-start').length === 0);
  const textarea = page.locator('.ant-sender textarea');
  await textarea.fill(prompt);
  const createResp = page.waitForResponse((r) => new URL(r.url()).pathname === '/api/sessions' && r.request().method() === 'POST');
  await page.locator('.oc-chat-send-btn').click();
  const resp = await createResp;
  assert(resp.ok(), `create session failed: ${resp.status()}`);
  return (await resp.json()).id;
}

async function verifyQueueLifecycle(page, llm, evidence) {
  const sid = await startNewMobileSession(page, 'e2e-hold-queue');
  await llm.reached('hold:queue');

  const textarea = page.locator('.ant-sender textarea');
  // Queue 2 items via TUI Tab hotkey (redundant 排队 button removed)
  for (const text of ['mobile-q-first', 'mobile-q-second']) {
    await textarea.fill(text);
    const queued = page.waitForResponse((r) => new URL(r.url()).pathname === `/api/sessions/${sid}/prompt` && r.request().method() === 'POST');
    await textarea.press('Tab');
    assert((await queued).ok(), `queue POST failed for ${text}`);
  }

  // Expand QueuePanel, verify 2 rows, reorder second up, delete the lower row, then steer!
  const panel = page.locator('.oc-queue-panel');
  await panel.waitFor({ state: 'visible' });
  await panel.getByText('queue 2').waitFor({ state: 'visible' });
  const toggleText = (await panel.locator('.oc-queue-toggle-btn').innerText()).trim();
  if (toggleText.includes('展开')) {
    await panel.locator('.oc-queue-header').click();
  }
  await page.waitForFunction(() => document.querySelectorAll('.oc-queue-row').length === 2);

  // Move 2nd item up so order becomes [mobile-q-second, mobile-q-first]
  const reordered = page.waitForResponse((r) => new URL(r.url()).pathname === `/api/sessions/${sid}/inputs/reorder` && r.request().method() === 'POST');
  await panel.locator('.oc-queue-row').nth(1).getByRole('button', { name: '上移' }).click();
  assert((await reordered).ok(), 'queue reorder failed');
  await page.waitForFunction(() => document.querySelectorAll('.oc-queue-row-text')[0]?.textContent.includes('mobile-q-second'));

  // Delete 2nd row (mobile-q-first)
  const deleted = page.waitForResponse((r) => /\/api\/sessions\/[^/]+\/inputs\/\d+$/.test(new URL(r.url()).pathname) && r.request().method() === 'DELETE');
  await panel.locator('.oc-queue-row').nth(1).getByRole('button', { name: '移除' }).click();
  assert((await deleted).ok(), 'queue delete failed');
  await page.waitForFunction(() => document.querySelectorAll('.oc-queue-row').length === 1);
  await evidence('mobile-queue-panel');

  // Trigger 「立即吸收」 (steer) → cancels hold:queue and runs mobile-q-second immediately!
  const steered = page.waitForResponse((r) => new URL(r.url()).pathname === `/api/sessions/${sid}/steer` && r.request().method() === 'POST');
  await panel.getByRole('button', { name: '立即吸收' }).click();
  assert((await steered).ok(), 'queue steer failed');
  llm.release('hold:queue');

  const answered = await ui.answer(page, sid, 'e2e-followup-ok:mobile-q-second');
  return { sessionId: sid, reordered: true, deleted: true, steered: true, reply: answered.visible_reply };
}

async function verifyQuestionBottomSheet(page, evidence) {
  const sid = await startNewMobileSession(page, 'e2e-question');
  const sheet = page.locator('.oc-chat-bottom-sheet.oc-question-sheet .ant-drawer-content-wrapper');
  await sheet.waitFor({ state: 'visible', timeout: 30000 });
  assert.equal(await sheet.locator('.ant-drawer-close').count(), 0, 'QuestionModal must have no close X');

  // Verify >=44px option buttons and Esc refusal
  const optBtn = sheet.locator('.oc-question-option-btn').filter({ hasText: '立即发布并校验' }).first();
  const rect = await optBtn.boundingBox();
  assert(rect && rect.height >= 43.5, `question option below 44px: ${JSON.stringify(rect)}`);
  await page.keyboard.press('Escape');
  assert(await sheet.isVisible(), 'QuestionModal must ignore Escape');
  await evidence('mobile-question-sheet');

  const ansResp = page.waitForResponse((r) => /\/api\/sessions\/[^/]+\/questions\/[^/]+\/answer$/.test(new URL(r.url()).pathname) && r.request().method() === 'POST');
  await optBtn.click();
  assert((await ansResp).ok(), 'question answer POST failed');
  await sheet.waitFor({ state: 'detached' });

  const answered = await ui.answer(page, sid, 'e2e-question-resolved');
  return { sessionId: sid, optionHeight: rect.height, reply: answered.visible_reply };
}

async function verifySubagentFullscreenSteer(page, llm, evidence) {
  const sid = await startNewMobileSession(page, 'e2e-subagent');
  await llm.reached('subagent:child');

  const header = page.locator('.ant-collapse-header').filter({ hasText: '🤖' }).first();
  await header.waitFor({ state: 'visible', timeout: 30000 });
  await header.click();
  await page.getByText(/README\.md|read/).first().waitFor({ state: 'visible', timeout: 15000 });
  const viewBtn = page.getByText('[→ view]').first();
  await viewBtn.click();

  const drawer = page.locator('.ant-drawer-content-wrapper').filter({ hasText: '← back' });
  await drawer.waitFor({ state: 'visible', timeout: 15000 });
  const steerInput = drawer.getByPlaceholder(/向运行中的子代理发送转向指令/);
  await steerInput.waitFor({ state: 'visible', timeout: 15000 });
  await steerInput.fill('e2e-steer-child 立即汇报结论');
  await evidence('mobile-subagent-fullscreen');

  const steerResp = page.waitForResponse((r) => /\/api\/sessions\/[^/]+\/subagents\/[^/]+\/steer$/.test(new URL(r.url()).pathname) && r.request().method() === 'POST');
  await drawer.locator('.oc-subagent-steer-bar .oc-chat-send-btn').click();
  assert((await steerResp).ok(), 'subagent steer POST failed');
  llm.release('subagent:child');

  await drawer.locator('.ant-drawer-close').click();
  await drawer.waitFor({ state: 'detached' });

  const answered = await ui.answer(page, sid, 'e2e-subagent-parent-done');
  return { sessionId: sid, steered: true, reply: answered.visible_reply };
}

async function verifyOfflineAndBackgroundResume(page, llm, { base, token, setAllowOffline }, evidence) {
  const sid = await startNewMobileSession(page, 'e2e-hold-resume');
  await llm.reached('hold:resume');

  // Simulate mobile entering elevator / background sleep: go offline while run finishes on server.
  setAllowOffline(true);
  await page.context().setOffline(true);
  await page.evaluate(() => {
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'hidden' });
    document.dispatchEvent(new Event('visibilitychange'));
    window.dispatchEvent(new Event('offline'));
  });
  await page.locator('.oc-stream-link-bar--offline').waitFor({ state: 'visible', timeout: 10000 });
  await evidence('mobile-offline-banner');

  // Release server-side LLM and wait (via Node, bypassing browser offline mode) until server finishes.
  llm.release('hold:resume');
  const deadline = Date.now() + 20000;
  while (Date.now() < deadline) {
    const r = await fetch(`${base}/api/sessions/${encodeURIComponent(sid)}`, {
      headers: { Authorization: `Bearer ${token}` },
    });
    if (r.ok) {
      const data = await r.json();
      if (data && data.draining === false && Array.isArray(data.messages) && data.messages.length >= 2) break;
    }
    await new Promise((res) => setTimeout(res, 150));
  }

  // Restore connectivity & wake foreground → must sync snapshot and converge without hanging!
  await page.context().setOffline(false);
  setAllowOffline(false);
  await page.evaluate(() => {
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'visible' });
    window.dispatchEvent(new Event('online'));
    document.dispatchEvent(new Event('visibilitychange'));
  });

  await page.locator('.ant-bubble-start').filter({ hasText: 'e2e-hold-resume-answer' }).first().waitFor({ state: 'visible', timeout: 25000 });
  await page.locator('.ant-spin-spinning').waitFor({ state: 'hidden', timeout: 10000 }).catch(() => {});
  await evidence('mobile-resumed-converged');
  return { sessionId: sid, converged: true };
}

module.exports = {
  verifyQueueLifecycle,
  verifyQuestionBottomSheet,
  verifySubagentFullscreenSteer,
  verifyOfflineAndBackgroundResume,
};
