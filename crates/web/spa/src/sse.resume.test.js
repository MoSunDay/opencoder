import { afterEach, expect, it, vi } from 'vitest';
import { openStream } from './sse.js';
import { authFetch } from './api.js';
vi.mock('./api.js', () => ({ authFetch: vi.fn(), apiGet: vi.fn() }));
afterEach(() => { vi.useRealTimers(); vi.resetAllMocks(); });
const response = (text) => ({ ok: true, body: new ReadableStream({ start(controller) { controller.enqueue(new TextEncoder().encode(text)); controller.close(); } }) });
it('recovers an unexpected EOF without losing deltas and stops only on the server end marker', async () => {
  vi.useFakeTimers();
  authFetch.mockResolvedValueOnce(response('id: 1\nevent: step_log\ndata: {"text":"one"}\n\n'))
    .mockResolvedValueOnce(response('id: 1\nevent: step_log\ndata: {"text":"one"}\n\nid: 2\nevent: step_log\ndata: {"text":"two"}\n\nevent: stream_end\ndata: {"finished":true}\n\n'));
  const frames = [], statuses = [];
  openStream({ path: '/api/executions/a/events', executionHistory: true, requireEnd: true, onFrame: (f) => frames.push(f), onStatus: (s) => statuses.push(s) });
  await vi.advanceTimersByTimeAsync(1100);
  expect(authFetch.mock.calls[1][1]).toBe('/api/executions/a/events?after=1');
  expect(frames.map((f) => f.data.text)).toEqual(['one', 'two']);
  expect(statuses).toContain('reconnecting');
  expect(statuses.at(-1)).toBe('closed');
  await vi.advanceTimersByTimeAsync(16000);
  expect(authFetch).toHaveBeenCalledTimes(2);
});
it('retries a node transport error while preserving persisted execution errors', async () => {
  vi.useFakeTimers();
  authFetch.mockResolvedValueOnce(response('event: error\ndata: {"error":"node offline"}\n\n'))
    .mockResolvedValueOnce(response('id: 3\nevent: error\ndata: {"error":"step failed"}\n\nevent: stream_end\ndata: {"finished":true}\n\n'));
  const frames = [];
  openStream({ path: '/api/executions/a/events', executionHistory: true, requireEnd: true, onFrame: (f) => frames.push(f) });
  await vi.advanceTimersByTimeAsync(1100);
  expect(frames).toEqual([{ seq: 3, event: 'error', data: { error: 'step failed' } }]);
});

it('notifies the owner of an empty completed stream without inventing a session event', async () => {
  vi.useFakeTimers();
  authFetch.mockResolvedValue(response('event: stream_end\ndata: {"finished":true}\n\n'));
  const onEnd = vi.fn(), onFrame = vi.fn();
  const stream = openStream({ path: '/api/sessions/a/events', after: 9, onFrame, onEnd });
  await vi.advanceTimersByTimeAsync(0);
  expect(onEnd).toHaveBeenCalledTimes(1);
  expect(onEnd).toHaveBeenCalledWith(9);
  expect(onFrame).not.toHaveBeenCalled();
  stream.abort();
  await vi.advanceTimersByTimeAsync(16000);
  expect(authFetch).toHaveBeenCalledTimes(1);
  expect(onEnd).toHaveBeenCalledTimes(1);
});

it('does not report completion when the caller aborts a stream', async () => {
  authFetch.mockResolvedValue({ ok: true, body: new ReadableStream({ start() {} }) });
  const onEnd = vi.fn();
  const stream = openStream({ path: '/api/sessions/a/events', onEnd });
  stream.abort();
  await Promise.resolve();
  expect(onEnd).not.toHaveBeenCalled();
});


it('resume() cancels backoff, resyncs via onResync, and reconnects immediately', async () => {
  vi.useFakeTimers();
  authFetch
    .mockRejectedValueOnce(new Error('network blip'))
    .mockResolvedValueOnce(response('id: 12\nevent: step_log\ndata: {"text":"after-wake"}\n\nevent: done\ndata: {}\n\n'));
  const onResync = vi.fn().mockResolvedValue(11);
  const frames = [], statuses = [];
  const stream = openStream({
    path: '/api/sessions/s1/events',
    sessionId: 's1',
    after: 5,
    onResync,
    onFrame: (f) => frames.push(f),
    onStatus: (s) => statuses.push(s),
  });
  await Promise.resolve();
  await Promise.resolve();
  // First connect failed → scheduled 1000ms backoff timer; wake immediately via resume() before timer fires.
  expect(statuses).toContain('reconnecting');
  expect(stream.resume()).toBe(true);
  await vi.advanceTimersByTimeAsync(10);
  expect(onResync).toHaveBeenCalledTimes(1);
  expect(authFetch).toHaveBeenCalledTimes(2);
  expect(authFetch.mock.calls[1][1]).toBe('/api/sessions/s1/events?after=11');
  expect(frames.map((f) => f.event)).toEqual(['step_log', 'done']);
  expect(stream.isStopped()).toBe(true);
});

it('resume(overrideAfter) reconnects directly from verified watermark without repeating onResync', async () => {
  authFetch
    .mockResolvedValueOnce({ ok: true, body: new ReadableStream({ start() {} }) })
    .mockResolvedValueOnce(response('id: 21\nevent: say\ndata: {"text":"resumed"}\n\nevent: done\ndata: {}\n\n'));
  const onResync = vi.fn().mockResolvedValue(99);
  const frames = [];
  const stream = openStream({
    path: '/api/sessions/s1/events',
    sessionId: 's1',
    after: 10,
    onResync,
    onFrame: (f) => frames.push(f),
  });
  await Promise.resolve();
  expect(stream.resume(20)).toBe(true);
  await new Promise((r) => setTimeout(r, 10));
  expect(onResync).not.toHaveBeenCalled();
  expect(authFetch.mock.calls[1][1]).toBe('/api/sessions/s1/events?after=20');
  expect(frames.map((f) => f.seq)).toEqual([21, null]);
});

it('stops cleanly without opening another fetch when onResync reports { done: true }', async () => {
  vi.useFakeTimers();
  authFetch.mockRejectedValueOnce(new Error('sleep drop'));
  const onResync = vi.fn().mockResolvedValue({ floor: 30, done: true });
  const statuses = [];
  const stream = openStream({
    path: '/api/sessions/s1/events',
    sessionId: 's1',
    after: 10,
    onResync,
    onStatus: (s) => statuses.push(s),
  });
  await Promise.resolve();
  await Promise.resolve();
  stream.resume();
  await vi.advanceTimersByTimeAsync(2000);
  expect(onResync).toHaveBeenCalledTimes(1);
  expect(authFetch).toHaveBeenCalledTimes(1);
  expect(stream.isStopped()).toBe(true);
  expect(statuses.at(-1)).toBe('closed');
});
