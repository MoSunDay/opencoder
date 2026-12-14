// Isolated browser acceptance over the current SPA bundle and a mutable fixture API.
const { chromium } = require('../../crates/web/spa/node_modules/playwright-core');
const { FIXTURES } = require('./spa_responsive_fixtures');
const { openPage } = require('./harness/navigation.js');
const { createServer } = require('node:http');
const { readFile, mkdir, writeFile } = require('node:fs/promises');
const path = require('node:path');
const assert = require('node:assert/strict');
const spa = path.resolve(__dirname, '../../crates/web/spa/dist');
const out = process.env.PROJECT_UI_ARTIFACTS || '/tmp/opencoder-project-ui';
const DAY_MS = 24 * 60 * 60 * 1000;
const NOW = Date.now();
const todo = (id, title, status, position, tags = []) => ({ id, title, draft: `${title}说明`, board_status: status, position, initiative_id: 'i', tag_ids: tags, created_at: NOW - 2 * DAY_MS, updated_at: NOW - DAY_MS });
const overview = { goals: [
  { id: 'p', title: '项目浏览器验收', status: 'active', created_at: NOW - 3 * DAY_MS, updated_at: NOW - 2 * DAY_MS, initiatives: [{ id: 'i', title: '子项浏览器验收', goal_id: 'p', todos: [todo('a', '可拖动任务', 'todo', 1000, ['local', 'focus']), todo('hidden', '隐藏任务', 'done', 1000), todo('b', '目标任务', 'done', 2000, ['local'])] }] },
  { id: 'p-newer', title: '近期更新验收项目', status: 'active', created_at: NOW - DAY_MS, updated_at: NOW - DAY_MS, initiatives: [] },
  { id: 'p-archived', title: '已归档验收项目', status: 'archived', created_at: NOW - 2 * DAY_MS, updated_at: NOW - 1000, initiatives: [] },
  { id: 'p-expired', title: '超七天历史项目', status: 'active', created_at: NOW - 10 * DAY_MS, updated_at: NOW - 10000, initiatives: [] },
], standalone_initiatives: [{ id: 'solo', title: '独立子项验收', todos: [] }], backlog: [todo('free', '未归属任务', 'backlog', 1000)], tags: [
  { id: 'parent', scope_type: 'project', scope_id: 'p', name: '模块' }, { id: 'local', scope_type: 'initiative', scope_id: 'i', name: '模块' }, { id: 'focus', scope_type: 'project', scope_id: 'p', name: '重点' },
] };
overview.goals[0].current_summary = '关键进展：全部子项已建立，核心工作：任务拆分完成，剩余卡点：等待子项验收';
overview.goals[0].summary_updated_at = 1700000000000;
overview.goals[0].initiatives[0].current_summary = '关键进展：接口联调完成，核心工作：修复分页读取，剩余卡点：等待设备';
overview.goals[0].initiatives[0].summary_updated_at = 1700000000000;
overview.backlog[0].initiative_id = null;
const requests = []; let failOrder = false;
const summaryHistory = new Map();
for (const [collection, row] of [['goals', overview.goals[0]], ['initiatives', overview.goals[0].initiatives[0]]]) {
  summaryHistory.set(`${collection}/${row.id}`, [
    { version: 2, current_summary: row.current_summary, created_at: row.summary_updated_at },
    { version: 1, current_summary: '初版现状：正在梳理任务', created_at: 1699999900000 },
  ]);
}
async function main() {
  const dragOnly = process.argv.includes('--drag-only');
  await mkdir(out, { recursive: true });
  const server = createServer(async (req, res) => {
    const url = new URL(req.url, 'http://localhost');
    const send = (status, data) => { res.writeHead(status, { 'content-type': 'application/json' }); res.end(JSON.stringify(data)); };
    try {
      if (url.pathname.startsWith('/api/')) {
        const history = url.pathname.match(/^\/api\/project\/(goals|initiatives)\/([^/]+)\/summary-versions(?:\/(\d+)\/restore)?$/);
        if (history) {
          const [, collection, id, version] = history;
          const key = `${collection}/${id}`; const versions = summaryHistory.get(key);
          if (!versions) return send(404, { error: '对象不存在' });
          if (req.method === 'GET') return send(200, { versions, limit: 10 });
          assert.equal(req.method, 'POST');
          const source = versions.find((item) => item.version === Number(version));
          if (!source) return send(404, { error: '版本不存在' });
          const restored = { version: versions[0].version + 1, current_summary: source.current_summary, created_at: Date.now(), restored_from: Number(version) };
          summaryHistory.set(key, [restored, ...versions].slice(0, 10));
          const row = collection === 'goals' ? overview.goals.find((row) => row.id === id) : overview.goals.flatMap((goal) => goal.initiatives).find((row) => row.id === id);
          Object.assign(row, { current_summary: restored.current_summary, summary_updated_at: restored.created_at });
          requests.push({ method: req.method, path: url.pathname, body: {} });
          return send(200, restored);
        }
        if (req.method !== 'GET') {
          let raw = ''; for await (const chunk of req) raw += chunk;
          const body = JSON.parse(raw || '{}'); requests.push({ method: req.method, path: url.pathname, body });
          if (url.pathname === '/api/project/todos/order') {
            if (failOrder) return send(500, { error: 'fixture write rejected' });
            for (const [index, id] of body.ids.entries()) {
              const row = overview.goals[0].initiatives[0].todos.find((todo) => todo.id === id);
              row.board_status = body.board_status; row.position = (index + 1) * 1000;
            }
          }
          const id = url.pathname.split('/')[4];
          if (url.pathname.startsWith('/api/project/tags') && req.method !== 'DELETE' && overview.tags.some((tag) => tag.id !== id && tag.scope_type === body.scope_type && tag.scope_id === body.scope_id && tag.name === body.name)) return send(409, { error: '同一归属已有同名 Tag' });
          if (url.pathname === '/api/project/tags') overview.tags.push({ ...body, id: 'created-tag' });
          if (id && url.pathname.startsWith('/api/project/tags/')) {
            if (req.method === 'PATCH') Object.assign(overview.tags.find((tag) => tag.id === id), body);
            if (req.method === 'DELETE') overview.tags = overview.tags.filter((tag) => tag.id !== id);
          }
          if (url.pathname === '/api/project/goals') { const ts = Date.now(); overview.goals.push({ ...body, id: 'new-project', status: 'active', initiatives: [], created_at: ts, updated_at: ts }); }
          if (id && url.pathname.startsWith('/api/project/goals/')) {
            if (req.method === 'PATCH') Object.assign(overview.goals.find((goal) => goal.id === id), body);
            if (req.method === 'DELETE') overview.goals = overview.goals.filter((goal) => goal.id !== id);
          }
          return send(200, { ok: true, id: 'created-tag' });
        }
        if (url.pathname === '/api/project/overview') return send(200, overview);
        if (url.pathname.endsWith('/comments')) return send(200, { comments: [], has_more: false });
        if (url.pathname.endsWith('/executions')) return send(200, { assignments: [] });
        return send(200, FIXTURES[url.pathname] || {});
      }
      const file = url.pathname.startsWith('/static/') ? url.pathname.slice(1) : 'index.html';
      const bytes = await readFile(path.join(spa, file));
      res.writeHead(200, { 'content-type': file.endsWith('.js') ? 'text/javascript' : file.endsWith('.css') ? 'text/css' : 'text/html' }); res.end(bytes);
    } catch (error) { send(500, { error: error.message }); }
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const browser = await chromium.launch({ executablePath: process.env.CHROME_PATH || chromium.executablePath(), args: ['--no-sandbox', '--disable-dev-shm-usage'] });
  const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
  async function navigate(label) {
    const item = page.locator('#fleet-page-menu').getByText(label, { exact: true });
    if (await item.isVisible()) await item.click();
    else {
      await page.getByRole('combobox', { name: '页面导航' }).click();
      await page.locator('.ant-select-dropdown:visible .ant-select-item-option-content').getByText(label, { exact: true }).click();
    }
  }
  async function drag(source, destination) {
    await source.click({ trial: true });
    const from = await source.boundingBox(); const target = await destination.boundingBox();
    const response = page.waitForResponse((r) => r.url().endsWith('/api/project/todos/order'));
    await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2); await page.mouse.down();
    await page.mouse.move(from.x + from.width / 2 + 12, from.y + from.height / 2, { steps: 3 });
    await page.mouse.move(target.x + target.width / 2, target.y + Math.min(target.height / 2, 70), { steps: 18 }); await page.mouse.up();
    return response;
  }
  const errors = []; const fullscreenDrawers = [];
  page.on('pageerror', (error) => { errors.push(error.message); console.error('PAGE ERROR', error.stack); });
  try {
    await page.addInitScript(() => localStorage.setItem('oc_token', 'fixture-token'));
    await page.goto(`http://127.0.0.1:${server.address().port}`, { waitUntil: 'networkidle' });
    await openPage(page, 'Overview');
    await page.getByRole('button', { name: '项目浏览器验收', exact: true }).waitFor();
    assert.deepEqual(await page.locator('#fleet-page-menu').getByRole('menuitem').allTextContents(), ['Overview', 'Tag']);
    assert.deepEqual(await page.locator('.fleet-content .ant-tabs').getByRole('tab').allTextContents(), ['项目', '子项', 'TODO']);
    const projectsTable = page.getByLabel('项目表格', { exact: true });
    const projectRowKeys = () => projectsTable.locator('tbody tr[data-row-key]').evaluateAll((rows) => rows.map((tr) => tr.dataset.rowKey));
    assert.deepEqual(await projectRowKeys(), ['p-newer', 'p'], 'projects table must default to active rows created in last 7 days sorted by updated_at desc');
    const statusFilter = projectsTable.getByLabel('项目状态筛选', { exact: true });
    const createdFilter = projectsTable.getByRole('group', { name: '项目创建时间筛选', exact: true });
    const toolbarAlignment = await projectsTable.locator('.project-table-toolbar').evaluate((bar) => {
      const statusRect = bar.querySelector('[aria-label="项目状态筛选"]').getBoundingClientRect();
      const createdRect = bar.querySelector('[aria-label="项目创建时间筛选"]').getBoundingClientRect();
      const clearBtn = [...bar.querySelectorAll('button')].find((btn) => btn.textContent.trim() === '清除全部列筛选');
      const clearRect = clearBtn.getBoundingClientRect();
      return {
        statusRight: statusRect.right,
        createdLeft: createdRect.left,
        createdRight: createdRect.right,
        clearLeft: clearRect.left,
        gapToStatus: Math.round(createdRect.left - statusRect.right),
        gapToClear: Math.round(clearRect.left - createdRect.right),
      };
    });
    assert(toolbarAlignment.createdLeft > toolbarAlignment.statusRight, `created filter must sit to the right of status toggle: ${JSON.stringify(toolbarAlignment)}`);
    assert(toolbarAlignment.clearLeft > toolbarAlignment.createdRight, `clear filter button must sit right beside created filter: ${JSON.stringify(toolbarAlignment)}`);
    assert(toolbarAlignment.gapToClear >= 0 && toolbarAlignment.gapToClear <= 24, `created filter must be adjacent to clear filter button: ${JSON.stringify(toolbarAlignment)}`);
    await statusFilter.getByText('已归档', { exact: true }).click();
    assert.deepEqual(await projectRowKeys(), ['p-archived'], 'archived status filter must keep 7-day created range');
    await statusFilter.getByText('全部', { exact: true }).click();
    assert.deepEqual(await projectRowKeys(), ['p-archived', 'p-newer', 'p'], 'all status filter must keep 7-day created range and updated_at desc order');
    await createdFilter.getByPlaceholder('创建开始日期').click();
    await page.locator('.ant-picker-dropdown:visible .ant-picker-presets').getByText('近 30 天', { exact: true }).click();
    assert.deepEqual(await projectRowKeys(), ['p-archived', 'p-expired', 'p-newer', 'p'], '30-day preset must reveal projects older than 7 days');
    await statusFilter.getByText('进行中', { exact: true }).click();
    assert.deepEqual(await projectRowKeys(), ['p-expired', 'p-newer', 'p'], 'status + created range must compose together');
    await statusFilter.getByText('全部', { exact: true }).click();
    await projectsTable.getByRole('img', { name: '筛选状态', exact: true }).click();
    const statusDropdown = page.locator('.project-column-filter:visible');
    await statusDropdown.locator('.ant-select').click();
    await page.locator('.ant-select-dropdown:visible .ant-select-item-option-content').getByText('已归档', { exact: true }).click();
    await statusDropdown.locator('.ant-select input').press('Escape');
    await page.locator('.ant-select-dropdown:visible').waitFor({ state: 'hidden' });
    await statusDropdown.getByRole('button', { name: /搜\s*索/ }).click();
    assert.deepEqual(await projectRowKeys(), ['p-archived'], 'status column search must filter rows and sync toolbar');
    assert.equal(await statusFilter.getByRole('radio', { name: '已归档', exact: true }).isChecked(), true);
    await projectsTable.getByRole('button', { name: '清除全部列筛选', exact: true }).click();
    assert.deepEqual(await projectRowKeys(), ['p-archived', 'p-expired', 'p-newer', 'p'], 'clearing all filters must clear both status and created time range');
    await statusFilter.getByText('进行中', { exact: true }).click();
    await createdFilter.getByPlaceholder('创建开始日期').click();
    await page.locator('.ant-picker-dropdown:visible .ant-picker-presets').getByText('近 7 天', { exact: true }).click();
    assert.deepEqual(await projectRowKeys(), ['p-newer', 'p']);
    let board, project;
    if (dragOnly) {
      await page.locator('.fleet-content .ant-tabs').getByRole('tab', { name: '子项', exact: true }).click();
      await page.getByRole('button', { name: '子项浏览器验收', exact: true }).click();
      board = page.getByRole('dialog', { name: '子项 · 子项浏览器验收' });
    } else {
    for (const width of [1920, 1280, 768, 390]) {
      await page.setViewportSize({ width, height: 1000 });
      await navigate('Overview');
      for (const tab of ['项目', '子项', 'TODO', 'Tag']) {
        if (tab === 'Tag') await navigate('Tag');
        else await page.locator('.fleet-content .ant-tabs').getByRole('tab', { name: tab, exact: true }).click();
        const table = tab === 'Tag' ? page.getByLabel('Tag 表格', { exact: true }) : page.getByRole('tabpanel', { name: tab, exact: true }).locator('.project-table');
        await table.waitFor();
        if (tab !== 'Tag') {
          // 关注人 stays in forms/detail drawers; project tables keep 负责人 only.
          assert.equal(await table.getByRole('columnheader', { name: /^负责人/ }).count(), 1, `${tab} table must list 负责人 column`);
          assert.equal(await table.getByRole('columnheader', { name: /^关注人/ }).count(), 0, `${tab} table must not list 关注人 column`);
        }
        if (tab === '项目' && width >= 1280) {
          const titleWidth = await table.getByRole('columnheader', { name: /^项目/ }).evaluate((el) => el.getBoundingClientRect().width);
          assert(titleWidth >= 430, `项目 column width ${titleWidth} at ${width}px must be widened`);
        }
        if (tab === '子项') {
          assert.equal(await table.getByRole('columnheader', { name: /^所属项目/ }).count(), 1, 'top-level 子项 table must keep 所属项目 column');
        }
        if (tab === '项目' || tab === '子项') {
          // 现状 moved out of the tables: it stays in the detail drawer only.
          const head = await table.locator('thead').allInnerTexts();
          assert(!head.includes('现状') && !head.includes('现状更新时间'), `${tab} table must not list 现状 columns`);
          const summary = tab === '项目' ? overview.goals[0].current_summary : overview.goals[0].initiatives[0].current_summary;
          assert.equal(await table.getByText(summary, { exact: true }).count(), 0);
        }
        const bounds = await table.evaluate((el) => ({ left: el.getBoundingClientRect().left, right: el.getBoundingClientRect().right, content: el.scrollWidth, width: el.clientWidth }));
        assert(bounds.left >= -1 && bounds.right <= width + 1 && bounds.content <= bounds.width + 1, `${tab} width ${width}: ${JSON.stringify(bounds)}`);
        await page.screenshot({ path: path.join(out, `${tab}-${width}.png`), fullPage: true, animations: 'disabled' });
      }
    }
    console.log('PASS responsive tables');
    await page.setViewportSize({ width: 1440, height: 1000 });
    await navigate('Overview');
    await page.locator('.fleet-content .ant-tabs').getByRole('tab', { name: '项目', exact: true }).click();
    await page.getByRole('button', { name: '项目浏览器验收', exact: true }).click();
    project = page.getByRole('dialog', { name: '项目 · 项目浏览器验收' });
    await project.getByRole('tab', { name: '概览', exact: true }).waitFor();
    await project.getByRole('button', { name: '展开现状', exact: true }).click();
    await project.getByLabel('现状', { exact: true }).getByText(overview.goals[0].current_summary, { exact: true }).waitFor();
    await project.getByRole('button', { name: '修改记录', exact: true }).click();
    const projectHistory = page.getByRole('dialog', { name: '现状修改记录', exact: true });
    await projectHistory.getByText('版本 2（当前）', { exact: true }).waitFor();
    await projectHistory.getByRole('button', { name: '恢复此版本', exact: true }).click();
    await page.getByRole('button', { name: '确认恢复', exact: true }).click();
    await projectHistory.getByText('版本 3（当前）', { exact: true }).waitFor();
    await projectHistory.getByText('恢复自版本 1', { exact: true }).waitFor();
    await projectHistory.locator('.ant-drawer-close').click();
    await projectHistory.waitFor({ state: 'hidden' });
    await project.getByLabel('现状', { exact: true }).getByText('初版现状：正在梳理任务', { exact: true }).waitFor();
    await project.getByRole('tab', { name: '子项', exact: true }).click();
    const projectInitiatives = project.getByLabel('项目内子项表格', { exact: true });
    await projectInitiatives.waitFor();
    assert.equal(await projectInitiatives.getByRole('columnheader', { name: /^所属项目/ }).count(), 0, 'project-internal 子项 table must not list 所属项目 column');
    assert.equal(await projectInitiatives.getByRole('columnheader', { name: /^子项/ }).count(), 1, 'project-internal 子项 table must list 子项 column');
    assert.equal(await projectInitiatives.getByRole('columnheader', { name: /^负责人/ }).count(), 1, 'project-internal 子项 table must list 负责人 column');
    assert.equal(await projectInitiatives.getByRole('columnheader', { name: /^关注人/ }).count(), 0, 'project-internal 子项 table must not list 关注人 column');
    for (const width of [1920, 1280, 768, 390]) {
      await page.setViewportSize({ width, height: 1000 });
      const bounds = await projectInitiatives.evaluate((el) => {
        const headers = [...el.querySelectorAll('thead th')].map((th) => ({ text: th.innerText.trim(), width: Math.round(th.getBoundingClientRect().width) }));
        return { content: el.scrollWidth, width: el.clientWidth, headers };
      });
      assert(bounds.content <= bounds.width + 1, `project-internal initiatives overflow at ${width}: ${JSON.stringify(bounds)}`);
      if (width >= 1280) {
        const titleCol = bounds.headers.find((h) => h.text.startsWith('子项'));
        assert(titleCol && titleCol.width >= 299, `project-internal 子项 column too narrow at ${width}: ${JSON.stringify(bounds)}`);
      }
      await page.screenshot({ path: path.join(out, `project-initiatives-${width}.png`), animations: 'disabled' });
    }
    await page.setViewportSize({ width: 1440, height: 1000 });
    await project.getByRole('button', { name: '子项浏览器验收', exact: true }).click();
    board = page.getByRole('dialog', { name: '子项 · 子项浏览器验收' });
    await board.getByRole('button', { name: '展开现状', exact: true }).click();
    await board.getByLabel('现状', { exact: true }).getByText(overview.goals[0].initiatives[0].current_summary, { exact: true }).waitFor();
    async function verifyFullscreen(drawer, kind, width) {
      await page.waitForFunction((title) => {
        const dialog = [...document.querySelectorAll('[role="dialog"]')].find((item) => item.getAttribute('aria-labelledby') && document.getElementById(item.getAttribute('aria-labelledby'))?.textContent === title);
        if (!dialog) return false;
        const bounds = dialog.getBoundingClientRect();
        return Math.abs(bounds.left) < 1 && Math.abs(bounds.width - innerWidth) < 1;
      }, kind === 'initiative' ? '子项 · 子项浏览器验收' : 'TODO · 可拖动任务');
      const bounds = await drawer.evaluate((el) => {
        const rect = el.getBoundingClientRect();
        return { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
      });
      assert(Math.abs(bounds.x) <= 1 && Math.abs(bounds.y) <= 1 && Math.abs(bounds.width - width) <= 1 && Math.abs(bounds.height - 1000) <= 1, `${kind} fullscreen ${width}: ${JSON.stringify(bounds)}`);
      fullscreenDrawers.push({ kind, viewport: { width, height: 1000 }, bounds });
      await page.screenshot({ path: path.join(out, `${kind}-fullscreen-${width}.png`), animations: 'disabled' });
    }
    for (const width of [1920, 1280, 768, 390]) {
      await page.setViewportSize({ width, height: 1000 });
      await verifyFullscreen(board, 'initiative', width);
      await board.getByRole('button', { name: '修改记录', exact: true }).click();
      const history = page.getByRole('dialog', { name: '现状修改记录', exact: true });
      await history.getByText('版本 2（当前）', { exact: true }).waitFor();
      assert(await history.evaluate((el) => el.scrollWidth <= el.clientWidth + 1), `history overflow ${width}`);
      await page.screenshot({ path: path.join(out, `summary-history-${width}.png`), animations: 'disabled' });
      await history.locator('.ant-drawer-close').click();
      await history.waitFor({ state: 'hidden' });
      await board.getByRole('button', { name: '可拖动任务', exact: true }).click();
      const todoDetail = page.getByRole('dialog', { name: 'TODO · 可拖动任务' });
      await verifyFullscreen(todoDetail, 'todo', width);
      await todoDetail.locator('.ant-drawer-close').click();
      await todoDetail.waitFor({ state: 'hidden' });
    }
    await page.setViewportSize({ width: 1440, height: 1000 });
    console.log('PASS fullscreen initiative and TODO drawers, summary history and restore');
    }
    await board.getByLabel('搜索子项 TODO', { exact: true }).fill('任务');
    await board.getByRole('combobox', { name: '筛选 Tag', exact: true }).click();
    await page.locator('.ant-select-item-option-content').getByText('模块', { exact: true }).click();
    await board.getByLabel('搜索子项 TODO', { exact: true }).click();
    assert.equal(await board.getByRole('button', { name: '隐藏任务', exact: true }).count(), 0);
    assert.equal((await drag(board.getByRole('button', { name: '可拖动任务', exact: true }), board.getByRole('button', { name: '目标任务', exact: true }))).status(), 200);
    await board.getByText('正在保存状态和顺序…', { exact: true }).waitFor({ state: 'hidden' });
    const move = requests.find((r) => r.path.endsWith('/todos/order'));
    assert(move, 'filtered drag did not persist'); assert.equal(move.body.initiative_id, 'i'); assert.equal(move.body.board_status, 'done');
    assert.deepEqual(move.body.ids, ['hidden', 'a', 'b']);
    await board.getByText('100%', { exact: true }).waitFor();
    console.log('PASS filtered drag');
    await board.locator('.ant-select-selection-item-remove').first().click();
    await board.getByText('按 Tag 分组', { exact: true }).click();
    assert.equal(await board.getByRole('button', { name: '可拖动任务', exact: true }).count(), 2);
    await page.screenshot({ path: path.join(out, 'grouped-board.png'), fullPage: true, animations: 'disabled' });
    const lanes = board.locator('.project-board-lane');
    failOrder = true;
    assert.equal((await drag(board.getByRole('button', { name: '可拖动任务', exact: true }).first(), lanes.nth(1))).status(), 500);
    await board.getByText('正在保存状态和顺序…', { exact: true }).waitFor({ state: 'hidden' });
    assert.equal(await lanes.filter({ hasText: '已完成' }).getByRole('button', { name: '可拖动任务', exact: true }).count(), 2);
    assert.equal(overview.goals[0].initiatives[0].todos.find((t) => t.id === 'a').board_status, 'done');
    failOrder = false;
    assert.equal((await drag(board.getByRole('button', { name: '可拖动任务', exact: true }).first(), lanes.nth(2))).status(), 200);
    await board.getByText('正在保存状态和顺序…', { exact: true }).waitFor({ state: 'hidden' });
    assert.equal(await lanes.filter({ hasText: '进行中' }).getByRole('button', { name: '可拖动任务', exact: true }).count(), 2);
    assert.deepEqual(overview.goals[0].initiatives[0].todos.find((t) => t.id === 'a').tag_ids, ['local', 'focus']);

    console.log('PASS grouped sync and failed save rollback');
    if (dragOnly) {
      assert.deepEqual(errors, []);
      await writeFile(path.join(out, 'receipt.json'), JSON.stringify({ result: 'PASS', scope: 'board-drag', filtered_drag: move.body,
        hidden_order_preserved: true, grouped_move_sync: true, failed_save_rollback: true, page_errors: errors }, null, 2));
      return;
    }

    await board.getByRole('button', { name: '可拖动任务', exact: true }).first().click();
    const detail = page.getByRole('dialog', { name: 'TODO · 可拖动任务' });
    await detail.getByRole('tab', { name: '设置', exact: true }).click();
    await detail.getByRole('combobox', { name: 'TODO Tag', exact: true }).click();
    assert.equal(await page.locator('.ant-select-dropdown').last().locator('.ant-select-item-option-content').getByText('模块', { exact: true }).count(), 1);
    await detail.getByRole('tab', { name: '设置', exact: true }).click(); await detail.locator('.ant-drawer-close').click();
    await board.locator('.ant-drawer-close').click();
    await project.locator('.ant-drawer-close').click();
    await page.locator('.fleet-content .ant-tabs').getByRole('tab', { name: '子项', exact: true }).click(); await page.getByRole('button', { name: '子项浏览器验收', exact: true }).click();
    await board.getByText('按 Tag 分组', { exact: true }).waitFor();
    assert.equal(await board.getByRole('button', { name: '可拖动任务', exact: true }).count(), 2);
    await board.locator('.ant-drawer-close').click();
    // Closing an initiative returns to its parent project (projectHierarchy
    // derives the owning project), so the project drawer is still open here.
    await project.locator('.ant-drawer-close').click();
    await project.waitFor({ state: 'hidden' });
    await navigate('Tag');
    const tags = page.getByLabel('Tag 表格', { exact: true });
    await tags.getByText('模块', { exact: true }).first().waitFor();
    assert.equal(await tags.getByText('模块', { exact: true }).count(), 2);
    await page.getByRole('button', { name: '新建 Tag', exact: true }).click();
    let tagEditor = page.getByRole('dialog', { name: '新建 Tag', exact: true });
    await tagEditor.getByLabel('Tag 名称', { exact: true }).fill('验收标签');
    for (const width of [1920, 1280, 768, 390]) {
      await page.setViewportSize({ width, height: 1000 });
      await page.waitForFunction(() => {
        const dialog = [...document.querySelectorAll('[role="dialog"]')].find((el) => document.getElementById(el.getAttribute('aria-labelledby'))?.textContent === '新建 Tag');
        if (!dialog) return false;
        const bounds = dialog.getBoundingClientRect();
        return bounds.left >= -1 && bounds.right <= innerWidth + 1;
      });
      const bounds = await tagEditor.evaluate((el) => ({ left: el.getBoundingClientRect().left, right: el.getBoundingClientRect().right, scroll: document.documentElement.scrollWidth }));
      assert(bounds.left >= -1 && bounds.right <= width + 1 && bounds.scroll <= width + 1, `Tag editor ${width}: ${JSON.stringify(bounds)}`);
      await page.screenshot({ path: path.join(out, `tag-editor-${width}.png`), animations: 'disabled' });
    }
    await page.setViewportSize({ width: 1440, height: 1000 });
    async function chooseTagOwner(type, owner) {
      await tagEditor.getByRole('combobox', { name: 'Tag 归属类型', exact: true }).click();
      await page.locator('.ant-select-dropdown:visible .ant-select-item-option-content').getByText(type, { exact: true }).click();
      await tagEditor.getByRole('combobox', { name: 'Tag 归属', exact: true }).click();
      await page.locator('.ant-select-dropdown:visible .ant-select-item-option-content').getByText(owner, { exact: true }).click();
    }
    await chooseTagOwner('子项', '独立子项验收 · 独立子项');
    await tagEditor.getByRole('button', { name: /保存 Tag/ }).click();
    await tagEditor.waitFor({ state: 'hidden' });
    await tags.getByLabel('编辑 Tag 验收标签', { exact: true }).waitFor();
    assert.deepEqual(requests.find((r) => r.path === '/api/project/tags').body, { name: '验收标签', scope_type: 'initiative', scope_id: 'solo' });
    await tags.getByLabel('编辑 Tag 验收标签', { exact: true }).click();
    tagEditor = page.getByRole('dialog', { name: '编辑 Tag', exact: true });
    await tagEditor.getByRole('combobox', { name: 'Tag 归属类型', exact: true }).click();
    await page.locator('.ant-select-dropdown:visible .ant-select-item-option-content').getByText('全局', { exact: true }).click();
    await tagEditor.getByRole('combobox', { name: 'Tag 归属', exact: true }).waitFor({ state: 'detached' });
    assert.equal(await tagEditor.getByRole('combobox', { name: 'Tag 归属', exact: true }).count(), 0);
    await tagEditor.getByRole('button', { name: /保存 Tag/ }).click();
    await tagEditor.waitFor({ state: 'hidden' });
    await tags.locator('.ant-table-row').filter({ hasText: '验收标签' }).getByText('全局', { exact: true }).waitFor();
    assert.deepEqual(requests.filter((r) => r.path === '/api/project/tags/created-tag' && r.method === 'PATCH').at(-1).body, { name: '验收标签', scope_type: 'global', scope_id: '' });
    await tags.getByLabel('编辑 Tag 验收标签', { exact: true }).click();
    for (const width of [1920, 1280, 768, 390]) {
      await page.setViewportSize({ width, height: 1000 });
      await page.waitForFunction(() => document.documentElement.scrollWidth <= innerWidth + 1);
      await page.screenshot({ path: path.join(out, `global-tag-editor-${width}.png`), animations: 'disabled' });
    }
    await page.setViewportSize({ width: 1440, height: 1000 });
    await chooseTagOwner('项目', '项目浏览器验收');
    await tagEditor.getByLabel('Tag 名称', { exact: true }).fill('模块');
    await tagEditor.getByRole('button', { name: /保存 Tag/ }).click();
    await page.getByText('同一归属已有同名 Tag', { exact: true }).waitFor();
    assert.equal(await tagEditor.getByLabel('Tag 名称', { exact: true }).inputValue(), '模块');
    await tagEditor.getByLabel('Tag 名称', { exact: true }).fill('已改名标签');
    await tagEditor.getByRole('button', { name: /保存 Tag/ }).click();
    await tagEditor.waitFor({ state: 'hidden' });
    const movedTag = tags.locator('.ant-table-row').filter({ hasText: '已改名标签' });
    await movedTag.getByText('项目浏览器验收', { exact: true }).waitFor();
    assert.deepEqual(requests.filter((r) => r.path === '/api/project/tags/created-tag' && r.method === 'PATCH').at(-1).body, { name: '已改名标签', scope_type: 'project', scope_id: 'p' });
    await movedTag.getByLabel('删除 Tag 已改名标签', { exact: true }).click();
    await page.getByRole('tooltip').getByRole('button', { name: /删.*除/ }).click();
    await tags.getByLabel('删除 Tag 已改名标签', { exact: true }).waitFor({ state: 'hidden' });
    console.log('PASS tag CRUD, owner changes and failed-save draft');
    await page.reload({ waitUntil: 'networkidle' });
    await page.getByLabel('Tag 表格', { exact: true }).waitFor();
    await navigate('Overview');
    await page.locator('.fleet-content .ant-tabs').getByRole('tab', { name: '项目', exact: true }).click();
    await page.getByRole('button', { name: '新建项目', exact: true }).click();
    const editor = page.getByRole('dialog', { name: '新建项目', exact: true });
    await editor.getByPlaceholder('一句话标题').fill('CRUD 验收项目');
    await editor.getByLabel('负责人', { exact: true }).click();
    await page.locator('.ant-select-dropdown:visible .ant-select-item-option-content').getByText('alice', { exact: true }).click();
    await page.locator('.ant-select-dropdown:visible').waitFor({ state: 'hidden' });
    await editor.getByLabel('关注人', { exact: true }).click();
    await page.locator('.ant-select-dropdown:visible .ant-select-item-option-content').getByText('bob', { exact: true }).click();
    await editor.getByLabel('关注人', { exact: true }).press('Escape');
    await page.locator('.ant-select-dropdown:visible').waitFor({ state: 'hidden' });
    await editor.getByPlaceholder('一句话标题').click();
    await editor.getByRole('button', { name: /保.*存/ }).click();
    await page.getByRole('button', { name: 'CRUD 验收项目', exact: true }).waitFor();
    const row = page.locator('.ant-table-row').filter({ hasText: 'CRUD 验收项目' });
    await row.getByText('alice', { exact: true }).waitFor();
    assert.equal(await row.getByText('bob', { exact: true }).count(), 0);
    assert.equal(overview.goals.find((goal) => goal.id === 'new-project').owner_user_name, 'alice');
    assert.deepEqual(overview.goals.find((goal) => goal.id === 'new-project').follower_user_names, ['bob']);
    await row.getByRole('button', { name: /操.*作/ }).click();
    await page.getByRole('menuitem', { name: '编辑', exact: true }).click();
    const editing = page.getByRole('dialog', { name: '编辑项目', exact: true });
    await editing.locator('.ant-form-item').filter({ has: page.getByLabel('负责人', { exact: true }) }).locator('.ant-select-clear').click();
    await editing.getByPlaceholder('一句话标题').fill('CRUD 已修改项目');
    await editing.getByRole('button', { name: /保.*存/ }).click();
    const updatedRow = page.locator('.ant-table-row').filter({ hasText: 'CRUD 已修改项目' });
    await updatedRow.getByText('未指定', { exact: true }).waitFor();
    assert.equal(await updatedRow.getByText('bob', { exact: true }).count(), 0);
    assert.deepEqual(overview.goals.find((goal) => goal.id === 'new-project').follower_user_names, ['bob']);
    await updatedRow.getByRole('button', { name: /操.*作/ }).click();
    await page.getByRole('menuitem', { name: '删除', exact: true }).click();
    await page.getByRole('dialog', { name: '删除该项目？' }).getByRole('button', { name: /确.*定/ }).click();
    await page.getByRole('button', { name: 'CRUD 已修改项目', exact: true }).waitFor({ state: 'hidden' });
    assert.deepEqual(errors, []);
    const receipt = { result: 'PASS', screenshots: out, widths: [1920, 1280, 768, 390], fullscreen_drawers: fullscreenDrawers, filtered_drag: move.body, grouped_cards: true, grouped_move_sync: true, failed_save_rollback: true, scope_precedence: true, tag_crud: true, tag_global_scope: true, tag_owner_changes: true, tag_failed_save_draft: true, project_crud: true, page_errors: errors };
    await writeFile(path.join(out, 'receipt.json'), JSON.stringify(receipt, null, 2));
    console.log(JSON.stringify(receipt));
  } catch (error) {
    await page.screenshot({ path: path.join(out, 'failure.png'), fullPage: true, animations: 'disabled' });
    require('node:fs').writeFileSync(path.join(out, 'failure.html'), await page.content());
    throw error;
  } finally { await browser.close(); await new Promise((resolve) => server.close(resolve)); }
}
main().catch((error) => { console.error(error); process.exitCode = 1; });
