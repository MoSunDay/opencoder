import { describe, expect, it } from 'vitest';
import {
  buildOperatorSelectGroups,
  defaultOperatorForNode,
  egressBadgeFor,
  flattenOperators,
  isOperatorSelectable,
  mergeOperatorGroups,
  roleBadgeFor,
} from './operatorSelectModel.js';
import {
  CHAT_OPERATOR_STORAGE_KEY,
  readStoredOperatorId,
  resolveDefaultOperatorId,
  writeStoredOperatorId,
} from './operatorMemory.js';
import {
  buildChatDeepLink,
  parseChatDeepLink,
  withChatFullscreen,
  withChatOperator,
} from './chatDeepLink.js';

const memoryStorage = (seed = {}) => {
  const map = new Map(Object.entries(seed));
  return {
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(k, String(v)),
    removeItem: (k) => map.delete(k),
  };
};

const sampleNodes = [
  { id: 'n4', name: 'node04', online: true, kinds: ['operator'], snapshot: { ready: true } },
  { id: 'n2', name: 'node02', online: false, kinds: ['operator'], snapshot: { ready: false } },
];

const sampleApiGroups = [
  {
    node_id: 'n4',
    node_name: 'node04',
    online: true,
    operators: [
      { id: 'op-root-n4', node_id: 'n4', name: 'root', role: 'root', linux_username: 'root', uid: 0, egress_mode: 'full', enabled: true },
      { id: 'op-alice', node_id: 'n4', name: 'dev-alice', role: 'isolated', linux_username: 'op-alice', uid: 1501, egress_mode: 'enforced', enabled: true },
      { id: 'op-airgap', node_id: 'n4', name: 'airgap', role: 'isolated', linux_username: 'op-airgap', uid: 1502, egress_mode: 'deny_all', enabled: false },
    ],
  },
  {
    node_id: 'n2',
    node_name: 'node02',
    online: false,
    operators: [
      { id: 'op-root-n2', node_id: 'n2', name: 'root', role: 'root', linux_username: 'root', uid: 0, egress_mode: 'full', enabled: true },
    ],
  },
];

describe('operatorSelectModel & operatorMemory (05-1)', () => {
  it('groups operators by node, disables offline/disabled options, and maps badges', () => {
    const merged = mergeOperatorGroups(sampleApiGroups, sampleNodes);
    const selectGroups = buildOperatorSelectGroups(merged, sampleNodes);
    expect(selectGroups).toHaveLength(2);
    expect(selectGroups[0].label).toBe('node04');
    expect(selectGroups[1].label).toBe('node02（离线）');

    const [rootOpt, aliceOpt, disabledOpt] = selectGroups[0].options;
    expect(rootOpt.disabled).toBe(false);
    expect(aliceOpt.disabled).toBe(false);
    expect(disabledOpt.disabled).toBe(true);
    expect(selectGroups[1].options[0].disabled).toBe(true);

    expect(roleBadgeFor('root')).toEqual({ label: 'root · 无限制', tone: 'root' });
    expect(roleBadgeFor('isolated')).toEqual({ label: '隔离用户', tone: 'isolated' });
    expect(egressBadgeFor('full').label).toBe('全网');
    expect(egressBadgeFor('deny_all').label).toBe('禁外网');
    expect(egressBadgeFor('enforced').label).toBe('白名单');
  });

  it('persists operator_id and resolves ?operator=, legacy ?node=, and stored fallback', () => {
    const store = memoryStorage();
    writeStoredOperatorId('op-alice', 'n4', store);
    expect(readStoredOperatorId(store)).toBe('op-alice');
    expect(store.getItem(CHAT_OPERATOR_STORAGE_KEY)).toBe('op-alice');

    const merged = mergeOperatorGroups(sampleApiGroups, sampleNodes);
    const ops = flattenOperators(merged);

    expect(resolveDefaultOperatorId({ operators: ops, nodes: sampleNodes, preferredOperatorId: 'op-root-n4' })).toBe('op-root-n4');
    // Legacy ?node=node04 maps to default selectable isolated operator on node04
    expect(resolveDefaultOperatorId({ operators: ops, nodes: sampleNodes, preferredNodeRef: 'node04' })).toBe('op-alice');
    // Stored operator restored when selectable
    expect(resolveDefaultOperatorId({ operators: ops, nodes: sampleNodes, storedOperatorId: 'op-alice' })).toBe('op-alice');
    // Offline/disabled stored operator does not force-bind
    expect(resolveDefaultOperatorId({ operators: ops, nodes: sampleNodes, storedOperatorId: 'op-airgap' })).toBeNull();
    expect(defaultOperatorForNode(ops, 'n4', sampleNodes)?.id).toBe('op-alice');
    expect(isOperatorSelectable(ops.find((o) => o.id === 'op-root-n2'), sampleNodes)).toBe(false);
  });

  it('parses and updates ?operator= deep links while keeping fullscreen and legacy ?node= compat', () => {
    expect(parseChatDeepLink('', '#chat?operator=op-alice&fullscreen=1', '/agent')).toEqual({
      page: 'chat',
      operator: 'op-alice',
      node: null,
      mode: null,
      isNew: false,
      fullscreen: true,
    });
    expect(buildChatDeepLink({ origin: 'http://localhost', operatorId: 'op-alice', fullscreen: true, isNew: false }))
      .toBe('http://localhost/agent#chat?operator=op-alice&mode=operator&fullscreen=1');
    expect(withChatOperator('http://localhost/agent#chat?node=node04&fullscreen=1', 'op-alice'))
      .toBe('/agent#chat?fullscreen=1&operator=op-alice');
    expect(withChatFullscreen('http://localhost/agent#chat?operator=op-alice', true))
      .toBe('/agent#chat?operator=op-alice&fullscreen=1');
  });
});
