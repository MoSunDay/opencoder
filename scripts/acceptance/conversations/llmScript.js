// conversations/llmScript.js — deterministic loopback OpenAI-compatible SSE
// server for conversations/{transcript,gates,attachments,mobile}.js.
// Routes every request by inspecting the user prompts (a scenario marker in
// the user message, plus message-history shape for round/summary/title/steer):
//   ladder         round 0 → bash tool (release-1); round 1 → thinking + bash
//                  (release-2); round 2 → Say split across gate `ladder:say`
//   switch         turn `first` holds at `switch:round` (mid-run model pick
//                  must refuse); turn `second` answers directly
//   compaction     round 0 → Say + bash + BIG_USAGE (over compaction budget);
//                  summary request → splits across `compaction:summary`;
//                  post-summary round → `e2e-after-compaction`
//   hold           user prompt carrying `e2e-hold-<tag>` holds once on
//                  `hold:<tag>` (aborts cleanly on turn_cancel / steer);
//                  follow-up turns answer immediately with `e2e-followup-ok`
//   question       round 0 → calls `question` tool with preset options;
//                  round 1 → echoes `e2e-question-resolved:<tool-output>`
//   subagent       round 0 → calls `task` tool (`explore`, prompt
//                  `e2e-subagent-child`); round 1 → `e2e-subagent-parent-done`
//   subagent-child initial child turn streams a status prefix and holds at
//                  `subagent:child`; steered retry (containing `e2e-steer-child`)
//                  replies immediately with `e2e-subagent-steered-ok`
//   title          max_tokens === 64, no tools → `e2e-title`
//   default        `e2e-unscripted-answer`
const http = require('node:http');
const path = require('node:path');

const SUMMARY_SYSTEM = 'You are an anchored context summarization assistant';
const SUMMARY_PREFIX = '[Conversation summary so far';
const MARKERS = ['ladder', 'switch', 'bg-compact', 'bg-shell', 'compaction', 'subagent-child', 'subagent', 'question', 'hold'];
const USAGE = { prompt_tokens: 10, completion_tokens: 4, total_tokens: 14 };
const BIG_USAGE = { prompt_tokens: 100000, completion_tokens: 4, total_tokens: 100004 };

const contentText = (content) => (typeof content === 'string' ? content
  : Array.isArray(content) ? content.map((part) => (part && part.text) || '').join('\n') : '');

function classify(request) {
  const messages = Array.isArray(request.messages) ? request.messages : [];
  if (request.max_tokens === 64 && !(request.tools || []).length) {
    return { kind: 'title', round: 0, hasSummary: false, turn: '', marker: 'title', texts: [], lastUser: '', lastTool: '' };
  }
  const system = messages.find((m) => m && m.role === 'system');
  if (typeof system?.content === 'string' && system.content.startsWith(SUMMARY_SYSTEM)) {
    return { kind: 'summary', round: 0, hasSummary: false, turn: '', marker: 'summary', texts: [], lastUser: '', lastTool: '' };
  }
  const users = messages.filter((m) => m && m.role === 'user');
  const texts = users.map((m) => contentText(m.content));
  const text = texts.join('\n');
  const lastUser = texts.at(-1) || '';
  const tools = messages.filter((m) => m && m.role === 'tool');
  const lastTool = tools.length ? contentText(tools.at(-1).content) : '';
  const hasSummary = texts.some((t) => t.startsWith(SUMMARY_PREFIX));
  const marker = hasSummary ? 'compaction' : MARKERS.find((name) => text.includes('e2e-' + name)) || 'default';
  const holdTag = /e2e-hold-([a-z0-9_-]+)/.exec(lastUser)?.[1] || /e2e-hold-([a-z0-9_-]+)/.exec(text)?.[1] || 'default';
  return {
    kind: marker,
    round: tools.length,
    hasSummary,
    turn: /-(first|second)\b/.exec(lastUser)?.[1] || '',
    marker,
    holdTag,
    texts,
    lastUser,
    lastTool,
  };
}

