// admin/operators/model.js — 节点 Operator 管理与 eBPF L4/L7 策略表单纯函数模型（严禁 class）。

export const EGRESS_MODE_OPTIONS = [
  { value: 'full', label: '全网放行 (full)' },
  { value: 'deny_all', label: '禁止外联 (deny_all)' },
  { value: 'enforced', label: 'L4/L7 白名单 (enforced)' },
];

export const L4_PROTO_OPTIONS = [
  { value: 'tcp', label: 'TCP' },
  { value: 'udp', label: 'UDP' },
  { value: 'both', label: 'TCP + UDP' },
];

export const L7_PROTO_OPTIONS = [
  { value: 'http1', label: 'HTTP/1.1' },
  { value: 'http2', label: 'HTTP/2' },
  { value: 'grpc', label: 'gRPC' },
];

export const TLS_MODE_OPTIONS = [
  { value: 'sni_only', label: 'SniOnly（无侵入 SNI/ALPN 校验）' },
  { value: 'mitm_l7', label: 'MitmL7（隔离 CA 深度 HTTP/1.1 & HTTP/2 检测）' },
];

export function canManageOperators(identity) {
  return !identity || identity.role === 'admin';
}

export function emptyL7Rule() {
  return {
    hostsText: '',
    methodsText: '',
    pathsText: '',
    protocols: ['http1', 'http2'],
    tls_mode: 'sni_only',
  };
}

export function emptyOperatorForm(defaultNodeId = '') {
  return {
    node_id: defaultNodeId || '',
    name: '',
    linux_username: '',
    enabled: true,
    path_grants: [],
    egress_mode: 'deny_all',
    l4_cidrs_text: '',
    l4_ports_text: '',
    l4_proto: 'tcp',
    l4_allow_dns: true,
    l4_block_private_ssrf: true,
    l4_block_quic: true,
    l7_rules: [],
  };
}

export function formatPortsText(ports = []) {
  return (Array.isArray(ports) ? ports : [])
    .map((p) => (p.start === p.end ? String(p.start) : `${p.start}-${p.end}`))
    .join(', ');
}

export function parsePortsText(text = '') {
  const raw = String(text || '').trim();
  if (!raw) return [];
  return raw
    .split(/[\s,]+/)
    .map((tok) => tok.trim())
    .filter(Boolean)
    .map((tok) => {
      if (tok.includes('-')) {
        const [a, b] = tok.split('-').map((s) => Number(s.trim()));
        if (!Number.isInteger(a) || !Number.isInteger(b) || a < 1 || b > 65535 || a > b) {
          throw new Error(`非法端口范围「${tok}」，示例：443 或 8000-8080`);
        }
        return { start: a, end: b };
      }
      const n = Number(tok);
      if (!Number.isInteger(n) || n < 1 || n > 65535) {
        throw new Error(`非法端口「${tok}」，需在 1..=65535 之间`);
      }
      return { start: n, end: n };
    });
}

