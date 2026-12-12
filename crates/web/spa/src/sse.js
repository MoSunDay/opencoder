// sse.js — SSE over fetch streaming so the Bearer header can be attached.
// Behavioral reference is the vanilla frontend's
// crates/web/src/assets/sse.js, whose reconnect decisions are mirrored:
//   * backoff 1s ×2 (cap 15s per product spec), reset on any received frame;
//   * max 5 consecutive failures, then a terminal 'failed' status;
//   * on reconnect, replay a bounded tail of the missed window through the
//     same reducer (the terminal frame of a finished run is always the head,
//     so a capped tail still converges — an uncapped replay of a fast stream
//     freezes the console, found by real-browser acceptance);
//   * on reconnect, an optional `onResync` callback owns the cursor: it
//     rebuilds the caller's fold state from the store snapshot at a /seq
//     watermark and returns that floor (frames at/below it are already
//     reflected); without it the capped-tail cursor below applies;
//   * a terminal done/error frame closes the stream for good, EXCEPT an
//     `error` frame carrying `data.lag` (server-side consumer lag, api.rs
//     map_broadcast_result) — that one is a re-sync signal and reconnects.
//
// openStream({ path, sessionId, after, onFrame, onStatus, signal }) →
// { abort() }. `path` must NOT carry an ?after= param; this module owns the
// cursor, starting at `after` (0 = full replay).

import { apiGet, authFetch } from './api.js';

const BACKOFF_START_MS = 1000;
const BACKOFF_CAP_MS = 15000;
/// Max frames replayed on reconnect (see reconnectCursor).
const REPLAY_CAP_FRAMES = 400;
const MAX_ATTEMPTS = 5;

