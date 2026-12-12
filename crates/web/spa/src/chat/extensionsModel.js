// chat/extensionsModel.js — /skill 与 /mcp 扩展目录纯函数模型（无 React、无 class）。

export function normalizeSkills(raw) {
  const list = Array.isArray(raw) ? raw : [];
  return list
    .filter((item) => item && typeof item.name === 'string' && item.name.trim())
    .map((item) => ({
      name: item.name.trim(),
      description: String(item.description || ''),
      enabled: Boolean(item.enabled),
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

export function extractMcpServers(config) {
  const raw = config && typeof config === 'object' && config.mcp_servers && typeof config.mcp_servers === 'object'
    ? config.mcp_servers
    : {};
  return Object.entries(raw)
    .filter(([name, cfg]) => Boolean(name && cfg && typeof cfg === 'object'))
    .map(([name, cfg]) => {
      const url = typeof cfg.url === 'string' ? cfg.url.trim() : '';
      const cmdParts = [
        typeof cfg.command === 'string' ? cfg.command.trim() : '',
        ...(Array.isArray(cfg.args) ? cfg.args.map((a) => String(a)) : []),
      ].filter(Boolean);
      return {
        name,
        enabled: Boolean(cfg.enabled),
        transport: url ? 'sse' : 'stdio',
        summary: url || cmdParts.join(' ') || '未配置命令',
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}

export function filterExtensions(items, query) {
  const list = Array.isArray(items) ? items : [];
  const q = String(query || '').trim().toLowerCase();
  if (!q) return list;
  return list.filter((item) => {
    const haystack = [item.name, item.description, item.summary, item.transport]
      .filter(Boolean)
      .join(' ')
      .toLowerCase();
    return haystack.includes(q);
  });
}

export function buildSkillTogglePatch(name, enabled) {
  return { skills: { [name]: { enabled: Boolean(enabled) } } };
}

export function buildMcpTogglePatch(name, enabled) {
  return { mcp_servers: { [name]: { enabled: Boolean(enabled) } } };
}

export function insertSkillToken(currentInput, skillName) {
  const cleanName = String(skillName || '').trim();
  if (!cleanName) return String(currentInput || '');
  const token = `$${cleanName} `;
  const prev = String(currentInput || '');
  if (!prev) return token;
  return /\s$/.test(prev) ? `${prev}${token}` : `${prev} ${token}`;
}
