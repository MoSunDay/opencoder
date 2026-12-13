// @vitest-environment jsdom
import '../test/setup-dom.js';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatPanel } from '../chat.jsx';
import { PendingModelNotice, SessionStatusBar } from './sessionStatusBar.jsx';
import { NARROW_SCREEN_QUERY } from '../ui/useMediaQuery.js';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
import { openStream } from '../sse.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn() }));

function mockNarrow(isNarrow) {
  return vi.spyOn(window, 'matchMedia').mockImplementation((query) => ({
    media: String(query),
    matches: query === NARROW_SCREEN_QUERY && isNarrow,
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
}

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  setState({ nodes: [] });
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('SessionStatusBar presentational states', () => {
  it('renders desktop idle state, context threshold coloring, and clickable /compact hint above 80%', () => {
    mockNarrow(false);
    const onCompact = vi.fn();
    const { rerender } = render(
      <SessionStatusBar
        modeKind="operator"
        agent="act"
        model="openai/gpt-5"
        usage={null}
        contextLimit={1_000_000}
        compactionThreshold={120_000}
        busy={false}
        elapsedMs={0}
        hasSession
        onSuggestCompact={onCompact}
      />,
    );
    const bar = screen.getByRole('status', { name: '会话状态栏' });
    expect(bar.textContent).toContain('act');
    expect(bar.textContent).toContain('gpt-5');
    expect(bar.textContent).toContain('0%');
    expect(bar.textContent).toContain('ctx (—/1m)');
    expect(bar.querySelector('.oc-tui-meter--ok')).toBeTruthy();
    expect(bar.textContent).toContain('空闲');
    expect(screen.queryByRole('button', { name: '建议 /compact' })).toBeNull();

    rerender(
      <SessionStatusBar
        modeKind="operator"
        agent="plan"
        model="openai/gpt-5"
        usage={{ input: 95_000, output: 5_000, total: 100_000 }}
        contextLimit={1_000_000}
        compactionThreshold={120_000}
        busy={false}
        elapsedMs={12_000}
        hasSession
        onSuggestCompact={onCompact}
      />,
    );
    expect(bar.textContent).toContain('[plan]');
    expect(bar.textContent).toContain('thr');
    expect(bar.textContent).toContain('▰▰▰▰▰▰▰▰▱▱');
    expect(bar.textContent).toContain('83%');
    expect(bar.textContent).toContain('ctx (100k/1m)');
    expect(bar.textContent).toContain('耗时 12s');
    const compactBtn = screen.getByRole('button', { name: '建议 /compact' });
    fireEvent.click(compactBtn);
    expect(onCompact).toHaveBeenCalledOnce();

    rerender(
      <SessionStatusBar
        modeKind="operator"
        agent="act"
        model="openai/gpt-5"
        usage={{ input: 10_000, output: 5_000, total: 15_000, contextWindow: 200_000 }}
        busy
        connecting={false}
        elapsedMs={12_000}
        hasSession
      />,
    );
    expect(bar.textContent).toContain('12s');
    expect(bar.textContent).not.toContain('streaming');
  });

  it('collapses secondary details into a compact single-line bar on narrow screens', () => {
    mockNarrow(true);
    render(
      <SessionStatusBar
        modeKind="operator"
        agent="act"
        model="provider/very-long-model-name"
        usage={{ input: 100_000, output: 30_000, total: 130_000, contextWindow: 200_000 }}
        busy={false}
        elapsedMs={0}
      />,
    );
    const bar = screen.getByRole('status', { name: '会话状态栏' });
    expect(bar.className).toContain('oc-chat-status-bar--narrow');
    expect(bar.textContent).toContain('very-long-model-name');
    expect(bar.textContent).toContain('thr 65%');
    expect(bar.textContent).not.toContain('130k/200k');
    expect(bar.textContent).not.toContain('空闲');
  });

  it('renders PendingModelNotice only when queued picks exist', () => {
    const { rerender } = render(<PendingModelNotice picks={[]} />);
    expect(screen.queryByRole('status', { name: '排队模型切换提示' })).toBeNull();
    rerender(<PendingModelNotice picks={[{ model: 'anthropic/claude-4' }]} />);
    expect(screen.getByRole('status', { name: '排队模型切换提示' }).textContent)
      .toContain('模型将在下一轮请求生效：claude-4');
  });
});

describe('ChatPanel status bar live timer & queued model pick lifecycle', () => {
  const nodes = [{ id: 'n1', name: 'n1', online: true, kinds: ['operator', 'agent'], snapshot: { ready: true } }];

  it('ticks elapsed duration while running, displays transient queued model notice, and clears it on model_override_applied without polluting transcript', async () => {
    let streamOpts;
    openStream.mockImplementation((opts) => {
      streamOpts = opts;
      return { abort: vi.fn() };
    });
    apiGet.mockImplementation(async (path) => {
      if (path === '/api/nodes') return { nodes };
      if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs: [{ session_id: 's1', title: '运行中对话' }] };
      if (path === '/api/models?node_id=n1') return { models: ['openai/gpt-4o', 'openai/gpt-5'], default: 'openai/gpt-4o' };
      if (path === '/api/sessions/s1') {
        return {
          draining: true,
          meta: { agent: 'act', model: 'openai/gpt-4o' },
          messages: [{ role: 'user', blocks: [{ kind: 'text', text: '处理任务' }] }],
        };
      }
      if (path === '/api/sessions/s1/seq') return { seq: 5 };
      if (path === '/api/sessions/s1/inputs') return { inputs: [] };
      if (path === '/api/sessions/s1/subagents') return { tasks: [] };
      if (path === '/api/sessions/s1/questions') return { questions: [] };
      return {};
    });
    apiPost.mockImplementation(async (path, body) => {
      if (path === '/api/sessions/s1/model') return { ok: true, model: body.value, queued: true };
      return { ok: true };
    });

    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    vi.setSystemTime(new Date('2026-12-12T12:00:00Z'));

    const { container } = render(<ChatPanel />);
    fireEvent.click(await screen.findByText('运行中对话'));
    await waitFor(() => expect(openStream).toHaveBeenCalledOnce());

    const bar = screen.getByRole('status', { name: '会话状态栏' });
    expect(bar.textContent).toContain('gpt-4o');
    expect(bar.textContent).toContain('0s');

    // Live timer advances second by second while draining.
    await act(async () => {
      vi.advanceTimersByTime(3000);
    });
    expect(bar.textContent).toContain('3s');

    // Queue a model switch mid-run via ModelModal.
    fireEvent.click(screen.getByRole('button', { name: 'gpt-4o' }));
    const radio = await screen.findByLabelText('openai/gpt-5');
    fireEvent.click(radio);
    fireEvent.click(screen.getByRole('button', { name: /确\s*定/ }));

    const pendingBanner = await screen.findByRole('status', { name: '排队模型切换提示' });
    expect(pendingBanner.textContent).toContain('模型将在下一轮请求生效：gpt-5');
    // Transcript still contains only the real message, never the transient hint.
    expect(container.querySelector('.oc-chat-transcript').textContent).not.toContain('下一轮请求生效');

    // Receive live llm_usage + model_override_applied receipt.
    await act(async () => {
      streamOpts.onFrame({
        event: 'llm_usage',
        data: { input_tokens: 90_000, output_tokens: 10_000, total_tokens: 100_000, context_window: 200_000 },
      });
      streamOpts.onFrame({
        event: 'model_override_applied',
        data: { mode: 'act', model: 'openai/gpt-5', error: null },
      });
    });

    await waitFor(() => expect(screen.queryByRole('status', { name: '排队模型切换提示' })).toBeNull());
    expect(bar.textContent).toContain('gpt-5');
    expect(bar.textContent).toContain('▰▰▰▰▰▱▱▱▱▱');
    expect(bar.textContent).toContain('50%');
    expect(bar.textContent).toContain('ctx (100k/200k)');
    expect(container.querySelector('.oc-chat-transcript').textContent).not.toContain('下一轮请求生效');
  });
});