function createScriptedLlm({ gatesDir }) {
  const requests = [];
  const gates = new Map();
  const heldOnce = new Set();
  const releaseFile = (name) => path.join(gatesDir, name);
  const server = http.createServer((req, res) => {
    handle(req, res).catch((error) => {
      requests.push({ error: error.message });
      if (!res.headersSent) res.writeHead(500, { 'content-type': 'application/json' });
      if (!res.writableEnded) res.end(JSON.stringify({ error: { message: error.message } }));
    });
  });
  const write = (res, payload) => {
    if (!res.writableEnded && !res.destroyed) res.write(`data: ${JSON.stringify(payload)}\n\n`);
  };
  const hold = (name, res) => new Promise((resolve) => {
    if (gates.has(name)) throw new Error(`gate reached twice: ${name}`);
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      gates.delete(name);
      resolve();
    };
    gates.set(name, finish);
    if (res) res.once('close', finish);
  });
  const SAY_FILL = 200;
  const text = async (res, ctx, before, after, usage, gate) => {
    const chunks = (list) => list.map((chunk) => ({ choices: [{ index: 0, delta: { role: 'assistant', content: chunk }, finish_reason: null }] }));
    for (const frame of chunks(before)) write(res, frame);
    if (gate) await hold(gate, res);
    if (res.writableEnded || res.destroyed) return;
    for (const [index, frame] of chunks(after).entries()) {
      write(res, frame);
      if (index < after.length - 1) await new Promise((r) => setTimeout(r, 120));
    }
    write(res, { choices: [{ index: 0, delta: {}, finish_reason: 'stop' }], usage });
    if (!res.writableEnded && !res.destroyed) res.end('data: [DONE]\n\n');
  };
  const plain = (res, ctx, chunks, usage) => text(res, ctx, chunks, [], usage);
  const toolCall = (res, id, name, argsObj, { thinking, say = [], usage = USAGE } = {}) => {
    const call = { index: 0, id, type: 'function', function: { name, arguments: JSON.stringify(argsObj) } };
    const content = (delta) => write(res, { choices: [{ index: 0, delta: { role: 'assistant', ...delta }, finish_reason: null }] });
    if (thinking) content({ reasoning_content: thinking });
    for (const chunk of say) content({ content: chunk });
    content({ tool_calls: [call] });
    write(res, { choices: [{ index: 0, delta: {}, finish_reason: 'tool_calls' }], usage });
    if (!res.writableEnded && !res.destroyed) res.end('data: [DONE]\n\n');
  };
  const tool = (res, ctx, release, marker, { thinking, say = [], usage = USAGE } = {}) => {
    const command = `while [ ! -f ${releaseFile(release)} ]; do sleep 0.2; done; echo ${marker}`;
    toolCall(res, 'call_' + release, 'bash', { command }, { thinking, say, usage });
  };
  const plans = {
    summary: (res, ctx) => text(res, ctx, ['e2e-summary-line-1\n'], ['## Important Details\n', '- e2e-summary-line-3\n'], USAGE, 'compaction:summary'),
    ladder: (res, ctx) => (ctx.round === 0 ? tool(res, ctx, 'release-1', 'E2E_TOOL_ONE')
      : ctx.round === 1 ? tool(res, ctx, 'release-2', 'E2E_TOOL_TWO', { thinking: 'e2e-think-step-2' })
        : text(res, ctx, ['e2e-say-part-1\n', ...Array(SAY_FILL).fill('x')], ['\ne2e-say-part-2 ', 'e2e-say-part-3'], USAGE, 'ladder:say')),
    switch: async (res, ctx) => {
      if (ctx.turn === 'first') await hold('switch:round', res);
      if (res.writableEnded || res.destroyed) return;
      return plain(res, ctx, [`e2e-switch-${ctx.turn || 'first'}-answer`], USAGE);
    },
    compaction: (res, ctx) => (ctx.hasSummary
      ? plain(res, ctx, ['e2e-after-compaction'], USAGE)
      : tool(res, ctx, 'release-compaction', 'E2E_COMPACTION_TOOL', { say: ['e2e-before-compaction\n'], usage: BIG_USAGE })),
    hold: async (res, ctx) => {
      const gateName = `hold:${ctx.holdTag}`;
      if (ctx.lastUser.includes('e2e-hold-') && !heldOnce.has(gateName)) {
        heldOnce.add(gateName);
        await hold(gateName, res);
        if (res.writableEnded || res.destroyed) return;
        return plain(res, ctx, [`e2e-hold-${ctx.holdTag}-answer`], USAGE);
      }
      return plain(res, ctx, [`e2e-followup-ok:${ctx.lastUser.trim()}`], USAGE);
    },
    question: (res, ctx) => {
      if (ctx.round === 0) {
        return toolCall(res, 'call_mobile_question', 'question', {
          question: '请选择移动端部署确认策略？',
          options: ['立即发布并校验', '仅预检不发布'],
        });
      }
      return plain(res, ctx, [`e2e-question-resolved:${ctx.lastTool.trim()}`], USAGE);
    },
    subagent: (res, ctx) => {
      if (ctx.round === 0) {
        return toolCall(res, 'call_mobile_task', 'task', {
          description: '移动端验收巡检',
          prompt: 'e2e-subagent-child',
          subagent_type: 'explore',
        });
      }
      return plain(res, ctx, ['e2e-subagent-parent-done'], USAGE);
    },
    'subagent-child': async (res, ctx) => {
      if (ctx.texts.some((t) => t.includes('e2e-steer-child'))) {
        return plain(res, ctx, ['e2e-subagent-steered-ok'], USAGE);
      }
      if (ctx.round === 0) {
        return toolCall(res, 'call_child_read', 'read', { path: 'README.md' });
      }
      if (!heldOnce.has('subagent:child')) {
        heldOnce.add('subagent:child');
        await hold('subagent:child', res);
        if (res.writableEnded || res.destroyed) return;
      }
      return plain(res, ctx, ['e2e-subagent-child-done'], USAGE);
    },
    'bg-shell': (res, ctx) => {
      if (ctx.round === 0) {
        return toolCall(res, 'call_bg_live', 'bash', {
          command: 'echo bg-line-1; echo bg-line-2; sleep 60',
          background: true,
        });
      }
      if (ctx.texts.length >= 2) {
        return plain(res, ctx, ['e2e-bg-settled'], USAGE);
      }
      return plain(res, ctx, ['e2e-bg-launched'], USAGE);
    },
    'bg-compact': (res, ctx) => {
      if (ctx.hasSummary) return plain(res, ctx, ['e2e-after-compaction'], USAGE);
      return toolCall(res, 'call_bg_compact', 'bash', {
        command: 'echo bg-compact-pre-1',
        background: true,
      }, { say: ['e2e-before-bg-compact\n'], usage: BIG_USAGE });
    },
    title: (res, ctx) => plain(res, ctx, ['e2e-title'], USAGE),
    default: (res, ctx) => plain(res, ctx, ['e2e-unscripted-answer'], USAGE),
  };
  async function handle(req, res) {
    let raw = ''; for await (const chunk of req) raw += chunk;
    const request = raw ? JSON.parse(raw) : {};
    if (req.url.endsWith('/embeddings')) {
      const inputs = Array.isArray(request.input) ? request.input : [request.input];
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ object: 'list', data: inputs.map((_, index) => ({ object: 'embedding', index, embedding: [1, 0, 0] })), model: request.model, usage: { prompt_tokens: 1, total_tokens: 1 } }));
      return;
    }
    const ctx = classify(request);
    requests.push({ model: request.model, kind: ctx.kind, round: ctx.round, hasSummary: ctx.hasSummary, turn: ctx.turn, stream: request.stream === true, tools: (request.tools || []).length, maxTokens: request.max_tokens ?? null });
    res.writeHead(200, { 'content-type': 'text/event-stream' });
    await plans[ctx.kind](res, ctx);
  }
  return {
    server, requests,
    listen: () => new Promise((resolve) => server.listen(0, '127.0.0.1', () => resolve(`http://127.0.0.1:${server.address().port}/v1`))),
    reached: (name) => new Promise((resolve, reject) => {
      const end = Date.now() + 30000;
      const poll = setInterval(() => {
        if (gates.has(name)) { clearInterval(poll); resolve(); }
        else if (Date.now() > end) { clearInterval(poll); reject(new Error(`gate never reached: ${name}`)); }
      }, 50);
    }),
    release: (name) => { const go = gates.get(name); gates.delete(name); if (go) go(); },
    close: () => new Promise((resolve) => { server.closeAllConnections?.(); server.close(() => resolve()); }),
  };
}
module.exports = { createScriptedLlm };
