// chat/configEnvModel.js — /config 生成参数与 /env 命名环境切换纯函数模型（无 React、无 class）。
//
// 字段口径对齐 crates/tui/src/model_menu/mode_config_form.rs：
//   modes.<act|plan>.{reasoning_effort, interleaved_thinking, max_tokens, context_limit, cache_salt}
// 以及 crates/web/src/api_ops.rs::patch_config：
//   - scope=repo | env | global；
//   - project.env 仅允许随 scope=repo 保存，严禁混入 global/env patch。

export const CONFIG_SCOPES = [
  { value: 'repo', label: '仓库 (repo)' },
  { value: 'env', label: '当前 Env (env)' },
  { value: 'global', label: '全局 (global)' },
];

export const REASONING_OPTIONS = [
  { value: '__inherit__', label: '继承共享设置' },
  { value: 'none', label: 'none（关闭）' },
  { value: 'minimal', label: 'minimal' },
  { value: 'low', label: 'low' },
  { value: 'medium', label: 'medium' },
  { value: 'high', label: 'high' },
  { value: 'xhigh', label: 'xhigh' },
];

export const TRI_BOOL_OPTIONS = [
  { value: '__inherit__', label: '继承默认' },
  { value: 'true', label: '开启' },
  { value: 'false', label: '关闭' },
];

export function boolToTri(value) {
  if (value === true) return 'true';
  if (value === false) return 'false';
  return '__inherit__';
}

export function triToBool(value) {
  if (value === 'true') return true;
  if (value === 'false') return false;
  return null;
}

/// 从 GET /api/config 返回对象中提取 Act/Plan 表单初值。
export function extractModeForm(config, mode = 'act') {
  const key = mode === 'plan' ? 'plan' : 'act';
  const section = (config && config.modes && config.modes[key]) || {};
  const shared = (config && config.modes && config.modes.shared) || {};
  return {
    reasoning_effort: typeof section.reasoning_effort === 'string' && section.reasoning_effort
      ? section.reasoning_effort
      : '__inherit__',
    interleaved_thinking: boolToTri(section.interleaved_thinking),
    max_tokens: Number.isFinite(section.max_tokens) ? String(section.max_tokens) : '',
    context_limit: Number.isFinite(section.context_limit) ? String(section.context_limit) : '',
    cache_salt: boolToTri(section.cache_salt),
    multimodal: boolToTri(section.multimodal),
    ultra: boolToTri(section.ultra),
    sharedHint: {
      reasoning_effort: shared.reasoning_effort || null,
      max_tokens: Number.isFinite(shared.max_tokens) ? shared.max_tokens : null,
      context_limit: Number.isFinite(shared.context_limit) ? shared.context_limit : null,
    },
  };
}

function parseOptionalPositiveInt(raw, fieldLabel) {
  const text = String(raw ?? '').trim();
  if (!text) return { ok: true, value: null };
  if (!/^\d+$/.test(text)) {
    return { ok: false, error: `${fieldLabel} 须为正整数或留空（继承）` };
  }
  const n = Number(text);
  if (!Number.isSafeInteger(n) || n <= 0) {
    return { ok: false, error: `${fieldLabel} 须大于 0` };
  }
  return { ok: true, value: n };
}

/// 校验并构造 modes.<act|plan> PATCH 载荷（不含 project.env，安全适配 repo/env/global）。
export function buildModeConfigPatch(mode, form) {
  const key = mode === 'plan' ? 'plan' : 'act';
  const maxTokens = parseOptionalPositiveInt(form?.max_tokens, 'max_tokens');
  if (!maxTokens.ok) return { error: maxTokens.error };
  const contextLimit = parseOptionalPositiveInt(form?.context_limit, 'context_limit');
  if (!contextLimit.ok) return { error: contextLimit.error };

  const reasoning = form?.reasoning_effort && form.reasoning_effort !== '__inherit__'
    ? form.reasoning_effort
    : null;

  return {
    patch: {
      modes: {
        [key]: {
          reasoning_effort: reasoning,
          interleaved_thinking: triToBool(form?.interleaved_thinking),
          max_tokens: maxTokens.value,
          context_limit: contextLimit.value,
          cache_salt: triToBool(form?.cache_salt),
          multimodal: triToBool(form?.multimodal),
          ultra: triToBool(form?.ultra),
        },
      },
    },
  };
}

/// 构造 Env 切换载荷（严格走 scope=repo，遵循 PATCH /api/config 契约）。
export function buildEnvSwitchPatch(action, envName = '') {
  if (action === 'select') {
    const clean = String(envName || '').trim();
    if (!clean) return { error: '请选择有效的 Env 名称' };
    return { scope: 'repo', patch: { project: { env: clean } } };
  }
  if (action === 'disable') {
    return { scope: 'repo', patch: { project: { env: '' } } };
  }
  if (action === 'clear') {
    return { scope: 'repo', patch: { project: { env: null } } };
  }
  return { error: '未知的 Env 切换操作' };
}

/// 生成附带 node_id 与可选 scope 的配置接口路径。
export function configEndpoint(path, nodeId, scope) {
  const query = new URLSearchParams();
  if (nodeId) query.set('node_id', nodeId);
  if (scope) query.set('scope', scope);
  const qs = query.toString();
  return qs ? `${path}?${qs}` : path;
}
