// scripts/acceptance/operators/adminFlows.js — /admin#operators UI 全生命周期 E2E（纯函数无 class）。
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const pause = (ms) => new Promise((r) => setTimeout(r, ms));

async function pickAntdSelectOption(page, selectLocator, optionText) {
  await selectLocator.click();
  const opt = page.locator('.ant-select-dropdown:not(.ant-select-dropdown-hidden) .ant-select-item-option')
    .filter({ hasText: optionText })
    .first();
  await opt.waitFor({ state: 'visible', timeout: 10000 });
  await opt.click();
  await pause(200);
}

async function runAdminOperatorUiCreateAndEdit(page, { opName, dataDir, outDir }) {
  await page.goto(`${page.e2eBase}/admin#operators`, { waitUntil: 'networkidle' });
  await page.getByText('内置不可删').first().waitFor({ timeout: 15000 });

  // Built-in root must NOT expose Edit or Delete buttons.
  const rootRow = page.locator('tr', { hasText: '内置不可删' }).first();
  assert.equal(await rootRow.getByRole('button', { name: '编辑' }).count(), 0, 'root must not have Edit');
  assert.equal(await rootRow.getByRole('button', { name: '删除' }).count(), 0, 'root must not have Delete');

  // 1. Create custom Operator via the real UI Drawer (name == linux_username == /home/<name>).
  await page.getByRole('button', { name: '新建 Operator' }).click();
  await page.getByText('新建节点 Operator').waitFor({ state: 'visible' });
  await page.getByLabel('Operator 名称').fill(opName);

  // Add POSIX ACL rw grant for dataDir.
  await page.getByRole('button', { name: '添加目录授权' }).click();
  await page.getByLabel('授权目录 1').fill(dataDir);
  const modeSel = page.locator('.ant-drawer .ant-select').filter({ has: page.getByLabel('授权权限 1') }).first();
  await pickAntdSelectOption(page, modeSel, '读写 (rw)');

  // Configure eBPF Enforced L4 + L7 HTTP/1.1 & HTTP/2 rule.
  const egressSel = page.locator('.ant-drawer .ant-select').filter({ has: page.getByLabel('网络策略模式') }).first();
  await pickAntdSelectOption(page, egressSel, 'L4/L7 白名单');
  await page.getByLabel('L4 白名单 CIDR').fill('192.0.2.0/24');
  await page.getByLabel('L4 允许端口').fill('443');
  await page.getByRole('button', { name: '添加 L7 HTTP/HTTP2/TLS 规则' }).click();
  await page.getByLabel('L7 域名 1').fill('api.example.com');
  await page.getByLabel('L7 方法 1').fill('GET');
  await page.getByLabel('L7 路径前缀 1').fill('/v1');

  await page.getByRole('button', { name: '创建并配置 Linux 隔离' }).click();
  const opRow = page.locator('tr', { hasText: opName }).first();
  await opRow.waitFor({ state: 'visible', timeout: 20000 });
  assert(await opRow.getByText(`/home/${opName}`).isVisible(), 'home dir must match /home/<name>');
  assert(await opRow.getByText('1 处 ACL').isVisible(), 'expected 1 处 ACL badge');
  assert(await opRow.getByText("eBPF 白名单（L4 1 CIDR · L7 1 规则）").isVisible(), 'expected enforced badge');

  // 2. Edit Drawer hot-update: switch eBPF mode to full for interactive bash tests.
  await opRow.getByRole('button', { name: '编辑' }).click();
  await page.getByText(`编辑 Operator · ${opName}`).waitFor({ state: 'visible' });
  const editEgressSel = page.locator('.ant-drawer .ant-select').filter({ has: page.getByLabel('网络策略模式') }).first();
  await pickAntdSelectOption(page, editEgressSel, '全网放行');
  await page.getByRole('button', { name: '保存并热更新策略' }).click();
  await opRow.getByText('全网').first().waitFor({ state: 'visible', timeout: 15000 });

  // 3. Audit Drawer: verify live kernel eBPF telemetry (driver + 10 hooks).
  await opRow.getByRole('button', { name: '审计' }).click();
  await page.getByText('eBPF 隔离状态与审计').waitFor({ state: 'visible' });
  await page.getByText('ebpf-co-re-aya').waitFor({ state: 'visible', timeout: 15000 });
  await page.screenshot({ path: path.join(outDir, 'e2e-admin-operators-audit.png') });
  await page.keyboard.press('Escape');
  await pause(250);

  assert(fs.existsSync(`/home/${opName}`), `/home/${opName} must exist on disk`);
  return { passed: true, opName, homeDir: `/home/${opName}` };
}

async function runAdminOperatorUiDeleteWithPurge(page, { opName }) {
  await page.goto(`${page.e2eBase}/admin#operators`, { waitUntil: 'networkidle' });
  const row = page.locator('tr', { hasText: opName }).first();
  await row.waitFor({ state: 'visible', timeout: 15000 });
  await row.getByRole('button', { name: '删除' }).click();
  await page.getByText(`确认删除 Operator「${opName}」？`).waitFor({ state: 'visible' });
  await page.getByRole('checkbox', { name: /同时彻底清理家目录/ }).check();
  await page.locator('.ant-modal-footer button.ant-btn-dangerous').last().click();
  await row.waitFor({ state: 'detached', timeout: 15000 });
  assert(!fs.existsSync(`/home/${opName}`), `/home/${opName} must be purged after purge_home=true`);
  return { passed: true, purgedHome: `/home/${opName}` };
}

module.exports = { runAdminOperatorUiCreateAndEdit, runAdminOperatorUiDeleteWithPurge };
