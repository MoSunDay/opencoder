// conversations/mobile/viewportMatrix.js — 多机型视口、软键盘视口、横屏与桌面零回归布局探测（纯函数，无 class）。
const assert = require('node:assert/strict');

const VIEWPORTS = {
  iphoneSE: { name: '375x667-se', width: 375, height: 667, narrow: true },
  iphone14: { name: '390x844-phone', width: 390, height: 844, narrow: true },
  android: { name: '412x915-android', width: 412, height: 915, narrow: true },
  keyboard: { name: '390x460-keyboard', width: 390, height: 460, narrow: true },
  landscape: { name: '844x390-landscape', width: 844, height: 390, narrow: false },
  desktop768: { name: '768x900-desktop-min', width: 768, height: 900, narrow: false },
  desktop1280: { name: '1280x800-desktop', width: 1280, height: 800, narrow: false },
};

const TOPBAR_MAX_HEIGHT = 52;
const TOUCH_TARGET_MIN = 40;
const DESKTOP_MIN = 768;

function measureLayout(page) {
  return page.evaluate(({ touchTarget }) => {
    const shown = (el) => !!el && el.getClientRects().length > 0 && getComputedStyle(el).display !== 'none';
    const rect = (el) => {
      if (!el || !shown(el)) return null;
      const r = el.getBoundingClientRect();
      return { top: r.top, bottom: r.bottom, left: r.left, right: r.right, width: r.width, height: r.height };
    };
    const sized = (selector) => [...document.querySelectorAll(selector)].filter(shown)
      .map((el) => ({ label: el.getAttribute('aria-label') || el.textContent.trim(), ...rect(el) }));
    const layout = document.querySelector('.oc-chat-layout');
    const drawerBody = document.querySelector('.oc-chat-drawer .ant-drawer-body');
    return {
      innerWidth,
      innerHeight,
      coarse: matchMedia('(pointer: coarse)').matches,
      scrollWidth: document.documentElement.scrollWidth,
      appHeaderShown: shown(document.querySelector('header.ant-layout-header')),
      layout: layout ? { scrollWidth: layout.scrollWidth, clientWidth: layout.clientWidth, ...rect(layout) } : null,
      topbar: rect(document.querySelector('.oc-chat-mobile-topbar')),
      transcript: rect(document.querySelector('.oc-chat-transcript')),
      sender: rect(document.querySelector('.ant-sender')),
      inlineSidebar: shown(document.querySelector('.oc-chat-layout > .oc-chat-sidebar')),
      trigger: rect(document.querySelector('.oc-chat-sidebar-trigger')),
      triggerText: document.querySelector('.oc-chat-sidebar-trigger')?.textContent.trim() ?? null,
      pill: rect(document.querySelector('.oc-chat-mobile-pill')),
      pillText: document.querySelector('.oc-chat-mobile-pill-text')?.textContent.trim() ?? null,
      newBtn: rect(document.querySelector('.oc-chat-new-btn-mobile')),
      quickBar: rect(document.querySelector('.oc-mobile-quick-bar')),
      quickChips: sized('.oc-mobile-quick-chip'),
      toolbarButtons: sized('.oc-chat-toolbar .ant-btn'),
      send: rect(document.querySelector('.oc-chat-send-btn')),
      drawer: rect(document.querySelector('.oc-chat-drawer .ant-drawer-content-wrapper')),
      drawerBodyPadding: drawerBody ? getComputedStyle(drawerBody).padding : null,
      rows: document.querySelectorAll('.oc-chat-sidebar .ant-conversations-item').length,
      touchTarget,
    };
  }, { touchTarget: TOUCH_TARGET_MIN });
}

const fits = (r, m) => Boolean(r && r.top >= -1 && r.left >= -1 && r.right <= m.innerWidth + 1 && r.bottom <= m.innerHeight + 1);

