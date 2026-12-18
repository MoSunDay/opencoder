// Session event subscription shared by prompt submission and compaction.
import { useCallback, useEffect, useRef, useState } from 'react';
import { apiGet } from '../api.js';
import { openStream } from '../sse.js';
import { carrySubagentLive, emptyStream, ensurePendingEcho, reduceFrame, resyncState, snapshotTurns, usageFromMessages } from '../reduce.js';
import { err } from '../notice.js';
import { appliedNotice } from './modelNotice.js';
import { completionState } from './stream/completion.js';
import { lastTurnDurationFromMessages, tokensTotalFromMessages } from '../transcript/tuiMetrics.js';

const BATCHABLE_DELTAS = new Set(['text_delta', 'reasoning_delta', 'compaction_delta']);

const SYNCED_BANNER_MS = 2500;

/// Pure check: whether a GET /api/sessions/:id snapshot represents a run still
/// in progress (`draining` or `initializing`/`running`).
export function isSessionRunning(detail) {
  if (!detail || typeof detail !== 'object') return false;
  if (detail.draining === true) return true;
  const st = detail.status || detail.meta?.status || '';
  return st === 'draining' || st === 'initializing' || st === 'running';
}

/// Best-effort read of a session's subagent task records (GET
/// /api/sessions/:id/subagents, api_subagents.rs task_json) — the durable
/// source of `child_session_id` / status / result the snapshot rebuild needs
/// to restore the 🤖 blocks (the live `subagent_start` frame is gone by the
/// time a transcript is reloaded). Never rejects — a failed or empty read
/// resolves to undefined, and turnsFromMessages then keeps the legacy flat
/// `task` rows exactly as before.
export async function subagentTasksOf(sid) {
  try {
    const j = await apiGet('/api/sessions/' + encodeURIComponent(sid) + '/subagents');
    return (j && j.tasks) || undefined;
  } catch {
    return undefined;
  }
}

export async function bgShellsOf(sid) {
  try {
    const j = await apiGet('/api/sessions/' + encodeURIComponent(sid) + '/bg');
    return (j && Array.isArray(j.shells)) ? j.shells : undefined;
  } catch {
    return undefined;
  }
}

