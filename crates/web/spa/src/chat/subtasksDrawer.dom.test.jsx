// @vitest-environment jsdom
import '../test/setup-dom.js';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { SubagentViewModal } from '../subagentView.jsx';
import { SubtasksDrawer } from './subtasksDrawer.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
import { openStream } from '../sse.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

const TASKS = [
  {
    id: 'task-run',
    kind: 'explore',
    name: 'swift-fox',
    status: 'running',
    child_session_id: 'child-run',
    prompt: 'check routes',
    result: null,
    ok: null,
    created_at: Date.now() - 12_000,
    updated_at: Date.now(),
  },
  {
    id: 'task-done',
    kind: 'build',
    name: 'steady-owl',
    status: 'completed',
    child_session_id: 'child-done',
    prompt: 'build spa',
    result: 'SPA built cleanly with zero drift',
    ok: true,
    created_at: 1000,
    updated_at: 16_000,
  },
];

beforeEach(() => {
  vi.resetAllMocks();
  setState({ identity: { name: 'admin', role: 'admin' } });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/sessions/s1/subagents') return { tasks: TASKS };
    return {};
  });
  apiPost.mockResolvedValue({ ok: true });
});

describe('SubagentViewModal live steering', () => {
  it('submits text + image steering for a running subagent and preserves draft on error', async () => {
    const onNotice = vi.fn();
    const onSteered = vi.fn();
    const runningTurn = {
      kind: 'subagent',
      id: 'task-run',
      name: 'swift-fox',
      status: 'running',
      childSessionId: 'child-run',
      events: [{ kind: 'text', role: 'assistant', text: 'scanning...' }],
    };
    render(
      <SubagentViewModal
        turn={runningTurn}
        open
        sessionId="s1"
        onNotice={onNotice}
        onSteered={onSteered}
        onClose={vi.fn()}
      />,
    );
    const textarea = await screen.findByPlaceholderText(/向运行中的子代理发送转向指令/);
    const pngFile = new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], 'diagram.png', { type: 'image/png' });
    fireEvent.change(screen.getByTestId('attach-image-input'), { target: { files: [pngFile] } });
    await waitFor(() => expect(document.querySelectorAll('.oc-chat-attachment img')).toHaveLength(1));

    fireEvent.change(textarea, { target: { value: '重点检查权限中间件' } });
    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 13 });
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith(
      '/api/sessions/s1/subagents/task-run/steer',
      { prompt: '重点检查权限中间件', images: [expect.stringMatching(/^data:image\/png;base64,/)] },
    ));
    expect(onSteered).toHaveBeenCalledWith('task-run');
    await waitFor(() => expect(textarea.value).toBe(''));

    // Error branch: preserves input and displays real error message.
    apiPost.mockRejectedValueOnce(new Error('subagent is not running'));
    fireEvent.change(textarea, { target: { value: '保留草稿' } });
    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 13 });
    expect(await screen.findByText(/subagent is not running/)).toBeTruthy();
    expect(textarea.value).toBe('保留草稿');
  });

  it('hides the steering bar for completed subagents and read-only viewers', () => {
    const { rerender } = render(
      <SubagentViewModal
        turn={{ kind: 'subagent', id: 't2', name: 'done-one', status: 'done', childSessionId: 'c2', events: [] }}
        open
        sessionId="s1"
        onClose={vi.fn()}
      />,
    );
    expect(screen.queryByPlaceholderText(/向运行中的子代理发送转向指令/)).toBeNull();

    setState({ identity: { name: 'viewer', role: 'viewer' } });
    rerender(
      <SubagentViewModal
        turn={{ kind: 'subagent', id: 't1', name: 'live-one', status: 'running', childSessionId: 'c1', events: [] }}
        open
        sessionId="s1"
        onClose={vi.fn()}
      />,
    );
    expect(screen.queryByPlaceholderText(/向运行中的子代理发送转向指令/)).toBeNull();
  });
});

describe('SubtasksDrawer (/subtasks)', () => {
  it('lists subtasks, supports two-click cancel, drill-in steering modal, and summary append', async () => {
    const onAppendSummary = vi.fn();
    const onNotice = vi.fn();
    render(
      <SubtasksDrawer
        open
        sessionId="s1"
        liveTurns={[]}
        onClose={vi.fn()}
        onNotice={onNotice}
        onAppendSummary={onAppendSummary}
      />,
    );
    expect(await screen.findByText(/swift-fox/)).toBeTruthy();
    expect(screen.getByText(/steady-owl/)).toBeTruthy();
    expect(screen.getByText(/SPA built cleanly/)).toBeTruthy();

    // Two-click cancel confirm on running subtask.
    const cancelBtn = screen.getByRole('button', { name: '取消子任务' });
    fireEvent.click(cancelBtn);
    expect(apiPost).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '再次点击确认取消' }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/sessions/s1/subagents/task-run/cancel'));

    // Append completed subtask summary into composer.
    fireEvent.click(screen.getByRole('button', { name: '追加摘要' }));
    expect(onAppendSummary).toHaveBeenCalledWith('【子任务 steady-owl 摘要】\nSPA built cleanly with zero drift');

    // Drill-in to SubagentViewModal from running subtask opens steering input.
    fireEvent.click(screen.getByRole('button', { name: '查看 / 转向' }));
    const steerBox = await screen.findByPlaceholderText(/向运行中的子代理发送转向指令/);
    expect(steerBox).toBeTruthy();
    expect(openStream).toHaveBeenCalled();
  });

  it('shows actual load error with retry action when /subagents fails', async () => {
    apiGet.mockRejectedValueOnce(new Error('node unreachable'));
    render(<SubtasksDrawer open sessionId="s1" liveTurns={[]} onClose={vi.fn()} onNotice={vi.fn()} />);
    expect(await screen.findByText('node unreachable')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /重\s*试/ }));
    expect(await screen.findByText(/swift-fox/)).toBeTruthy();
  });
});
