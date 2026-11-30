// conversations/sse.js — record one session's SSE event stream as the wire
// ground truth behind the browser observations: authenticated
// GET /api/sessions/:id/events?after=<seq>, `id:` / `event:` / `data:`
// framing (crates/control/src/api/stream.rs) until the terminal
// `stream_end` frame. A second subscriber never disturbs the page's own feed.
async function recordEvents({ base, token, sessionId, after = 0 }) {
  const events = [];
  const response = await fetch(`${base}/api/sessions/${encodeURIComponent(sessionId)}/events?after=${after}`, {
    headers: { authorization: `Bearer ${token}` }, signal: AbortSignal.timeout(240000),
  });
  if (!response.ok) throw new Error(`events ${response.status}: ${await response.text()}`);
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  const pump = (async () => {
    let buffer = '';
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return;
      buffer += decoder.decode(value, { stream: true });
      for (let cut = buffer.indexOf('\n\n'); cut >= 0; cut = buffer.indexOf('\n\n')) {
        const frame = buffer.slice(0, cut);
        buffer = buffer.slice(cut + 2);
        const row = { seq: null, event: '', data: '' };
        for (const line of frame.split('\n')) {
          if (line.startsWith('id:')) row.seq = Number(line.slice(3).trim());
          else if (line.startsWith('event:')) row.event = line.slice(6).trim();
          else if (line.startsWith('data:')) row.data += line.slice(5).trim();
        }
        if (!row.event) continue; // keep-alive comment frames carry no event
        if (row.event === 'stream_end') return;
        events.push(row);
      }
    }
  })();
  return { events, pump, kinds: () => events.map((row) => row.event) };
}
module.exports = { recordEvents };
