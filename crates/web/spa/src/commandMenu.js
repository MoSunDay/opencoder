// commandMenu.js — pure slash-command + `$skill` + `@agent` catalog for the
// composer.
// TUI parity source: the tui slash commands (act/plan/compact/model/
// annotation/fork/clear_context) and the runner's TEXT control heads
// (crates/session/src/control_cmd.rs): while a drain runs, /act //plan
// travel as ordinary prompts and the runner applies them at the boundary.
// The clear-context heads (`/act_clear_context`, legacy `/clear_context`)
// arm the 5s countdown only for an IDLE plan session (sessionGates.clearGate
// — clear_confirm.rs parity); on a busy session the text steers verbatim.
// Agent entries (`@name`) mirror the TUI `/agent` picker: picking switches
// the session's primary agent (POST /api/sessions/:id/agent) or, with no
// session yet, stages it onto creation. No React, no fetch — vitest
// exercises the filter directly.
import { fuzzyScore } from './fuzzy.js';

/// The fixed `/` catalog. `kind` drives execution in chat.jsx:
///   agent      → POST /agent (busy: send the text, runner applies it)
///   agentpick  → switch the primary agent to `value` (@-entry pick)
///   agentcmd   → complete the token into `/agent ` for a manual name
///   text       → send as a normal prompt (runner control heads)
///   compact    → POST /compact
///   model      → open the model picker modal
///   annotation → open the annotation input modal
///   fork       → POST /fork, select the new session
export const COMMAND_CATALOG = [
  { cmd: '/act', desc: '切换到 act 模式', kind: 'agent', value: 'act' },
  { cmd: '/plan', desc: '切换到 plan 只读模式', kind: 'agent', value: 'plan' },
  {
    cmd: '/agent',
    desc: '切换 primary agent：@ 选择，或输入 /agent <name>',
    kind: 'agentcmd',
  },
  { cmd: '/act_clear_context', desc: '清空上下文：保留计划并执行，切回 act（仅 plan 空闲可武装，5s 可撤回）', kind: 'text' },
  { cmd: '/clear_context', desc: '清空上下文（旧写法，门控同上）', kind: 'text' },
  { cmd: '/compact', desc: '压缩上下文', kind: 'compact' },
  { cmd: '/model', desc: '切换模型', kind: 'model' },
  { cmd: '/annotation', desc: '设置批注', kind: 'annotation' },
  { cmd: '/fork', desc: 'fork 当前会话', kind: 'fork' },
  { cmd: '/config', desc: '查看/编辑 Act/Plan 生成参数配置', kind: 'config' },
  { cmd: '/env', desc: '切换命名配置环境（Env）', kind: 'env' },
  { cmd: '/envs', desc: '切换命名配置环境（/env 别名）', kind: 'env' },
  { cmd: '/subtasks', desc: '查看与管理当前会话的子任务（Steering / 取消 / 摘要）', kind: 'subtasks' },
  { cmd: '/bg', desc: '查看与管理当前会话后台执行的 Shell（实时输出 / 终止）', kind: 'bg' },
  { cmd: '/skill', desc: '查看节点 Skill 目录、插入引用或切换默认注入', kind: 'skillmenu' },
  { cmd: '/mcp', desc: '查看与启停节点 MCP Server 配置', kind: 'mcp' },
  { cmd: '/review', desc: '审阅当前 Plan 计划、修改摘要与工作区文件', kind: 'review' },
  { cmd: '/new', desc: '开启空白新任务（保留历史会话，提交后自动新建）', kind: 'new_dialog' },
  { cmd: '/stop', desc: '中断当前执行（等同双击 Esc）', kind: 'stop' },
  { cmd: '/task', desc: '查看与切换历史会话列表', kind: 'task_list' },
  { cmd: '/todo', desc: '将当前需求草稿沉淀为项目 TODO 并复制深链', kind: 'promote_todo' },
];

/// Bare slash commands intercepted locally in the composer (no session POST).
export const LOCAL_DRAWER_COMMANDS = Object.freeze({
  '/config': 'config',
  '/env': 'env',
  '/envs': 'env',
  '/subtasks': 'subtasks',
  '/bg': 'bg',
  '/skill': 'skillmenu',
  '/mcp': 'mcp',
  '/review': 'review',
  '/new': 'new_dialog',
  '/stop': 'stop',
  '/task': 'task_list',
  '/todo': 'promote_todo',
});

/// GET /api/skills items → `$` entries. Disabled skills still list (the TUI
/// completes them too; the runner rejects at admission with its own error).
export function skillsToCommands(skills) {
  const list = Array.isArray(skills) ? skills : [];
  return list
    .filter((s) => s && typeof s.name === 'string' && s.name)
    .map((s) => ({ cmd: '$' + s.name, desc: String(s.description || ''), kind: 'skill', value: s.name }));
}

