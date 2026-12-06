const assert = require('node:assert/strict');
const { test } = require('node:test');
const { CASES, verifyCoverage } = require('./scope');
const pages = ['project', 'projectTags', 'brain', 'topics', 'schedules', 'dag', 'todos', 'team', 'chat', 'agents', 'nodes', 'users',
  'ontologyGraph', 'ontologyEntities', 'ontologyTypes', 'ontologyRelationships'];

test('every registered page has a functional case, separate from responsive snapshots', () => {
  assert.equal(Object.keys(verifyCoverage(pages)).length, 16);
  assert(CASES.some((item) => item.terminal));
});
test('new pages fail the gate until they have functional acceptance', () => assert.throws(() => verifyCoverage([...pages, 'new-page']), /missing=new-page/));
test('removed pages cannot silently stay in the acceptance matrix', () => assert.throws(() => verifyCoverage(pages.filter((page) => page !== 'chat')), /unknown=chat/));
test('duplicate case names cannot overwrite evidence', () => assert.throws(() => verifyCoverage(pages, [...CASES, CASES[0]]), /duplicate/));
test('every scripted case points at an existing acceptance script', () => {
  const fs = require('node:fs');
  const path = require('node:path');
  for (const item of CASES.filter((entry) => entry.script)) {
    assert(fs.existsSync(path.join(__dirname, '..', item.script)), `${item.name}: missing ${item.script}`);
  }
  assert(CASES.some((item) => item.name === 'chat-mobile' && item.script === 'conversations/mobile.js' && item.pages.length === 1));
});
