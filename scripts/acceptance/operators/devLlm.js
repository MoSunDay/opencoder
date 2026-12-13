// scripts/acceptance/operators/devLlm.js — 轻量回环 OpenAI SSE 桩，支持真实 bash 工具回合与普通回复（纯函数无 class）。
const http = require('node:http');

function textOf(content) {
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) return content.map((p) => (p && p.text) || '').join('\n');
  return '';
}

function writeSse(res, chunks) {
  res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
  for (const chunk of chunks) {
    res.write(`data: ${JSON.stringify(chunk)}\n\n`);
  }
  res.write('data: [DONE]\n\n');
  res.end();
}

function createOperatorTestLlm() {
  const server = http.createServer((req, res) => {
    const bufs = [];
    req.on('data', (c) => bufs.push(c));
    req.on('end', () => {
      let body = {};
      try { body = JSON.parse(Buffer.concat(bufs).toString('utf8')); } catch {}
      const messages = Array.isArray(body.messages) ? body.messages : [];
      if (body.max_tokens === 64 && !(body.tools || []).length) {
        return writeSse(res, [{
          id: 't1',
          choices: [{ index: 0, delta: { role: 'assistant', content: 'e2e-op-title' }, finish_reason: 'stop' }],
          usage: { prompt_tokens: 4, completion_tokens: 2, total_tokens: 6 },
        }]);
      }

      const users = messages.filter((m) => m && m.role === 'user').map((m) => textOf(m.content));
      const tools = messages.filter((m) => m && m.role === 'tool').map((m) => textOf(m.content));
      const lastUser = users.at(-1) || '';
      const bashMatch = /RUN_BASH:(.+)/.exec(lastUser);

      if (bashMatch && tools.length === 0) {
        const command = bashMatch[1].trim();
        return writeSse(res, [{
          id: 'tc1',
          choices: [{
            index: 0,
            delta: {
              role: 'assistant',
              tool_calls: [{
                index: 0,
                id: 'call_e2e_bash_1',
                type: 'function',
                function: { name: 'bash', arguments: JSON.stringify({ command }) },
              }],
            },
            finish_reason: 'tool_calls',
          }],
          usage: { prompt_tokens: 10, completion_tokens: 8, total_tokens: 18 },
        }]);
      }

      const reply = tools.length > 0
        ? `E2E_BASH_DONE:${tools.at(-1).trim()}`
        : `E2E_CHAT_OK:${lastUser.slice(0, 60)}`;
      return writeSse(res, [{
        id: 'm1',
        choices: [{ index: 0, delta: { role: 'assistant', content: reply }, finish_reason: 'stop' }],
        usage: { prompt_tokens: 10, completion_tokens: 6, total_tokens: 16 },
      }]);
    });
  });

  return {
    listen: () => new Promise((resolve, reject) => {
      server.on('error', reject);
      server.listen(0, '127.0.0.1', () => {
        const { port } = server.address();
        resolve(`http://127.0.0.1:${port}/v1`);
      });
    }),
    close: () => new Promise((resolve) => server.close(() => resolve())),
  };
}

module.exports = { createOperatorTestLlm };
