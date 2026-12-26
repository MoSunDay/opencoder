// Node-owned conversations. Two creation lanes share this console:
//   - Operator 模式（缺省）: operator-kind executions — newId('operator'), body
//       without `kind`, first prompt admitted with creation;
//   - Agent 模式: agent-kind sessions — newId('agent'), body carries
//     `kind: 'agent'` plus the selected concrete Agent. The first prompt is
//     persisted into that Agent's how by the worker.
// Everything else (dialog list, transcript, act/plan, @ menu, model /
// compact / fork / interrupt) is lane-agnostic and reused verbatim. Selection
// is required before creating or sending.
// This panel is the console's chat entry (nav label「Agent」, page key `chat`).
import { ChatDialogs } from './chat/ChatDialogs.jsx';
import { ChatComposerArea } from './chat/chatComposerArea.jsx';
import { MobileStatusStrip } from './chat/MobileStatusStrip.jsx';
import { ChatWelcome } from './chat/chatWelcome.jsx';
import { TranscriptStage } from './chat/transcriptStage.jsx';
import { useTuiComposerKeys } from './chat/useTuiComposerKeys.js';
import './chat/chatDesign.css';
import { useRunAttention } from './chat/useRunAttention.js';
import { useAutoStickScroll } from './chat/useAutoStickScroll.js';
import { useClearConfirm } from './chat/useClearConfirm.js';
import {
  CLEAR_MODE_FLASH,
  MODE_BUSY_FLASH,
  clearGate,
  clearRefusalText,
  enterDecision,
  isClearContext,
  headRest,
  liveSubagentCount,
} from './chat/sessionGates.js';
import { useSessionCommands } from './chat/useSessionCommands.js';
import { useCanEdit } from './ui/permissions.jsx';
import { COARSE_POINTER_QUERY, NARROW_SCREEN_QUERY, useMediaQuery } from './ui/useMediaQuery.js';
import { useTranscriptKeyboardLink, useVisualViewport } from './ui/useVisualViewport.js';
import { Alert, Button } from 'antd';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { apiGet, apiPost } from './api.js';
import { canUseNode, newId } from './fleet/model.js';
import { useNodes } from './fleet/useNodes.js';
import { bgShellsOf, subagentTasksOf, useTranscriptStream } from './chat/useTranscriptStream.js';
import { bgShellCountsOf } from './chat/bgModel.js';
import { useChatDrawers } from './chat/useChatDrawers.js';
import { consumedEchoText, emptyStream, foldedMessages, turnsFromMessages, usageFromMessages } from './reduce.js';
import { lastTurnDurationFromMessages, tokensTotalFromMessages } from './transcript/tuiMetrics.js';
import { ChatSidebar } from './chat/chatMobileNav.jsx';
import { CHAT_NODE_STORAGE_KEY } from './chat/nodeMemory.js';
import { CHAT_OPERATOR_STORAGE_KEY, describeOperatorUnavailable } from './chat/operatorMemory.js';
import { useChatOperators } from './chat/useChatOperators.js';
import { buildSessionCreatePayload, effectiveOperatorId } from './chat/operatorIdentity.js';
import { ChatBottomStatusBar, ChatCollapsedRail, ChatTopControls, formatMobileTopSummary, isMobileContextCritical } from './chat/chatTopControls.jsx';
import { OperatorSelect } from './chat/chatToolbar.jsx';
import { useSessionStatus } from './chat/useSessionStatus.js';
import { useChatCatalogs, useDialogsList } from './chat/useChatCatalogs.js';
import { useRunLifecycle } from './chat/runLifecycle.js';
import { postSessionInput } from './chat/inputAttempt.js';
import { attachmentDataUrls, describeSendError } from './chat/attachments.js';
import { useChatAttachments } from './chat/useChatAttachments.js';
import { useDraftPersistence } from './chat/useDraftStorage.js';
import { imageFingerprint } from './ui/imageSrc.js';
import { LOCAL_DRAWER_COMMANDS, commandsForInput } from './commandMenu.js';
import { insertSkillToken } from './chat/extensionsModel.js';
import { insertFilePathToken } from './chat/planReviewModel.js';
import { parseChatDeepLink, withChatFullscreen } from './chat/chatDeepLink.js';
import { useShellNav } from './shell/shellNavContext.jsx';
import { mergeBuiltinPrimaryAgentCards } from './agents/builtins.js';
import { err, info, ok, warn } from './notice.js';

/// chat 模式持久化键（usehooks-ts useLocalStorage，与 nav 的 oc_nav_page 同
/// 约定）：'operator' | 'agent'，缺省 'operator'。陌生/损坏值在读取处收敛为
/// operator（modeKind），不写回覆盖。
export const CHAT_MODE_STORAGE_KEY = 'oc_chat_mode';
export { CHAT_NODE_STORAGE_KEY, CHAT_OPERATOR_STORAGE_KEY };

