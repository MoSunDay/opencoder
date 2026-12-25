// Pure-functional O(1) structural metadata & incremental prefix memoization
// for reduce.js and reduce/snapshot.js. Uses WeakMap keyed by immutable turns
// array identity so zero extra keys leak onto state/turn objects.

const META_BY_TURNS = new WeakMap();
const SNAPSHOT_CACHE = [];
const MAX_SNAPSHOT_CACHE = 8;

const isLiveSayTurn = (t) => !!(t && t.kind === 'steps' && t.role === 'assistant' && t.sayStreaming === true);
const isTopThinkTurn = (t) => !!(t && t.kind === 'think');
const isRunningBgTurn = (t) => !!(t && t.kind === 'bg_shell' && t.status === 'running');

function scanTurnsMeta(turns) {
  const subagents = new Map();
  const bgShells = new Map();
  let runningBgShells = 0;
  let liveSayCount = 0;
  let topLevelThinkCount = 0;
  for (let i = 0; i < turns.length; i += 1) {
    const t = turns[i];
    if (!t) continue;
    if (t.kind === 'subagent' && t.id) subagents.set(t.id, i);
    else if (t.kind === 'bg_shell') {
      if (t.id) bgShells.set(t.id, i);
      if (t.status === 'running') runningBgShells += 1;
    } else if (t.kind === 'think') topLevelThinkCount += 1;
    else if (isLiveSayTurn(t)) liveSayCount += 1;
  }
  return { len: turns.length, subagents, bgShells, runningBgShells, liveSayCount, topLevelThinkCount };
}

export function turnsMetaOf(turns) {
  if (!Array.isArray(turns)) {
    return { len: 0, subagents: new Map(), bgShells: new Map(), runningBgShells: 0, liveSayCount: 0, topLevelThinkCount: 0 };
  }
  const hit = META_BY_TURNS.get(turns);
  if (hit && hit.len === turns.length) return hit;
  const fresh = scanTurnsMeta(turns);
  META_BY_TURNS.set(turns, fresh);
  return fresh;
}

export function fastSubagentIndex(turns, id) {
  if (!id || !Array.isArray(turns) || turns.length === 0) return -1;
  const meta = turnsMetaOf(turns);
  const idx = meta.subagents.get(id);
  if (idx !== undefined && idx < turns.length) {
    const t = turns[idx];
    if (t && t.kind === 'subagent' && t.id === id) return idx;
  }
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    if (turns[i] && turns[i].kind === 'subagent' && turns[i].id === id) {
      meta.subagents.set(id, i);
      return i;
    }
  }
  return -1;
}

export function fastBgShellIndex(turns, id) {
  if (!id || !Array.isArray(turns) || turns.length === 0) return -1;
  const meta = turnsMetaOf(turns);
  const idx = meta.bgShells.get(id);
  if (idx !== undefined && idx < turns.length) {
    const t = turns[idx];
    if (t && t.kind === 'bg_shell' && t.id === id) return idx;
  }
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    if (turns[i] && turns[i].kind === 'bg_shell' && turns[i].id === id) {
      meta.bgShells.set(id, i);
      return i;
    }
  }
  return -1;
}

export function fastClearSayStreaming(turns, clearFn) {
  if (!Array.isArray(turns) || turns.length === 0) return Array.isArray(turns) ? turns : [];
  const meta = turnsMetaOf(turns);
  if (meta.liveSayCount === 0) return turns;
  const next = clearFn(turns);
  if (next !== turns) {
    META_BY_TURNS.set(next, { ...meta, len: next.length, liveSayCount: 0 });
  }
  return next;
}

export function fastFlushPendingThink(turns, flushFn) {
  if (!Array.isArray(turns) || turns.length === 0) return turns;
  const meta = turnsMetaOf(turns);
  if (meta.topLevelThinkCount === 0) return turns;
  return flushFn(turns);
}

export function fastReconcileOrphanedBgShells(turns, nowMs, reconcileFn) {
  if (!Array.isArray(turns) || turns.length === 0) return turns;
  const meta = turnsMetaOf(turns);
  if (meta.runningBgShells === 0) return turns;
  const next = reconcileFn(turns, nowMs);
  if (next !== turns) {
    META_BY_TURNS.set(next, { ...meta, len: next.length, runningBgShells: 0 });
  }
  return next;
}

