// @vitest-environment jsdom
// DAG panel DOM smoke: 定义 tab (defs table → dispatch modal → POST), the
// def editor's validation feedback, 运行 tab rows (status tag / 执行节点
// badge / cancel gating), and RunDetail's SSE fold + run_finished handling.
// api.js and sse.js are mocked at the protocol seam exactly like
// queuePanel.dom.test.jsx; the graph itself (React Flow) stays unmounted —
// the def fetch is left pending so the loading branch renders instead.

import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

const apiGetMock = vi.fn();
const apiPostMock = vi.fn();
const apiDelMock = vi.fn();
const openStreamMock = vi.fn();
vi.mock('../api.js', () => ({
  apiGet: (...a) => apiGetMock(...a),
  apiPost: (...a) => apiPostMock(...a),
  apiDel: (...a) => apiDelMock(...a),
}));
vi.mock('../sse.js', () => ({
  openStream: (...a) => openStreamMock(...a),
}));

import '../test/setup-dom.js';
import { err } from '../notice.js';
import { DefsTab } from './defsTab.jsx';
import { DefEditor } from './defEditor.jsx';
import { RunsTable } from './runsTable.jsx';
import { RunDetail } from './runDetail.jsx';
import { setState } from '../store.js';

const DEFS = [
  { id: 'dag-etl', name: 'etl', spec: { name: 'etl', steps: [{ name: 'fetch', kind: { type: 'binary', resource: 'tool' } }, { name: 'review', depends_on: ['fetch'], kind: { type: 'agent', prompt: 'r' } }] }, updated_at: 1700000000000 },
  { id: 'dag-other', name: 'nightly', spec: { name: 'nightly', steps: [{ name: 'only', kind: { type: 'agent', prompt: 'r' } }] }, updated_at: 1700000100000 },
];

const RUNS = [
  { id: 'run-aaaaaaaa1111', dag_id: 'dag-etl', name: 'etl', node_id: 'node-1', status: 'running', created_at: 1700000000000 },
  { id: 'run-bbbbbbbb2222', dag_id: 'dag-other', name: 'nightly', status: 'pending', created_at: 1700000050000 },
  { id: 'run-cccccccc3333', dag_id: 'dag-etl', name: 'etl', status: 'done', finished_at: 1700000090000, created_at: 1700000010000 },
];

/// The api.js seam is mocked, so fixtures ARE the parsed bodies (plain
/// values — not fetch Response shapes).
const jsonResponse = (body) => Promise.resolve(body);

beforeEach(() => {
  apiGetMock.mockReset().mockImplementation((path) => {
    if (/^\/api\/dag\/defs\/[^/]+$/.test(String(path))) {
      return jsonResponse(DEFS[0]); // single def view (RunDetail spec fetch)
    }
    if (String(path).startsWith('/api/dag/defs')) {
      return jsonResponse(DEFS);
    }
    if (String(path).startsWith('/api/dag/runs')) {
      return jsonResponse(RUNS);
    }
    if (path === '/api/nodes') return jsonResponse({ nodes: [{
      id: 'node-1', name: 'worker-a', online: true, kinds: ['dag'],
      snapshot: { ready: true, active_agent_loops: 0, cpu_capacity: 4 },
    }] });
    return jsonResponse({});
  });
  apiPostMock.mockReset().mockResolvedValue({ run_id: 'run-new12345678' });
  apiDelMock.mockReset().mockResolvedValue({ ok: true });
  openStreamMock.mockReset().mockReturnValue({ abort: vi.fn() });
  setState({ nodes: [{
    id: 'node-1', name: 'worker-a', online: true, kinds: ['dag'],
    snapshot: { ready: true, active_agent_loops: 0, cpu_capacity: 4 },
  }] });
});