export function ChatPanel({ onNotice, onCreated, initialPrompt = '', launchKind }) {
  const canEdit = useCanEdit();
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const coarse = useMediaQuery(COARSE_POINTER_QUERY);
  const mobileInput = narrow || coarse;
  const viewport = useVisualViewport({ enabled: narrow });
  const { nodes, error: nodesError } = useNodes();
  const shellNav = useShellNav();
  const [dialogSel, setDialogSel] = useState(null);
  const [stream, setStream] = useState(emptyStream);
  const [busy, setBusy] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [input, setInput] = useState(initialPrompt);
  const [queueVersion, setQueueVersion] = useState(0);
  const [sessionAgent, setSessionAgent] = useState('act');
  const {
    modelOpen, setModelOpen, annoOpen, setAnnoOpen, annoText, setAnnoText,
    configDrawerTab, setConfigDrawerTab, subtasksOpen, setSubtasksOpen, bgOpen, setBgOpen,
    extDrawerTab, setExtDrawerTab, reviewOpen, setReviewOpen, promoteTodoOpen, setPromoteTodoOpen,
  } = useChatDrawers();
  const [drawerOpenSignal, setDrawerOpenSignal] = useState(0);
  const [quickSettingsSignal, setQuickSettingsSignal] = useState(0);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [questionRefreshSignal, setQuestionRefreshSignal] = useState(0);
  const [hasPendingQuestion, setHasPendingQuestion] = useState(false);
  useRunAttention({ busy, hasPendingQuestion });

  // Pending image attachments (picker / clipboard / drag&drop). Kept
  // across a failed send so nothing is lost; cleared only on success.
  const attachments = useChatAttachments();

  const streamRef = useRef(null);
  // Transcript scroll container (streaming Say + live region ride below the list).
  const transcriptScrollRef = useRef(null);
  const transcriptContentRef = useRef(null);
  const followBottomRef = useRef(null);
  const kbLink = useTranscriptKeyboardLink({ enabled: narrow, viewport, scrollRef: transcriptScrollRef });
  const createAttempt = useRef(null);
  const inputAttempt = useRef(null);
  const sendingRef = useRef(false);
  const aliveRef = useRef(true);
  const nodeSelectRef = useRef(null);
  const composerBoxRef = useRef(null);
  const recordSubmittedRef = useRef(null);

  // 创建链路执行类型：Agent 模式用 agent（节点 kinds 过滤 + newId('agent') +
  // body.kind），其余一律收敛为 Operator 现状（含陌生持久化值）。
  const initialDeepLink = useMemo(() => (
    typeof window !== 'undefined' ? parseChatDeepLink(window.location.search, window.location.hash, window.location.pathname) : null
  ), []);
  const [localFullscreen, setLocalFullscreen] = useState(() => Boolean(initialDeepLink?.fullscreen));
  const fullscreen = shellNav && typeof shellNav.chatFullscreen === 'boolean'
    ? shellNav.chatFullscreen
    : localFullscreen;
  const toggleFullscreen = useCallback(() => {
    const next = !fullscreen;
    if (shellNav?.onToggleChatFullscreen) {
      shellNav.onToggleChatFullscreen(next);
      return;
    }
    setLocalFullscreen(next);
    if (typeof window !== 'undefined') {
      try {
        window.history.replaceState(window.history.state, '', withChatFullscreen(window.location.href, next));
      } catch {
        // Ignore history restrictions in synthetic environments.
      }
    }
  }, [fullscreen, shellNav]);
  const modeKind = 'operator';
  const {
    operators, selectGroups: operatorSelectGroups, operatorSel, selectedOperator,
    nodeSel, operatorReady, operatorsError, handleOperatorChange, handleSelectNodeDefault,
  } = useChatOperators(nodes, initialDeepLink);
  const { clearCurrentDraft } = useDraftPersistence({ nodeSel, modeKind, dialogSel, input, setInput, initialPrompt });
  const effectiveOpId = effectiveOperatorId(selectedOperator);
  const hasNode = !!nodeSel;
  const { skills, agents, workspaceFiles } = useChatCatalogs(nodeSel, onNotice);
  const {
    activeModel, contextLimit, compactionThreshold, pendingModelPicks, runStartedAt, frozenElapsedMs,
    resetSessionStatus, syncSessionMeta, handleModelPicked, handleModelEvent,
  } = useSessionStatus({ nodeSel, dialogSel, modeKind, agent: sessionAgent, busy });
  const laneRef = useRef({ node: nodeSel, operator: effectiveOpId, kind: modeKind });
  if (laneRef.current.node !== nodeSel || laneRef.current.operator !== effectiveOpId || laneRef.current.kind !== modeKind) {
    laneRef.current = { node: nodeSel, operator: effectiveOpId, kind: modeKind };
  }
  const lane = laneRef.current;
  const isCurrentLane = () => aliveRef.current && laneRef.current === lane;
  const nodeReady = operatorReady && canUseNode(nodes, nodeSel, modeKind);
  // Agent 模式「执行 Agent」的可选集：只认 Agent 配置（GET /api/agents）里
  // primary 的注册卡。内置 act/plan/command 是 operator 宿主循环的角色，
  // 不进入 Agent 执行泳道的下拉；agentCatalog（内置在前 + 注册卡）只服务
  // Operator 模式的切换面（`@` 菜单与选中兜底）。
  const registeredAgents = useMemo(() => (agents || []).filter((a) => a && a.primary), [agents]);
  const agentCatalog = useMemo(() => mergeBuiltinPrimaryAgentCards(registeredAgents), [registeredAgents]);
  const selectedAgent = useMemo(() => registeredAgents.find((agent) => agent.name === sessionAgent), [registeredAgents, sessionAgent]);

  const selectionRef = useRef({ node: nodeSel, operator: effectiveOpId, kind: modeKind, dialog: dialogSel });
  selectionRef.current = { node: nodeSel, operator: effectiveOpId, kind: modeKind, dialog: dialogSel };
  const { dialogs, setDialogs, dialogsLoading, loadDialogs } = useDialogsList({ modeKind, selectionRef, aliveRef, onNotice });
  const {
    interruptLatched, runningDialogIds,
    markInterrupted, clearInterrupted, markBackgroundRunning, clearBackgroundRunning,
  } = useRunLifecycle({ nodeSel, modeKind, dialogSel, busy, streamStatus: stream.status, dialogs });

  // Fire-time gate snapshot (busy + agent) — the armed clear-confirm can
  // outlive the render that armed it, and its expiry callback must re-check
  // the admission gate against the CURRENT session state, not the armed one.
  const { total: bgTotal, running: liveBg } = bgShellCountsOf(stream.turns);
  const gateStateRef = useRef({ busy: false, agent: 'act' });
  gateStateRef.current = { busy: busy || liveBg > 0, agent: sessionAgent };

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      if (streamRef.current) {
        streamRef.current.abort();
      }
    };
  }, []);



  const resetTranscript = useCallback(() => {
    if (streamRef.current) {
      streamRef.current.abort();
      streamRef.current = null;
    }
    setStream(emptyStream());
    setBusy(false);
    setConnecting(false);
  }, []);

  useEffect(() => {
    resetTranscript();
    setDialogSel(null);
    setModelOpen(false); setAnnoOpen(false); setSubtasksOpen(false);
    setSessionAgent(modeKind === 'agent' ? (registeredAgents[0]?.name || '') : 'act');
    createAttempt.current = null;
    loadDialogs(nodeSel, modeKind, effectiveOpId);
  }, [nodeSel, effectiveOpId, modeKind, resetTranscript, loadDialogs]);

  // Keep a concrete selection even while the registry request is loading or
  // when a persisted/remote value no longer resolves to a selectable Agent.
  // The selectable set is mode-scoped: Agent 模式只有注册卡（选不中就收敛到
  // 第一张注册卡；配置为空收敛为 ''，交给发送门禁拦截）；Operator 模式沿用
  // 内置在前 + 注册卡的目录。
  useEffect(() => {
    const catalog = modeKind === 'agent' ? registeredAgents : agentCatalog;
    if (catalog.some((agent) => agent.name === sessionAgent)) return;
    if (catalog[0]) setSessionAgent(catalog[0].name);
    else if (modeKind === 'agent' && sessionAgent) setSessionAgent('');
  }, [agents, sessionAgent, modeKind]);

  // onAgentSwitched: a steer-admitted /agent switch echoed mid-run keeps the toolbar agent current.
  const { reloadAfterDone, openSessionStream, streamLink, retryConnection } = useTranscriptStream({ streamRef, aliveRef, setStream, setBusy, setConnecting, setQueueVersion, onNotice, selectionRef, onAgentSwitched: (name) => setSessionAgent(name), onModelEvent: handleModelEvent, onMetaLoaded: syncSessionMeta, busy, onForegroundSync: () => setQuestionRefreshSignal((n) => n + 1) });

  const sendSession = async (prompt, delivery, images = []) => {
    let sid = dialogSel;
    if (!sid) {
      // Creation lanes: Agent 模式 → newId('agent') + body.kind + concrete
      // agent；Operator 模式维持现状（newId('operator')，body 不带 kind）。
      // A changed launch configuration needs a fresh ID; identical retries
      // retain their ID for the server's idempotent create path.
      // imageFingerprint keeps multi-MiB base64 payloads out of the key.
      const attemptKey = JSON.stringify([nodeSel, effectiveOpId, modeKind, sessionAgent, prompt, imageFingerprint(images)]);
      if (createAttempt.current?.key !== attemptKey) createAttempt.current = { key: attemptKey, id: newId(modeKind) };
      const body = buildSessionCreatePayload({ id: createAttempt.current.id, nodeId: nodeSel, operatorId: effectiveOpId, agent: sessionAgent, prompt, images });
      const j = await apiPost('/api/sessions', body);
      if (!j?.id) throw new Error('服务未返回会话 ID，请重试确认');
      sid = j.id;
      if (!isCurrentLane()) return;
      onCreated?.(sid);
      createAttempt.current = null;
      selectionRef.current = { node: nodeSel, operator: effectiveOpId, kind: modeKind, dialog: sid };
      setDialogSel(sid);
      setDialogs((d) => [{
        session_id: sid, title: (prompt || (images.length ? '[图片]' : '')).slice(0, 40),
        first_created_at: Date.now(), last_created_at: Date.now(), task_count: null,
      }].concat(d));
    }
    if (!isCurrentLane()) return;
    // A fresh session carries no separate prompt POST: its first
    // prompt rode the creation request, so the cursor stays at 0 and the
    // stream replays the complete new session without a readiness
    // round-trip to the node before its local session row exists.
    let after = 0;
    if (dialogSel) {
      // Snapshot the persisted head BEFORE the POST: if /seq is fetched after
      // the prompt is admitted, events emitted in between get seq ≤ head and
      // are never replayed — this turn's first frames would be lost forever.
      const q = await apiGet('/api/sessions/' + encodeURIComponent(sid) + '/seq');
      after = q?.seq || 0;
      await postSessionInput(apiPost, inputAttempt, sid, {
        prompt, delivery: delivery === 'queue' ? 'queue' : 'steer', images,
      });
    }
    // Optimistic echo, injected THROUGH the stream reset (TUI push_user
    // parity): a fresh run carries no steer/queue echo frame, so this echo is
    // the run's only user anchor and must render immediately — no waiting on
    // server frames. consumedEchoText applies the echo contract: compound
    // control commands echo only their tail; a bare control command echoes
    // nothing → no bubble at all. `optimistic` marks the turn as a LOCAL
    // prediction: a later steer/queue_consumed frame echoing the SAME text
    // folds into it instead of pushing a duplicate (reduce.js dedup).
    if (!isCurrentLane()) return;
    const echo = consumedEchoText(prompt);
    await openSessionStream(sid, after, [...stream.turns, ...(echo
      ? [{ kind: 'text', role: 'user', text: echo, optimistic: true }]
      : [])], stream.usage, stream.tokensTotal || 0);
  };

  /// The one dispatch lane: busy POSTs onto the live session (steer/queue
  /// ride the OPEN stream — never restart it), idle opens a fresh run via
  /// sendSession. The clear-confirm fire path calls this DIRECTLY so a fire
  /// can never re-arm.
  const dispatchSubmit = async (prompt, delivery, keepDraft, images = []) => {
    followBottomRef.current?.();
    if (dialogSel) clearInterrupted(dialogSel);
    recordSubmittedRef.current?.(prompt);
    if (busy && dialogSel) {
      // A drain is already streaming: admit the prompt on the live session —
      // the runner takes it at the next boundary and the OPEN stream carries
      // the queue/steer echo. Never restart the stream here (startStream
      // resets the transcript, wiping the run in progress). The queue fold
      // re-reads its endpoints right after a successful POST so the new row
      // shows up without waiting for its own poll.
      setInput('');
      setSubmitting(true);
      try {
        await postSessionInput(apiPost, inputAttempt, dialogSel,
          { prompt, delivery: delivery === 'queue' ? 'queue' : 'steer', images });
        clearCurrentDraft();
        setQueueVersion((v) => v + 1);
        attachments.clear();
      } catch (e) {
        if (onNotice) {
          // Plain-text sends keep the historical error copy; only an
          // image-carrying send can hit the body limit, so it gets the
          // attachment-specific explanation.
          onNotice(err(images.length ? describeSendError(e) : '发送失败: ' + ((e && e.message) || '')));
        }
        setInput(prompt);
      } finally {
        setSubmitting(false);
      }
      return;
    }
    if (busy) {
      // Session creation/admission is still pending; preserve the draft.
      // Return WITHOUT clearing the composer — clearing here used to swallow
      // the typed input with no notice and no recovery path.
      return;
    }
    sendingRef.current = true;
    setSubmitting(true);
    // keepDraft: the clear-confirm expiry fires WITHOUT merging composer
    // text (TUI app_loop_confirm.rs fires command_text of the armed rest
    // only) — whatever was typed during the window stays in the composer.
    setInput(keepDraft || '');
    setBusy(true);
    setConnecting(true);
    try {
      await sendSession(prompt, delivery, images);
      if (!keepDraft) clearCurrentDraft();
      attachments.clear();
    } catch (e) {
      if (!isCurrentLane()) return;
      setConnecting(false);
      setBusy(false);
      setInput(prompt);
      setStream((s) => ({ ...s, status: 'error', error: images.length ? describeSendError(e) : ((e && e.message) || '发送失败') }));
    } finally { sendingRef.current = false; setSubmitting(false); }
  };

  /// Fire of the armed clear-context confirm (manual Enter / 确认 button /
  /// window expiry). The admission gate is RE-CHECKED here: a guard armed
  /// while idle can meet a later turn or a mode change (TUI
  /// fire_clear_confirm / fire_clear_confirm_now parity). A refusal flashes
  /// and puts the merged command text back into the composer (the TUI pushes
  /// it to history for ↑ recall — nothing is lost either way). `keepDraft`
  /// carries composer text typed during the window on the expiry path, where
  /// the TUI fires the armed rest WITHOUT merging and keeps the draft.
  // Deliberately NOT memoized: the hook stores onFire in a ref refreshed on
  // every render, so each fire must capture the CURRENT dispatchSubmit — a
  // memoized closure would drive the lane of the render that armed (a
  // dialog opened afterwards would ride the creation lane instead of /prompt).
  const fireClearCommand = (text, keepDraft) => {
    const gate = clearGate(gateStateRef.current);
    if (gate !== 'arm') {
      onNotice?.(warn(clearRefusalText(gate)));
      setInput(text);
      return;
    }
    dispatchSubmit(text, 'steer', keepDraft);
  };

  /// Live subagent 🤖 blocks — the web `subagents_running` feeding
  /// switchGate (a direct switch refuses while a child drains, TUI
  /// worker.rs::gate_switch parity) and the Tab queue hotkey.
  const liveSubagents = liveSubagentCount(stream.turns);

  const {
    armed: armedClear, isArmed: isClearArmed, remaining: clearRemaining, arm: armClear, cancel: cancelClear, fireEarly: fireClearEarly,
  } = useClearConfirm({
    // Expiry path: the TUI fires the armed rest WITHOUT merging composer
    // text (app_loop_confirm.rs::confirm_tick → fire_clear_confirm), so the
    // typed draft travels along as keepDraft and stays in the composer.
    onFire: (text) => fireClearCommand(text, input),
  });

  /// Esc during the armed window: 回撤 — drop the arm and restore the
  /// swallowed draft verbatim (clear_confirm.rs intercept Cancel).
  const cancelArmClear = () => {
    const draft = cancelClear();
    setInput(draft == null ? '' : draft);
  };

  const send = async (rawPrompt, delivery) => {
    const prompt = (typeof rawPrompt === 'string' && rawPrompt.trim()) || input.trim();
    const images = attachmentDataUrls(attachments.list);
    // Armed countdown: Enter fires early — the composer text merges into the
    // compound rest first (a re-typed clear command supersedes), exactly the
    // TUI armed-guard intercept. A blank composer fires what was armed, bare.
    if (armedClear && !sendingRef.current) {
      fireClearEarly(prompt);
      return;
    }
    if ((!prompt && images.length === 0) || sendingRef.current) {
      return;
    }
    if (!nodeReady) {
      onNotice?.(warn(nodeSel ? '所选节点当前不可执行，请选择可用节点' : '请先选择执行节点'));
      return;
    }
    const localKind = images.length === 0 ? LOCAL_DRAWER_COMMANDS[prompt.toLowerCase()] : null;
    if (localKind) {
      setInput('');
      execCommand({ kind: localKind, cmd: prompt.toLowerCase() });
      return;
    }
    // Agent 模式的执行目标必须落在一张配置的注册卡上：内置角色不是该泳道
    // 的可选目标，配置为空时给出去配置的指引，而不是静默回落到内置 act。
    if (modeKind === 'agent' && !registeredAgents.some((agent) => agent.name === sessionAgent)) {
      onNotice?.(warn(registeredAgents.length ? '请先选择执行 Agent' : 'Agent 配置中还没有可用的 Agent，请先在「Agent 配置」页创建'));
      return;
    }
    // Session gates (key_handler.rs running path + clear_confirm.rs gate):
    // a bare mode switch while busy is refused with the draft preserved; the
    // clear-context text arms only for an idle plan session and refuses for
    // an idle non-plan one; while BUSY it steers verbatim (the runner applies
    // the fold at its consumption point — submission and effect are separate).
    // The clear-context fold is a command, not a prompt: images cannot ride
    // it (the fold would drop them), so refuse and keep both draft + images.
    if (images.length && isClearContext(prompt)) {
      onNotice?.(warn('清除上下文时不能附带图片'));
      return;
    }
    const decision = enterDecision({ text: prompt, busy: busy || liveBg > 0, agent: sessionAgent });
    if (decision === 'block') {
      onNotice?.(warn(MODE_BUSY_FLASH));
      return;
    }
    if (decision === 'clear-refuse') {
      onNotice?.(warn(CLEAR_MODE_FLASH));
      return;
    }
    if (decision === 'clear-arm') {
      const head = headRest(prompt);
      armClear(head ? head.rest : null, prompt);
      setInput('');
      return;
    }
    dispatchSubmit(prompt, delivery, '', images);
  };

  // done/error → a terminal frame always stops the stream: release the
  // composer. error previously left busy latched forever (Sender loading,
  // questionModal polling a dead stream); P1-4 makes server error frames
  // reliable, so the terminal path must reset too. The transcript reload
  // stays done-only: a failed run must not clobber what is already shown.
  // (Lag-marked errors never reach here — reduce.js keeps them non-terminal.)
  useEffect(() => {
    if (stream.status !== 'done' && stream.status !== 'error') {
      return;
    }
    setBusy(false);
    setConnecting(false);
    if (stream.status === 'done' && dialogSel) {
      reloadAfterDone(dialogSel, stream.turns);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stream.status]);

  const autoStick = useAutoStickScroll({
    scrollRef: transcriptScrollRef,
    contentRef: transcriptContentRef,
    turns: stream.turns,
    pendingSay: stream.pendingSay,
    status: stream.status,
    resetKey: `${nodeSel || ''}:${modeKind}:${dialogSel || 'new'}`,
  });
  followBottomRef.current = () => autoStick.scrollToBottom({ smooth: false });

  // 支持运行中安全切换会话：仅中止前端 SSE 订阅（绝不取消远端执行），
  // 为原会话挂上后台运行徽标并提示用户可随时切回继续观看流式进度。
  const openDialog = async (sid) => {
    if (busy && sid && sid === dialogSel) return;
    if (busy && dialogSel && sid !== dialogSel) {
      markBackgroundRunning(dialogSel);
      notice(info('已切换会话；原会话仍在远端后台运行，可随时切回查看进度'));
    }
    selectionRef.current = { node: nodeSel, kind: modeKind, dialog: sid };
    const owner = nodeSel;
    const current = () => aliveRef.current && selectionRef.current.node === owner
      && selectionRef.current.kind === modeKind && selectionRef.current.dialog === sid;
    setDialogSel(sid);
    resetTranscript();
    resetSessionStatus();
    if (!sid) {
      return;
    }
    try {
      let cursorError;
      const q = await apiGet('/api/sessions/' + encodeURIComponent(sid) + '/seq')
        .catch((error) => { cursorError = error; return null; });
      // Subagent records ride along (parallel, best-effort) so the rebuilt
      // transcript keeps its robot blocks even when no stream follows (idle
      // session: no `initializing`/`draining` turn ahead to resync them).
      const [j, subagents, bgShells] = await Promise.all([
        apiGet('/api/sessions/' + encodeURIComponent(sid)),
        subagentTasksOf(sid),
        bgShellsOf(sid),
      ]);
      const msgs = (j && j.messages) || [];
      const agent = j && j.meta && j.meta.agent;
      if (current()) {
        syncSessionMeta(j && j.meta);
        const agentLane = modeKind === 'agent' ? registeredAgents : agentCatalog;
        setSessionAgent(agentLane.some((item) => item.name === agent) ? agent : agentLane[0]?.name || '');
        // Mirror TUI resume: fold compacted history, latest active round ctx, lifetime tok cost & last turn duration.
        const folded = turnsFromMessages(foldedMessages(msgs, j && j.meta), subagents, bgShells);
        const latestUsage = usageFromMessages(msgs, j && j.meta);
        const totalTok = tokensTotalFromMessages(msgs, subagents, 0);
        const lastTurnMs = lastTurnDurationFromMessages(msgs);
        setStream({
          ...emptyStream(),
          turns: folded,
          usage: latestUsage,
          tokensTotal: totalTok,
          lastTurnMs: lastTurnMs > 0 ? lastTurnMs : null,
        });
        if (j.initializing || j.draining) {
          if (cursorError) throw cursorError;
          clearBackgroundRunning(sid);
          setBusy(true);
          setConnecting(true);
          await openSessionStream(sid, j.initializing ? 0 : q?.seq || 0, folded, latestUsage, totalTok);
        } else {
          clearBackgroundRunning(sid);
        }
      }
    } catch (e) {
      if (current()) {
        setStream((s) => ({ ...s, status: 'error', error: '读取会话失败: ' + e.message }));
      }
    }
  };

  // 显式「新建对话」：复位为新会话草稿态，保留当前节点、当前泳道模式，
  // 并将执行 Agent 复位为该泳道的默认角色。
  const startNewDialog = () => {
    if (!nodeSel) return;
    if (busy && dialogSel) {
      markBackgroundRunning(dialogSel);
      notice(info('已新建草稿；原会话仍在远端后台运行，可随时切回查看进度'));
    }
    cancelClear();
    selectionRef.current = { node: nodeSel, operator: effectiveOpId, kind: modeKind, dialog: null };
    setDialogSel(null);
    resetTranscript();
    resetSessionStatus();
    setModelOpen(false);
    setAnnoOpen(false);
    createAttempt.current = null;
    inputAttempt.current = null;
    setSessionAgent(modeKind === 'agent' ? (registeredAgents[0]?.name || '') : 'act');
    composerBoxRef.current?.querySelector('textarea')?.focus();
  };

  const openNodePicker = () => {
    if (narrow) setQuickSettingsSignal((v) => v + 1);
    else if (sidebarCollapsed) setSidebarCollapsed(false);
    setTimeout(() => nodeSelectRef.current?.focus?.(), 0);
  };
  const toggleSidebar = () => setSidebarCollapsed((v) => !v);
  const openTaskList = () => {
    if (narrow) setDrawerOpenSignal((v) => v + 1);
    else setSidebarCollapsed(false);
  };

  const appendDraft = (text) => {
    setInput((prev) => (prev && prev.trim() ? `${prev}\n${text}` : text));
    composerBoxRef.current?.querySelector('textarea')?.focus();
  };

  const notice = useCallback((msg) => { if (onNotice) onNotice(msg); }, [onNotice]);

  // The command lane (execCommand / switchAgent / pickCommand / annotation /
  // delete / interrupt) lives in chat/useSessionCommands.js and reaches the
  // gates through busy + liveSubagents. execText is the gated send below —
  // 'text' catalog entries therefore obey the same enterDecision table as a
  // typed submission.
  const {
    interrupt, execCommand, switchAgent, pickCommand, setAnnotation, deleteDialog, deleteAllDialogs,
  } = useSessionCommands({
    dialogSel, nodeSel, effectiveOpId, modeKind, busy, liveSubagents, liveBg,
    selectionRef, aliveRef, dialogs, notice,
    setInput, setSessionAgent, setModelOpen, setAnnoOpen, setConfigDrawerTab, setSubtasksOpen, setBgOpen, setExtDrawerTab, setReviewOpen, setPromoteTodoOpen, setDialogSel, setDialogs,
    setBusy, setConnecting, resetTranscript, loadDialogs, openDialog: (...a) => openDialog(...a), openSessionStream,
    execText: (...args) => send(...args),
    onInterrupted: (sid) => { markInterrupted(sid); setQueueVersion((v) => v + 1); },
    onNewDialog: startNewDialog,
    onOpenTaskList: openTaskList,
  });


  // Command completion uses the selected node’s catalog. `@` agent entries
  // follow the mode's selectable set — Agent 模式只列 Agent 配置的注册卡
  // （与「执行 Agent」下拉同源）；Operator 模式保持内置 primary 角色在前 +
  // 注册卡（act/plan 切换与自定义 Agent 提及）。The switch endpoint
  // (POST /api/sessions/:id/agent) rejects non-primary names, so the menu
  // only ever offers switchable agents.
  const menuEntries = useMemo(() => (
    hasNode ? commandsForInput(input, skills, modeKind === 'agent' ? registeredAgents : agentCatalog, workspaceFiles) : []
  ), [hasNode, input, skills, modeKind, registeredAgents, agentCatalog, workspaceFiles]);
  const toggleActPlan = () => switchAgent(sessionAgent === 'plan' ? 'act' : 'plan');
  const tuiKeys = useTuiComposerKeys({
    input, setInput, hasImages: attachments.list.length > 0, narrow, mobileInput, nodeReady, modeKind,
    sessionAgent, busy, liveSubagents, liveBg, armedClear, isClearArmed, cancelArmClear, armClear, fireClearEarly, menuEntries,
    onPickCommand: pickCommand, onToggleActPlan: toggleActPlan, onSwitchToPlan: () => switchAgent('plan'),
    onQueue: (draft) => send(draft, 'queue'), onSteer: (draft) => send(draft, 'steer'),
    onInterrupt: interrupt, onNotice: notice,
  });
  recordSubmittedRef.current = tuiKeys.recordSubmitted;
  // A Say is streaming (non-blank pendingSay): the running ladder and the
  // live region retire with it until the Say seals (TUI parity).
  const sayStreaming = (stream.pendingSay || '').trim().length > 0;

  const topControlProps = {
    nodes, nodeSel, onNodeChange: handleSelectNodeDefault,
    operatorSelectGroups, operators, operatorSel, selectedOperator, onOperatorChange: handleOperatorChange,
    nodeSelectRef, nodeDisabled: busy,
    sessionAgent, canEdit, onAgentChange: switchAgent, hasNode, sidebarCollapsed, onToggleSidebar: toggleSidebar, dialogCount: dialogs.length, hasRunningDialogs: runningDialogIds.size > 0, fullscreen, onToggleFullscreen: toggleFullscreen,
    activeModel, usage: stream.usage, contextLimit, compactionThreshold, busy, connecting, runStartedAt, frozenElapsedMs, pendingModelPicks, sessionId: dialogSel,
    onOpenModel: () => setModelOpen(true),
    onSuggestCompact: () => execCommand({ kind: 'compact', cmd: '/compact' }),
    onToggleMode: toggleActPlan,
    escHint: tuiKeys.escHint, bgRunning: liveBg, bgTotal, onOpenBg: () => setBgOpen(true),
  };
  const renderOperatorSelect = () => <OperatorSelect {...topControlProps} />;
  const renderTopControls = (closeSheet) => <ChatTopControls {...topControlProps} closeSheet={closeSheet} />;

  return (
    <div className={['oc-chat-layout', fullscreen ? 'oc-chat-layout--fullscreen' : '', sidebarCollapsed ? 'oc-chat-layout--sidebar-collapsed' : ''].filter(Boolean).join(' ')}>
      <ChatSidebar
        nodeSel={nodeSel}
        onNewDialog={startNewDialog}
        openDrawerSignal={drawerOpenSignal}
        openQuickSettingsSignal={quickSettingsSignal}
        disabled={busy}
        dialogs={dialogs}
        runningIds={runningDialogIds}
        activeKey={dialogSel}
        onActiveChange={openDialog}
        onDelete={canEdit ? deleteDialog : undefined}
        onDeleteAll={canEdit ? deleteAllDialogs : undefined}
        loading={dialogsLoading}
        mobileTopSummary={formatMobileTopSummary({ selectedOperator, nodes, nodeSel, sessionAgent, activeModel })}
        mobileBusy={busy || connecting}
        mobileCtxWarn={isMobileContextCritical(stream.usage, contextLimit, compactionThreshold)}
        fullscreen={fullscreen}
        sidebarCollapsed={sidebarCollapsed}
        onToggleSidebar={toggleSidebar}
        onToggleFullscreen={toggleFullscreen}
        renderOperatorSelect={renderOperatorSelect}
        renderQuickSettings={renderTopControls}
      />

      <div className="oc-chat-main">
        {!narrow && sidebarCollapsed ? <ChatCollapsedRail onToggleSidebar={toggleSidebar} dialogCount={dialogs.length} hasRunningDialogs={runningDialogIds.size > 0} fullscreen={fullscreen} onToggleFullscreen={toggleFullscreen} /> : null}

        {!nodeReady && (nodesError || nodeSel) ? (
          <Alert
            type={nodesError ? 'error' : 'warning'}
            showIcon
            style={{ marginBottom: 10 }}
            title={nodesError || '所选节点当前不可执行，请选择可用节点'}
            description={describeOperatorUnavailable(selectedOperator, nodes, operatorsError || nodesError)}
            action={!nodesError && nodeSel ? (
              <Button size="small" onClick={openNodePicker}>切换节点</Button>
            ) : undefined}
          />
        ) : null}
        <TranscriptStage
          scrollRef={transcriptScrollRef}
          contentRef={transcriptContentRef}
          autoStick={autoStick}
          kbLink={kbLink}
          connecting={connecting}
          busy={busy}
          stream={stream}
          sayStreaming={sayStreaming}
          dialogSel={dialogSel}
          onNotice={notice}
          onOpenBg={() => setBgOpen(true)}
          streamLink={streamLink}
          onRetryConnection={retryConnection}
          showFooter={hasNode}
          renderEmpty={(stream.turns?.length || stream.error || sayStreaming) ? undefined : () => (
            <ChatWelcome
              nodes={nodes} nodeSel={nodeSel} selectedOperator={selectedOperator} nodeReady={nodeReady} modeKind={modeKind}
              sessionAgent={sessionAgent} selectedAgent={selectedAgent} activeModel={activeModel}
              dialogSel={dialogSel} narrow={narrow} canEdit={canEdit} onQuickCommand={execCommand}
              onSelectNode={(id) => { handleSelectNodeDefault(id); setTimeout(() => composerBoxRef.current?.querySelector('textarea')?.focus(), 0); }}
            />
          )}
        />

        <ChatComposerArea
          pendingModelPicks={pendingModelPicks}
          hasNode={hasNode}
          dialogSel={dialogSel}
          queueVersion={queueVersion}
          sessionAgent={sessionAgent}
          interruptLatched={interruptLatched}
          onClearInterrupted={() => { if (dialogSel) clearInterrupted(dialogSel); }}
          notice={notice}
          onEditRow={appendDraft}
          armedClear={armedClear}
          clearRemaining={clearRemaining}
          onConfirmClear={() => fireClearEarly(input)}
          onCancelClear={cancelArmClear}
          menuEntries={menuEntries}
          visibleMenuEntries={tuiKeys.visibleMenuEntries}
          menuIndex={tuiKeys.menuIndex}
          onHoverMenuIndex={tuiKeys.setMenuIndex}
          onPickCommand={pickCommand}
          onInsertDirect={(entry) => {
            if (entry.kind === 'skill') setInput((p) => insertSkillToken(p, entry.value));
            else if (entry.kind === 'file') setInput((p) => insertFilePathToken(p, entry.value));
            else if (entry.kind === 'agentcmd') setInput((p) => (p && !/\s$/.test(p) ? `${p} /agent ` : `${p || ''}/agent `));
            composerBoxRef.current?.querySelector('textarea')?.focus();
          }}
          modeKind={modeKind}
          nodeReady={nodeReady}
          onOpenNodePicker={openNodePicker}
          skills={skills}
          agents={modeKind === 'agent' ? registeredAgents : agentCatalog}
          workspaceFiles={workspaceFiles}
          liveSubagents={liveSubagents}
          bgRunning={liveBg}
          bgTotal={bgTotal}
          onToggleActPlan={() => switchAgent(sessionAgent === 'plan' ? 'act' : 'plan')}
          onCompact={() => execCommand({ kind: 'compact', cmd: '/compact' })}
          onOpenConfig={() => setConfigDrawerTab('config')}
          onOpenBg={() => setBgOpen(true)}
          onOpenSubtasks={() => setSubtasksOpen(true)}
          onNewDialog={startNewDialog}
          onOpenModel={() => setModelOpen(true)}
          onOpenPromoteTodo={() => setPromoteTodoOpen(true)}
          composerBoxRef={composerBoxRef}
          input={input}
          onInputChange={setInput}
          onSend={send}
          onInterrupt={interrupt}
          onKeyDown={tuiKeys.handleKeyDown}
          busy={busy}
          submitting={submitting}
          viewportHeight={viewport.height}
          attachments={attachments}
          bottomStatusBar={hasNode ? (
            narrow ? (
              <MobileStatusStrip
                agent={sessionAgent}
                usage={stream.usage}
                contextLimit={contextLimit}
                compactionThreshold={compactionThreshold}
                busy={busy}
                connecting={connecting}
                runStartedAt={runStartedAt}
                frozenElapsedMs={frozenElapsedMs}
                bgRunning={liveBg}
                bgTotal={bgTotal}
                liveSubagents={liveSubagents}
                hasSession={Boolean(dialogSel)}
                canEdit={canEdit}
                onOpenQuickSettings={() => setQuickSettingsSignal((v) => v + 1)}
                onSuggestCompact={() => execCommand({ kind: 'compact', cmd: '/compact' })}
                onOpenBg={() => setBgOpen(true)}
                onOpenSubtasks={() => setSubtasksOpen(true)}
              />
            ) : <ChatBottomStatusBar {...topControlProps} />
          ) : null}
        />
      </div>

      <ChatDialogs
        modelOpen={modelOpen}
        sessionId={dialogSel}
        nodeId={nodeSel}
        onCloseModel={() => setModelOpen(false)}
        onModelPicked={handleModelPicked}
        notice={notice}
        launchOpen={false}
        annoOpen={annoOpen}
        onCloseAnno={() => setAnnoOpen(false)}
        annoText={annoText}
        setAnnoText={setAnnoText}
        onSaveAnnotation={setAnnotation}
        configDrawerTab={configDrawerTab}
        onCloseConfigDrawer={() => setConfigDrawerTab(null)}
        configBusy={busy}
        subtasksOpen={subtasksOpen}
        onCloseSubtasks={() => setSubtasksOpen(false)}
        bgOpen={bgOpen}
        onCloseBg={() => setBgOpen(false)}
        liveTurns={stream.turns}
        onAppendSubtaskSummary={(text) => { appendDraft(text); setSubtasksOpen(false); }}
        extDrawerTab={extDrawerTab}
        onCloseExtDrawer={() => setExtDrawerTab(null)}
        onInsertSkill={(name) => { setInput((p) => insertSkillToken(p, name)); setExtDrawerTab(null); composerBoxRef.current?.querySelector('textarea')?.focus(); }}
        reviewOpen={reviewOpen}
        onCloseReview={() => setReviewOpen(false)}
        sessionAgent={sessionAgent}
        liveSubagents={liveSubagents + liveBg}
        workspaceFiles={workspaceFiles}
        onInsertPath={(p) => { setInput((prev) => insertFilePathToken(prev, p)); setReviewOpen(false); composerBoxRef.current?.querySelector('textarea')?.focus(); }}
        onConfirmPlanClear={() => execCommand({ kind: 'text', cmd: '/act_clear_context' })}
        promoteTodoOpen={promoteTodoOpen}
        onClosePromoteTodo={() => setPromoteTodoOpen(false)}
        modeKind={modeKind}
        draftText={input}
        questionSessionId={canEdit && hasNode ? dialogSel : null}
        questionActive={busy}
        questionRefreshSignal={questionRefreshSignal}
        onQuestionChange={setHasPendingQuestion}
      />

    </div>
  );
}