export function fastReplaceTurn(turns, idx, nextTurn) {
  const prevMeta = turnsMetaOf(turns);
  const prevTurn = turns[idx];
  const next = turns.slice();
  next[idx] = nextTurn;
  let { subagents, bgShells, runningBgShells, liveSayCount, topLevelThinkCount } = prevMeta;
  if (prevTurn !== nextTurn) {
    runningBgShells += Number(isRunningBgTurn(nextTurn)) - Number(isRunningBgTurn(prevTurn));
    liveSayCount += Number(isLiveSayTurn(nextTurn)) - Number(isLiveSayTurn(prevTurn));
    topLevelThinkCount += Number(isTopThinkTurn(nextTurn)) - Number(isTopThinkTurn(prevTurn));
    if ((nextTurn && nextTurn.kind === 'subagent' && nextTurn.id) && !(prevTurn && prevTurn.kind === 'subagent' && prevTurn.id === nextTurn.id)) {
      subagents = new Map(subagents);
      subagents.set(nextTurn.id, idx);
    }
    if ((nextTurn && nextTurn.kind === 'bg_shell' && nextTurn.id) && !(prevTurn && prevTurn.kind === 'bg_shell' && prevTurn.id === nextTurn.id)) {
      bgShells = new Map(bgShells);
      bgShells.set(nextTurn.id, idx);
    }
  }
  META_BY_TURNS.set(next, { len: next.length, subagents, bgShells, runningBgShells, liveSayCount, topLevelThinkCount });
  return next;
}

export function fastAppendTurn(turns, turn) {
  const prevMeta = turnsMetaOf(turns);
  const next = turns.slice();
  const idx = next.length;
  next.push(turn);
  let { subagents, bgShells, runningBgShells, liveSayCount, topLevelThinkCount } = prevMeta;
  if (turn && turn.kind === 'subagent' && turn.id) {
    subagents = new Map(subagents);
    subagents.set(turn.id, idx);
  }
  if (turn && turn.kind === 'bg_shell') {
    if (turn.id) {
      bgShells = new Map(bgShells);
      bgShells.set(turn.id, idx);
    }
    if (turn.status === 'running') runningBgShells += 1;
  }
  if (isLiveSayTurn(turn)) liveSayCount += 1;
  if (isTopThinkTurn(turn)) topLevelThinkCount += 1;
  META_BY_TURNS.set(next, { len: next.length, subagents, bgShells, runningBgShells, liveSayCount, topLevelThinkCount });
  return next;
}

function sameOptionalArray(a, b) {
  if (a === b) return true;
  const emptyA = !Array.isArray(a) || a.length === 0;
  const emptyB = !Array.isArray(b) || b.length === 0;
  return emptyA && emptyB;
}

function prefixMatchesByRef(messages, prevMessages) {
  const n = prevMessages.length;
  if (messages.length < n) return false;
  if (n > 0 && (messages[0] !== prevMessages[0] || messages[n - 1] !== prevMessages[n - 1])) {
    return false;
  }
  for (let i = 1; i < n - 1; i += 1) {
    if (messages[i] !== prevMessages[i]) return false;
  }
  return true;
}

export function clearTurnsSnapshotCache() {
  SNAPSHOT_CACHE.length = 0;
}

export function memoizedTurnsFromMessages(messages, subagents, bgShells, hasCompactionInRange, runRange, finalize) {
  const list = Array.isArray(messages) ? messages : [];
  let best = null;
  for (let i = SNAPSHOT_CACHE.length - 1; i >= 0; i -= 1) {
    const entry = SNAPSHOT_CACHE[i];
    if (!sameOptionalArray(entry.subagents, subagents)) continue;
    if (entry.messages === list && sameOptionalArray(entry.bgShells, bgShells)) {
      return entry.finalTurns;
    }
    if (!best && list.length >= entry.msgs.length && entry.msgs.length > 0 && prefixMatchesByRef(list, entry.msgs)) {
      best = entry;
      break;
    }
  }

  let state;
  if (best && !hasCompactionInRange(list, best.msgs.length)) {
    state = {
      turns: best.rawTurns.slice(),
      pendingThink: best.pendingThink,
      activeTurnStartTs: best.activeTurnStartTs,
      taskResultIds: best.taskResultIds.size > 0 ? new Set(best.taskResultIds) : new Set(),
    };
    if (list.length > best.msgs.length) {
      runRange(list, best.msgs.length, list.length, state);
    }
  } else {
    state = {
      turns: [],
      pendingThink: '',
      activeTurnStartTs: null,
      taskResultIds: new Set(),
    };
    runRange(list, 0, list.length, state);
  }

  const needsFinalizeCopy = Boolean(state.pendingThink) || (Array.isArray(bgShells) && bgShells.length > 0);
  const rawTurnsSnapshot = needsFinalizeCopy ? state.turns.slice() : state.turns;
  const finalTurns = finalize(state.turns, state.pendingThink, list, bgShells);
  const record = {
    messages: list,
    msgs: list.slice(),
    subagents,
    bgShells,
    rawTurns: rawTurnsSnapshot,
    pendingThink: state.pendingThink,
    activeTurnStartTs: state.activeTurnStartTs,
    taskResultIds: state.taskResultIds,
    finalTurns,
  };
  SNAPSHOT_CACHE.push(record);
  if (SNAPSHOT_CACHE.length > MAX_SNAPSHOT_CACHE) SNAPSHOT_CACHE.shift();
  return finalTurns;
}
