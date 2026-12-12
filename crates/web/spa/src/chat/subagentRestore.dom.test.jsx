// @vitest-environment jsdom
// Snapshot restore of the 🤖 blocks through useTranscriptStream: the done
// reload (reloadAfterDone) and the reconnect rebuild (onResync) read the
// session's subagent task records (GET /api/sessions/:id/subagents) in
// parallel with the snapshot and hand them to snapshotTurns / resyncState,
// so a reloaded transcript keeps its foldable blocks (childSessionId, status,
// summary) instead of collapsing them into flat `task` rows. The read is
// best-effort: a failure degrades to the legacy rows and raises no notice.
// The live fold state of a block (child events / usage, reduce.js
// carrySubagentLive) survives the rebuild, so the live → done transition
// never blanks an expanded block. ./sse.js is module-mocked so the stream
// config (onResync) is reachable; ./api.js is mocked for the JSON reads
// (same pattern as stream/completion.dom.test.jsx).

import '../test/setup-dom.js';
import { act, cleanup, fireEvent, render, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { useState } from 'react';
import { useTranscriptStream } from './useTranscriptStream.js';
import { emptyStream, reduceFrame } from '../reduce.js';
import { apiGet, apiPost } from '../api.js';
import { TranscriptView } from '../transcript.jsx';

const { openStreamMock, abortMock } = vi.hoisted(() => ({ openStreamMock: vi.fn(), abortMock: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: openStreamMock }));
vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn().mockResolvedValue({ ok: true }), authFetch: vi.fn() }));

// Store shape: the `task` call, its result in a `tool` message, the Say.
const MESSAGES = [
  { role: 'user', blocks: [{ kind: 'text', text: 'look around' }] },
  { role: 'assistant', blocks: [{ kind: 'tool_use', id: 'task-1', name: 'task', input: { prompt: 'scan the tree' } }] },
  { role: 'tool', blocks: [{ kind: 'tool_result', tool_use_id: 'task-1', output: 'found 3 files', is_error: false }] },
  { role: 'assistant', blocks: [{ kind: 'text', text: 'all set' }] },
];
// GET /api/sessions/:id/subagents → {tasks: [task_json]} (api_subagents.rs).
const RECORDS = [{ id: 'task-1', kind: 'explore', status: 'completed', child_session_id: 'child-9', prompt: 'scan the tree', result: 'found 3 files', ok: true, created_at: 1700000000123 }];

const refs = { streamRef: { current: null }, aliveRef: { current: true },
  selectionRef: { current: { node: 'node-a', kind: 'operator', dialog: 's1' } } };
const { onNotice } = vi.hoisted(() => ({ onNotice: vi.fn() }));

/// `seed` = the live stream state a test starts from (the fold a run left
/// behind when `done` landed); default: the empty idle stream.
function useChatStream(seed) {
  const [stream, setStream] = useState(() => seed || emptyStream);
  const [busy, setBusy] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const actions = useTranscriptStream({ ...refs, setStream, setBusy, setConnecting, setQueueVersion: vi.fn(), onNotice, selectionRef: refs.selectionRef });
  return { ...actions, stream, busy, connecting };
}

/// Route the three JSON reads by path; `subagents` may throw to simulate a
/// failed read.
function routeApi({ tasks, seq = 7 } = {}) {
  apiGet.mockImplementation(async (path) => {
    if (path.endsWith('/subagents')) {
      if (tasks instanceof Error) throw tasks;
      return { tasks };
    }
    if (path.endsWith('/seq')) return { seq };
    return { messages: MESSAGES, meta: {}, draining: false };
  });
}

beforeEach(() => {
  refs.streamRef.current = null;
  refs.selectionRef.current = { node: 'node-a', kind: 'operator', dialog: 's1' };
  refs.aliveRef.current = true;
  openStreamMock.mockReset().mockReturnValue({ abort: abortMock });
  abortMock.mockReset();
  onNotice.mockReset();
});

afterEach(() => { refs.streamRef.current?.abort(); cleanup(); vi.resetAllMocks(); });

const kindsOf = (stream) => stream.turns.map((t) => t.kind);

it('reloadAfterDone restores the 🤖 block from the subagent records read in parallel', async () => {
  routeApi({ tasks: RECORDS });
  const { result } = renderHook(useChatStream);
  await act(async () => { await result.current.reloadAfterDone('s1'); });
  expect(apiGet).toHaveBeenCalledWith('/api/sessions/s1/subagents');
  expect(kindsOf(result.current.stream)).toEqual(['text', 'subagent', 'text']);
  expect(result.current.stream.turns[1]).toMatchObject({ kind: 'subagent', id: 'task-1', childSessionId: 'child-9', status: 'done', ok: true, summary: 'found 3 files' });
  expect(onNotice).not.toHaveBeenCalled();
});

it('a failed or empty subagents read degrades to the legacy flat task rows without a notice', async () => {
  routeApi({ tasks: new Error('offline') });
  const { result } = renderHook(useChatStream);
  await act(async () => { await result.current.reloadAfterDone('s1'); });
  expect(kindsOf(result.current.stream)).toEqual(['text', 'tool', 'text']);
  expect(result.current.stream.turns[1]).toMatchObject({ kind: 'tool', name: 'task', output: 'found 3 files' });
  expect(onNotice).not.toHaveBeenCalled();
  // A present-but-empty list is a normal 200 → same legacy shape.
  routeApi({ tasks: [] });
  const second = renderHook(useChatStream);
  await act(async () => { await second.result.current.reloadAfterDone('s1'); });
  expect(kindsOf(second.result.current.stream)).toEqual(['text', 'tool', 'text']);
  // A session read that fails still raises the console notice as before.
  routeApi({ tasks: RECORDS });
  apiGet.mockImplementation(async (path) => { if (path.endsWith('/subagents')) return { tasks: RECORDS }; throw new Error('boom'); });
  const third = renderHook(useChatStream);
  await act(async () => { await third.result.current.reloadAfterDone('s1'); });
  expect(onNotice).toHaveBeenCalledTimes(1);
  expect(onNotice.mock.calls[0][0].text).toContain('刷新会话记录失败');
});