describe('DefsTab', () => {
  it('includes editable TODO context in the native DAG dispatch', async () => {
    render(<DefsTab onNotice={vi.fn()} onDispatched={vi.fn()} initialPrompt="原任务" />);
    fireEvent.click((await screen.findAllByText('派发'))[0]);
    fireEvent.change(screen.getByLabelText('DAG 任务要求'), { target: { value: '修改后的任务' } });
    fireEvent.click(await screen.findByText('确认派发'));
    await waitFor(() => expect(apiPostMock).toHaveBeenCalledWith('/api/dag/defs/dag-etl/dispatch', {
      id: expect.stringMatching(/^dag-/), input: { prompt: '修改后的任务' },
    }));
  });
  it('renders the defs table and dispatches to any node by default', async () => {
    const onDispatched = vi.fn();
    const onNotice = vi.fn();
    apiPostMock.mockRejectedValueOnce(new Error('connection lost')).mockResolvedValueOnce({ run_id: 'run-new12345678' });
    render(<DefsTab onNotice={onNotice} onDispatched={onDispatched} />);
    expect(await screen.findByText('etl')).toBeTruthy();
    expect(await screen.findByText('nightly')).toBeTruthy();
    // step count column
    expect(screen.queryByText('步骤数')).toBeNull();
    expect(screen.queryByText('类型')).toBeNull();

    fireEvent.click(screen.getAllByText('派发')[0]); // row action opens the modal
    expect(await screen.findByText(/整个工作流会在同一个节点完成/)).toBeTruthy();
    fireEvent.click(await screen.findByText('确认派发'));
    await waitFor(() => expect(apiPostMock).toHaveBeenCalledTimes(1));
    expect(onNotice).toHaveBeenLastCalledWith(err(expect.stringContaining('connection lost')));
    await waitFor(() => expect(screen.getByText('确认派发').closest('button').disabled).toBe(false));
    fireEvent.click(screen.getByText('确认派发'));
    await waitFor(() => expect(apiPostMock).toHaveBeenCalledTimes(2));
    expect(apiPostMock.mock.calls[0][1].id).toBe(apiPostMock.mock.calls[1][1].id);
    expect(apiPostMock).toHaveBeenLastCalledWith('/api/dag/defs/dag-etl/dispatch', { id: expect.stringMatching(/^dag-/) });
    expect(onNotice).toHaveBeenLastCalledWith(err(''));
    expect(onDispatched).toHaveBeenCalledWith('run-new12345678');
  });

  it('loads dispatch nodes without first visiting the fleet page', async () => {
    setState({ nodes: [] });
    render(<DefsTab onNotice={vi.fn()} onDispatched={vi.fn()} />);
    fireEvent.click((await screen.findAllByText('派发'))[0]);
    expect(await screen.findByText(/整个工作流会在同一个节点完成/)).toBeTruthy();
    // open the antd Select and pick the node option
    const selector = await waitFor(() => {
      const el = screen.getByRole('combobox');
      expect(el).toBeTruthy();
      return el;
    });
    fireEvent.mouseDown(selector);
    const opt = await screen.findByText(/worker-a/);
    fireEvent.click(opt);
    fireEvent.click(await screen.findByText('确认派发'));
    await waitFor(() =>
      expect(apiPostMock).toHaveBeenCalledWith('/api/dag/defs/dag-etl/dispatch', { id: expect.stringMatching(/^dag-/), node_id: 'node-1' }),
    );
    expect(apiGetMock).toHaveBeenCalledWith('/api/nodes');
  });

  it('shows node fetch failures in the dispatch drawer', async () => {
    apiGetMock.mockImplementation((path) => path === '/api/nodes'
      ? Promise.reject(new Error('connection lost')) : jsonResponse(DEFS));
    render(<DefsTab onNotice={vi.fn()} />);
    fireEvent.click((await screen.findAllByText('派发'))[0]);
    expect(await screen.findByText('获取节点失败: connection lost')).toBeTruthy();
  });

  it('deletes a def through the confirm popover', async () => {
    render(<DefsTab onNotice={vi.fn()} onDispatched={vi.fn()} />);
    fireEvent.click((await screen.findAllByText('删除'))[0]);
    fireEvent.click(await screen.findByText('删 除')); // popconfirm ok button splits CJK
    await waitFor(() => expect(apiDelMock).toHaveBeenCalledWith('/api/dag/defs/dag-etl'));
  });

  it('marks degraded rows (no spec, error) and disables dispatch/edit but not delete', async () => {
    // legacy python def that the server can no longer decode → DEGRADED row
    apiGetMock.mockImplementation((path) =>
      jsonResponse(String(path).startsWith('/api/dag/defs')
        ? [DEFS[0], { id: 'dag-legacy', name: 'legacy', created_at: 1700000000000, updated_at: 1700000000000, error: 'parse dag spec: 该定义使用已下线的 python 步骤，无法解析' }]
        : {}));
    render(<DefsTab onNotice={vi.fn()} onDispatched={vi.fn()} />);
    expect(await screen.findByText(/定义无法解析：parse dag spec/)).toBeTruthy();
    expect(screen.getByText('legacy')).toBeTruthy();
    // row order mirrors the payload: row 0 healthy, row 1 degraded; antd
    // wraps button labels in <span>, so reach the native button element.
    const rowButtons = (text) => screen.getAllByText(text).map((el) => el.closest('button'));
    expect(rowButtons('派发')[0].disabled).toBe(false);
    expect(rowButtons('派发')[1].disabled).toBe(true);
    expect(rowButtons('编辑')[0].disabled).toBe(false);
    expect(rowButtons('编辑')[1].disabled).toBe(true);
    expect(rowButtons('删除')[1].disabled).toBe(false); // cleanup stays possible
  });

  it('filters defs by name/id through the controlled dag-def-search box (case-insensitive)', async () => {
    render(<DefsTab onNotice={vi.fn()} onDispatched={vi.fn()} />);
    expect(await screen.findByText('etl')).toBeTruthy();
    expect(screen.getByText('nightly')).toBeTruthy();
    // 大写输入命中小写定义名：nightly 行在、etl 行消失。
    fireEvent.change(screen.getByLabelText('dag-def-search'), { target: { value: 'NIGHT' } });
    await waitFor(() => expect(screen.queryByText('etl')).toBeNull());
    expect(screen.getByText('nightly')).toBeTruthy();
    // 按 ID 同样能命中。
    fireEvent.change(screen.getByLabelText('dag-def-search'), { target: { value: 'dag-other' } });
    expect(screen.getByText('nightly')).toBeTruthy(); // id = dag-other
    expect(screen.queryByText('etl')).toBeNull();
  });
});

