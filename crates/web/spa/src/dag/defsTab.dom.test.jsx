// @vitest-environment jsdom
// DefsTab save-envelope round-trip for the definition memory estimate: the
// editor always sends the current declaration next to `spec`, an emptied
// field is an explicit clear (key omitted), a new definition can declare
// one, and a malformed value never reaches POST /api/dag/defs. api.js is
// mocked at the protocol seam exactly like dag.dom.test.jsx.

import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

const apiGetMock = vi.fn();
const apiPostMock = vi.fn();
vi.mock('../api.js', () => ({
  apiGet: (...a) => apiGetMock(...a),
  apiPost: (...a) => apiPostMock(...a),
  apiDel: vi.fn(),
}));
vi.mock('../sse.js', () => ({ openStream: vi.fn() }));

import '../test/setup-dom.js';
import { DefsTab } from './defsTab.jsx';

const GIB = 2 ** 30;
const SPEC = { name: 'etl', steps: [{ name: 'fetch', kind: { type: 'binary', resource: 'tool' } }] };
// The api.js seam is mocked, so fixtures ARE the parsed bodies.
const DEFS = [
  { id: 'dag-etl', name: 'etl', spec: SPEC, updated_at: 1700000000000, memory_estimate_bytes: 2 * GIB },
  { id: 'dag-plain', name: 'plain', spec: { name: 'plain', steps: [{ name: 'only', kind: { type: 'agent', prompt: 'r' } }] }, updated_at: 1700000100000 },
];

beforeEach(() => {
  apiGetMock.mockReset().mockImplementation((path) => {
    if (String(path).startsWith('/api/dag/defs')) return Promise.resolve(DEFS);
    if (path === '/api/nodes') return Promise.resolve({ nodes: [] });
    return Promise.resolve({});
  });
  apiPostMock.mockReset().mockResolvedValue({});
});

const saveButton = () => screen.getByRole('button', { name: /保\s*存/ });

/// Open the editor for the named row (row order mirrors the payload) and
/// wait until the estimate field shows the stored declaration.
async function editRow(name) {
  expect(await screen.findByText(name)).toBeTruthy();
  const idx = DEFS.findIndex((d) => d.name === name);
  fireEvent.click(screen.getAllByText('编辑')[idx].closest('button'));
  const field = await screen.findByLabelText('dag-def-memory-estimate');
  await waitFor(() => expect(field.value).toBe(String(DEFS[idx].memory_estimate_bytes ?? '')));
  return field;
}

async function openCreate() {
  fireEvent.click(await screen.findByRole('button', { name: '新建定义' }));
  return screen.findByLabelText('dag-def-memory-estimate');
}

describe('DefsTab memory estimate envelope', () => {
  it('re-sends the declared estimate when a stored spec is saved unchanged', async () => {
    render(<DefsTab onNotice={vi.fn()} onDispatched={vi.fn()} />);
    // the table surfaces the stored declaration next to the name
    expect(await screen.findByText('内存预估 ≈ 2 GiB')).toBeTruthy();
    const field = await editRow('etl');
    expect(field.value).toBe(String(2 * GIB));
    expect(await screen.findByText(/≈ 2 GiB · 受理时作为节点选点的硬约束/)).toBeTruthy();
    fireEvent.click(saveButton());
    await waitFor(() => expect(apiPostMock).toHaveBeenCalledWith('/api/dag/defs', { spec: SPEC, memory_estimate_bytes: 2 * GIB }));
  });

  it('omits the key when the field is emptied (explicit clear)', async () => {
    render(<DefsTab onNotice={vi.fn()} onDispatched={vi.fn()} />);
    const field = await editRow('etl');
    fireEvent.change(field, { target: { value: '' } });
    expect(await screen.findByText('留空 = 不约束；保存即清除已声明的预估')).toBeTruthy();
    fireEvent.click(saveButton());
    await waitFor(() => expect(apiPostMock).toHaveBeenCalledTimes(1));
    const [path, body] = apiPostMock.mock.calls[0];
    expect(path).toBe('/api/dag/defs');
    expect(body).toEqual({ spec: SPEC });
    expect('memory_estimate_bytes' in body).toBe(false);
  });

  it('leaves an undeclared definition undeclared when saved untouched', async () => {
    render(<DefsTab onNotice={vi.fn()} onDispatched={vi.fn()} />);
    const field = await editRow('plain');
    expect(field.value).toBe('');
    fireEvent.click(saveButton());
    await waitFor(() => expect(apiPostMock).toHaveBeenCalledWith('/api/dag/defs', { spec: DEFS[1].spec }));
  });

  it('declares the typed estimate on a new definition', async () => {
    render(<DefsTab onNotice={vi.fn()} onDispatched={vi.fn()} />);
    const field = await openCreate();
    expect(field.value).toBe('');
    fireEvent.change(field, { target: { value: '536870912' } });
    expect(await screen.findByText(/≈ 512 MiB · 受理时/)).toBeTruthy();
    fireEvent.click(saveButton());
    await waitFor(() => expect(apiPostMock).toHaveBeenCalledTimes(1));
    const body = apiPostMock.mock.calls[0][1];
    expect(body.memory_estimate_bytes).toBe(536870912);
    expect(Array.isArray(body.spec.steps)).toBe(true);
  });

  it('refuses a malformed estimate locally and never posts', async () => {
    render(<DefsTab onNotice={vi.fn()} onDispatched={vi.fn()} />);
    const field = await openCreate();
    fireEvent.change(field, { target: { value: '2GiB' } });
    fireEvent.click(saveButton());
    expect(await screen.findByText('spec 校验未通过')).toBeTruthy();
    expect((await screen.findAllByText(/内存预估须为非负整数字节/)).length).toBeGreaterThan(0);
    expect(apiPostMock).not.toHaveBeenCalled();
  });
});
