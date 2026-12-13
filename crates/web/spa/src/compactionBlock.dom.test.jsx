// @vitest-environment jsdom — 📝 Compaction block (TUI compaction_block.rs
// parity) in the transcript: a snapshot summary renders as ONE borderless
// ghost Collapse, CLOSED by default with the `📝 Compaction (N lines)`
// header; opening shows `📝 Compaction` + the body; a still-streaming block
// (compaction_delta) opens EXPANDED and keeps the user's disclosure through
// the finalize rerender; Ctrl/Cmd+L resets it like every level. The last
// describe drives the REAL ChatPanel (chat/testSupport.js fetch router +
// controlled SSE stream, like chat.dom.test.jsx) through the compacting
// transcript_reset rebuild and the twin dedup.
import { afterEach, describe, expect, it } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

import './test/setup-dom.js';
import './chat/testSupport.js';
import { ChatPanel } from './chat.jsx';
import { COMPACTION_SUMMARY_PREFIX } from './reduce.js';
import { setCredentials } from './store.js';
import { TranscriptView } from './transcript.jsx';

import { chatTestState } from './chat/testSupport.js';

const SUMMARY = '- first prompt answered\n- second prompt pending\n- notes kept';
const block = (text, streaming) => ({ kind: 'compaction', text, ...(streaming === undefined ? {} : { streaming }) });

const mount = (turns) => render(
  <TranscriptView turns={turns} usage={null} status="streaming" error={null} emptyText="无" />,
);
const rerender = (mounted, turns) => mounted.rerender(
  <TranscriptView turns={turns} usage={null} status="streaming" error={null} emptyText="无" />,
);
const bodyOf = (mounted) => mounted.container.querySelector('[data-compaction-body]');
const headerOf = (mounted) => mounted.container.querySelector('[data-compaction-block] .ant-collapse-header');

afterEach(() => {
  cleanup();
});

describe('snapshot summary block (collapsed by default)', () => {
  it('renders `📝 Compaction (N lines)` with NO body mounted until opened', () => {
    const mounted = mount([block(SUMMARY)]);
    expect(screen.getByText('📝 Compaction (3 lines)')).toBeTruthy();
    expect(bodyOf(mounted)).toBeNull();
    expect(screen.queryByText(/first prompt answered/)).toBeNull();
    // Borderless start bubble of its own — never inside an assistant Turn.
    expect(mounted.container.querySelectorAll('.ant-bubble')).toHaveLength(1);
    expect(mounted.container.querySelector('.ant-bubble-start')).toBeTruthy();
    expect(mounted.container.querySelector('[data-compaction-block]').closest('.ant-bubble')).toBeTruthy();
  });

  it('click expands to `📝 Compaction` + the mono body; clicking again collapses with the count back', () => {
    const mounted = mount([block(SUMMARY)]);
    fireEvent.click(screen.getByText('📝 Compaction (3 lines)'));
    expect(screen.getByText('📝 Compaction')).toBeTruthy();
    expect(screen.queryByText(/lines\)/)).toBeNull();
    const body = bodyOf(mounted);
    expect(body).toBeTruthy();
    expect(body.textContent).toBe(SUMMARY);
    expect(body.style.whiteSpace).toBe('pre-wrap');
    expect(headerOf(mounted).getAttribute('aria-expanded')).toBe('true');
    fireEvent.click(screen.getByText('📝 Compaction'));
    expect(screen.getByText('📝 Compaction (3 lines)')).toBeTruthy();
    expect(headerOf(mounted).getAttribute('aria-expanded')).toBe('false');
    expect(bodyOf(mounted)).toBe(body); // antd keeps the panel mounted
    expect(body.closest('.ant-collapse-item').classList.contains('ant-collapse-item-active')).toBe(false);
  });

  it('sits at its persisted position: folded head above the continued run', () => {
    const mounted = mount([
      block(SUMMARY),
      { kind: 'text', role: 'user', text: 'tail prompt' },
      { kind: 'text', role: 'assistant', text: 'tail answer' },
    ]);
    const bubbles = mounted.container.querySelectorAll('.ant-bubble');
    expect(bubbles).toHaveLength(3);
    expect(bubbles[0].textContent).toContain('📝 Compaction (3 lines)');
    expect(bubbles[0].textContent).not.toContain('first prompt answered');
    expect(bubbles[1].textContent).toContain('tail prompt');
    expect(bubbles[2].textContent).toContain('tail answer');
  });

  it('Ctrl/Cmd+L (collapse all) resets an opened block to the collapsed header', () => {
    const mounted = mount([block(SUMMARY)]);
    fireEvent.click(screen.getByText('📝 Compaction (3 lines)'));
    expect(screen.getByText('📝 Compaction')).toBeTruthy();
    fireEvent.keyDown(window, { key: 'l', ctrlKey: true });
    expect(screen.getByText('📝 Compaction (3 lines)')).toBeTruthy();
    expect(bodyOf(mounted)).toBeNull(); // the bubble remounted (epoch key)
  });
});

