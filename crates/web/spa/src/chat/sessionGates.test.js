// sessionGates.test.js — pure-gate contract, aligned with the TUI suites the
// behavior is ported from (control_cmd_tests.rs, key_handler_running_mode_tests,
// clear_confirm.rs tests, worker.rs gate_switch tests). DOM wiring lives in
// sessionGates.clear.dom.test.jsx / sessionGates.switch.dom.test.jsx.
import { describe, expect, it } from 'vitest';
import {
  CLEAR_CONFIRM_WINDOW_MS,
  CLEAR_CONTEXT_CMD,
  CLEAR_MODE_FLASH,
  COMPACT_BUSY_FLASH,
  MODE_BUSY_FLASH,
  clearBannerText,
  clearGate,
  clearRefusalText,
  commandText,
  compactGate,
  enterDecision,
  headRest,
  isBareModeSwitch,
  isClearContext,
  isExpired,
  liveSubagentCount,
  mergeTyped,
  remainingSecs,
  splitControlPrefix,
  switchGate,
} from './sessionGates.js';

describe('splitControlPrefix (control_cmd.rs parity)', () => {
  it('parses the primary heads bare and compound', () => {
    expect(splitControlPrefix('/act')).toEqual({ cmd: 'switch', name: 'act', rest: null });
    expect(splitControlPrefix('/plan')).toEqual({ cmd: 'switch', name: 'plan', rest: null });
    expect(splitControlPrefix('/plan review skill'))
      .toEqual({ cmd: 'switch', name: 'plan', rest: 'review skill' });
    expect(splitControlPrefix('/act_clear_context'))
      .toEqual({ cmd: 'clear', rest: null });
    expect(splitControlPrefix('/clear_context keep the tail'))
      .toEqual({ cmd: 'clear', rest: 'keep the tail' });
  });

  it('parses /agent <name> with the name part of the command', () => {
    expect(splitControlPrefix('/agent writer'))
      .toEqual({ cmd: 'switch', name: 'writer', rest: null });
    expect(splitControlPrefix('/agent plan review'))
      .toEqual({ cmd: 'switch', name: 'plan', rest: 'review' });
    expect(splitControlPrefix('/agent')).toEqual({ cmd: 'agentlist', name: null, rest: null });
  });

  it('rejects non-commands and token extensions', () => {
    expect(splitControlPrefix('修复这个 bug')).toBeNull();
    expect(splitControlPrefix('/action plan')).toBeNull();
    expect(splitControlPrefix('')).toBeNull();
    expect(splitControlPrefix(undefined)).toBeNull();
  });
});

describe('head_rest (clear_confirm.rs parity)', () => {
  it('splits compound and bare clear commands, both spellings', () => {
    expect(headRest('/act_clear_context')).toEqual({ rest: null });
    expect(headRest('  /act_clear_context write the plan ')).toEqual({ rest: 'write the plan' });
    expect(headRest('/clear_context')).toEqual({ rest: null });
    expect(headRest('/clear_context tail')).toEqual({ rest: 'tail' });
    expect(headRest('/act_clear_contextx tail')).toBeNull();
    expect(headRest('修复这个 bug')).toBeNull();
    expect(headRest('')).toBeNull();
  });

  it('isClearContext covers compound tails', () => {
    expect(isClearContext('/act_clear_context tail')).toBe(true);
    expect(isClearContext('/clear_context')).toBe(true);
    expect(isClearContext('/act')).toBe(false);
    expect(isClearContext('hello')).toBe(false);
  });
});

describe('merge_typed (clear_confirm.rs parity)', () => {
  it('blank input leaves the armed rest untouched', () => {
    expect(mergeTyped('armed rest', '   ')).toBe('armed rest');
    expect(mergeTyped(null, '')).toBeNull();
  });

  it('plain text appends; no armed rest becomes the rest', () => {
    expect(mergeTyped('armed rest', 'and lint')).toBe('armed rest and lint');
    expect(mergeTyped(null, 'run the checks')).toBe('run the checks');
  });

  it('a re-typed clear command supersedes — its tail wins', () => {
    expect(mergeTyped('stale', '/act_clear_context fresh tail')).toBe('fresh tail');
    expect(mergeTyped('stale', '/clear_context')).toBeNull();
    expect(mergeTyped('stale', '/act_clear_context')).toBeNull();
  });
});

describe('countdown helpers', () => {
  it('remaining_secs ceils and clamps; expired fires at the window edge', () => {
    expect(remainingSecs(0, 0, CLEAR_CONFIRM_WINDOW_MS)).toBe(5);
    expect(remainingSecs(0, 1000, CLEAR_CONFIRM_WINDOW_MS)).toBe(4);
    expect(remainingSecs(0, 4200, CLEAR_CONFIRM_WINDOW_MS)).toBe(1);
    expect(remainingSecs(0, 99999, CLEAR_CONFIRM_WINDOW_MS)).toBe(0);
    expect(isExpired(0, 4999, CLEAR_CONFIRM_WINDOW_MS)).toBe(false);
    expect(isExpired(0, 5000, CLEAR_CONFIRM_WINDOW_MS)).toBe(true);
  });

  it('command_text and the banner are the render contract', () => {
    expect(commandText(null)).toBe('/act_clear_context');
    expect(commandText('review')).toBe('/act_clear_context review');
    expect(CLEAR_CONTEXT_CMD).toBe('/act_clear_context');
    expect(clearBannerText(5)).toBe('[clear] 5s 之后仅保留计划并执行…');
  });
});

