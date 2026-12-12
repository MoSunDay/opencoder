// @vitest-environment jsdom
// QueuePanel DOM smoke: pending steer + queue rows render from the two
// inputs endpoints, 删除 hits DELETE /inputs/:seq, the queue-only ↑/↓ hit
// POST /inputs/reorder with the {a,b} seq pair, `›` (立即吸收) hits
// POST /steer and maps the `action` to a notice (ok / info, err on refusal),
// planActive folds the panel away and rows going 0 → N pop it open (TUI
// rearm_queue_fold parity). api.js is module-mocked (same pattern as
// sse.test.js) — no signing, no network.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

const { apiGetMock, apiPostMock, apiDelMock } = vi.hoisted(() => ({
  apiGetMock: vi.fn(),
  apiPostMock: vi.fn(),
  apiDelMock: vi.fn(),
}));
vi.mock('./api.js', () => ({
  apiGet: apiGetMock,
  apiPost: apiPostMock,
  apiDel: apiDelMock,
}));

import './test/setup-dom.js';
import { QueuePanel, rowsFromInputs, swapQueueRows } from './queuePanel.jsx';

const steerFixture = {
  inputs: [
    { seq: 1, delivery: 'steer', prompt: 'steer one', admitted_seq: 1, promoted_seq: null },
    { seq: 2, delivery: 'steer', prompt: 'steer two', admitted_seq: 2, promoted_seq: null },
  ],
};
const queueFixture = {
  inputs: [
    { seq: 5, delivery: 'queue', prompt: 'queue A', admitted_seq: 3, promoted_seq: null },
    { seq: 6, delivery: 'queue', prompt: 'queue B', admitted_seq: 4, promoted_seq: null },
  ],
};

const installApi = () => {
  apiGetMock.mockReset();
  apiPostMock.mockReset().mockResolvedValue({ ok: true });
  apiDelMock.mockReset().mockResolvedValue({ ok: true });
  apiGetMock.mockImplementation((path) => {
    if (String(path).includes('delivery=queue')) {
      return Promise.resolve(queueFixture);
    }
    return Promise.resolve(steerFixture);
  });
};

beforeEach(installApi);

afterEach(() => {
  cleanup();
});

describe('rowsFromInputs', () => {
  it('normalizes inputs and tolerates garbage', () => {
    expect(rowsFromInputs(undefined)).toEqual([]);
    const rows = rowsFromInputs([
      { seq: 3, delivery: 'queue', prompt: 'b' },
      { seq: 1, delivery: 'steer', prompt: 'a' },
      { seq: 'x', delivery: 'steer', prompt: 'bad' },
      null,
    ]);
    expect(rows).toEqual([
      { seq: 3, delivery: 'queue', prompt: 'b' },
      { seq: 1, delivery: 'steer', prompt: 'a' },
    ]);
  });
});