export function openStream({ path, sessionId, after, onFrame, onStatus, onResync, onEnd, signal, executionHistory = false, requireEnd = false }) {
  // `ctrl` is the CURRENT connection's abort controller: restart() swaps it
  // after aborting so the replacement stream gets a fresh signal.
  let ctrl = new AbortController();
  let stopped = false;
  // True once restart() retired the live connection: its readLoop must stop
  // consuming buffered blocks immediately (they would double-deliver what the
  // replacement stream is about to replay).
  let retired = false;
  let attempts = 0;
  let backoff = BACKOFF_START_MS;
  let lastSeq = Number.isFinite(after) ? after : 0;
  let timer = null;
  let releaseReconnect = false;
  let connectGen = 0;

  const report = (status, info) => {
    if (typeof onStatus === 'function') {
      onStatus(status, info);
    }
  };
  const externalAbort = () => stop();
  if (signal) {
    if (signal.aborted) {
      stop();
    } else {
      signal.addEventListener('abort', externalAbort, { once: true });
    }
  }

  function stop() {
    if (stopped) {
      return;
    }
    stopped = true;
    connectGen += 1;
    clearTimeout(timer);
    timer = null;
    ctrl.abort();
    if (signal) {
      signal.removeEventListener('abort', externalAbort);
    }
    report('closed');
  }

  /// Parse one SSE block (lines up to a blank line) → {event, data} | null.
  function parseBlock(block) {
    let event = 'message';
    let idSeq = null;
    const dataLines = [];
    for (const rawLine of block.split('\n')) {
      const line = rawLine.replace(/\r$/, '');
      if (!line || line.startsWith(':')) {
        continue; // keep-alive comment
      }
      if (line.startsWith('event:')) {
        event = line.slice(6).trim();
      } else if (line.startsWith('data:')) {
        dataLines.push(line.slice(5).replace(/^ /, ''));
      } else if (line.startsWith('id:')) {
        const n = parseInt(line.slice(3).trim(), 10);
        if (Number.isFinite(n)) {
          idSeq = n;
        }
      }
    }
    if (!dataLines.length) {
      return null;
    }
    const raw = dataLines.join('\n');
    let data;
    try {
      data = JSON.parse(raw);
    } catch {
      data = { raw };
    }
    // ONLY the SSE `id:` line is the persisted event-row seq (api_events.rs):
    // it feeds reduce.js's applySeq watermark and handleBlock's transport
    // dedup. A `seq` field INSIDE data is a different namespace — e.g.
    // steer/queue_consumed carry the session_inputs row seq (TUI queue-row
    // identity), which restarts from 1 each session and stays far below the
    // event watermark mid-run. Lifting it onto frame.seq made the transport
    // dedup silently DROP the live steer echo as a "replay repeat" (the echo
    // then only reappeared after the done rebuild), and let applySeq regress
    // the resync cursor. Live frames not yet persisted simply carry seq null.
    return { event, data, seq: idSeq };
  }

  function handleBlock(block) {
    const frame = parseBlock(block);
    if (!frame) {
      return;
    }
    if (frame.event === 'stream_end' && frame.data?.finished === true) {
      stop();
      // Transport completion is distinct from a session done/error event.
      // The chat owner must reconcile it even when no runner event exists.
      onEnd?.(lastSeq);
      return;
    }
    if (frame.event === 'reconnect') {
      releaseReconnect = true;
      attempts = 0;
      backoff = 100;
      restart();
      return;
    }
    if (executionHistory && frame.event === 'error' && frame.seq === null) { restart(); return; }
    attempts = 0; // any frame proves the stream is alive
    backoff = BACKOFF_START_MS;
    report('live');
    // Transport dedup (mirror of the server's tier-1 check): a frame whose
    // seq sits at/below the last seq we DELIVERED is a replay repeat — drop
    // it whole (no onFrame, no lag/terminal handling: the original copy
    // already made those decisions). lastSeq only ever advances here, so an
    // ascending replay never trips the guard.
    const seq = frame.seq !== null && Number.isFinite(frame.seq) ? frame.seq : null;
    if (seq !== null && seq <= lastSeq) {
      return;
    }
    if (seq !== null) {
      lastSeq = seq;
    }
    if (typeof onFrame === 'function') {
      onFrame(frame);
    }
    // Server-side consumer lag carries a `lag` marker (api.rs
    // map_broadcast_result): we fell behind the broadcast, but the RUN is
    // usually still going. Treat it as a re-sync signal — reconnect from the
    // persisted head — never as a terminal error (that used to freeze the
    // tab on `error` forever while the run kept producing).
    if (frame.event === 'error' && frame.data && Number.isFinite(frame.data.lag)) {
      restart();
      return;
    }
    if (!executionHistory && (frame.event === 'done' || frame.event === 'error')) {
      stop(); // terminal for the subscribed task: never reconnect
    }
  }

  async function readLoop(resp) {
    const reader = resp.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    for (;;) {
      const { done, value } = await reader.read();
      if (stopped || retired) {
        try {
          reader.cancel();
        } catch {
          /* already gone */
        }
        return;
      }
      if (done) {
        break;
      }
      buffer += decoder.decode(value, { stream: true });
      let sep;
      while ((sep = buffer.indexOf('\n\n')) >= 0) {
        const block = buffer.slice(0, sep);
        buffer = buffer.slice(sep + 2);
        handleBlock(block);
        if (stopped || retired) {
          // Blocks still buffered on a retired connection are dropped: the
          // reconnect replay covers them from the cursor.
          return;
        }
      }
    }
    if (stopped || retired) {
      return; // restart()/stop() already owns the reconnection decision
    }
    if (executionHistory && !requireEnd) {
      // Fleet streams replay multiple runs of one execution. Historical
      // done/error frames are boundaries, and only EOF ends this snapshot.
      // The caller reopens from its last seq when execution resumes.
      stop();
      return;
    }
    // Server closed cleanly WITHOUT a terminal frame (proxy timeout, server
    // restart mid-run). Mirror of sse.js's error → tryReconnect path: retry
    // from the last cursor; the attempt cap ends pathological loops. (A clean
    // close is never the normal end — finished tasks carry a done frame.)
    scheduleReconnect();
  }

  /// Retire the CURRENT connection without closing the stream: abort its
  /// controller (the old readLoop dies with a silent AbortError) but keep the
  /// stream logically open — `stopped` stays false, no 'closed' is reported —
  /// then reconnect from the persisted head. This is the lag path (P0-2): the
  /// server keeps its merged stream alive after a Lagged recv error, so
  /// scheduling a reconnect while the old readLoop kept running delivered
  /// every frame twice (old + new stream racing) and stacked one connection
  /// per repeated lag frame until some terminal frame aborted the shared
  /// controller. restart() guarantees at most one live connection.
  function restart() {
    if (stopped) {
      return;
    }
    retired = true;
    connectGen += 1;
    ctrl.abort();
    ctrl = new AbortController();
    scheduleReconnect();
  }

  /// Mirror of sse.js tryReconnect: every retry re-reads the persisted head
  /// via /api/sessions/:id/seq so a reconnect never replays the whole dialog
  /// from 0 (frames missed in the gap are covered by the done → transcript
  /// reload in chat.jsx). Never regress below the last cursor we actually saw.
  function scheduleReconnect() {
    if (stopped) {
      return;
    }
    if (attempts >= MAX_ATTEMPTS) {
      report('failed');
      stop();
      return;
    }
    const delay = Math.min(backoff, BACKOFF_CAP_MS);
    backoff *= 2;
    attempts += 1;
    const gen = connectGen;
    report('reconnecting', { attempt: attempts, delay });
    timer = setTimeout(async () => {
      timer = null;
      if (stopped || gen !== connectGen) {
        return;
      }
      const resolved = await reconnectCursor();
      if (stopped || gen !== connectGen) return;
      if (resolved && typeof resolved === 'object' && resolved.done) {
        stop();
        return;
      }
      connect(resolved);
    }, delay);
  }

  /// Reconnect cursor: the run may have raced ahead while the link was down,
  /// so ask the store for the head — then cap how much of the missed window
  /// gets replayed (a fast stream can miss tens of thousands of delta frames
  /// and folding them all back in freezes the tab; a finished run's terminal
  /// frame IS the head, so the capped tail still converges).
  async function reconnectCursor() {
    if (releaseReconnect) {
      releaseReconnect = false;
      return lastSeq;
    }
    // Resync protocol (round-2 #5): when the app supplies `onResync` it owns
    // the re-sync — it rebuilds the fold state from the store snapshot at a
    // /seq watermark and returns that floor; we stream strictly above it.
    // Without a rebuild the replay tail folds into the dirty live state and
    // every frame consumed since the last id'd one double-folds (live frames
    // carry no seq, so the client cannot dedup them against the replay).
    // Never regress below the last seq actually delivered.
    if (typeof onResync === 'function') {
      try {
        const res = await onResync(lastSeq);
        if (res && typeof res === 'object') {
          if (res.done) {
            return { done: true, cursor: Number.isFinite(res.floor) ? Math.max(lastSeq, res.floor) : lastSeq };
          }
          if (Number.isFinite(res.floor) && res.floor >= 0) {
            return Math.max(lastSeq, res.floor);
          }
        } else if (Number.isFinite(res) && res >= 0) {
          return Math.max(lastSeq, res);
        }
      } catch {
        /* snapshot unavailable: fall through to the capped legacy cursor */
      }
    }
    if (!sessionId) {
      return lastSeq;
    }
    try {
      const j = await apiGet('/api/sessions/' + encodeURIComponent(sessionId) + '/seq');
      const head = j && typeof j.seq === 'number' ? j.seq : 0;
      return Math.max(lastSeq, head - REPLAY_CAP_FRAMES);
    } catch {
      return lastSeq; // seq fetch failed: counts as another attempt on retry
    }
  }

  async function connect(after) {
    if (stopped) {
      return;
    }
    const myCtrl = ctrl;
    retired = false; // this connection owns the stream until the next restart()
    const pathAndQuery = path + (path.includes('?') ? '&' : '?') + 'after=' + after;
    try {
      const resp = await authFetch('GET', pathAndQuery, undefined, { signal: myCtrl.signal });
      if (stopped || retired || myCtrl.signal.aborted) {
        return;
      }
      if (!resp.ok || !resp.body) {
        throw new Error('stream HTTP ' + resp.status);
      }
      report('open');
      await readLoop(resp);
    } catch (e) {
      if (stopped || myCtrl.signal.aborted || (e && e.name === 'AbortError')) {
        return;
      }
      scheduleReconnect();
    }
  }

  /// Immediate foreground/online resume: cancels any backoff wait, retires
  /// a potentially half-open socket, resyncs via onResync (or uses an
  /// explicit caller-verified `overrideAfter` watermark), and reconnects now.
  function resume(overrideAfter) {
    if (stopped) return false;
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    attempts = 0;
    backoff = BACKOFF_START_MS;
    retired = true;
    const gen = ++connectGen;
    ctrl.abort();
    ctrl = new AbortController();
    report('reconnecting', { attempt: 0, delay: 0 });
    if (Number.isFinite(overrideAfter) && overrideAfter >= 0) {
      const nextAfter = Math.max(lastSeq, overrideAfter);
      lastSeq = nextAfter;
      connect(nextAfter);
      return true;
    }
    Promise.resolve(reconnectCursor()).then((resolved) => {
      if (stopped || gen !== connectGen) return;
      if (resolved && typeof resolved === 'object' && resolved.done) {
        stop();
        return;
      }
      connect(resolved);
    });
    return true;
  }

  connect(Number.isFinite(after) ? after : 0);

  return { abort: stop, resume, isStopped: () => stopped };
}
