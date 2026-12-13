// conversations/mobile/composerFlows.js — 节点自动绑定、抽屉导航、Enter换行/草稿恢复、快捷BottomSheet（/ $ @ 模型 /config）与>4MiB大图压缩上传预览（纯函数，无 class）。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const zlib = require('node:zlib');
const ui = require('../support');
const { measureLayout, fits } = require('./viewportMatrix');

const ANSWER = 'e2e-unscripted-answer';

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) {
    c ^= buf[i];
    for (let k = 0; k < 8; k += 1) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(data.length, 0);
  head.write(type, 4, 4, 'ascii');
  const tail = Buffer.alloc(4);
  tail.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])), 0);
  return Buffer.concat([head, data, tail]);
}

/// Generates a valid 1200x1200 RGB PNG using store-only deflate (~4.32 MiB > 4 MiB)
/// so the browser decodes it via createImageBitmap and triggers client-side compression.
function writeLargePng(filePath, width = 1200, height = 1200) {
  const rowBytes = 1 + width * 3;
  const raw = Buffer.allocUnsafe(rowBytes * height);
  for (let y = 0; y < height; y += 1) {
    const off = y * rowBytes;
    raw[off] = 0; // filter None
    for (let x = 0; x < width; x += 1) {
      const p = off + 1 + x * 3;
      raw[p] = (x * 7 + y) & 0xff;
      raw[p + 1] = (y * 5 + x) & 0xff;
      raw[p + 2] = ((x ^ y) * 3) & 0xff;
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 2; // RGB
  const idat = zlib.deflateSync(raw, { level: 0 });
  const png = Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', idat),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
  fs.writeFileSync(filePath, png);
  return png.length;
}

async function openDrawer(page) {
  await page.locator('.oc-chat-sidebar-trigger').click();
  const drawer = page.locator('.oc-chat-drawer .ant-drawer-content-wrapper');
  await drawer.waitFor({ state: 'visible' });
  return page.locator('.oc-chat-drawer');
}

async function closeDrawer(page) {
  await page.locator('.oc-chat-drawer .ant-drawer-close').click();
  await page.locator('.oc-chat-drawer').waitFor({ state: 'detached' });
}

async function verifyDrawerAndAutoNode(page, evidence) {
  // Sole online node-a auto-binds without manual picking; composer becomes enabled.
  await page.waitForFunction(() => !document.querySelector('.ant-sender textarea')?.disabled, { timeout: 30000 });
  const drawer = await openDrawer(page);
  const m = await measureLayout(page);
  const expectedWidth = Math.min(340, 0.86 * m.innerWidth);
  assert(m.drawer, 'left drawer did not render');
  assert(Math.abs(m.drawer.width - expectedWidth) <= 2, `drawer width ${m.drawer.width} != ${expectedWidth}`);
  assert(Math.abs(m.drawer.height - m.innerHeight) <= 2, `drawer height ${m.drawer.height} != ${m.innerHeight}`);
  assert.equal(m.drawerBodyPadding, '0px', `drawer body padding must be 0px, got ${m.drawerBodyPadding}`);
  assert.equal(await drawer.locator('.oc-chat-sidebar').count(), 1, 'drawer must hold .oc-chat-sidebar');
  assert(await drawer.getByText('切换页面').isVisible(), 'drawer must expose 切换页面 fold');
  await evidence('mobile-drawer');
  await closeDrawer(page);
  assert.equal(await page.locator('.oc-chat-drawer').count(), 0, 'closed drawer must be destroyed');
  return { drawer: m.drawer, pillText: m.pillText };
}

async function verifyDraftEnterNewlineAndSend(page, base, evidence) {
  const textarea = page.locator('.ant-sender textarea');
  let posts = 0;
  const onReq = (req) => {
    if (req.method() === 'POST' && new URL(req.url()).pathname === '/api/sessions') posts += 1;
  };
  page.on('request', onReq);
  await textarea.click();
  await textarea.fill('第一行需求');
  await textarea.press('Enter');
  await textarea.type('第二行补充说明');
  await page.waitForTimeout(250);
  page.off('request', onReq);

  const val = await textarea.inputValue();
  assert(val.includes('\n') && val.includes('第一行需求') && val.includes('第二行补充说明'),
    `mobile Enter must insert newline instead of sending, got: ${JSON.stringify(val)}`);
  assert.equal(posts, 0, 'mobile Enter must NOT trigger POST /api/sessions');

  // Reload page and confirm per-node draft is restored from localStorage.
  await page.goto(`${base}/agent#chat`, { waitUntil: 'networkidle' });
  await page.locator('.oc-chat-mobile-topbar').waitFor({ state: 'visible' });
  await page.waitForFunction(() => !document.querySelector('.ant-sender textarea')?.disabled, { timeout: 30000 });
  await page.waitForFunction(
    () => (document.querySelector('.ant-sender textarea')?.value || '').includes('第二行补充说明'),
    { timeout: 10000 },
  );

  // Submit via Send button and wait for scripted reply.
  const createResp = page.waitForResponse((r) => new URL(r.url()).pathname === '/api/sessions' && r.request().method() === 'POST');
  await page.locator('.oc-chat-send-btn').click();
  const resp = await createResp;
  assert(resp.ok(), `mobile create session failed: ${resp.status()}`);
  const sessionId = (await resp.json()).id;
  const answered = await ui.answer(page, sessionId, ANSWER);
  const m = await measureLayout(page);
  assert(fits(m.sender, m), 'composer left viewport after answer');
  await evidence('mobile-send-answer');

  // Reopen via drawer after resetting to a fresh task via drawer 「回到新任务」.
  await openDrawer(page);
  await page.locator('.oc-chat-drawer .oc-chat-reset-draft-btn').click();
  await page.waitForFunction(() => document.querySelectorAll('.ant-bubble-start').length === 0);
  await openDrawer(page);
  await page.waitForFunction(() => document.querySelectorAll('.oc-chat-sidebar .ant-conversations-item').length >= 1);
  const reloaded = page.waitForResponse((r) => new URL(r.url()).pathname === `/api/sessions/${sessionId}` && r.request().method() === 'GET');
  await page.locator('.oc-chat-drawer .oc-chat-sidebar .ant-conversations-item').first().click();
  await page.locator('.oc-chat-drawer').waitFor({ state: 'detached' });
  assert((await reloaded).ok(), 'reopening session from drawer failed');
  await page.locator('.ant-bubble-start').filter({ hasText: ANSWER }).first().waitFor({ state: 'visible' });
  await evidence('mobile-reopen');
  return { sessionId, newlineDraft: val, status: answered.status };
}

async function verifyQuickBarSheetsAndModel(page, evidence) {
  const textarea = page.locator('.ant-sender textarea');

  // 1) / command picker → /config drawer
  await page.getByRole('button', { name: '打开命令选择器' }).click();
  const cmdSheet = page.locator('.oc-chat-command-sheet');
  await cmdSheet.waitFor({ state: 'visible' });
  await cmdSheet.getByLabel('搜索命令、技能或 Agent').fill('config');
  await cmdSheet.locator('[data-cmd="/config"]').click();
  const cfgDrawer = page.locator('.ant-drawer-content-wrapper').filter({ hasText: '会话配置与命名环境' });
  await cfgDrawer.waitFor({ state: 'visible' });
  await evidence('mobile-config-sheet');
  await cfgDrawer.locator('.ant-drawer-close').click();
  await cfgDrawer.waitFor({ state: 'detached' });

  // 2) $ skill picker → $mobile-demo
  await page.getByRole('button', { name: '打开技能选择器' }).click();
  await cmdSheet.waitFor({ state: 'visible' });
  await cmdSheet.getByLabel('搜索命令、技能或 Agent').fill('mobile-demo');
  await cmdSheet.locator('[data-cmd="$mobile-demo"]').click();
  await page.waitForFunction(() => (document.querySelector('.ant-sender textarea')?.value || '').includes('$mobile-demo'));
  await textarea.fill('');

  // 3) @ agent picker → @plan (and back to act via act/plan chip)
  await page.getByRole('button', { name: '打开 Agent 选择器' }).click();
  await cmdSheet.waitFor({ state: 'visible' });
  await cmdSheet.locator('[data-cmd="@plan"]').click();
  await page.waitForFunction(() => document.querySelector('.oc-mobile-quick-chip--active')?.textContent.includes('plan'));
  await page.getByRole('button', { name: '切换 act 或 plan' }).click();
  await page.waitForFunction(() => !document.querySelector('.oc-mobile-quick-chip--active'));

  // 4) ModelModal search & switch to alt/alt-model
  await page.getByRole('button', { name: '选择模型' }).click();
  const modelSheet = page.locator('.ant-drawer-content-wrapper').filter({ hasText: '切换模型' });
  await modelSheet.waitFor({ state: 'visible' });
  await modelSheet.getByLabel('搜索模型').fill('alt');
  const altRadio = modelSheet.locator('.oc-model-picker-radio').filter({ hasText: 'alt' }).first();
  await altRadio.waitFor({ state: 'visible' });
  await altRadio.click();
  const modelPicked = page.waitForResponse((r) => /\/api\/sessions\/[^/]+\/model$/.test(new URL(r.url()).pathname) && r.request().method() === 'POST');
  await modelSheet.getByRole('button', { name: /确\s*定/ }).click();
  assert((await modelPicked).ok(), 'model switch failed');
  await modelSheet.waitFor({ state: 'detached' });
  await evidence('mobile-model-switched');
  return { configOpened: true, skillInserted: '$mobile-demo', agentSwitched: 'plan->act', modelSwitched: 'alt/alt-model' };
}

async function verifyLargeImageUploadAndLightbox(page, rootDir, sessionId, evidence) {
  const pngPath = path.join(rootDir, 'large-mobile-upload.png');
  const originalBytes = writeLargePng(pngPath);
  assert(originalBytes > 4 * 1024 * 1024, `fixture PNG must exceed 4 MiB, got ${originalBytes}`);

  await page.locator('.ant-sender input[type="file"]').setInputFiles(pngPath);
  await page.locator('.oc-chat-attachment img').first().waitFor({ state: 'visible', timeout: 20000 });
  const hintText = await page.locator('.oc-chat-attachment-hint').first().innerText();
  assert(hintText.includes('已自动压缩'), `expected compression hint, got: ${hintText}`);

  await page.locator('.ant-sender textarea').fill('e2e-large-image-caption');
  const promptResp = page.waitForResponse((r) => new URL(r.url()).pathname === `/api/sessions/${sessionId}/prompt` && r.request().method() === 'POST');
  await page.locator('.oc-chat-send-btn').click();
  const resp = await promptResp;
  assert(resp.ok(), `compressed image upload rejected: ${resp.status()}`);
  const payload = resp.request().postDataJSON();
  assert(Array.isArray(payload.images) && payload.images.length === 1, 'uploaded payload missing compressed image');
  const decodedBytes = Buffer.from(payload.images[0].split(',')[1] || '', 'base64').length;
  assert(decodedBytes <= 3.5 * 1024 * 1024, `compressed payload exceeded 3.5 MiB: ${decodedBytes}`);

  await ui.answer(page, sessionId, ANSWER);
  const chatImg = page.locator('img.oc-chat-image').last();
  await chatImg.waitFor({ state: 'visible' });
  await chatImg.click();
  const lightbox = page.locator('.oc-image-lightbox');
  await lightbox.waitFor({ state: 'visible' });
  await evidence('mobile-image-lightbox');
  await lightbox.getByRole('button', { name: '关闭图片预览' }).click();
  await lightbox.waitFor({ state: 'detached' });
  return { originalBytes, compressedBytes: decodedBytes, hintText };
}

module.exports = {
  verifyDrawerAndAutoNode,
  verifyDraftEnterNewlineAndSend,
  verifyQuickBarSheetsAndModel,
  verifyLargeImageUploadAndLightbox,
};