describe('QueuePanel', () => {
  it('renders nothing without a session', async () => {
    const { container } = render(<QueuePanel sessionId={null} refreshSignal={0} />);
    await act(async () => {});
    expect(container.textContent).toBe('');
    expect(apiGetMock).not.toHaveBeenCalled();
  });

  it('fetches both deliveries and renders one row per pending input', async () => {
    render(<QueuePanel sessionId="s1" refreshSignal={0} />);
    await waitFor(() => {
      expect(screen.getByText('steer one')).toBeTruthy();
    });
    expect(screen.getByText('queue A')).toBeTruthy();
    expect(screen.getByText('steer two')).toBeTruthy();
    expect(screen.getByText('queue B')).toBeTruthy();
    const paths = apiGetMock.mock.calls.map((c) => c[0]);
    expect(paths).toContain('/api/sessions/s1/inputs?delivery=steer');
    expect(paths).toContain('/api/sessions/s1/inputs?delivery=queue');
    // steer rows get no arrows; queue rows get both.
    expect(screen.getAllByLabelText('上移')).toHaveLength(2);
    expect(screen.getAllByLabelText('下移')).toHaveLength(2);
  });

  it('deletes through DELETE /api/sessions/:id/inputs/:seq and refreshes', async () => {
    render(<QueuePanel sessionId="s1" refreshSignal={0} />);
    await waitFor(() => {
      expect(screen.getByText('steer one')).toBeTruthy();
    });
    const callsAfterLoad = apiGetMock.mock.calls.length;
    fireEvent.click(screen.getAllByLabelText('移除')[0]);
    await waitFor(() => {
      expect(apiDelMock).toHaveBeenCalledWith('/api/sessions/s1/inputs/1');
    });
    await waitFor(() => {
      expect(apiGetMock.mock.calls.length).toBeGreaterThan(callsAfterLoad);
    });
  });

  it('reorders queue rows with the adjacent seq as {a,b}', async () => {
    const { rerender } = render(<QueuePanel sessionId="s1" refreshSignal={0} />);
    await waitFor(() => {
      expect(screen.getByText('queue A')).toBeTruthy();
    });
    // First queue row ↓ swaps with the next: a=5, b=6.
    fireEvent.click(screen.getAllByLabelText('下移')[0]);
    await waitFor(() => {
      expect(apiPostMock).toHaveBeenCalledWith('/api/sessions/s1/inputs/reorder', { a: 5, b: 6 });
    });
    // Second queue row ↑ swaps with the previous: a=6, b=5.
    fireEvent.click(screen.getAllByLabelText('上移')[1]);
    await waitFor(() => {
      expect(apiPostMock).toHaveBeenCalledWith('/api/sessions/s1/inputs/reorder', { a: 6, b: 5 });
    });
    // refreshSignal bump pulls both endpoints again.
    const calls = apiGetMock.mock.calls.length;
    rerender(<QueuePanel sessionId="s1" refreshSignal={1} />);
    await waitFor(() => {
      expect(apiGetMock.mock.calls.length).toBeGreaterThan(calls);
    });
  });

  it('degrades to an empty hint when the endpoints return no inputs', async () => {
    apiGetMock.mockResolvedValue({});
    render(<QueuePanel sessionId="s1" refreshSignal={0} />);
    expect(await screen.findByText('暂无待处理输入')).toBeTruthy();
  });

  it('hides the whole panel in plan mode (TUI queue fold)', async () => {
    const { container } = render(<QueuePanel sessionId="s1" refreshSignal={0} planActive />);
    await act(async () => {});
    expect(container.textContent).toBe('');
  });

  it('`›` posts /steer and maps a started drain to a success notice, then refreshes', async () => {
    apiPostMock.mockResolvedValue({ ok: true, action: 'started' });
    const onNotice = vi.fn();
    render(<QueuePanel sessionId="s1" refreshSignal={0} onNotice={onNotice} />);
    await screen.findByText('steer one');
    const callsBefore = apiGetMock.mock.calls.length;
    fireEvent.click(screen.getByLabelText('立即吸收'));
    await waitFor(() => {
      expect(apiPostMock).toHaveBeenCalledWith('/api/sessions/s1/steer');
    });
    expect(onNotice).toHaveBeenCalledTimes(1);
    expect(onNotice.mock.calls[0][0]).toEqual({ type: 'success', text: '已启动排空，将立即消费待处理输入' });
    // The click never toggled the fold underneath the button.
    expect(screen.getByText('收起 ▾')).toBeTruthy();
    expect(screen.getByText('steer one')).toBeTruthy();
    // The panel pulls both endpoints again after the request.
    await waitFor(() => {
      expect(apiGetMock.mock.calls.length).toBeGreaterThan(callsBefore);
    });
  });

  it('`›` maps a noop to an info notice, and a refused POST to an error notice', async () => {
    apiPostMock.mockResolvedValueOnce({ ok: true, action: 'noop' });
    const onNotice = vi.fn();
    render(<QueuePanel sessionId="s1" refreshSignal={0} onNotice={onNotice} />);
    await screen.findByText('steer one');
    fireEvent.click(screen.getByLabelText('立即吸收'));
    await waitFor(() => {
      expect(onNotice).toHaveBeenCalledTimes(1);
    });
    expect(onNotice.mock.calls[0][0]).toEqual({ type: 'info', text: '暂无可立即吸收的待处理输入' });
    cleanup();
    apiPostMock.mockRejectedValueOnce(new Error('HTTP 500: boom'));
    const failing = vi.fn();
    render(<QueuePanel sessionId="s1" refreshSignal={0} onNotice={failing} />);
    await screen.findByText('steer one');
    fireEvent.click(screen.getByLabelText('立即吸收'));
    await waitFor(() => {
      expect(failing).toHaveBeenCalledTimes(1);
    });
    expect(failing.mock.calls[0][0]).toEqual({ type: 'error', text: '立即吸收失败: HTTP 500: boom' });
  });

  it('`›` is offered only while rows are pending', async () => {
    apiGetMock.mockResolvedValue({});
    render(<QueuePanel sessionId="s1" refreshSignal={0} />);
    expect(await screen.findByText('暂无待处理输入')).toBeTruthy();
    expect(screen.queryByLabelText('立即吸收')).toBeNull();
  });

  it('a newly admitted row (0 → N) pops a folded panel open', async () => {
    apiGetMock.mockResolvedValue({});
    const { rerender } = render(<QueuePanel sessionId="s1" refreshSignal={0} />);
    expect(await screen.findByText('暂无待处理输入')).toBeTruthy();
    // The user folds the empty panel, then a row gets admitted.
    fireEvent.click(screen.getByText('收起 ▾'));
    expect(screen.getByText('展开 ▸')).toBeTruthy();
    installApi();
    rerender(<QueuePanel sessionId="s1" refreshSignal={1} />);
    expect(await screen.findByText('steer one')).toBeTruthy();
    expect(screen.getByText('收起 ▾')).toBeTruthy();
    // While rows stay pending the user's fold choice stands.
    fireEvent.click(screen.getByText('收起 ▾'));
    expect(screen.getByText('展开 ▸')).toBeTruthy();
    expect(screen.queryByText('steer one')).toBeNull();
    rerender(<QueuePanel sessionId="s1" refreshSignal={2} />);
    await act(async () => {});
    expect(screen.getByText('展开 ▸')).toBeTruthy();
    expect(screen.queryByText('steer one')).toBeNull();
  });

  it('swaps two rows immutably via swapQueueRows and ignores missing/identical seqs', () => {
    const base = [{ seq: 5, prompt: 'A' }, { seq: 6, prompt: 'B' }];
    const swapped = swapQueueRows(base, 5, 6);
    expect(swapped.map((r) => r.seq)).toEqual([6, 5]);
    expect(base.map((r) => r.seq)).toEqual([5, 6]);
    expect(swapQueueRows(base, 5, 5)).toBe(base);
    expect(swapQueueRows(base, 5, 999)).toBe(base);
  });

  it('surfaces actual error and resyncs from GET /inputs when delete fails (never silently drops)', async () => {
    apiDelMock.mockRejectedValueOnce(new Error('HTTP 500: store locked'));
    const onNotice = vi.fn();
    render(<QueuePanel sessionId="s1" refreshSignal={0} onNotice={onNotice} />);
    await screen.findByText('steer one');
    const getsBefore = apiGetMock.mock.calls.length;

    fireEvent.click(screen.getAllByLabelText('移除')[0]);
    await waitFor(() => expect(onNotice).toHaveBeenCalledWith({
      type: 'error', text: '删除待处理输入失败: HTTP 500: store locked',
    }));
    expect(await screen.findByText('删除待处理输入失败: HTTP 500: store locked')).toBeTruthy();
    await waitFor(() => expect(apiGetMock.mock.calls.length).toBeGreaterThan(getsBefore));
    expect(screen.getByText('steer one')).toBeTruthy();
  });

  it('surfaces actual error and resyncs server order when reorder fails', async () => {
    apiPostMock.mockRejectedValueOnce(new Error('HTTP 409: already promoted'));
    const onNotice = vi.fn();
    render(<QueuePanel sessionId="s1" refreshSignal={0} onNotice={onNotice} />);
    await screen.findByText('queue A');
    const getsBefore = apiGetMock.mock.calls.length;

    fireEvent.click(screen.getAllByLabelText('下移')[0]);
    await waitFor(() => expect(onNotice).toHaveBeenCalledWith({
      type: 'error', text: '调整队列顺序失败: HTTP 409: already promoted',
    }));
    await waitFor(() => expect(apiGetMock.mock.calls.length).toBeGreaterThan(getsBefore));
    const labels = [...document.querySelectorAll('.oc-queue-row[data-delivery="queue"] .oc-queue-row-text')]
      .map((el) => el.textContent);
    expect(labels).toEqual(['queue A', 'queue B']);
  });

  it('deduplicates concurrent clicks while delete or reorder is in flight', async () => {
    let finishDel;
    apiDelMock.mockImplementationOnce(() => new Promise((resolve) => { finishDel = resolve; }));
    render(<QueuePanel sessionId="s1" refreshSignal={0} />);
    await screen.findByText('steer one');

    const delBtn = screen.getAllByLabelText('移除')[0];
    fireEvent.click(delBtn);
    fireEvent.click(delBtn);
    expect(apiDelMock).toHaveBeenCalledTimes(1);
    expect(delBtn.disabled || delBtn.className.includes('ant-btn-loading')).toBe(true);

    await act(async () => { finishDel({ ok: true }); });
    await waitFor(() => expect(delBtn.disabled).toBe(false));
  });

  it('recalls prompt into composer via 编辑 only after DELETE succeeds and leaves composer untouched on error', async () => {
    const onEditRow = vi.fn();
    const onNotice = vi.fn();
    render(<QueuePanel sessionId="s1" refreshSignal={0} onEditRow={onEditRow} onNotice={onNotice} />);
    await screen.findByText('steer one');

    fireEvent.click(screen.getAllByLabelText('编辑')[0]);
    await waitFor(() => expect(apiDelMock).toHaveBeenCalledWith('/api/sessions/s1/inputs/1'));
    expect(onEditRow).toHaveBeenCalledWith('steer one');

    apiDelMock.mockRejectedValueOnce(new Error('HTTP 404: input 2 not pending'));
    fireEvent.click(screen.getAllByLabelText('编辑')[1]);
    await waitFor(() => expect(onNotice).toHaveBeenCalledWith({
      type: 'error', text: '回填编辑失败: HTTP 404: input 2 not pending',
    }));
    expect(onEditRow).toHaveBeenCalledTimes(1);
  });

  it('isolates row and steer clicks via stopPropagation and attaches coarse-pointer action classes', async () => {
    const outerClick = vi.fn();
    const onEditRow = vi.fn();
    render(
      <div onClick={outerClick}>
        <QueuePanel sessionId="s1" refreshSignal={0} onEditRow={onEditRow} />
      </div>,
    );
    await screen.findByText('queue A');

    const steerBtn = screen.getByLabelText('立即吸收');
    const downBtn = screen.getAllByLabelText('下移')[0];
    const editBtn = screen.getAllByLabelText('编辑')[0];
    const delBtn = screen.getAllByLabelText('移除')[0];
    expect(steerBtn.className).toContain('oc-queue-steer-btn');
    expect(downBtn.className).toContain('oc-queue-action-btn');
    expect(editBtn.className).toContain('oc-queue-action-btn');
    expect(delBtn.className).toContain('oc-queue-action-btn');

    fireEvent.click(steerBtn);
    fireEvent.click(downBtn);
    fireEvent.click(editBtn);
    fireEvent.click(delBtn);
    await act(async () => {});
    expect(outerClick).not.toHaveBeenCalled();
    expect(screen.getByText('收起 ▾')).toBeTruthy();
  });

  it('renders hard-cancel latch banner when interruptLatched with pending rows and notifies onSteerSubmitted', async () => {
    apiPostMock.mockResolvedValueOnce({ ok: true, action: 'started' });
    const onSteerSubmitted = vi.fn();
    const { rerender } = render(
      <QueuePanel sessionId="s1" refreshSignal={0} interruptLatched onSteerSubmitted={onSteerSubmitted} />,
    );
    const banner = await screen.findByRole('status', { name: '硬取消锁存提示' });
    expect(banner.textContent).toContain('已硬取消，已暂停自动续跑');
    expect(banner.textContent).toContain('点击「立即吸收」或发送新消息即可恢复运行');

    // Inline 立即吸收 button inside the banner triggers POST /steer and clears latch via callback.
    const inlineBtn = within(banner).getByRole('button', { name: '立即吸收' });
    fireEvent.click(inlineBtn);
    await waitFor(() => expect(apiPostMock).toHaveBeenCalledWith('/api/sessions/s1/steer'));
    expect(onSteerSubmitted).toHaveBeenCalledWith('started');

    // Without pending rows, no latch banner renders.
    apiGetMock.mockResolvedValue({});
    rerender(<QueuePanel sessionId="s1" refreshSignal={1} interruptLatched onSteerSubmitted={onSteerSubmitted} />);
    await screen.findByText('暂无待处理输入');
    expect(screen.queryByRole('status', { name: '硬取消锁存提示' })).toBeNull();
  });
});