describe('streaming block (compaction_delta → compaction)', () => {
  it('opens EXPANDED while streaming and the finalize rerender keeps it open with the complete text', () => {
    const mounted = mount([block('# Summary\n- par', true)]);
    expect(screen.getByText('📝 Compaction')).toBeTruthy();
    expect(bodyOf(mounted).textContent).toBe('# Summary\n- par');
    rerender(mounted, [block(SUMMARY, false)]);
    expect(screen.getByText('📝 Compaction')).toBeTruthy();
    expect(bodyOf(mounted).textContent).toBe(SUMMARY);
    expect(headerOf(mounted).getAttribute('aria-expanded')).toBe('true');
  });

  it('a user collapse during streaming survives the finalize (disclosure is the user\'s)', () => {
    const mounted = mount([block('# Summary\n- par', true)]);
    fireEvent.click(screen.getByText('📝 Compaction'));
    expect(screen.getByText('📝 Compaction (2 lines)')).toBeTruthy();
    rerender(mounted, [block(SUMMARY, false)]);
    expect(screen.getByText('📝 Compaction (3 lines)')).toBeTruthy();
    expect(headerOf(mounted).getAttribute('aria-expanded')).toBe('false');
  });
});

describe('ChatPanel — compacting transcript_reset rebuild', () => {
  const pickNode = async () => {
    fireEvent.mouseDown(screen.getByLabelText('选择 Operator').closest('.ant-select'));
    const el = await waitFor(() => {
      const hit = document.querySelector('.oc-op-option[data-node-name="Worker"]');
      if (!hit) throw new Error('wait Worker');
      return hit.closest('.ant-select-item-option');
    });
    fireEvent.click(el);
  };
  const mountChat = async () => {
    setCredentials('smoke-token', '');
    const { container } = render(<ChatPanel />);
    await pickNode();
    const textarea = await waitFor(() => {
      const el = container.querySelector('textarea.ant-sender-input');
      expect(el).toBeTruthy();
      expect(el.disabled).toBe(false);
      return el;
    });
    return { container, textarea };
  };
  const submit = async (container, textarea, value) => {
    await act(async () => {
      fireEvent.change(textarea, { target: { value } });
    });
    await act(async () => {
      fireEvent.keyDown(container.querySelector('textarea.ant-sender-input'), { key: 'Enter', keyCode: 13 });
    });
  };
  const send = async (wire) => {
    await waitFor(() => expect(chatTestState.liveEventCtl).toBeTruthy());
    await act(async () => {
      chatTestState.liveEventCtl.enqueue(new TextEncoder().encode(wire));
    });
  };
  const summaryMessage = { role: 'user', synthetic: true, blocks: [{ kind: 'text', text: `${COMPACTION_SUMMARY_PREFIX}\n${SUMMARY}` }] };

  it('the summary heads the rebuilt transcript as a collapsed block and the remembered echo is NOT re-pushed; a replaying `compaction` frame stacks no twin', async () => {
    chatTestState.sessionSnapshots.s1 = {
      messages: [
        { role: 'user', blocks: [{ kind: 'text', text: 'old prompt' }] },
        { role: 'assistant', blocks: [{ kind: 'text', text: 'old answer' }] },
        summaryMessage,
        { role: 'assistant', blocks: [{ kind: 'text', text: 'continuing the work' }] },
      ],
    };
    const { container, textarea } = await mountChat();
    // A plain prompt drives the admitted turn. The clear-context TEXT no
    // longer submits directly on the real ChatPanel: it is a gated
    // submission (TUI clear_confirm.rs parity — idle act → refused, idle
    // plan → armed confirm, busy → verbatim steer; sessionGates.clear.dom
    // .test.jsx pins that wiring), and which prompt made the server compact
    // is invisible to the SPA — the transcript_reset + store snapshot alone
    // decide the rebuild below. The optimistic echo is the verbatim prompt.
    await submit(container, textarea, '收尾总结');
    await waitFor(() => {
      const echo = container.querySelector('.ant-bubble-end');
      expect(echo).toBeTruthy();
      expect(echo.textContent).toContain('收尾总结');
    });
    await send('event: transcript_reset\ndata: {}\n\n');
    await waitFor(() => {
      expect(chatTestState.hits.some((h) => h.url === '/api/sessions/s1')).toBe(true);
    });
    await waitFor(() => {
      expect(screen.getByText('📝 Compaction (3 lines)')).toBeTruthy();
    });
    // [Compaction, continued run] — the summarized head is gone, and the
    // compacting rebuild drops the in-flight echo (no user bubble at all).
    expect(container.querySelectorAll('.ant-bubble')).toHaveLength(2);
    expect(container.querySelectorAll('.ant-bubble-end')).toHaveLength(0);
    expect(screen.queryByText('old prompt')).toBeNull();
    expect(screen.queryByText('old answer')).toBeNull();
    // The echo is asserted on the TRANSCRIPT bubbles, not the whole screen:
    // the sidebar conversation label legitimately carries the first prompt
    // as the session title (chat.jsx setDialogs) — that is not a re-push.
    expect([...container.querySelectorAll('.ant-bubble')].some((b) => b.textContent.includes('收尾总结'))).toBe(false);
    expect(screen.getByText('continuing the work')).toBeTruthy();
    await send('event: compaction\ndata: ' + JSON.stringify({ summary: SUMMARY }) + '\n\n');
    await send('event: done\ndata: {}\n\n');
    await waitFor(() => {
      expect(container.querySelector('.ant-sender-actions-btn-loading-button')).toBeFalsy();
    });
    expect(screen.getAllByText('📝 Compaction (3 lines)')).toHaveLength(1);
    expect(container.querySelectorAll('.ant-bubble')).toHaveLength(2);
  });

  it('live compaction_delta frames open ONE expanded block that the `compaction` frame finalizes in place', async () => {
    const { container, textarea } = await mountChat();
    await submit(container, textarea, '帮我整理一下上下文');
    await waitFor(() => {
      expect(container.querySelector('.ant-sender-actions-btn-loading-button')).toBeTruthy();
    });
    await send('event: compaction_delta\ndata: ' + JSON.stringify({ text: '# Summary\n' }) + '\n\n');
    await waitFor(() => {
      expect(screen.getByText('📝 Compaction')).toBeTruthy();
    });
    await send('event: compaction_delta\ndata: ' + JSON.stringify({ text: '- par' }) + '\n\n');
    await waitFor(() => {
      expect(container.querySelector('[data-compaction-body]').textContent).toBe('# Summary\n- par');
    });
    expect(container.querySelectorAll('[data-compaction-block]')).toHaveLength(1);
    await send('event: compaction\ndata: ' + JSON.stringify({ summary: SUMMARY }) + '\n\n');
    await waitFor(() => {
      expect(container.querySelector('[data-compaction-body]').textContent).toBe(SUMMARY);
    });
    // Expanded through finalize (user state), still ONE block, no sys row.
    expect(screen.getByText('📝 Compaction')).toBeTruthy();
    expect(container.querySelectorAll('[data-compaction-block]')).toHaveLength(1);
    expect(within(container).queryByText(/🗜/)).toBeNull();
    await send('event: done\ndata: {}\n\n');
    await waitFor(() => {
      expect(container.querySelector('.ant-sender-actions-btn-loading-button')).toBeFalsy();
    });
  });
});
