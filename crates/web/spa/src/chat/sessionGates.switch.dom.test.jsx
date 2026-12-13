// @vitest-environment jsdom
// Direct-switch + queue-entry gates on the web console (TUI parity:
// worker.rs::gate_switch via sessionGates.js):
//   busy toolbar switch → refused with the shared busy flash — the
//      Segmented stays put, no /agent POST; a compound `/plan <task>` is a
//      steer submission, not a switch;
//   a live 🤖 subagent with an idle parent refuses the direct switch the
//      same way — the running block rebuilds from the snapshot task records
//      (subagentRestore fixture pattern) — and Tab still queues;
//   composer queue entry: the 排队 button and the Tab hotkey POST
//      delivery:'queue' while a drain runs, and the queue fold re-reads its
//      rows right after (refreshSignal bump).
import '../test/setup-dom.js';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatPanel } from '../chat.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
import { MODE_BUSY_FLASH } from './sessionGates.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
const { openStreamMock } = vi.hoisted(() => ({ openStreamMock: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: openStreamMock }));

const nodes = [{ id: 'n1', name: 'n1', online: true, kinds: ['agent', 'operator'], snapshot: { ready: true } }];
const dialogs = [{ session_id: 's1', title: '已有会话', first_created_at: 1, last_created_at: 2 }];
// The task call + its result rebuild a 🤖 block; the record's running status
// is what makes it LIVE for the switch gate (mapSubagentStatus).
const MESSAGES = [
  { role: 'user', blocks: [{ kind: 'text', text: 'look around' }] },
  { role: 'assistant', blocks: [{ kind: 'tool_use', id: 'task-1', name: 'task', input: { prompt: 'scan the tree' } }] },
  { role: 'tool', blocks: [{ kind: 'tool_result', tool_use_id: 'task-1', output: 'found 3 files', is_error: false }] },
  { role: 'assistant', blocks: [{ kind: 'text', text: 'all set' }] },
];
const RUNNING_TASKS = [{ id: 'task-1', kind: 'explore', status: 'running', child_session_id: 'child-9', prompt: 'scan the tree', created_at: 1700000000123 }];

const notice = vi.fn();
const promptPosts = () => apiPost.mock.calls.filter(([p]) => p.endsWith('/prompt'));
const composer = (container) => container.querySelector('textarea.ant-sender-input');
const clicked = (text) => notice.mock.calls.some(([n]) => n.text === text);
let sessionSnapshot;
let sessionTasks;

const pickNode = async () => {
  fireEvent.mouseDown(screen.getByLabelText('选择 Operator').closest('.ant-select'));
  const el = await waitFor(() => {
    const hit = document.querySelector('.oc-op-option[data-node-id="n1"]');
    if (!hit) throw new Error('wait n1');
    return hit.closest('.ant-select-item-option');
  });
  fireEvent.click(el);
};

const type = async (container, text) => {
  const input = composer(container);
  await waitFor(() => expect(input.disabled).toBe(false));
  fireEvent.change(input, { target: { value: text } });
};

const press = (container, key) => fireEvent.keyDown(composer(container), { key, keyCode: 13 });

const selectedAgent = (container) => container
  .querySelector('.ant-segmented[aria-label="agent 切换"]')
  ?.querySelector('.ant-segmented-item-selected')?.textContent;

const clickAgentSegment = (container, label) => {
  const item = [...container.querySelector('.ant-segmented[aria-label="agent 切换"]')
    .querySelectorAll('.ant-segmented-item')].find((el) => el.textContent === label);
  expect(item).toBeTruthy();
  fireEvent.click(item);
};

const openSession = async () => {
  const view = render(<ChatPanel onNotice={notice} />);
  await pickNode();
  fireEvent.click(await screen.findByText('已有会话'));
  await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/sessions/s1'));
  return view;
};

/// Latch busy: the first prompt POSTs and the frameless mocked stream keeps
/// the drain open.
const latchBusy = async (container) => {
  await type(container, '第一条');
  press(container, 'Enter');
  await waitFor(() => expect(promptPosts()).toHaveLength(1));
};