function splitTokens(text = '') {
  return String(text || '')
    .split(/[\n,]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

export function operatorToForm(op) {
  if (!op) return emptyOperatorForm('');
  const policy = op.egress_policy || { mode: op.egress_mode || 'full' };
  const mode = policy.mode || op.egress_mode || 'full';
  const l4 = policy.l4 || {};
  const l7 = Array.isArray(policy.l7) ? policy.l7 : [];
  return {
    node_id: op.node_id || '',
    name: op.name || '',
    linux_username: op.linux_username || '',
    enabled: op.enabled !== false,
    path_grants: (Array.isArray(op.path_grants) ? op.path_grants : []).map((g) => ({
      path: g.path || '',
      mode: g.mode === 'rw' ? 'rw' : 'ro',
    })),
    egress_mode: mode,
    l4_cidrs_text: (Array.isArray(l4.cidrs) ? l4.cidrs : []).join('\n'),
    l4_ports_text: formatPortsText(l4.ports),
    l4_proto: l4.proto || 'tcp',
    l4_allow_dns: l4.allow_dns !== false,
    l4_block_private_ssrf: l4.block_private_ssrf !== false,
    l4_block_quic: l4.block_quic !== false,
    l7_rules: l7.map((r) => ({
      hostsText: (Array.isArray(r.hosts) ? r.hosts : []).join(', '),
      methodsText: (Array.isArray(r.methods) ? r.methods : []).join(', '),
      pathsText: (Array.isArray(r.path_prefixes) ? r.path_prefixes : []).join(', '),
      protocols: Array.isArray(r.protocols) && r.protocols.length ? r.protocols : ['http1', 'http2'],
      tls_mode: r.tls_mode || 'sni_only',
    })),
  };
}

export function buildEgressPolicyFromForm(form) {
  if (form.egress_mode === 'full') return { mode: 'full' };
  if (form.egress_mode === 'deny_all') return { mode: 'deny_all' };
  const cidrs = splitTokens(form.l4_cidrs_text);
  const ports = parsePortsText(form.l4_ports_text);
  const l7 = (Array.isArray(form.l7_rules) ? form.l7_rules : []).map((r, idx) => {
    const hosts = splitTokens(r.hostsText);
    if (!hosts.length) {
      throw new Error(`第 ${idx + 1} 条 L7 规则至少需填写一个域名（如 api.example.com）`);
    }
    const methods = splitTokens(r.methodsText).map((m) => m.toUpperCase());
    const path_prefixes = splitTokens(r.pathsText);
    const protocols = Array.isArray(r.protocols) && r.protocols.length ? r.protocols : ['http1', 'http2'];
    return {
      hosts,
      methods,
      path_prefixes,
      protocols,
      tls_mode: r.tls_mode || 'sni_only',
    };
  });
  return {
    mode: 'enforced',
    l4: {
      cidrs,
      ports,
      proto: form.l4_proto || 'tcp',
      allow_dns: Boolean(form.l4_allow_dns),
      block_private_ssrf: Boolean(form.l4_block_private_ssrf),
      block_quic: Boolean(form.l4_block_quic),
    },
    l7,
  };
}

function normalizePathGrants(grants = []) {
  return (Array.isArray(grants) ? grants : [])
    .map((g) => ({ path: String(g?.path || '').trim(), mode: g?.mode === 'rw' ? 'rw' : 'ro' }))
    .filter((g) => g.path.length > 0);
}

export function formToCreatePayload(form) {
  const name = String(form.name || '').trim();
  if (!name) throw new Error('请输入 Operator 名称（小写字母开头）');
  const linux_username = String(form.linux_username || '').trim();
  const payload = {
    name,
    path_grants: normalizePathGrants(form.path_grants),
    egress_policy: buildEgressPolicyFromForm(form),
  };
  if (linux_username) payload.linux_username = linux_username;
  return payload;
}

export function formToPatchPayload(form) {
  return {
    enabled: Boolean(form.enabled),
    path_grants: normalizePathGrants(form.path_grants),
    egress_policy: buildEgressPolicyFromForm(form),
  };
}

export function filterOperators(rows = [], { nodeId = 'all', search = '' } = {}) {
  const q = String(search || '').trim().toLowerCase();
  return (Array.isArray(rows) ? rows : []).filter((op) => {
    if (!op) return false;
    if (nodeId && nodeId !== 'all' && op.node_id !== nodeId) return false;
    if (!q) return true;
    const hay = [op.node_name, op.node_id, op.name, op.linux_username, op.home_dir, op.id, op.egress_mode]
      .filter(Boolean)
      .join(' ')
      .toLowerCase();
    return hay.includes(q);
  });
}

export function summarizeEgressPolicy(op) {
  const mode = op?.egress_mode || op?.egress_policy?.mode || 'full';
  if (op?.role === 'root') return '全网放行（root 豁免）';
  if (mode === 'full') return '全网放行';
  if (mode === 'deny_all') return '禁止外联（eBPF L4 阻断）';
  if (mode === 'enforced') {
    const cidrs = op?.egress_policy?.l4?.cidrs?.length || 0;
    const l7 = op?.egress_policy?.l7?.length || 0;
    return `eBPF 白名单（L4 ${cidrs} CIDR · L7 ${l7} 规则）`;
  }
  return mode;
}
