// @vitest-environment jsdom
import '../test/setup-dom.js';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { COMPACTION_SUMMARY_PREFIX } from '../reduce/snapshot.js';
import { emptyStream, reduceFrame, resyncState, snapshotTurns } from '../reduce.js';
import { itemsFromTurns } from '../bubbleItems.js';
import { TranscriptView } from '../transcript.jsx';
import {
  compactGate,
  envSwitchGate,
  liveBgCount,
  switchGate,
} from './sessionGates.js';
import { SessionStatusBar } from './sessionStatusBar.jsx';

describe('reduce.js bg_shell_start / bg_shell_end & orphan settle', () => {
  it('folds start (with dedup), end, and reconciles orphaned running bg shells on done', () => {
    let st = emptyStream();
    st = reduceFrame(st, {
      event: 'bg_shell_start',
      data: { id: 'bg_01', command: 'cargo test', workdir: '/repo', pid: 501, started_at_ms: 1000 },
    }, 1000);
    // Duplicate start ignored
    st = reduceFrame(st, {
      event: 'bg_shell_start',
      data: { id: 'bg_01', command: 'cargo test', workdir: '/repo', pid: 501, started_at_ms: 1000 },
    }, 1000);
    st = reduceFrame(st, {
      event: 'bg_shell_start',
      data: { id: 'bg_02', command: 'sleep 30', workdir: '/repo', pid: 502, started_at_ms: 1500 },
    }, 1500);
    expect(liveBgCount(st.turns)).toBe(2);

    st = reduceFrame(st, {
      event: 'bg_shell_end',
      data: { id: 'bg_01', ok: true, cancelled: false, exit_code: 0, summary: 'all passed', completed_at_ms: 3500 },
    }, 3500);
    expect(liveBgCount(st.turns)).toBe(1);
    const doneShell = st.turns.find((t) => t.kind === 'bg_shell' && t.id === 'bg_01');
    expect(doneShell.status).toBe('completed');
    expect(doneShell.exitCode).toBe(0);
    expect(doneShell.summary).toBe('all passed');

    // Terminal done reconciles orphaned running bg_02.
    st = reduceFrame(st, { event: 'done', data: {} }, 4000);
    expect(liveBgCount(st.turns)).toBe(0);
    const orphan = st.turns.find((t) => t.kind === 'bg_shell' && t.id === 'bg_02');
    expect(orphan.status).toBe('cancelled');
    expect(orphan.cancelled).toBe(true);
  });
});

describe('sessionGates liveBgCount parity', () => {
  it('blocks mode switch, /compact, and /env while liveBg > 0 even when parent busy=false', () => {
    expect(switchGate({ busy: false, liveSubagents: 0, liveBg: 1 })).toBe('skip');
    expect(switchGate({ busy: false, liveSubagents: 0, liveBg: 0 })).toBe('run');
    expect(compactGate(false, 1)).toBe('skip');
    expect(compactGate(false, 0)).toBe('run');
    expect(envSwitchGate(false, 1)).toBe('skip');
    expect(envSwitchGate(false, 0)).toBe('run');
  });
});

describe('snapshot/resync bg_shell restore and Compaction auto-fold parity', () => {
  it('folds pre-compaction bg shells above summary by default and keeps post-compaction expanded', () => {
    const summaryMsg = {
      id: 'm-sum',
      role: 'user',
      synthetic: true,
      created_at: 2000,
      blocks: [{ type: 'text', text: `${COMPACTION_SUMMARY_PREFIX}\nPrior context summary` }],
    };
    const bgShells = [
      {
        id: 'bg_pre',
        bg_id: 'bg_pre',
        command: 'echo old-build',
        status: 'completed',
        exit_code: 0,
        started_at: 1000,
        completed_at: 1500,
        summary: 'old ok',
      },
      {
        id: 'bg_post',
        bg_id: 'bg_post',
        command: 'npm run dev',
        status: 'running',
        exit_code: null,
        started_at: 3000,
        completed_at: null,
        summary: null,
      },
    ];
    const snap = snapshotTurns([summaryMsg], {}, [], bgShells);
    const resynced = resyncState({
      messages: [summaryMsg],
      meta: {},
      draining: true,
      headSeq: 10,
      subagents: [],
      bgShells,
    });
    expect(liveBgCount(resynced.turns)).toBe(1);

    const items = itemsFromTurns(snap.turns);
    expect(items.some((it) => it.role === 'bgShellFold')).toBe(true);
    expect(items.some((it) => it.role === 'bgShell' && it.content.id === 'bg_post')).toBe(true);

    const onOpenBg = vi.fn();
    render(
      <TranscriptView
        turns={snap.turns}
        usage={null}
        status="streaming"
        error={null}
        sessionId="s1"
        onOpenBg={onOpenBg}
      />,
    );
    // Post-compaction shell is visible & expanded immediately; pre-compaction is folded under header.
    expect(screen.getByText(/npm run dev/)).toBeTruthy();
    expect(screen.queryByText(/echo old-build/)).toBeNull();
    expect(screen.getByText('bg shells (1)')).toBeTruthy();

    // Clicking the collapsed header expands the pre-compaction shell.
    fireEvent.click(screen.getByText('bg shells (1)'));
    expect(screen.getByText(/echo old-build/)).toBeTruthy();

    // Clicking "查看 /bg" triggers onOpenBg.
    fireEvent.click(screen.getAllByRole('button', { name: '查看 /bg' })[0]);
    expect(onOpenBg).toHaveBeenCalled();
  });
});

describe('SessionStatusBar bg shell badge & running parity', () => {
  it('renders clickable running bg capsule, shows bg spinner, and disables compact button', () => {
    const onOpenBg = vi.fn();
    const onSuggestCompact = vi.fn();
    render(
      <SessionStatusBar
        agent="act"
        model="mock/model"
        usage={{ total: 190_000, contextWindow: 200_000 }}
        contextLimit={200_000}
        compactionThreshold={160_000}
        busy={false}
        hasSession
        canEdit
        bgRunning={2}
        bgTotal={3}
        onOpenBg={onOpenBg}
        onSuggestCompact={onSuggestCompact}
      />,
    );

    const bgBtn = screen.getByRole('button', { name: '后台 2' });
    expect(bgBtn.className).toContain('oc-status-bg-btn--running');
    expect(screen.getByText('bg: 2')).toBeTruthy();
    // While bgRunning > 0, compact button must NOT be clickable (renders non-interactive Tag instead).
    expect(screen.queryByRole('button', { name: '建议 /compact' })).toBeNull();

    fireEvent.click(bgBtn);
    expect(onOpenBg).toHaveBeenCalledTimes(1);
  });
});
