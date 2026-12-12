// @vitest-environment jsdom
// 05-3 移动端切后台/锁屏/弱网 SSE 自动重连、状态补齐与任务待确认提醒回归单测。
import '../test/setup-dom.js';
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useState } from 'react';
import { emptyStream } from '../reduce.js';
import { isSessionRunning, useTranscriptStream } from './useTranscriptStream.js';
import { StreamLinkBar } from './transcriptStage.jsx';
import { QuestionModal } from '../questionModal.jsx';
import { useRunAttention } from './useRunAttention.js';
import { apiGet, apiPost } from '../api.js';

const { openStreamMock } = vi.hoisted(() => ({ openStreamMock: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: openStreamMock }));
vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn().mockResolvedValue({ ok: true }), authFetch: vi.fn() }));

const FINAL_MESSAGES = [
  { role: 'user', blocks: [{ kind: 'text', text: '修复弱网重连' }] },
  { role: 'assistant', blocks: [{ kind: 'tool_use', id: 'task-1', name: 'task', input: { prompt: '检查 SSE' } }] },
  { role: 'tool', blocks: [{ kind: 'tool_result', tool_use_id: 'task-1', output: '已完成修复', is_error: false }] },
  { role: 'assistant', blocks: [{ kind: 'text', text: '已全部收敛' }] },
];
const SUBAGENT_RECORDS = [
  { id: 'task-1', kind: 'explore', status: 'completed', child_session_id: 'child-7', prompt: '检查 SSE', result: '已完成修复', ok: true, created_at: 1700000000123 },
];

function setVisibility(state) {
  Object.defineProperty(document, 'visibilityState', {
    configurable: true,
    get: () => state,
  });
}

function makeFakeStreamHandle({ stopped = false } = {}) {
  let isClosed = stopped;
  return {
    abort: vi.fn(() => { isClosed = true; }),
    resume: vi.fn(() => !isClosed),
    isStopped: vi.fn(() => isClosed),
  };
}

let refs;
let onNotice;
let onForegroundSync;

beforeEach(() => {
  refs = {
    streamRef: { current: null },
    aliveRef: { current: true },
    selectionRef: { current: { node: 'node-a', kind: 'operator', dialog: 's1' } },
  };
  onNotice = vi.fn();
  onForegroundSync = vi.fn();
  openStreamMock.mockReset().mockImplementation(() => makeFakeStreamHandle());
  apiGet.mockReset();
  apiPost.mockReset().mockResolvedValue({ ok: true });
  setVisibility('visible');
  document.title = 'OpenCoder';
  localStorage.clear();
});

