import { describe, expect, it } from 'vitest';
import {
  CHAT_NODE_STORAGE_KEY,
  describeNodeUnavailable,
  readStoredNodeId,
  resolveDefaultNodeId,
  writeStoredNodeId,
} from './nodeMemory.js';

function memoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (key) => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => { map.set(key, String(value)); },
    removeItem: (key) => { map.delete(key); },
  };
}

const mkNode = (id, overrides = {}) => ({
  id,
  name: overrides.name ?? id,
  online: true,
  kinds: ['operator', 'agent'],
  snapshot: { ready: true },
  ...overrides,
});

describe('nodeMemory storage helpers', () => {
  it('writes and reads plain node ids and clears on empty input', () => {
    const store = memoryStorage();
    expect(readStoredNodeId(store)).toBeNull();
    writeStoredNodeId('node-a', store);
    expect(store.getItem(CHAT_NODE_STORAGE_KEY)).toBe('node-a');
    expect(readStoredNodeId(store)).toBe('node-a');
    writeStoredNodeId('', store);
    expect(readStoredNodeId(store)).toBeNull();
  });

  it('accepts JSON-quoted legacy values and safely returns null on corrupt or throwing storage', () => {
    expect(readStoredNodeId(memoryStorage({ [CHAT_NODE_STORAGE_KEY]: '"node-json"' }))).toBe('node-json');
    expect(readStoredNodeId(memoryStorage({ [CHAT_NODE_STORAGE_KEY]: '"unterminated' }))).toBeNull();
    expect(readStoredNodeId(memoryStorage({ [CHAT_NODE_STORAGE_KEY]: '   ' }))).toBeNull();
    const broken = {
      getItem: () => { throw new Error('blocked'); },
      setItem: () => { throw new Error('quota'); },
      removeItem: () => { throw new Error('blocked'); },
    };
    expect(readStoredNodeId(broken)).toBeNull();
    expect(() => writeStoredNodeId('node-a', broken)).not.toThrow();
    expect(readStoredNodeId(null)).toBeNull();
  });
});

describe('resolveDefaultNodeId', () => {
  it('restores remembered node only when online, ready and supporting the mode kind', () => {
    const nodes = [
      mkNode('n1'),
      mkNode('n2', { kinds: ['operator'] }),
      mkNode('n3', { online: false }),
    ];
    expect(resolveDefaultNodeId(nodes, 'operator', 'n2')).toBe('n2');
    expect(resolveDefaultNodeId(nodes, 'agent', 'n2')).toBeNull();
    expect(resolveDefaultNodeId(nodes, 'operator', 'n3')).toBeNull();
    expect(resolveDefaultNodeId(nodes, 'operator', 'missing')).toBeNull();
  });

  it('auto-selects the sole online executable node when there is no remembered node', () => {
    const singleOnline = [
      mkNode('n1', { online: false }),
      mkNode('n2'),
    ];
    expect(resolveDefaultNodeId(singleOnline, 'operator', null)).toBe('n2');
    expect(resolveDefaultNodeId([mkNode('n1'), mkNode('n2')], 'operator', null)).toBeNull();
    expect(resolveDefaultNodeId([mkNode('n1', { online: false })], 'operator', null)).toBeNull();
    expect(resolveDefaultNodeId([mkNode('n1', { snapshot: { ready: false } })], 'operator', null)).toBeNull();
  });

  it('filters sole-node auto-selection by mode kind', () => {
    const nodes = [
      mkNode('n1', { kinds: ['operator', 'agent'] }),
      mkNode('n2', { kinds: ['operator'] }),
    ];
    expect(resolveDefaultNodeId(nodes, 'operator', null)).toBeNull();
    expect(resolveDefaultNodeId(nodes, 'agent', null)).toBe('n1');
  });
});

describe('describeNodeUnavailable', () => {
  it('describes offline, not-ready and incompatible states while noting draft retention', () => {
    const nodes = [
      mkNode('n1', { name: 'Alpha', online: false }),
      mkNode('n2', { name: 'Beta', snapshot: { ready: false } }),
      mkNode('n3', { name: 'Gamma', kinds: ['operator'] }),
    ];
    expect(describeNodeUnavailable(nodes, 'n1', 'operator', '')).toContain('Alpha');
    expect(describeNodeUnavailable(nodes, 'n1', 'operator', '')).toContain('已离线');
    expect(describeNodeUnavailable(nodes, 'n1', 'operator', '')).toContain('草稿已保留');
    expect(describeNodeUnavailable(nodes, 'n2', 'operator', '')).toContain('尚未就绪');
    expect(describeNodeUnavailable(nodes, 'n3', 'agent', '')).toContain('不支持当前模式');
    expect(describeNodeUnavailable(nodes, null, 'operator', '')).toBeNull();
    expect(describeNodeUnavailable(nodes, 'n1', 'operator', 'load failed')).toBeNull();
  });
});
