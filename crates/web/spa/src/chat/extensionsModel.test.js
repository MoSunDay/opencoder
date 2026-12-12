import { describe, expect, it } from 'vitest';
import {
  buildMcpTogglePatch,
  buildSkillTogglePatch,
  extractMcpServers,
  filterExtensions,
  insertSkillToken,
  normalizeSkills,
} from './extensionsModel.js';

describe('extensionsModel', () => {
  it('normalizes and sorts skills while dropping invalid entries', () => {
    const list = normalizeSkills([
      { name: ' zeta ', description: 'last', enabled: 1 },
      null,
      { name: '   ', description: 'blank' },
      { name: 'alpha', enabled: false },
    ]);
    expect(list).toEqual([
      { name: 'alpha', description: '', enabled: false },
      { name: 'zeta', description: 'last', enabled: true },
    ]);
    expect(normalizeSkills(null)).toEqual([]);
  });

  it('extracts stdio and sse MCP servers sorted by name', () => {
    const servers = extractMcpServers({
      mcp_servers: {
        remote: { enabled: true, url: 'https://mcp.example/sse' },
        fs: { enabled: false, command: 'npx', args: ['-y', '@mcp/fs'] },
        empty: {},
        broken: null,
      },
    });
    expect(servers).toEqual([
      { name: 'empty', enabled: false, transport: 'stdio', summary: '未配置命令' },
      { name: 'fs', enabled: false, transport: 'stdio', summary: 'npx -y @mcp/fs' },
      { name: 'remote', enabled: true, transport: 'sse', summary: 'https://mcp.example/sse' },
    ]);
    expect(extractMcpServers(null)).toEqual([]);
  });

  it('filters extensions by name, description, summary, or transport case-insensitively', () => {
    const items = [
      { name: 'debug', description: 'Trace logs' },
      { name: 'remote', transport: 'sse', summary: 'https://example/mcp' },
    ];
    expect(filterExtensions(items, '').length).toBe(2);
    expect(filterExtensions(items, 'TRACE').map((i) => i.name)).toEqual(['debug']);
    expect(filterExtensions(items, 'SSE').map((i) => i.name)).toEqual(['remote']);
    expect(filterExtensions(items, 'missing')).toEqual([]);
  });

  it('builds minimal toggle patches for skills and mcp_servers', () => {
    expect(buildSkillTogglePatch('debug', true)).toEqual({ skills: { debug: { enabled: true } } });
    expect(buildMcpTogglePatch('fs', false)).toEqual({ mcp_servers: { fs: { enabled: false } } });
  });

  it('inserts $skill token with clean spacing', () => {
    expect(insertSkillToken('', 'debug')).toBe('$debug ');
    expect(insertSkillToken('请帮我', 'debug')).toBe('请帮我 $debug ');
    expect(insertSkillToken('请帮我 ', 'debug')).toBe('请帮我 $debug ');
    expect(insertSkillToken('keep', '  ')).toBe('keep');
  });
});