afterEach(() => {
  refs.streamRef.current?.abort();
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function useHarness({ initialBusy = false, initialConnecting = false } = {}) {
  const [stream, setStream] = useState(emptyStream);
  const [busy, setBusy] = useState(initialBusy);
  const [connecting, setConnecting] = useState(initialConnecting);
  const api = useTranscriptStream({
    ...refs,
    setStream,
    setBusy,
    setConnecting,
    setQueueVersion: vi.fn(),
    onNotice,
    busy,
    onForegroundSync,
  });
  return { ...api, stream, busy, connecting, setBusy, setConnecting };
}

describe('isSessionRunning', () => {
  it('detects draining, initializing, and running states purely', () => {
    expect(isSessionRunning(null)).toBe(false);
    expect(isSessionRunning({ draining: false })).toBe(false);
    expect(isSessionRunning({ draining: true })).toBe(true);
    expect(isSessionRunning({ draining: false, status: 'initializing' })).toBe(true);
    expect(isSessionRunning({ draining: false, meta: { status: 'running' } })).toBe(true);
  });
});

describe('useTranscriptStream foreground & network recovery', () => {
  it('resumes SSE at latest watermark and triggers QuestionModal poll when returning to foreground while draining', async () => {
    const handle = makeFakeStreamHandle();
    openStreamMock.mockReturnValue(handle);
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/sessions/s1/seq') return { seq: 18 };
      if (path === '/api/sessions/s1') return { draining: true, meta: { agent: 'act' }, messages: [{ role: 'user', blocks: [{ kind: 'text', text: '继续' }] }] };
      if (path === '/api/sessions/s1/subagents') return { tasks: [] };
      return {};
    });

    const { result } = renderHook(() => useHarness({ initialBusy: true, initialConnecting: true }));
    await act(async () => { await result.current.openSessionStream('s1', 5, []); });

    setVisibility('hidden');
    document.dispatchEvent(new Event('visibilitychange'));
    setVisibility('visible');
    await act(async () => {
      document.dispatchEvent(new Event('visibilitychange'));
      await Promise.resolve();
      await Promise.resolve();
    });

    await waitFor(() => expect(handle.resume).toHaveBeenCalledWith(18));
    expect(onForegroundSync).toHaveBeenCalledTimes(1);
    expect(result.current.connecting).toBe(false);
    expect(result.current.busy).toBe(true);
    expect(result.current.streamLink).toBe('synced');
  });

  it('converges via reloadAfterDone + subagentTasksOf when run finished while app was locked/backgrounded', async () => {
    const handle = makeFakeStreamHandle();
    openStreamMock.mockReturnValue(handle);
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/sessions/s1/seq') return { seq: 42 };
      if (path === '/api/sessions/s1') return { draining: false, meta: { agent: 'act' }, messages: FINAL_MESSAGES };
      if (path === '/api/sessions/s1/subagents') return { tasks: SUBAGENT_RECORDS };
      return {};
    });

    const { result } = renderHook(() => useHarness({ initialBusy: true, initialConnecting: true }));
    await act(async () => { await result.current.openSessionStream('s1', 10, []); });
    expect(result.current.connecting).toBe(true);

    setVisibility('visible');
    await act(async () => {
      document.dispatchEvent(new Event('visibilitychange'));
      await Promise.resolve();
      await Promise.resolve();
    });

    await waitFor(() => expect(result.current.busy).toBe(false));
    expect(handle.abort).toHaveBeenCalled();
    expect(result.current.connecting).toBe(false);
    expect(result.current.stream.status).toBe('done');
    expect(result.current.stream.turns.map((t) => t.kind)).toEqual(['text', 'subagent', 'text']);
    expect(result.current.stream.turns[1]).toMatchObject({ childSessionId: 'child-7', status: 'done' });
    expect(result.current.streamLink).toBe('synced');
  });

  it('shows offline banner on disconnect and recovers via online event or manual retry even after stream failed', async () => {
    const failedHandle = makeFakeStreamHandle({ stopped: true });
    const recoveredHandle = makeFakeStreamHandle();
    openStreamMock
      .mockReturnValueOnce(failedHandle)
      .mockReturnValueOnce(recoveredHandle);

    let online = false;
    apiGet.mockImplementation(async (path) => {
      if (!online) throw new Error('network offline');
      if (path === '/api/sessions/s1/seq') return { seq: 25 };
      if (path === '/api/sessions/s1') return { draining: false, status: 'initializing', meta: {}, messages: [] };
      if (path === '/api/sessions/s1/subagents') return { tasks: [] };
      return {};
    });

    const { result } = renderHook(() => useHarness({ initialBusy: true }));
    await act(async () => { await result.current.openSessionStream('s1', 3, []); });

    act(() => { window.dispatchEvent(new Event('offline')); });
    expect(result.current.streamLink).toBe('offline');

    // Render StreamLinkBar and click retry while still offline → stays offline.
    const view = render(<StreamLinkBar status={result.current.streamLink} onRetry={result.current.retryConnection} />);
    expect(screen.getByRole('button', { name: '网络已断开，点击重试' })).toBeTruthy();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: '网络已断开，点击重试' }));
      await Promise.resolve();
    });
    expect(result.current.streamLink).toBe('offline');

    // Network comes back → online event triggers probe + fresh SSE open from watermark 25.
    online = true;
    await act(async () => {
      window.dispatchEvent(new Event('online'));
      await Promise.resolve();
      await Promise.resolve();
    });
    await waitFor(() => expect(openStreamMock).toHaveBeenCalledTimes(2));
    expect(openStreamMock.mock.calls[1][0]).toMatchObject({ sessionId: 's1', after: 25 });
    expect(result.current.streamLink).toBe('synced');

    view.rerender(<StreamLinkBar status={result.current.streamLink} onRetry={result.current.retryConnection} />);
    expect(screen.getByText('已同步最新进度')).toBeTruthy();
  });

  it('polls QuestionModal immediately on foreground resume without waiting for the 2s interval', async () => {
    vi.useFakeTimers();
    apiGet
      .mockResolvedValueOnce({ questions: [] })
      .mockResolvedValueOnce({ questions: [{ id: 'q-wake', question: '确认继续部署吗？', options: ['确认'] }] });
    const onQuestionChange = vi.fn();

    render(<QuestionModal sessionId="s1" active={true} onQuestionChange={onQuestionChange} />);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(screen.queryByText('确认继续部署吗？')).toBeNull();

    setVisibility('visible');
    await act(async () => {
      document.dispatchEvent(new Event('visibilitychange'));
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(screen.getByText('确认继续部署吗？')).toBeTruthy();
    expect(onQuestionChange).toHaveBeenCalledWith(true);
  });
});

describe('useRunAttention', () => {
  it('updates document.title for pending questions and hidden completions, and only notifies when granted', () => {
    const notifySpy = vi.fn();
    function FakeNotification(title, opts) {
      notifySpy(title, opts);
    }
    FakeNotification.permission = 'default';
    window.Notification = FakeNotification;

    setVisibility('hidden');
    const { rerender } = renderHook(
      ({ busy, hasPendingQuestion }) => useRunAttention({ busy, hasPendingQuestion }),
      { initialProps: { busy: true, hasPendingQuestion: false } },
    );

    // Pending question while permission is default → title updates, no Web Notification.
    rerender({ busy: true, hasPendingQuestion: true });
    expect(document.title).toBe('【待确认】OpenCoder');
    expect(notifySpy).not.toHaveBeenCalled();

    // Grant permission, resolve question, then finish run in background → title + Notification.
    FakeNotification.permission = 'granted';
    rerender({ busy: true, hasPendingQuestion: false });
    expect(document.title).toBe('OpenCoder');

    rerender({ busy: false, hasPendingQuestion: false });
    expect(document.title).toBe('【已完成】OpenCoder');
    expect(notifySpy).toHaveBeenCalledTimes(1);
    expect(notifySpy.mock.calls[0][0]).toContain('已完成');

    // Returning to foreground restores title.
    setVisibility('visible');
    act(() => { document.dispatchEvent(new Event('visibilitychange')); });
    expect(document.title).toBe('OpenCoder');
  });
});
