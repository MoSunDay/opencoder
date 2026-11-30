// conversations/llmScript.js — scripted loopback LLM for transcript.js.
// OpenAI-compatible `POST /chat/completions` SSE (what crates/llm sends:
// stream + include_usage, tools with `bash`), whose answer is derived from the
// conversation itself so the node drives a REAL session:
//   * summarization requests (system prompt of the compaction pipeline) → a
//     summary streamed in chunks;
//   * otherwise the scenario is read from the latest user text marker
//     (`e2e-<scenario>`) and the round from the number of `tool` results.
// Named gates let the browser script hold the model mid-stream, observe the
// transcript, then release it (`reached` / `release`). Tool calls run `bash`
// on the node and block until a release FILE exists, so in-flight states are
// observable deterministically (release files live in `gatesDir`). `/embeddings`
// is answered like platform.js.
const http = require('node:http');
const path = require('node:path');

const SUMMARY_SYSTEM = 'You are an anchored context summarization assistant';
const SUMMARY_PREFIX = '[Conversation summary so far';
const MARKERS = ['ladder', 'switch', 'compaction'];
const USAGE = { prompt_tokens: 10, completion_tokens: 4, total_tokens: 14 };
const BIG_USAGE = { prompt_tokens: 100000, completion_tokens: 4, total_tokens: 100004 };

const contentText = (content) => (typeof content === 'string' ? content
  : Array.isArray(content) ? content.map((part) => part && part.text || '').join('\n') : '');

function classify(request) {
  const messages = Array.isArray(request.messages) ? request.messages : [];
  // title generation: the whole transcript, no tools, max_tokens 64
  if (request.max_tokens === 64 && !(request.tools || []).length) {
    return { kind: 'title', round: 0, hasSummary: false, turn: '', marker: 'title' };
  }
  const system = messages.find((m) => m && m.role === 'system');
  if (typeof system?.content === 'string' && system.content.startsWith(SUMMARY_SYSTEM)) {
    return { kind: 'summary', round: 0, hasSummary: false, marker: 'summary' };
  }
  const users = messages.filter((m) => m && m.role === 'user');
  const texts = users.map((m) => contentText(m.content));
  const text = texts.join('\n');
  const hasSummary = texts.some((t) => t.startsWith(SUMMARY_PREFIX));
  // The summarized head takes the scenario marker with it; a continuation
  // request carries only the synthetic summary + the retained tail, so it
  // continues the compaction scenario (the only one that yields a summary).
  const marker = hasSummary ? 'compaction' : MARKERS.find((name) => text.includes('e2e-' + name)) || 'default';
  return {
    kind: marker,
    round: messages.filter((m) => m && m.role === 'tool').length,
    hasSummary,
    // latest user text: tells the turns of one scenario apart
    turn: /-(first|second)\b/.exec(texts.at(-1) || '')?.[1] || '',
    marker,
  };
}

// `gatesDir` must be traversable by the node's unprivileged workload
// identity (the agent drops bash tools to a dedicated uid): 0o755, outside
// the 0o700 evidence root.
function createScriptedLlm({ gatesDir }) {
  const requests = [];
  const gates = new Map();
  const releaseFile = (name) => path.join(gatesDir, name);
  const server = http.createServer((req, res) => {
    handle(req, res).catch((error) => {
      requests.push({ error: error.message });
      if (!res.headersSent) res.writeHead(500, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ error: { message: error.message } }));
    });
  });
  const write = (res, payload) => res.write(`data: ${JSON.stringify(payload)}\n\n`);
  const hold = (name) => new Promise((resolve) => {
    if (gates.has(name)) throw new Error(`gate reached twice: ${name}`);
    gates.set(name, resolve);
  });
  // Text answers stream as content deltas. The node persists TextDelta
  // frames in batches (crates/session/src/event_sink.rs: DELTA_BATCH /
  // DELTA_BYTES) and the web SSE reads persisted events, so a held stream is
  // only VISIBLE in the browser once a batch flushed: `before` therefore
  // carries ≥ DELTA_BYTES of 1-char deltas (≈49 B each) ahead of the gate,
  // then the stream holds, then `after` streams after the release.
  const SAY_FILL = 200;
  const text = async (res, ctx, before, after, usage, gate) => {
    const chunks = (list) => list.map((chunk) => ({ choices: [{ index: 0, delta: { role: 'assistant', content: chunk }, finish_reason: null }] }));
    for (const frame of chunks(before)) write(res, frame);
    if (gate) await hold(gate);
    for (const [index, frame] of chunks(after).entries()) {
      write(res, frame);
      if (index < after.length - 1) await new Promise((r) => setTimeout(r, 120));
    }
    write(res, { choices: [{ index: 0, delta: {}, finish_reason: 'stop' }], usage });
    res.end('data: [DONE]\n\n');
  };
  const plain = (res, ctx, chunks, usage) => text(res, ctx, chunks, [], usage);
  // A tool-call round: optional reasoning (opens a NEW ladder step — TUI
  // chat_steps.rs: calls append to the current step until a later thinking
  // run opens the next one, so two rounds → `Step(1)` / `Step(2)`) and an
  // optional Say ahead of the call. The bash command blocks until the
  // release FILE exists, so the in-flight state is observable.
  const tool = (res, ctx, release, marker, { thinking, say = [], usage = USAGE } = {}) => {
    const command = `while [ ! -f ${releaseFile(release)} ]; do sleep 0.2; done; echo ${marker}`;
    const call = { index: 0, id: 'call_' + release, type: 'function', function: { name: 'bash', arguments: JSON.stringify({ command }) } };
    const content = (delta) => write(res, { choices: [{ index: 0, delta: { role: 'assistant', ...delta }, finish_reason: null }] });
    if (thinking) content({ reasoning_content: thinking });
    for (const chunk of say) content({ content: chunk });
    content({ tool_calls: [call] });
    write(res, { choices: [{ index: 0, delta: {}, finish_reason: 'tool_calls' }], usage });
    res.end('data: [DONE]\n\n');
  };
  const plans = {
    summary: (res, ctx) => text(res, ctx, ['e2e-summary-line-1\n'], ['## Important Details\n', '- e2e-summary-line-3\n'], USAGE, 'compaction:summary'),
    ladder: (res, ctx) => (ctx.round === 0 ? tool(res, ctx, 'release-1', 'E2E_TOOL_ONE')
      : ctx.round === 1 ? tool(res, ctx, 'release-2', 'E2E_TOOL_TWO', { thinking: 'e2e-think-step-2' })
        : text(res, ctx, ['e2e-say-part-1\n', ...Array(SAY_FILL).fill('x')], ['\ne2e-say-part-2 ', 'e2e-say-part-3'], USAGE, 'ladder:say')),
    // turn 1 holds before its first frame (the browser provokes the refused
    // mid-run pick), turn 2 answers on whatever model the session now uses.
    switch: async (res, ctx) => {
      if (ctx.turn === 'first') await hold('switch:round');
      return plain(res, ctx, [`e2e-switch-${ctx.turn || 'first'}-answer`], USAGE);
    },
    // round 1 reports a usage over the compaction budget → the runner
    // summarizes before round 2 (crates/session/src/runner/mod.rs should_compact)
    compaction: (res, ctx) => (ctx.hasSummary
      ? plain(res, ctx, ['e2e-after-compaction'], USAGE)
      : tool(res, ctx, 'release-compaction', 'E2E_COMPACTION_TOOL', { say: ['e2e-before-compaction\n'], usage: BIG_USAGE })),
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
