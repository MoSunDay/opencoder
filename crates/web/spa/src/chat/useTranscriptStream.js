// Session event subscription shared by prompt submission and compaction.
import { useCallback } from 'react';
import { apiGet } from '../api.js';
import { openStream } from '../sse.js';
import { carrySubagentLive, emptyStream, ensurePendingEcho, reduceFrame, resyncState, snapshotTurns, usageFromMessages } from '../reduce.js';
import { err } from '../notice.js';
import { appliedNotice } from './modelNotice.js';
import { completionState } from './stream/completion.js';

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

export function useTranscriptStream({ streamRef, aliveRef, setStream, setBusy, setConnecting, setQueueVersion, onNotice, selectionRef, onAgentSwitched, onModelEvent, onMetaLoaded }) {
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
      const [j, subagents] = await Promise.all([
        apiGet('/api/sessions/' + encodeURIComponent(sid)),
        subagentTasksOf(sid),
      ]);
      if (j && j.meta && current()) onMetaLoaded?.(j.meta);
      const msgs = (j && j.messages) || [];
      if (msgs.length && current()) {
        setStream((s) => {
          const snapshot = snapshotTurns(msgs, j && j.meta, subagents);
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
            usage: usageFromMessages(msgs),
          };
        });
      }
    } catch (e) {
      if (current()) onNotice?.(err('刷新会话记录失败: ' + e.message));
    }
  }, [onNotice, onMetaLoaded, selectionRef, aliveRef, setStream]);

  const startStream = useCallback(({ path, sessionId, after, initialTurns, initialUsage }) => {
    const owner = selectionRef.current.node;
    const controller = new AbortController();
    const current = () => !controller.signal.aborted && aliveRef.current
      && selectionRef.current.node === owner && selectionRef.current.dialog === sessionId;
    if (streamRef.current) {
      streamRef.current.abort();
    }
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
      pendingEcho: initialPendingEcho,
      status: 'streaming',
    });
    openStream({
      path,
      sessionId,
      signal: controller.signal,
      after: after || 0,
      onEnd: async () => {
        if (!current()) return;
        setConnecting(false);
        const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(15000)]);
        try {
          const detail = await apiGet('/api/executions/' + encodeURIComponent(sessionId), { signal });
          if (!current()) return;
          let snapshot;
          let subagents;
          try {
            // The subagent records ride along (best-effort, never rejects) so
            // the completion rebuild keeps its 🤖 blocks like the done reload.
            [snapshot, subagents] = await Promise.all([
              apiGet('/api/sessions/' + encodeURIComponent(sessionId), { signal }),
              subagentTasksOf(sessionId),
            ]);
          } catch (error) {
            // Startup failures can have an execution receipt but no session.
            if (!detail.error && !['error', 'cancelled', 'interrupted'].includes(detail.execution?.status)) throw error;
          }
          if (current()) setStream((s) => completionState(s, detail, snapshot, subagents));
        } catch (error) {
          if (current()) setStream((s) => ({ ...s, status: 'error', error: '读取执行结果失败: ' + error.message }));
        } finally {
          if (current()) setBusy(false);
        }
      },
      onFrame: (f) => {
        if (!current()) return;
        setConnecting(false);
        setStream((s) => reduceFrame(s, f, Date.now()));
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
        if (st === 'failed') {
          setConnecting(false);
          setBusy(false);
          if (onNotice) {
            onNotice(err('SSE 流连接失败（已重试 5 次）'));
          }
        }
      },
      // Round-2 #5 resync: every reconnect (lag re-sync or retry) rebuilds
      // the fold state from the store snapshot at the /seq watermark instead
      // of folding the replay tail into the dirty live state — live frames
      // carry no seq, so replaying after=lastSeq would re-fold every frame
      // consumed since the last id'd one (doubled text, duplicated tool
      // rows, re-pushed echo turns). The snapshot's `draining` flag also
      // closes the finished-while-disconnected gap: a run that ended during
      // the outage has its terminal frame at seq ≤ head (never replayed), so
      // a non-draining rebuild lands status 'done' and releases busy instead
      // of latching 'streaming' forever. Returns null on failure → sse.js
      // falls back to the capped legacy cursor (today's behavior). The
      // subagent records (best-effort, same read as reloadAfterDone) restore
      // the 🤖 blocks in the rebuilt state.
      onResync: async () => {
        if (!sessionId) {
          return null;
        }
        const sid = sessionId;
        try {
          const q = await apiGet('/api/sessions/' + encodeURIComponent(sid) + '/seq');
          const head = q && typeof q.seq === 'number' ? q.seq : 0;
          const [j, subagents] = await Promise.all([
            apiGet('/api/sessions/' + encodeURIComponent(sid)),
            subagentTasksOf(sid),
          ]);
          if (!current()) {
            return null;
          }
          if (j && j.meta) onMetaLoaded?.(j.meta);
          setStream((s) => {
            const next = resyncState({
              messages: (j && j.messages) || [],
              meta: j && j.meta,
              draining: !!(j && j.draining),
              headSeq: head,
              pendingEcho: s.pendingEcho,
              subagents,
            });
            // Same rebuild contract as the done reload: a 🤖 block the live
            // fold already filled keeps its child events across the rebuild.
            return { ...next, turns: carrySubagentLive(next.turns, s.turns) };
          });
          return head;
        } catch {
          return null;
        }
      },
    });
    // Cancelling a subscription also invalidates its pending snapshot reads,
    // including when a newer stream belongs to the same session and node.
    streamRef.current = controller;
  }, [onNotice, onAgentSwitched, onModelEvent, onMetaLoaded, reloadAfterDone, selectionRef, aliveRef, setStream, setBusy, setConnecting, setQueueVersion, streamRef]);

  /// seq head → authenticated /events stream (prompt + 压缩 share the open path).
  /// `after` is the pre-POST seq head owned by the caller; when omitted we
  /// fetch /seq here (no ordering guarantee —
  /// callers that need only-this-turn's events must snapshot BEFORE posting).
  /// `initialTurns` threads the caller's optimistic echo turns into
  /// startStream's reset state (see startStream's comment).
  const openSessionStream = useCallback(async (sid, after, initialTurns) => {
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
    });
  }, [startStream]);

  return { reloadAfterDone, startStream, openSessionStream };
}