describe('DefEditor', () => {
  it('surfaces local validation problems and never calls onSave', async () => {
    const onSave = vi.fn();
    render(<DefEditor open def={null} saving={false} onClose={vi.fn()} onSave={onSave} />);
    fireEvent.click(screen.getByText('JSON')); // default is now the canvas mode
    // the estimate field is a textbox too: address the spec textarea by placeholder
    const area = screen.getByPlaceholderText('粘贴或编辑工作流 JSON');
    fireEvent.change(area, { target: { value: '{ nope' } });
    fireEvent.click(screen.getByText('保 存'));
    expect(await screen.findByText(/JSON 解析失败/)).toBeTruthy();
    expect(onSave).not.toHaveBeenCalled();

    // a spec-level problem list renders the same way
    fireEvent.change(area, {
      target: { value: JSON.stringify({ name: 'x', steps: [{ name: 'Bad', kind: { type: 'binary', resource: 'tool' } }] }) },
    });
    fireEvent.click(screen.getByText('保 存'));
    expect(await screen.findByText(/steps\[0\]\.name 必须匹配/)).toBeTruthy();
    expect(onSave).not.toHaveBeenCalled();
  });

  it('keeps the drawer open with the server 400 problem list when save rejects', async () => {
    const onSave = vi.fn().mockRejectedValue(
      Object.assign(new Error('HTTP 400'), { status: 400, body: { problems: ['spec.steps 不能为空'] } }),
    );
    render(<DefEditor open def={null} saving={false} onClose={vi.fn()} onSave={onSave} />);
    fireEvent.click(screen.getByText('JSON')); // default is now the canvas mode
    fireEvent.change(screen.getByPlaceholderText('粘贴或编辑工作流 JSON'), {
      target: { value: JSON.stringify({ name: 'ok', steps: [{ name: 'a', kind: { type: 'binary', resource: 'tool' } }] }) },
    });
    fireEvent.click(screen.getByText('保 存'));
    expect(await screen.findByText('spec.steps 不能为空')).toBeTruthy();
    expect(onSave).toHaveBeenCalledTimes(1);
  });
});