/// Agent entries for the `@` menu — the input list is mode-dependent and
/// the caller (chat.jsx) decides: Operator mode passes the builtin primaries
/// merged in front of the registered cards
/// (`mergeBuiltinPrimaryAgentCards`), Agent mode passes the registered
/// cards only. `value` is the switch target for POST /api/sessions/:id/agent
/// (or the staged creation `agent`); `desc` carries the server-computed
/// one-line identity (prompt-pool soul.md first line). Only primary-capable
/// cards are selectable — the switch endpoint 400s on anything else, so
/// `primary !== false` keeps the picker honest about what it can switch to.
export function agentsToCommands(agents) {
  const list = Array.isArray(agents) ? agents : [];
  return list
    .filter((a) => a && typeof a.name === 'string' && a.name && a.primary !== false)
    .map((a) => ({ cmd: '@' + a.name, desc: String(a.description || ''), kind: 'agentpick', value: a.name }));
}

/// GET /api/workspace/files paths → `#` entries for workspace file mentions.
/// Uses `#` so existing `@agent` fuzzy matching remains completely unaffected.
export function filesToCommands(files) {
  const list = Array.isArray(files) ? files : [];
  return list
    .filter((p) => typeof p === 'string' && p.trim())
    .map((raw) => {
      const clean = raw.trim().replace(/^\.\//, '');
      return { cmd: '#' + clean, desc: '工作区文件', kind: 'file', value: clean };
    });
}

/// The trailing `/word` | `$word` | `@word` token of the composer text, or
/// null when the text does not end in one (whitespace-terminated or plain
/// prose). `@` rides the same trailing-token rule as the TUI file-mention
/// sigil — here it opens the agent picker side of the menu instead.
export function lastCommandToken(text) {
  const t = typeof text === 'string' ? text : '';
  const m = t.match(/(\/|\$|@|#)([^\s]*)$/);
  if (!m) {
    return null;
  }
  return { sigil: m[1], query: m[2] };
}

/// Cap on rendered menu rows — a long `$` tail must not flood the composer.
export const MENU_CAP = 8;

/// Entries matching the LAST `/…`/`$…`/`@…` token of `text`. Fixed commands
/// and skills keep the case-insensitive prefix on `cmd` (sigil included —
/// `$deb` matches `$debug`, never `/debug`); agent entries (`@name`) use the
/// TUI fuzzy matcher instead: subsequence on the agent name (primary) with
/// the description as fallback, so `@cd` matches `coder` and `@wr` matches
/// `writer`. An empty query lists that sigil's whole side; the list caps at
/// MENU_CAP, fuzzy agent hits sorted best-score-first (TUI parity).
export function filterCommands(catalog, text) {
  const token = lastCommandToken(text);
  if (!token) {
    return [];
  }
  const needle = (token.sigil + token.query).toLowerCase();
  const entries = (Array.isArray(catalog) ? catalog : [])
    .filter((e) => e && typeof e.cmd === 'string');
  const fuzzyHits = [];
  const rest = [];
  entries.forEach((e) => {
    if (e.kind === 'agentpick') {
      // `@` entries answer the `@` sigil only — `/act` must never surface
      // `@writer` just because the description fuzzily matches.
      if (token.sigil !== '@') {
        return;
      }
      const q = token.query.toLowerCase();
      const score = fuzzyScore(q, e.value.toLowerCase())
        ?? fuzzyScore(q, String(e.desc || '').toLowerCase());
      if (score !== null) {
        fuzzyHits.push([score, e]);
      }
      return;
    }
    if (e.kind === 'file') {
      if (token.sigil !== '#') {
        return;
      }
      const q = token.query.toLowerCase();
      const score = fuzzyScore(q, e.value.toLowerCase());
      if (score !== null) {
        fuzzyHits.push([score, e]);
      }
      return;
    }
    if (e.cmd.toLowerCase().startsWith(needle)) {
      rest.push(e);
    }
  });
  fuzzyHits.sort((a, b) => a[0] - b[0]);
  return rest.concat(fuzzyHits.map(([, e]) => e)).slice(0, MENU_CAP);
}

/// Catalog + skills + agents + workspace files in one call.
export function commandsForInput(text, skills, agents, files = []) {
  return filterCommands(
    COMMAND_CATALOG.concat(
      skillsToCommands(skills),
      agentsToCommands(agents),
      filesToCommands(files),
    ),
    text,
  );
}

/// Menu click → new composer text. Skill entries complete the token into
/// `$name `; the `/agent` command entry completes into `/agent ` (the manual
/// name then rides the prompt, runner-parsed); other entries replace it with
/// `cmd ` so arguments can follow.
export function replaceToken(text, entry) {
  const t = typeof text === 'string' ? text : '';
  const token = lastCommandToken(t);
  if (!token) {
    return t;
  }
  const head = t.slice(0, t.length - (token.sigil + token.query).length);
  const inserted = entry && entry.kind === 'skill'
    ? '$' + String((entry && entry.value) || '')
    : (entry && entry.kind === 'file'
      ? String((entry && entry.value) || '')
      : String((entry && entry.cmd) || ''));
  return head + inserted + ' ';
}

/// Composer text minus the trailing `/…`/`$…` token — chat.jsx clears the
/// token before executing a picked command so nothing stale is left behind.
export function stripLastToken(text) {
  const t = typeof text === 'string' ? text : '';
  const token = lastCommandToken(t);
  return token ? t.slice(0, t.length - (token.sigil + token.query).length) : t;
}