async function assertNarrowShell(page, vp, evidence) {
  await page.setViewportSize({ width: vp.width, height: vp.height });
  await page.locator('.oc-chat-mobile-topbar').waitFor({ state: 'visible' });
  await page.waitForTimeout(150);
  const m = await measureLayout(page);
  assert.equal(m.innerWidth, vp.width);
  assert.equal(m.innerHeight, vp.height);
  assert.equal(m.coarse, true, `${vp.name}: touch emulation must yield (pointer: coarse)`);
  assert.equal(m.appHeaderShown, false, `${vp.name}: platform header must be hidden on immersive mobile chat`);
  assert.equal(m.inlineSidebar, false, `${vp.name}: inline sidebar must stay hidden`);
  assert(m.scrollWidth <= m.innerWidth + 1, `${vp.name}: document horizontal overflow ${m.scrollWidth} > ${m.innerWidth}`);
  assert(m.layout && m.layout.scrollWidth <= m.layout.clientWidth + 1, `${vp.name}: chat layout horizontal overflow`);
  assert(m.topbar && m.topbar.height <= TOPBAR_MAX_HEIGHT + 1, `${vp.name}: topbar height ${m.topbar?.height} > ${TOPBAR_MAX_HEIGHT}`);
  assert(m.trigger && m.trigger.height >= TOUCH_TARGET_MIN - 0.5, `${vp.name}: trigger below 40px: ${JSON.stringify(m.trigger)}`);
  assert(m.pill && m.pill.height >= TOUCH_TARGET_MIN - 0.5, `${vp.name}: center pill below 40px: ${JSON.stringify(m.pill)}`);
  assert(m.newBtn && m.newBtn.height >= TOUCH_TARGET_MIN - 0.5, `${vp.name}: new button below 40px: ${JSON.stringify(m.newBtn)}`);
  assert(fits(m.sender, m), `${vp.name}: composer outside viewport: ${JSON.stringify(m.sender)}`);
  assert(m.transcript && m.transcript.bottom <= m.sender.top + 2, `${vp.name}: transcript overlaps composer`);
  assert(m.send && fits(m.send, m) && m.send.height >= TOUCH_TARGET_MIN - 0.5 && m.send.width >= TOUCH_TARGET_MIN - 0.5,
    `${vp.name}: send button below 40x40: ${JSON.stringify(m.send)}`);
  assert(m.quickBar && fits(m.quickBar, m), `${vp.name}: mobile quick bar missing or clipped`);
  if (evidence) await evidence(`mobile-vp-${vp.name}`);
  return m;
}

async function runViewportMatrix(page, evidence) {
  const results = {};
  for (const key of ['iphoneSE', 'iphone14', 'android', 'keyboard']) {
    results[key] = await assertNarrowShell(page, VIEWPORTS[key], evidence);
  }
  // Restore baseline 390x844 for interactive mobile scenarios
  await page.setViewportSize({ width: VIEWPORTS.iphone14.width, height: VIEWPORTS.iphone14.height });
  await page.locator('.oc-chat-mobile-topbar').waitFor({ state: 'visible' });
  return results;
}

async function runDesktopAndLandscapeRegression(page, evidence) {
  const results = {};
  // Landscape phone (844x390 -> >=768px desktop split, zero horizontal overflow, composer fits)
  await page.setViewportSize({ width: VIEWPORTS.landscape.width, height: VIEWPORTS.landscape.height });
  await page.locator('.oc-chat-layout > .oc-chat-sidebar').waitFor({ state: 'visible' });
  await page.waitForTimeout(150);
  const land = await measureLayout(page);
  assert(land.scrollWidth <= land.innerWidth + 1, `landscape horizontal overflow: ${land.scrollWidth} > ${land.innerWidth}`);
  assert(fits(land.sender, land), `landscape composer outside viewport: ${JSON.stringify(land.sender)}`);
  await evidence('mobile-vp-844x390-landscape');
  results.landscape = { innerWidth: land.innerWidth, innerHeight: land.innerHeight, scrollWidth: land.scrollWidth, sender: land.sender };

  // Desktop 768x900 & 1280x800 zero-regression
  for (const key of ['desktop768', 'desktop1280']) {
    const vp = VIEWPORTS[key];
    await page.setViewportSize({ width: vp.width, height: vp.height });
    await page.locator('.oc-chat-layout > .oc-chat-sidebar').waitFor({ state: 'visible' });
    await page.waitForTimeout(150);
    const m = await measureLayout(page);
    assert.equal(m.trigger, null, `${vp.name}: mobile trigger must not render on desktop`);
    assert.equal(m.quickBar, null, `${vp.name}: mobile quick bar must not render on desktop`);
    assert.equal(m.inlineSidebar, true, `${vp.name}: inline sidebar must render on desktop`);
    assert(m.scrollWidth <= m.innerWidth + 1, `${vp.name}: desktop horizontal overflow`);
    assert(fits(m.sender, m), `${vp.name}: desktop composer outside viewport`);
    await evidence(`mobile-vp-${vp.name}`);
    results[key] = { innerWidth: m.innerWidth, innerHeight: m.innerHeight, inlineSidebar: m.inlineSidebar, rows: m.rows, sender: m.sender };
  }

  // Edge 767px returns cleanly to mobile immersive shell with zero stale drawer
  await page.setViewportSize({ width: DESKTOP_MIN - 1, height: 900 });
  await page.locator('.oc-chat-sidebar-trigger').waitFor({ state: 'visible' });
  const edge = await measureLayout(page);
  assert.equal(edge.inlineSidebar, false, '767px must return to mobile shell');
  assert.equal(await page.locator('.oc-chat-drawer').count(), 0, 'no stale drawer may linger after resize');
  await evidence('mobile-vp-767-edge');
  results.edge767 = { innerWidth: edge.innerWidth, triggerText: edge.triggerText, topbarHeight: edge.topbar?.height };
  return results;
}

module.exports = {
  VIEWPORTS,
  TOPBAR_MAX_HEIGHT,
  TOUCH_TARGET_MIN,
  measureLayout,
  fits,
  runViewportMatrix,
  runDesktopAndLandscapeRegression,
};