it('onResync hands the records to resyncState at the seq watermark', async () => {
  routeApi({ tasks: RECORDS, seq: 7 });
  const { result } = renderHook(useChatStream);
  await act(async () => { await result.current.openSessionStream('s1', 0, []); });
  const cfg = openStreamMock.mock.calls[0][0];
  let head = null;
  await act(async () => { head = await cfg.onResync(); });
  expect(head).toBe(7);
  expect(result.current.stream.applySeq).toBe(7);
  expect(kindsOf(result.current.stream)).toEqual(['text', 'subagent', 'text']);
  expect(result.current.stream.turns[1]).toMatchObject({ childSessionId: 'child-9', status: 'done' });
  // Without records the same rebuild lands the legacy flat rows.
  routeApi({ tasks: new Error('offline'), seq: 8 });
  await act(async () => { head = await cfg.onResync(); });
  expect(head).toBe(8);
  expect(kindsOf(result.current.stream)).toEqual(['text', 'tool', 'text']);
});

/// The live fold of the run behind MESSAGES when `done` lands: the 🤖 block
/// already carries the child's Say and usage (subagent_start / _child frames).
function liveDoneStream() {
  let st = reduceFrame(emptyStream(), { event: 'subagent_start', data: { id: 'task-1', kind: 'explore', prompt: 'scan the tree', child_session_id: 'child-9' } }, 0);
  st = reduceFrame(st, { event: 'subagent_child', data: { id: 'task-1', event: { TextDelta: 'child says hi' } } }, 1);
  st = reduceFrame(st, { event: 'subagent_child', data: { id: 'task-1', event: { LlmUsage: { input_tokens: 3, output_tokens: 4, total_tokens: 7 } } } }, 2);
  st = reduceFrame(st, { event: 'subagent_end', data: { id: 'task-1', ok: true, cancelled: false, summary: 'found 3 files' } }, 3);
  return {
    ...st,
    status: 'done',
    turns: [{ kind: 'text', role: 'user', text: 'look around' }, ...st.turns, { kind: 'text', role: 'assistant', text: 'all set' }],
  };
}

it('the live → done rebuild keeps the block\'s child events / usage — an expanded block does not go blank', async () => {
  routeApi({ tasks: RECORDS });
  const live = liveDoneStream();
  expect(live.turns[1]).toMatchObject({ kind: 'subagent', id: 'task-1', status: 'done', usage: { total: 7 } });
  expect(live.turns[1].events).toMatchObject([{ kind: 'text', text: 'child says hi' }]);
  const { result } = renderHook(() => useChatStream(live));
  await act(async () => { await result.current.reloadAfterDone('s1'); });
  const block = result.current.stream.turns[1];
  // The record still owns status / ok / summary; the child fold rides along.
  expect(block).toMatchObject({
    kind: 'subagent', id: 'task-1', status: 'done', ok: true, summary: 'found 3 files', childSessionId: 'child-9',
    usage: { input: 3, output: 4, total: 7 },
  });
  expect(block.events).toEqual(live.turns[1].events);
  // Rendered: expanding the rebuilt block shows the child lines and the
  // usage chip — not the empty pane a bare `events: []` rebuild produced.
  const view = render(<TranscriptView turns={result.current.stream.turns} usage={null} status="done" error={null} emptyText="无" />);
  fireEvent.click(view.container.querySelector('.ant-collapse-header'));
  await waitFor(() => { expect(view.getByText('child says hi')).toBeTruthy(); });
  expect(view.getByText('Σ 7 tokens')).toBeTruthy();
  view.unmount();
  // Without a live block to carry from (a cold reload) the rebuilt block
  // starts with empty events, exactly as before.
  const cold = renderHook(() => useChatStream());
  await act(async () => { await cold.result.current.reloadAfterDone('s1'); });
  expect(cold.result.current.stream.turns[1]).toMatchObject({ kind: 'subagent', events: [], usage: null });
});

it('restored running subagent block opens SubagentViewModal with active steering after reload', async () => {
  const runningRecords = [{
    id: 'task-1',
    kind: 'explore',
    name: 'swift-fox',
    status: 'running',
    child_session_id: 'child-9',
    prompt: 'scan the tree',
    result: null,
    ok: null,
    created_at: 1700000000123,
  }];
  routeApi({ tasks: runningRecords });
  const { result } = renderHook(useChatStream);
  await act(async () => { await result.current.reloadAfterDone('s1'); });
  expect(result.current.stream.turns[1]).toMatchObject({ kind: 'subagent', id: 'task-1', childSessionId: 'child-9', status: 'running' });

  const { findByText, findByPlaceholderText } = render(
    <TranscriptView turns={result.current.stream.turns} sessionId="s1" onNotice={onNotice} />,
  );
  fireEvent.click(await findByText('[→ view]'));
  const steerInput = await findByPlaceholderText(/向运行中的子代理发送转向指令/);
  fireEvent.change(steerInput, { target: { value: '刷新后继续转向' } });
  fireEvent.keyDown(steerInput, { key: 'Enter', keyCode: 13 });
  await waitFor(() => expect(apiPost).toHaveBeenCalledWith(
    '/api/sessions/s1/subagents/task-1/steer',
    { prompt: '刷新后继续转向' },
  ));
});
