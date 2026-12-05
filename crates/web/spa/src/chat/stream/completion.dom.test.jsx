// @vitest-environment jsdom
import '../../test/setup-dom.js';
import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { useState } from 'react';
import { useTranscriptStream } from '../useTranscriptStream.js';
import { emptyStream, reduceFrame } from '../../reduce.js';
import { apiGet, authFetch } from '../../api.js';

vi.mock('../../api.js', () => ({ apiGet: vi.fn(), authFetch: vi.fn() }));
const end = 'event: stream_end\ndata: {"finished":true}\n\n';
const response = (text = end) => ({ ok: true, body: new ReadableStream({ start(controller) {
  controller.enqueue(new TextEncoder().encode(text)); controller.close();
} }) });
const refs = { streamRef: { current: null }, aliveRef: { current: true },
  selectionRef: { current: { node: 'node-a', kind: 'operator', dialog: 's1' } } };

/// `seed` = the live stream state a test starts from (default: idle/empty).
function useChatStream(seed) {
  const [stream, setStream] = useState(() => seed || emptyStream);
  const [busy, setBusy] = useState(true);
  const [connecting, setConnecting] = useState(true);
  const actions = useTranscriptStream({ ...refs, setStream, setBusy, setConnecting, setQueueVersion: vi.fn() });
  return { ...actions, stream, busy, connecting };
}

beforeEach(() => {
  refs.streamRef.current = null;
  refs.selectionRef.current = { node: 'node-a', kind: 'operator', dialog: 's1' };
  authFetch.mockResolvedValue(response());
  apiGet.mockImplementation(async (path) => path.includes('/executions/')
    ? { execution: { status: 'idle' } }
    : { draining: false, messages: [
      { role: 'user', blocks: [{ kind: 'text', text: 'hello' }] },
      { role: 'assistant', blocks: [{ kind: 'text', text: 'saved answer' }] },
    ] });
});
afterEach(() => { refs.streamRef.current?.abort(); vi.resetAllMocks(); vi.restoreAllMocks(); vi.useRealTimers(); });

it('loads the saved answer and releases waiting when the only event is stream_end', async () => {
  const { result } = renderHook(useChatStream);
  await act(() => result.current.openSessionStream('s1', 0, [{ kind: 'text', role: 'user', text: 'hello' }]));
  await waitFor(() => expect(result.current.stream.status).toBe('done'));
  expect(result.current.stream.turns.filter((turn) => turn.role === 'user')).toHaveLength(1);
  expect(result.current.stream.turns.some((turn) => turn.text === 'saved answer')).toBe(true);
  expect(result.current.connecting).toBe(false);
  expect(result.current.busy).toBe(false);
});

it('shows an initialization error even when no session transcript was created', async () => {
  apiGet.mockImplementation(async (path) => {
    if (path.includes('/executions/')) return { execution: { status: 'error' }, error: 'runtime could not start' };
    throw new Error('session not found');
  });
  const { result } = renderHook(useChatStream);
  await act(() => result.current.openSessionStream('s1', 0, []));
  await waitFor(() => expect(result.current.stream.error).toBe('runtime could not start'));
  expect(result.current.stream.status).toBe('error');
  expect(result.current.connecting).toBe(false);
  expect(result.current.busy).toBe(false);
});

it('shows cancellation before initialization without replacing it with a read error', async () => {
  apiGet.mockImplementation(async (path) => {
    if (path.includes('/executions/')) return { execution: { status: 'cancelled' } };
    throw new Error('execution cancelled before session initialization');
  });
  const { result } = renderHook(useChatStream);
  await act(() => result.current.openSessionStream('s1', 0, []));
  await waitFor(() => expect(result.current.stream.error).toBe('执行已取消'));
  expect(result.current.busy).toBe(false);
  expect(result.current.connecting).toBe(false);
});

it('shows a result-read failure instead of leaving the composer busy', async () => {
  apiGet.mockRejectedValue(new Error('node offline'));
  const { result } = renderHook(useChatStream);
  await act(() => result.current.openSessionStream('s1', 0, []));
  await waitFor(() => expect(result.current.stream.status).toBe('error'));
  expect(result.current.stream.error).toContain('node offline');
  expect(result.current.busy).toBe(false);
  expect(result.current.connecting).toBe(false);
});