describe('RunsTable', () => {
  it('renders status tags, short ids and the unclaimed-node hint', async () => {
    render(<RunsTable onNotice={vi.fn()} />);
    expect(await screen.findByText('run-aaaa')).toBeTruthy(); // 8-char short id    expect(screen.getByText('运行中')).toBeTruthy();
    expect(screen.getByText('已完成')).toBeTruthy();
    expect(screen.getByText('任意节点排队中')).toBeTruthy(); // pending, unclaimed
    expect(screen.getByText(/worker-a/)).toBeTruthy(); // claimed → fleet name badge
  });

  it('gates cancel to pending|running|cancelling and posts the cancel call', async () => {
    render(<RunsTable onNotice={vi.fn()} />);
    await screen.findByText('运行中');
    const cancels = screen
      .getAllByText('取消')
      .map((el) => el.closest('button'))
      .filter(Boolean);
    // rows order: running (enabled), pending (enabled), done (disabled)
    expect(cancels[0].disabled).toBe(false);
    expect(cancels[1].disabled).toBe(false);
    expect(cancels[2].disabled).toBe(true);
    fireEvent.click(cancels[0]);
    fireEvent.click(await screen.findByText('取消运行'));
    await waitFor(() => expect(apiPostMock).toHaveBeenCalledWith('/api/dag/runs/run-aaaaaaaa1111/cancel', {}));
  });

  it('opens the detail view from 查看', async () => {
    render(<RunsTable onNotice={vi.fn()} />);
    fireEvent.click((await screen.findAllByText('查看'))[0]);
    expect(await screen.findByText('← 返回运行列表')).toBeTruthy();
  });

  it('renders the name column with a spec.name fallback', async () => {
    // Compat servers lift spec.name to the row top level; rows that only
    // carry the spec snapshot still resolve, missing-everything shows '-'.
    apiGetMock.mockImplementation((path) => {
      if (String(path).startsWith('/api/dag/runs')) {
        return jsonResponse([
          { id: 'run-dddddddd4444', dag_id: 'dag-etl', name: 'etl', status: 'running', created_at: 1700000000000 },
          { id: 'run-eeeeeeee5555', dag_id: 'dag-other', spec: { name: 'nightly' }, status: 'pending', created_at: 1700000050000 },
          { id: 'run-ffffffff6666', dag_id: 'dag-etl', status: 'done', created_at: 1700000010000 },
        ]);
      }
      return jsonResponse({});
    });
    render(<RunsTable onNotice={vi.fn()} />);
    expect(await screen.findByText('etl')).toBeTruthy(); // top-level name
    expect(screen.getByText('nightly')).toBeTruthy(); // spec.name fallback
    expect(screen.getByText('-')).toBeTruthy(); // no name anywhere
  });

  it('filters runs by name/status through the controlled dag-run-search box (case-insensitive)', async () => {
    render(<RunsTable onNotice={vi.fn()} />);
    expect(await screen.findByText('运行中')).toBeTruthy();
    // 按名称过滤：其它两行消失，只剩 nightly。
    fireEvent.change(screen.getByLabelText('dag-run-search'), { target: { value: 'nightly' } });
    await waitFor(() => expect(screen.queryByText('etl')).toBeNull());
    expect(screen.getByText('nightly')).toBeTruthy();
    // 大写状态命中：只剩 done 状态的行（名字同为 etl）。
    fireEvent.change(screen.getByLabelText('dag-run-search'), { target: { value: 'DONE' } });
    await waitFor(() => expect(screen.queryByText('nightly')).toBeNull());
    expect(screen.getByText('etl')).toBeTruthy();
    expect(screen.getByText('已完成')).toBeTruthy();
    expect(screen.queryByText('运行中')).toBeNull();
    expect(screen.queryByText('等待节点确认')).toBeNull();
  });
});

describe('RunDetail', () => {
  it('reports a missing immutable definition and allows retry', async () => {
    apiGetMock.mockResolvedValue({});
    render(<RunDetail run={RUNS[0]} onClose={vi.fn()} />);
    expect(await screen.findByText('执行缺少工作流定义快照')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /重\s*试/ }));
    await waitFor(() => expect(apiGetMock).toHaveBeenCalledTimes(2));
    expect(openStreamMock).not.toHaveBeenCalled();
  });
});