describe('clear_gate (clear_confirm.rs parity)', () => {
  it('running takes precedence over the mode', () => {
    expect(clearGate({ busy: true, agent: 'plan' })).toBe('refuse-running');
    expect(clearGate({ busy: true, agent: 'act' })).toBe('refuse-running');
    expect(clearGate({ busy: false, agent: 'act' })).toBe('refuse-mode');
    expect(clearGate({ busy: false, agent: 'plan' })).toBe('arm');
  });

  it('refusal text maps running to the shared busy flash', () => {
    expect(clearRefusalText('refuse-running')).toBe(MODE_BUSY_FLASH);
    expect(clearRefusalText('refuse-mode')).toBe(CLEAR_MODE_FLASH);
    expect(clearRefusalText('arm')).toBe(CLEAR_MODE_FLASH);
  });
});

describe('is_bare_mode_switch (key_handler.rs parity)', () => {
  it('covers /act //plan and /agent <name> without a tail', () => {
    expect(isBareModeSwitch('/act')).toBe(true);
    expect(isBareModeSwitch('  /plan  ')).toBe(true);
    expect(isBareModeSwitch('/agent writer')).toBe(true);
  });

  it('excludes compound forms and non-switch commands', () => {
    expect(isBareModeSwitch('/plan review this')).toBe(false);
    expect(isBareModeSwitch('/agent writer review')).toBe(false);
    expect(isBareModeSwitch('/agent')).toBe(false);
    expect(isBareModeSwitch('/act_clear_context')).toBe(false);
    expect(isBareModeSwitch('plain text')).toBe(false);
  });
});

describe('switch_gate + compact_gate (worker.rs parity)', () => {
  it('refuses the direct switch while busy or a subagent is live', () => {
    expect(switchGate({ busy: true, liveSubagents: 0 })).toBe('skip');
    expect(switchGate({ busy: false, liveSubagents: 2 })).toBe('skip');
    expect(switchGate({ busy: true, liveSubagents: 1 })).toBe('skip');
    expect(switchGate({ busy: false, liveSubagents: 0 })).toBe('run');
  });

  it('counts only running subagent turns', () => {
    expect(liveSubagentCount([])).toBe(0);
    expect(liveSubagentCount([
      { kind: 'subagent', status: 'running' },
      { kind: 'subagent', status: 'done' },
      { kind: 'subagent', status: 'cancelled' },
      { kind: 'text' },
      null,
    ])).toBe(1);
    expect(liveSubagentCount(undefined)).toBe(0);
  });

  it('/compact is refused while busy', () => {
    expect(compactGate(true)).toBe('skip');
    expect(compactGate(false)).toBe('run');
    expect(COMPACT_BUSY_FLASH).toContain('busy');
  });
});

describe('enterDecision (key_handler.rs running path + clear arm gate)', () => {
  it('blocks a bare mode switch while busy and keeps the decision pure', () => {
    expect(enterDecision({ text: '/plan', busy: true, agent: 'act' })).toBe('block');
    expect(enterDecision({ text: '/agent writer', busy: true, agent: 'act' })).toBe('block');
    expect(enterDecision({ text: '/plan', busy: false, agent: 'act' })).toBe('submit');
  });

  it('steers compound text and plain prompts while busy', () => {
    expect(enterDecision({ text: '/plan review', busy: true, agent: 'act' })).toBe('steer');
    expect(enterDecision({ text: '普通任务', busy: true, agent: 'plan' })).toBe('steer');
  });

  it('arms clear-context only for an idle plan session', () => {
    expect(enterDecision({ text: '/act_clear_context', busy: false, agent: 'plan' })).toBe('clear-arm');
    expect(enterDecision({ text: '/act_clear_context 复述计划', busy: false, agent: 'plan' })).toBe('clear-arm');
    expect(enterDecision({ text: '/act_clear_context', busy: false, agent: 'act' })).toBe('clear-refuse');
  });

  it('busy clear-context text steers verbatim (never refused, never armed)', () => {
    expect(enterDecision({ text: '/act_clear_context', busy: true, agent: 'act' })).toBe('steer');
    expect(enterDecision({ text: '/clear_context 保留计划执行', busy: true, agent: 'plan' })).toBe('steer');
  });

  it('submits idle prompts', () => {
    expect(enterDecision({ text: '开工', busy: false, agent: 'act' })).toBe('submit');
  });
});