it('does not let a late completion replace a new subscription to the same conversation', async () => {
  let finish;
  apiGet.mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
  const { result } = renderHook(useChatStream);
  await act(() => result.current.openSessionStream('s1', 0, []));
  await waitFor(() => expect(finish).toBeTypeOf('function'));
  authFetch.mockResolvedValue({ ok: true, body: new ReadableStream({ start() {} }) });
  await act(() => result.current.openSessionStream('s1', 10, [{ kind: 'text', role: 'user', text: 'next prompt' }]));
  await act(async () => finish({ execution: { status: 'error' }, error: 'old failure' }));
  expect(result.current.stream.status).toBe('streaming');
  expect(result.current.stream.turns[0].text).toBe('next prompt');
  expect(result.current.stream.error).toBeNull();
});

it('releases waiting with an error when the completion read exceeds fifteen seconds', async () => {
  vi.useFakeTimers();
  // Drive the platform deadline with the test clock while keeping real signals
  // and the API's abort/rejection behavior across the whole completion flow.
  vi.spyOn(AbortSignal, 'timeout').mockImplementation((milliseconds) => {
    const controller = new AbortController();
    setTimeout(() => controller.abort(new DOMException('Result read timed out', 'TimeoutError')), milliseconds);
    return controller.signal;
  });
  apiGet.mockImplementation((_path, { signal }) => new Promise((_resolve, reject) => {
    signal.addEventListener('abort', () => reject(signal.reason), { once: true });
  }));
  const { result } = renderHook(useChatStream);
  await act(async () => {
    await result.current.openSessionStream('s1', 0, []);
    await vi.advanceTimersByTimeAsync(14999);
  });
  expect(AbortSignal.timeout).toHaveBeenCalledWith(15000);
  expect(result.current.busy).toBe(true);
  await act(() => vi.advanceTimersByTimeAsync(1));
  expect(result.current.stream.status).toBe('error');
  expect(result.current.stream.error).toContain('读取执行结果失败');
  expect(result.current.busy).toBe(false);
  expect(result.current.connecting).toBe(false);
});

it('hands the subagent records to the completion rebuild and keeps the live block state', async () => {
  // The persisted run holds a `task` call: only its task record lets the
  // rebuild restore the 🤖 block instead of collapsing it into flat rows.
  const messages = [
    { role: 'user', blocks: [{ kind: 'text', text: 'look around' }] },
    { role: 'assistant', blocks: [{ kind: 'tool_use', id: 'task-1', name: 'task', input: { prompt: 'scan the tree' } }] },
    { role: 'tool', blocks: [{ kind: 'tool_result', tool_use_id: 'task-1', output: 'found 3 files', is_error: false }] },
    { role: 'assistant', blocks: [{ kind: 'text', text: 'saved answer' }] },
  ];
  const tasks = [{ id: 'task-1', kind: 'explore', status: 'completed', child_session_id: 'child-9', result: 'found 3 files', ok: true, created_at: 1700000000123 }];
  const reads = [];
  apiGet.mockImplementation(async (path) => {
    reads.push(path);
    if (path.includes('/executions/')) return { execution: { status: 'idle' } };
    if (path.endsWith('/subagents')) return { tasks };
    return { draining: false, messages };
  });
  // The live fold already streamed child frames into the block.
  let live = reduceFrame(emptyStream(), { event: 'subagent_start', data: { id: 'task-1', kind: 'explore', prompt: 'scan the tree', child_session_id: 'child-9' } }, 0);
  live = reduceFrame(live, { event: 'subagent_child', data: { id: 'task-1', event: { TextDelta: 'child says hi' } } }, 1);
  const initial = [{ kind: 'text', role: 'user', text: 'look around' }, ...live.turns];
  const { result } = renderHook(() => useChatStream());
  await act(() => result.current.openSessionStream('s1', 0, initial));
  await waitFor(() => expect(result.current.stream.status).toBe('done'));
  expect(reads).toContain('/api/sessions/s1/subagents');
  expect(result.current.stream.turns.map((turn) => turn.kind)).toEqual(['text', 'subagent', 'text']);
  expect(result.current.stream.turns[1]).toMatchObject({
    kind: 'subagent', id: 'task-1', childSessionId: 'child-9', status: 'done', ok: true, summary: 'found 3 files',
  });
  // The record restores the block; the live fold's child Say rides along —
  // the child was still streaming (pendingSay, no boundary frame yet) while
  // the record already reads completed, so it lands like subagent_end would.
  expect(live.turns[0]).toMatchObject({ pendingSay: 'child says hi', events: [] });
  expect(result.current.stream.turns[1].events).toMatchObject([{ kind: 'text', role: 'assistant', text: 'child says hi' }]);
  expect(result.current.stream.turns[1].pendingSay).toBe('');
  expect(result.current.stream.turns.some((turn) => turn.name === 'task')).toBe(false);
  expect(result.current.busy).toBe(false);
  expect(result.current.connecting).toBe(false);
});