export function useTranscriptStream({
  streamRef,
  aliveRef,
  setStream,
  setBusy,
  setConnecting,
  setQueueVersion,
  onNotice,
  selectionRef,
  onAgentSwitched,
  onModelEvent,
  onMetaLoaded,
  busy = false,
  onForegroundSync,
}) {
  // Non-intrusive link state surfaced at the top edge of the transcript pane:
  // 'idle' | 'live' | 'reconnecting' | 'synced' | 'offline'
  const [streamLink, setStreamLink] = useState('idle');
  const streamLinkRef = useRef('idle');
  const busyRef = useRef(busy);
  const needsResumeRef = useRef(false);
  const reconcilingRef = useRef(false);
  const syncedTimerRef = useRef(null);
  const onForegroundSyncRef = useRef(onForegroundSync);

  busyRef.current = busy;
  onForegroundSyncRef.current = onForegroundSync;

  const updateStreamLink = useCallback((next) => {
    streamLinkRef.current = next;
    setStreamLink(next);
  }, []);

  const clearSyncedTimer = useCallback(() => {
    if (syncedTimerRef.current) {
      clearTimeout(syncedTimerRef.current);
      syncedTimerRef.current = null;
    }
  }, []);

  const flashSynced = useCallback((afterState = 'idle') => {
    clearSyncedTimer();
    updateStreamLink('synced');
    syncedTimerRef.current = setTimeout(() => {
      syncedTimerRef.current = null;
      if (!aliveRef.current) return;
      if (streamLinkRef.current === 'synced') {
        updateStreamLink(afterState);
      }
    }, SYNCED_BANNER_MS);
  }, [aliveRef, clearSyncedTimer, updateStreamLink]);

  useEffect(() => () => { clearSyncedTimer(); }, [clearSyncedTimer]);

  /// Normalize the transcript from the store once a run reaches `done` —
  /// mirrors the vanilla frontend's done → loadTranscript(). Kept best-effort:
  /// if the fetch fails or returns nothing we keep the streamed turns. The
  /// subagent records ride along (read in parallel) so the rebuilt transcript
  /// keeps its 🤖 blocks instead of collapsing them into flat task rows, and
  /// the live fold state of each block (child events / usage) travels across
  /// the rebuild by id (carrySubagentLive) so an expanded block never blanks.
  /// The live turns are read INSIDE the functional update — the latest state
  /// at the moment the rebuild lands, not the caller's render-time copy.
  const reloadAfterDone = useCallback(async (sid) => {
    const owner = selectionRef.current.node;
    const current = () => aliveRef.current && selectionRef.current.node === owner && selectionRef.current.dialog === sid;
    try {
      const [j, subagents, bgShells] = await Promise.all([
        apiGet('/api/sessions/' + encodeURIComponent(sid)),
        subagentTasksOf(sid),
        bgShellsOf(sid),
      ]);
      if (j && j.meta && current()) onMetaLoaded?.(j.meta);
      const msgs = (j && j.messages) || [];
      if (msgs.length && current()) {
        setStream((s) => {
          const snapshot = snapshotTurns(msgs, j && j.meta, subagents, bgShells);
          return {
            ...s,
            // TUI rebuild_after_reset parity: a clear-context reset fires
            // inside the admitted turn, so the store snapshot has NOT
            // recorded the echo yet — re-push the user boundary if the
            // rebuilt turns lack it. A COMPACTING rebuild folds the in-flight
            // prompt into the summary (compactedPrompt): the echo is neither
            // in the snapshot nor re-pushed. The functional update reads the
            // LIVE pendingEcho; on the done path it is already null and the
            // snapshot itself carries the echo → no-op, behavior unchanged.
            turns: ensurePendingEcho(carrySubagentLive(snapshot.turns, s.turns), s.pendingEcho, { dropEcho: snapshot.compactedPrompt }),
            usage: usageFromMessages(msgs, j && j.meta),
            tokensTotal: tokensTotalFromMessages(msgs, subagents, s.tokensTotal || 0),
            lastTurnMs: lastTurnDurationFromMessages(msgs) || s.lastTurnMs || null,
          };
        });
      }
    } catch (e) {
      if (current()) onNotice?.(err('刷新会话记录失败: ' + e.message));
    }
  }, [onNotice, onMetaLoaded, selectionRef, aliveRef, setStream]);

  const startStream = useCallback(({ path, sessionId, after, initialTurns, initialUsage, initialTokensTotal = 0, preserveState = false }) => {
    const owner = selectionRef.current.node;
    const controller = new AbortController();
    const current = () => !controller.signal.aborted && aliveRef.current
      && selectionRef.current.node === owner && selectionRef.current.dialog === sessionId;
    if (streamRef.current) {
      streamRef.current.abort();
    }
    needsResumeRef.current = true;
    if (!preserveState) {
      clearSyncedTimer();
      updateStreamLink('idle');
      // startStream RESETS the whole stream state, so a caller's optimistic
      // user echo must ride IN via initialTurns (pushing it before this call is
      // a guaranteed wipe). A fresh run never sees a steer/queue echo frame
      // first, so the optimistic turn is the run's ONLY user anchor — mirror
      // the TUI push_user + pending_turn_echo pair: seed pendingEcho from the
      // last initial turn when it is a user text turn (bare control commands
      // echo nothing → empty initialTurns → null), so a transcript_reset
      // rebuild (reloadAfterDone → ensurePendingEcho) re-pushes the boundary.
      const initialList = Array.isArray(initialTurns) ? initialTurns : [];
      const lastInitial = initialList[initialList.length - 1];
      const initialPendingEcho = lastInitial && lastInitial.kind === 'text' && lastInitial.role === 'user'
        ? lastInitial.text
        : null;
      setStream({
        ...emptyStream(),
        turns: initialTurns || [],
        usage: initialUsage || null,
        tokensTotal: initialTokensTotal || 0,
        turnStartedAt: Date.now(),
        pendingEcho: initialPendingEcho,
        status: 'streaming',
      });
    } else {
      setStream((s) => ({ ...s, status: 'streaming' }));
    }
    // Leading-edge + rAF delta coalescing: first token lands immediately (0ms latency),
    // bursts within the same animation frame fold in ONE setStream call (<=60fps), and
    // any boundary frame flushes buffered deltas synchronously first to preserve order.
    let deltaQueue = [];
    let deltaRaf = 0;
    let coolingDown = false;
    const cancelDeltaBatch = () => {
      if (deltaRaf && typeof window !== 'undefined' && typeof window.cancelAnimationFrame === 'function') {
        window.cancelAnimationFrame(deltaRaf);
      }
      deltaRaf = 0;
      coolingDown = false;
      deltaQueue = [];
    };
    const flushDeltas = () => {
      if (deltaRaf && typeof window !== 'undefined' && typeof window.cancelAnimationFrame === 'function') {
        window.cancelAnimationFrame(deltaRaf);
      }
      deltaRaf = 0;
      coolingDown = false;
      if (deltaQueue.length === 0) return;
      const batch = deltaQueue;
      deltaQueue = [];
      if (!current()) return;
      setStream((s) => {
        let next = s;
        for (let i = 0; i < batch.length; i += 1) {
          next = reduceFrame(next, batch[i].frame, batch[i].ts);
        }
        return next;
      });
    };
    const armCooldown = () => {
      if (typeof window === 'undefined' || typeof window.requestAnimationFrame !== 'function') return;
      coolingDown = true;
      deltaRaf = window.requestAnimationFrame(() => {
        deltaRaf = 0;
        coolingDown = false;
        if (deltaQueue.length > 0) {
          flushDeltas();
          armCooldown();
        }
      });
    };

    const handle = openStream({
      path,
      sessionId,
      signal: controller.signal,
      after: after || 0,
      onEnd: async () => {
        flushDeltas();
        if (!current()) return;
        needsResumeRef.current = false;
        setConnecting(false);
        const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(15000)]);
        try {
          const detail = await apiGet('/api/executions/' + encodeURIComponent(sessionId), { signal });
          if (!current()) return;
          let snapshot;
          let subagents;
          let bgShells;
          try {
            // Subagent & bg_shell records ride along (best-effort) so completion rebuild restores both.
            [snapshot, subagents, bgShells] = await Promise.all([
              apiGet('/api/sessions/' + encodeURIComponent(sessionId), { signal }),
              subagentTasksOf(sessionId),
              bgShellsOf(sessionId),
            ]);
          } catch (error) {
            // Startup failures can have an execution receipt but no session.
            if (!detail.error && !['error', 'cancelled', 'interrupted'].includes(detail.execution?.status)) throw error;
          }
          if (current()) {
            if (snapshot && snapshot.meta) onMetaLoaded?.(snapshot.meta);
            setStream((s) => completionState(s, detail, snapshot, subagents, bgShells));
          }
        } catch (error) {
          if (current()) setStream((s) => ({ ...s, status: 'error', error: '读取执行结果失败: ' + error.message }));
        } finally {
          if (current()) {
            setBusy(false);
            if (streamLinkRef.current === 'reconnecting' || streamLinkRef.current === 'live') {
              updateStreamLink('idle');
            }
          }
        }
      },
      onFrame: (f) => {
        if (!current()) return;
        setConnecting(false);
        const now = Date.now();
        if (f && BATCHABLE_DELTAS.has(f.event)) {
          if (!coolingDown) {
            setStream((s) => reduceFrame(s, f, now));
            armCooldown();
          } else {
            deltaQueue.push({ frame: f, ts: now });
          }
          return;
        }
        flushDeltas();
        setStream((s) => reduceFrame(s, f, now));
        if (f && (f.event === 'done' || (f.event === 'error' && !(f.data && Number.isFinite(f.data.lag))))) {
          needsResumeRef.current = false;
          if (streamLinkRef.current === 'reconnecting' || streamLinkRef.current === 'live') {
            updateStreamLink('idle');
          }
        }
        // Live-only applied receipts (runner model_switch.rs): transient toast,
        // never a transcript marker (reduce.js default arm keeps state untouched).
        const n = appliedNotice(f);
        if (n && onNotice) onNotice(n);
        if (f && (f.event === 'model_override_applied' || f.event === 'model_switched')) {
          onModelEvent?.(f);
        }
        // A steer-admitted /agent switch echoes agent_switched mid-run — keep the
        // toolbar's agent readout current (QueuePanel plan hiding reads it).
        if (f && f.event === 'agent_switched' && f.data && f.data.agent && onAgentSwitched) {
          onAgentSwitched(String(f.data.agent));
        }
        // A consumed input frees a QueuePanel row — pull-only refresh.
        if (f && (f.event === 'queue_consumed' || f.event === 'steer_consumed')) {
          setQueueVersion((v) => v + 1);
        }
        // The wire payload is {} (runner/event.rs): only the store snapshot
        // knows the collapsed transcript — refetch immediately.
        if (f && f.event === 'transcript_reset' && sessionId) {
          reloadAfterDone(sessionId, []);
        }
      },
      onStatus: (st) => {
        if (!current()) return;
        if (st === 'reconnecting') {
          needsResumeRef.current = true;
          clearSyncedTimer();
          updateStreamLink('reconnecting');
        } else if (st === 'open' || st === 'live') {
          if (streamLinkRef.current === 'reconnecting' || streamLinkRef.current === 'offline') {
            flashSynced('live');
          } else if (streamLinkRef.current !== 'synced') {
            updateStreamLink('live');
          }
        } else if (st === 'failed') {
          needsResumeRef.current = true;
          clearSyncedTimer();
          updateStreamLink('offline');
          setConnecting(false);
          setBusy(false);
          if (onNotice) {
            onNotice(err('SSE 流连接失败（已重试 5 次）'));
          }
        }
      },
      // Round-2 #5 resync: every reconnect (lag re-sync or retry) rebuilds
      // the fold state from the store snapshot at the /seq watermark instead
      // of folding the replay tail into the dirty live state.
      onResync: async () => {
        if (!sessionId) {
          return null;
        }
        const sid = sessionId;
        try {
          const q = await apiGet('/api/sessions/' + encodeURIComponent(sid) + '/seq');
          const head = q && typeof q.seq === 'number' ? q.seq : 0;
          const [j, subagents, bgShells] = await Promise.all([
            apiGet('/api/sessions/' + encodeURIComponent(sid)),
            subagentTasksOf(sid),
            bgShellsOf(sid),
          ]);
          if (!current()) {
            return null;
          }
          if (j && j.meta) onMetaLoaded?.(j.meta);
          const running = isSessionRunning(j);
          setStream((s) => {
            const next = resyncState({
              messages: (j && j.messages) || [],
              meta: j && j.meta,
              draining: running,
              headSeq: head,
              pendingEcho: s.pendingEcho,
              subagents,
              bgShells,
              preserveTokensTotal: s.tokensTotal || 0,
            });
            // Same rebuild contract as the done reload: a 🤖 block the live
            // fold already filled keeps its child events across the rebuild.
            return { ...next, turns: carrySubagentLive(next.turns, s.turns) };
          });
          if (!running) {
            needsResumeRef.current = false;
            setConnecting(false);
            setBusy(false);
          }
          return head;
        } catch {
          return null;
        }
      },
    });
    // Cancelling a subscription also invalidates its pending snapshot reads,
    // including when a newer stream belongs to the same session and node.
    streamRef.current = {
      abort: () => {
        cancelDeltaBatch();
        controller.abort();
        handle?.abort?.();
      },
      resume: (overrideAfter) => (typeof handle?.resume === 'function' ? handle.resume(overrideAfter) : false),
      isStopped: () => (typeof handle?.isStopped === 'function' ? handle.isStopped() : controller.signal.aborted),
      sessionId,
      path,
    };
  }, [onNotice, onAgentSwitched, onModelEvent, onMetaLoaded, reloadAfterDone, selectionRef, aliveRef, setStream, setBusy, setConnecting, setQueueVersion, streamRef, clearSyncedTimer, updateStreamLink, flashSynced]);

  /// seq head → authenticated /events stream (prompt + 压缩 share the open path).
  const openSessionStream = useCallback(async (sid, after, initialTurns, initialUsage, initialTokensTotal = 0) => {
    let head = after;
    if (head === undefined) {
      const q = await apiGet('/api/sessions/' + encodeURIComponent(sid) + '/seq');
      head = q?.seq || 0;
    }
    startStream({
      path: '/api/sessions/' + encodeURIComponent(sid) + '/events',
      sessionId: sid,
      after: head,
      initialTurns,
      initialUsage,
      initialTokensTotal,
    });
  }, [startStream]);

  /// Foreground / network recovery: probes GET /api/sessions/:id + /seq,
  /// resumes SSE from the latest watermark when still running, or runs
  /// reloadAfterDone + subagentTasksOf to converge when already finished.
  const reconcileForeground = useCallback(async (reason = 'visibility') => {
    if (!aliveRef.current) return;
    onForegroundSyncRef.current?.();
    const sid = selectionRef.current?.dialog;
    const shouldReconcile = Boolean(
      sid && (
        reason === 'manual'
        || busyRef.current
        || needsResumeRef.current
        || streamLinkRef.current === 'reconnecting'
        || streamLinkRef.current === 'offline'
      ),
    );
    if (!shouldReconcile) {
      if (streamLinkRef.current === 'offline' && (typeof navigator === 'undefined' || navigator.onLine !== false)) {
        updateStreamLink('idle');
      }
      return;
    }
    if (reconcilingRef.current) return;
    reconcilingRef.current = true;
    const owner = selectionRef.current?.node;
    const stillCurrent = () => aliveRef.current
      && selectionRef.current?.node === owner
      && selectionRef.current?.dialog === sid;

    clearSyncedTimer();
    updateStreamLink('reconnecting');
    try {
      const [q, detail] = await Promise.all([
        apiGet('/api/sessions/' + encodeURIComponent(sid) + '/seq'),
        apiGet('/api/sessions/' + encodeURIComponent(sid)),
      ]);
      if (!stillCurrent()) return;
      const head = q && typeof q.seq === 'number' ? q.seq : 0;
      if (detail && detail.meta) onMetaLoaded?.(detail.meta);

      if (isSessionRunning(detail)) {
        const [subagents, bgShells] = await Promise.all([
          subagentTasksOf(sid),
          bgShellsOf(sid),
        ]);
        if (!stillCurrent()) return;
        setStream((s) => {
          const next = resyncState({
            messages: (detail && detail.messages) || [],
            meta: detail && detail.meta,
            draining: true,
            headSeq: head,
            pendingEcho: s.pendingEcho,
            subagents,
            bgShells,
            preserveTokensTotal: s.tokensTotal || 0,
          });
          return { ...next, turns: carrySubagentLive(next.turns, s.turns) };
        });
        setConnecting(false);
        setBusy(true);
        needsResumeRef.current = true;
        const active = streamRef.current;
        const resumed = Boolean(
          active && active.sessionId === sid && !active.isStopped?.() && active.resume?.(head),
        );
        if (!resumed) {
          startStream({
            path: '/api/sessions/' + encodeURIComponent(sid) + '/events',
            sessionId: sid,
            after: head,
            preserveState: true,
          });
        }
        flashSynced('live');
      } else {
        if (streamRef.current) {
          streamRef.current.abort();
          streamRef.current = null;
        }
        await reloadAfterDone(sid);
        if (!stillCurrent()) return;
        setStream((s) => (s.status === 'streaming'
          ? { ...s, status: detail?.error ? 'error' : 'done', error: detail?.error || s.error }
          : s));
        setConnecting(false);
        setBusy(false);
        needsResumeRef.current = false;
        flashSynced('idle');
      }
    } catch {
      if (stillCurrent()) {
        needsResumeRef.current = true;
        setConnecting(false);
        updateStreamLink('offline');
      }
    } finally {
      reconcilingRef.current = false;
    }
  }, [aliveRef, selectionRef, streamRef, onMetaLoaded, setStream, setConnecting, setBusy, startStream, reloadAfterDone, clearSyncedTimer, updateStreamLink, flashSynced]);

  const retryConnection = useCallback(() => {
    reconcileForeground('manual');
  }, [reconcileForeground]);

  useEffect(() => {
    if (typeof document === 'undefined' || typeof window === 'undefined') return undefined;
    const onVisibilityChange = () => {
      if (document.visibilityState === 'visible') {
        reconcileForeground('visibility');
      }
    };
    const onOnline = () => {
      reconcileForeground('online');
    };
    const onOffline = () => {
      if (!aliveRef.current) return;
      if (busyRef.current || needsResumeRef.current || selectionRef.current?.dialog) {
        if (busyRef.current) needsResumeRef.current = true;
        clearSyncedTimer();
        updateStreamLink('offline');
      }
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    window.addEventListener('online', onOnline);
    window.addEventListener('offline', onOffline);
    return () => {
      document.removeEventListener('visibilitychange', onVisibilityChange);
      window.removeEventListener('online', onOnline);
      window.removeEventListener('offline', onOffline);
    };
  }, [aliveRef, selectionRef, reconcileForeground, clearSyncedTimer, updateStreamLink]);

  return { reloadAfterDone, startStream, openSessionStream, streamLink, retryConnection };
}