const switchHits = () => apiPost.mock.calls.filter(([p]) => p.endsWith('/agent'));

beforeEach(() => {
  vi.resetAllMocks();
  notice.mockReset();
  sessionSnapshot = { meta: { agent: 'act' }, messages: [] };
  sessionTasks = [];
  setState({ nodes: [] });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs };
    if (path === '/api/sessions/s1') return sessionSnapshot;
    if (path.endsWith('/subagents')) return { tasks: sessionTasks };
    if (path.endsWith('/seq')) return { seq: 0 };
    if (path.includes('/inputs')) return { inputs: [] };
    return {};
  });
  apiPost.mockImplementation(async (path) => (path === '/api/sessions' ? { id: 'agent-created' } : { ok: true }));
});

describe('direct-switch gate', () => {
  it('busy toolbar switch refuses — flash, Segmented stays act, no /agent POST', async () => {
    const { container } = await openSession();
    await latchBusy(container);
    clickAgentSegment(container, 'plan');
    await waitFor(() => expect(clicked(MODE_BUSY_FLASH)).toBe(true));
    expect(switchHits()).toHaveLength(0);
    expect(selectedAgent(container)).toBe('act');
  });

  it('busy compound `/plan <task>` is a steer submission, not a switch', async () => {
    const { container } = await openSession();
    await latchBusy(container);
    await type(container, '/plan review this');
    press(container, 'Enter');
    await waitFor(() => expect(promptPosts()).toHaveLength(2));
    expect(promptPosts()[1][1]).toMatchObject({ prompt: '/plan review this', delivery: 'steer' });
    expect(switchHits()).toHaveLength(0);
  });

  it('live subagent with an idle parent refuses the switch — Tab still queues', async () => {
    sessionSnapshot = { meta: { agent: 'act' }, messages: MESSAGES };
    sessionTasks = RUNNING_TASKS;
    const { container } = await openSession();
    // The 🤖 block rebuild rides the dialog read (parallel subagents fetch).
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/sessions/s1/subagents'));
    await act(async () => { clickAgentSegment(container, 'plan'); });
    await waitFor(() => expect(clicked(MODE_BUSY_FLASH)).toBe(true));
    expect(switchHits()).toHaveLength(0);
    expect(selectedAgent(container)).toBe('act');
    // queueHotkey covers live subagents too (busy is false here).
    await type(container, '跟进子任务');
    fireEvent.keyDown(composer(container), { key: 'Tab' });
    await waitFor(() => expect(promptPosts()).toHaveLength(1));
    expect(promptPosts()[0][1]).toMatchObject({ prompt: '跟进子任务', delivery: 'queue' });
  });
});

describe('composer queue entry', () => {
  it('omits 排队 button and queues via Tab hotkey while re-reading queue rows', async () => {
    const { container } = await openSession();
    await latchBusy(container);
    expect(screen.queryByLabelText('排队')).toBeNull();
    await type(container, '排队一条');
    const inputCalls = () => apiGet.mock.calls.filter(([p]) => p.includes('/inputs')).length;
    const before = inputCalls();
    fireEvent.keyDown(composer(container), { key: 'Tab' });
    await waitFor(() => expect(promptPosts()).toHaveLength(2));
    expect(promptPosts()[1][1]).toMatchObject({ prompt: '排队一条', delivery: 'queue' });
    await waitFor(() => expect(inputCalls()).toBeGreaterThan(before));
    expect(composer(container).value).toBe('');
  });

  it('Tab queues the busy draft and clears the composer for the next entry', async () => {
    const { container } = await openSession();
    await latchBusy(container);
    await type(container, 'Tab 排队');
    fireEvent.keyDown(composer(container), { key: 'Tab' });
    await waitFor(() => expect(promptPosts()).toHaveLength(2));
    expect(promptPosts()[1][1]).toMatchObject({ prompt: 'Tab 排队', delivery: 'queue' });
    expect(composer(container).value).toBe('');
  });
});
