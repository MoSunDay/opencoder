// @vitest-environment jsdom
// Applied receipts through useTranscriptStream's onFrame: the runner's
// `model_override_applied` / `config_reload_applied` frames (chat/modelNotice.js)
// toast through onNotice and leave NO transcript marker (reduce.js default
// arm), an `agent_switched` echo (steer-admitted /agent switch) reaches the
// optional onAgentSwitched so the toolbar keeps the live agent, and the
// existing queue_consumed → setQueueVersion bump is untouched. ./sse.js is
// module-mocked so the stream config (onFrame) is reachable; ./api.js is
// mocked for the /seq read (same pattern as subagentRestore.dom.test.jsx).

import '../test/setup-dom.js';
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { useState } from 'react';
import { useTranscriptStream } from './useTranscriptStream.js';
import { emptyStream, reduceFrame } from '../reduce.js';

const { openStreamMock, abortMock, onNotice, setQueueVersion } = vi.hoisted(() => ({
  openStreamMock: vi.fn(),
  abortMock: vi.fn(),
  onNotice: vi.fn(),
  setQueueVersion: vi.fn(),
}));
vi.mock('../sse.js', () => ({ openStream: openStreamMock }));
vi.mock('../api.js', () => ({ apiGet: vi.fn().mockResolvedValue({ seq: 0 }), authFetch: vi.fn() }));

const refs = { streamRef: { current: null }, aliveRef: { current: true },
  selectionRef: { current: { node: 'node-a', kind: 'agent', dialog: 's1' } } };

function useChatStream({ onAgentSwitched } = {}) {
  const [stream, setStream] = useState(emptyStream);
  const [busy, setBusy] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const actions = useTranscriptStream({ ...refs, setStream, setBusy, setConnecting, setQueueVersion, onNotice, selectionRef: refs.selectionRef, onAgentSwitched });
  return { ...actions, stream };
}

beforeEach(() => {
  refs.streamRef.current = null;
  refs.aliveRef.current = true;
  openStreamMock.mockReset().mockReturnValue({ abort: abortMock });
  onNotice.mockReset();
  setQueueVersion.mockReset();
});

afterEach(() => { refs.streamRef.current?.abort(); cleanup(); });

/// Open the stream and hand back its onFrame plus the latest stream state.
const openLive = async (props) => {
  const { result } = renderHook((p) => useChatStream(p), { initialProps: props });
  await act(async () => { await result.current.openSessionStream('s1', 0, []); });
  return { result, onFrame: openStreamMock.mock.calls[0][0].onFrame };
};
const frame = (onFrame, f) => act(async () => { onFrame(f); });

it('a model_override_applied receipt toasts 模型已生效 and adds no transcript marker', async () => {
  const { result, onFrame } = await openLive();
  const before = result.current.stream.turns;
  await frame(onFrame, { event: 'model_override_applied', data: { mode: 'act', model: 'm2', error: null } });
  expect(onNotice).toHaveBeenCalledTimes(1);
  expect(onNotice.mock.calls[0][0]).toEqual({ type: 'success', text: '模型已生效: m2' });
  expect(result.current.stream.turns).toBe(before);
});

it('a refused model pick and a refused config reload toast errors; a clean reload stays silent', async () => {
  const { result, onFrame } = await openLive();
  await frame(onFrame, { event: 'model_override_applied', data: { mode: 'act', model: 'm2', error: 'unknown model' } });
  expect(onNotice).toHaveBeenCalledTimes(1);
  expect(onNotice.mock.calls[0][0]).toEqual({ type: 'error', text: '模型应用失败: unknown model' });
  await frame(onFrame, { event: 'config_reload_applied', data: { error: 'bad toml' } });
  expect(onNotice).toHaveBeenCalledTimes(2);
  expect(onNotice.mock.calls[1][0]).toEqual({ type: 'error', text: '配置应用失败: bad toml' });
  await frame(onFrame, { event: 'config_reload_applied', data: { error: null } });
  expect(onNotice).toHaveBeenCalledTimes(2);
  expect(result.current.stream.turns).toEqual([]);
});

it('an agent_switched echo reaches onAgentSwitched; without the callback the frame stays inert', async () => {
  const onAgentSwitched = vi.fn();
  const { result, onFrame } = await openLive({ onAgentSwitched });
  await frame(onFrame, { event: 'agent_switched', data: { agent: 'plan' } });
  expect(onAgentSwitched).toHaveBeenCalledWith('plan');
  // No agent in the payload → nothing to switch to.
  await frame(onFrame, { event: 'agent_switched', data: {} });
  expect(onAgentSwitched).toHaveBeenCalledTimes(1);
  expect(onNotice).not.toHaveBeenCalled();
  expect(result.current.stream.turns).toEqual([]);
  cleanup();
  const bare = await openLive();
  await frame(bare.onFrame, { event: 'agent_switched', data: { agent: 'plan' } });
  expect(bare.result.current.stream.turns).toEqual([]);
});

it('queue_consumed still bumps the queue version and raises no notice', async () => {
  const { onFrame } = await openLive();
  await frame(onFrame, { event: 'queue_consumed', data: {} });
  expect(setQueueVersion).toHaveBeenCalledTimes(1);
  expect(onNotice).not.toHaveBeenCalled();
  // The pure reduce contract is unchanged: a receipt frame is a no-op there.
  const s = reduceFrame(emptyStream(), { event: 'model_override_applied', data: { mode: 'act', model: 'm2' } }, 1);
  expect(s.turns).toEqual([]);
});
