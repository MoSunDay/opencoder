// useSessionCommands.js — the chat console's command lane, moved out of
// chat.jsx verbatim (delete/fork/annotation/compact/interrupt/@ menu) and
// re-plugged onto the session gates (sessionGates.js):
//   - agent/agentpick with a live session is DIRECT-switch gated
//     (worker.rs::gate_switch parity): busy parent turn or a live subagent
//     refuses with the shared busy flash — never queued, the controlled
//     Segmented/Select value stays untouched; without a session the pick
//     still stages locally onto creation;
//   - `@name` menu picks gate BEFORE stripLastToken so a refusal keeps the
//     typed token (idle retry needs no retyping);
//   - /compact while busy is refused outright (no POST, no stream reset).
import { apiDel, apiGet, apiPost } from '../api.js';
import { Modal } from 'antd';
import { replaceToken, stripLastToken } from '../commandMenu.js';
import { COMPACT_BUSY_FLASH, ENV_BUSY_FLASH, MODE_BUSY_FLASH, compactGate, envSwitchGate, switchGate } from './sessionGates.js';
import { err, ok, warn } from '../notice.js';
import { buildDialogsQueryUrl } from './operatorIdentity.js';

export function useSessionCommands({
  dialogSel, nodeSel, effectiveOpId = null, modeKind, busy, liveSubagents, liveBg = 0,
  selectionRef, aliveRef, dialogs,
  notice, setInput, setSessionAgent, setModelOpen, setAnnoOpen, setConfigDrawerTab, setSubtasksOpen, setBgOpen, setExtDrawerTab, setReviewOpen, setPromoteTodoOpen,
  setDialogSel, setDialogs, setBusy, setConnecting, resetTranscript, loadDialogs,
  openDialog, openSessionStream, execText, onInterrupted, onNewDialog, onOpenTaskList,
}) {
  const interrupt = async () => {
    if (!dialogSel) return;
    try {
      await apiPost('/api/sessions/' + encodeURIComponent(dialogSel) + '/interrupt');
      onInterrupted?.(dialogSel);
    } catch (e) { notice?.(err('中断失败: ' + e.message)); }
  };

  /// Session commands are relayed to the selected conversation owner. agent/
  /// agentpick (@name) hit the switch endpoint through the DIRECT-switch
  /// gate; compact opens a drain-facing POST; the picker kinds just open
  /// their modal; 'text' kinds ride the normal prompt path (execText — the
  /// gated send).
  const execCommand = async (entry) => {
    const kind = entry && entry.kind;
    const sid = dialogSel;
    const current = () => aliveRef.current && selectionRef.current.node === nodeSel
      && selectionRef.current.kind === modeKind && selectionRef.current.dialog === sid;
    if (kind === 'agent' || kind === 'agentpick') {
      const next = String((entry && entry.value) || '');
      if (!next) {
        return;
      }
      if (!sid) {
        // No session yet: stage the agent locally — it rides creation
        // (POST /api/sessions `agent`) with the next prompt. Nothing runs
        // here, so busy gates never apply (TUI stages the same way).
        setSessionAgent(next);
        return;
      }
      // Direct switch with a session: TUI gate_switch parity — a parent turn
      // in flight or a live subagent REFUSES (never queued, never applied
      // mid-flight); the controlled Segmented/Select value stays as-is.
      if (switchGate({ busy, liveSubagents, liveBg }) === 'skip') {
        notice?.(warn(MODE_BUSY_FLASH));
        return;
      }
      try {
        await apiPost('/api/sessions/' + encodeURIComponent(sid) + '/agent', { value: next });
        if (current()) setSessionAgent(next);
      } catch (e) {
        notice?.(err('切换 agent 失败: ' + ((e && e.message) || '')));
      }
      return;
    }
    if (kind === 'compact') {
      if (!sid) {
        notice?.(warn('先发送一条提示词新建对话'));
        return;
      }
      if (compactGate(busy, liveSubagents + liveBg) === 'skip') {
        notice?.(warn(COMPACT_BUSY_FLASH));
        return;
      }
      try {
        // Same pre-POST snapshot as sendSession: Compaction/TranscriptReset
        // frames emitted between the POST ack and a late /seq fetch would be
        // skipped forever.
        const q = await apiGet('/api/sessions/' + encodeURIComponent(sid) + '/seq');
        const after = q?.seq || 0;
        await apiPost('/api/sessions/' + encodeURIComponent(sid) + '/compact');
        if (!current()) return;
        setBusy(true);
        setConnecting(true);
        await openSessionStream(sid, after); // compaction deltas arrive on the stream
      } catch (e) {
        if (!current()) return;
        setConnecting(false);
        setBusy(false);
        notice?.(err('压缩失败: ' + ((e && e.message) || '')));
      }
      return;
    }
    if (kind === 'model') {
      setModelOpen(true);
      return;
    }
    if (kind === 'annotation') {
      setAnnoOpen(true);
      return;
    }
    if (kind === 'config') {
      setConfigDrawerTab?.('config');
      return;
    }
    if (kind === 'env') {
      if (envSwitchGate(busy, liveBg) === 'skip') {
        notice?.(warn(ENV_BUSY_FLASH));
        return;
      }
      setConfigDrawerTab?.('env');
      return;
    }
    if (kind === 'subtasks') {
      if (!sid) {
        notice?.(warn('先发送一条提示词新建对话'));
        return;
      }
      setSubtasksOpen?.(true);
      return;
    }
    if (kind === 'bg') {
      if (!sid) {
        notice?.(warn('先发送一条提示词新建对话'));
        return;
      }
      setBgOpen?.(true);
      return;
    }
    if (kind === 'skillmenu') {
      setExtDrawerTab?.('skill');
      return;
    }
    if (kind === 'mcp') {
      setExtDrawerTab?.('mcp');
      return;
    }
    if (kind === 'review') {
      setReviewOpen?.(true);
      return;
    }
    if (kind === 'new_dialog') {
      onNewDialog?.();
      return;
    }
    if (kind === 'stop') {
      if (!sid || (!busy && liveSubagents === 0 && liveBg === 0)) {
        notice?.(warn('当前没有运行中的任务'));
        return;
      }
      await interrupt();
      return;
    }
    if (kind === 'task_list') {
      onOpenTaskList?.();
      return;
    }
    if (kind === 'promote_todo') {
      setPromoteTodoOpen?.(true);
      return;
    }
    if (kind === 'fork') {
      if (!sid) {
        notice?.(warn('先发送一条提示词新建对话'));
        return;
      }
      try {
        const j = await apiPost('/api/sessions/' + encodeURIComponent(sid) + '/fork');
        if (j && j.id && current()) {
          setDialogs((d) => [{
            session_id: j.id, title: 'fork · ' + sid.slice(0, 12),
            first_created_at: Date.now(), last_created_at: Date.now(), task_count: null,
          }].concat(d.filter((x) => x.session_id !== j.id)));
          await openDialog(j.id);
        }
      } catch (e) {
        notice?.(err('fork 失败: ' + ((e && e.message) || '')));
      }
      return;
    }
    // 'text' (and anything unknown): the runner consumes it as a prompt —
    // through the gated send (bare switches block while busy; clear-context
    // arms only for an idle plan session).
    execText?.(entry.cmd, 'steer');
  };

  const switchAgent = (value) => {
    execCommand({ kind: 'agent', cmd: '/' + value, value });
  };

  /// Sidebar hover 删除 → confirm → DELETE /api/sessions/:id. The server
  /// cascades messages/events/inputs and cancels any running drain, so no
  /// client-side interrupt is needed before the call.
  const deleteDialog = (sid) => {
    if (!sid) {
      return;
    }
    Modal.confirm({
      title: '删除会话',
      content: '删除后该会话的消息、事件与队列输入将一并清除。',
      okText: '删除',
      okButtonProps: { danger: true },
      cancelText: '取消',
      onOk: async () => {
        try {
          await apiDel('/api/sessions/' + encodeURIComponent(sid));
          if (selectionRef.current.kind !== modeKind || selectionRef.current.node !== nodeSel) return;
          if (sid === selectionRef.current.dialog) {
            resetTranscript();
            setDialogSel(null);
          }
          setDialogs((d) => d.filter((x) => x.session_id !== sid));
          notice?.(ok('会话已删除'));
        } catch (e) {
          notice?.(err('删除会话失败: ' + ((e && e.message) || '')));
        }
      },
    });
  };

  /// Bulk clear-all: DELETE /api/nodes/:id/dialogs removes every TERMINAL
  /// (done | error | cancelled) dialog of the selected node in one call; the
  /// server SKIPS sessions whose node task is still pending/running/cancelling
  /// so running work survives the sweep. Secondary confirm mirrors the
  /// per-dialog deleteDialog gate.
  const deleteAllDialogs = () => {
    if (!nodeSel || !dialogs.length) {
      return;
    }
    Modal.confirm({
      title: '删除全部会话',
      content: `将删除当前节点 ${modeKind === 'agent' ? 'Agent' : 'Operator'} 模式的所有已完成会话（消息、事件与队列输入一并清除）；正在运行中的会话会保留。`,
      okText: '全部删除',
      okButtonProps: { danger: true },
      cancelText: '取消',
      onOk: async () => {
        try {
          const j = await apiDel(buildDialogsQueryUrl(nodeSel, modeKind, effectiveOpId));
          const skipped = (j && j.skipped) || [];
          if (selectionRef.current.node !== nodeSel || selectionRef.current.kind !== modeKind) return;
          if (dialogSel && !skipped.includes(dialogSel)) {
            resetTranscript();
            setDialogSel(null);
          }
          loadDialogs(nodeSel, modeKind, effectiveOpId);
          const removed = (j && j.removed) || 0;
          notice?.(ok(skipped.length
            ? `已删除 ${removed} 个会话，${skipped.length} 个运行中的会话已保留`
            : `已删除 ${removed} 个会话`));
        } catch (e) {
          notice?.(err('批量删除会话失败: ' + ((e && e.message) || '')));
        }
      },
    });
  };

  const setAnnotation = async (text) => {
    setAnnoOpen(false);
    if (!dialogSel) {
      notice?.(warn('先发送一条提示词新建对话'));
      return;
    }
    try {
      // AnnotationBody { text: Option<String> } — blank means CLEAR.
      await apiPost('/api/sessions/' + encodeURIComponent(dialogSel) + '/annotation', { text });
      notice?.(ok(text ? '批注已保存' : '批注已清除'));
    } catch (e) {
      notice?.(err('批注保存失败: ' + ((e && e.message) || '')));
    }
  };

  /// Menu click: skills and the `/agent` command entry complete the token in
  /// place; agent picks (`@name`) and everything else wipe the token from the
  /// composer and execute immediately. An agent pick with a live session is
  /// gated BEFORE the strip so a refusal keeps the typed `@token`.
  const pickCommand = (entry) => {
    if (!entry) {
      return;
    }
    if (entry.kind === 'skill' || entry.kind === 'agentcmd' || entry.kind === 'file') {
      setInput((t) => replaceToken(t, entry));
      return;
    }
    if (entry.kind === 'agentpick' && dialogSel && switchGate({ busy, liveSubagents, liveBg }) === 'skip') {
      notice?.(warn(MODE_BUSY_FLASH));
      return;
    }
    if (entry.kind === 'env' && envSwitchGate(busy, liveBg) === 'skip') {
      notice?.(warn(ENV_BUSY_FLASH));
      return;
    }
    setInput((t) => stripLastToken(t));
    execCommand(entry);
  };

  return { interrupt, execCommand, switchAgent, pickCommand, setAnnotation, deleteDialog, deleteAllDialogs };
}
