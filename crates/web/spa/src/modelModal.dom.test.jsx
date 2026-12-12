// @vitest-environment jsdom
// ModelModal DOM smoke: the pick POSTs /api/sessions/:id/model {value} and the
// response shape drives the notice (TUI parity) — an idle switch
// ({ok, model}) toasts `模型已切换`, a pick queued for the next request
// ({ok, queued:true}) toasts `模型将在下一次请求生效`, a refused POST (400/409)
// toasts a red error and keeps the modal open. api.js is module-mocked (same
// pattern as queuePanel.dom.test.jsx) — no signing, no network.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const { apiGetMock, apiPostMock } = vi.hoisted(() => ({
  apiGetMock: vi.fn(),
  apiPostMock: vi.fn(),
}));
vi.mock('./api.js', () => ({ apiGet: apiGetMock, apiPost: apiPostMock }));

import './test/setup-dom.js';
import { ModelModal } from './modelModal.jsx';
import { NARROW_SCREEN_QUERY } from './ui/useMediaQuery.js';

const MODELS = { models: ['m1', 'm2'], default: 'm1' };

const installApi = () => {
  apiGetMock.mockReset().mockResolvedValue(MODELS);
  apiPostMock.mockReset().mockResolvedValue({ ok: true, model: 'm2' });
};

beforeEach(installApi);

afterEach(() => {
  cleanup();
});

/// Mount with fresh spies; the list is awaited so the pick below is real.
const mount = async () => {
  const onNotice = vi.fn();
  const onClose = vi.fn();
  render(<ModelModal open sessionId="s1" onClose={onClose} onNotice={onNotice} />);
  await waitFor(() => {
    expect(screen.getByRole('radio', { name: 'm2' })).toBeTruthy();
  });
  return { onNotice, onClose };
};

/// Choose the non-default id — proves the pick, not the default, travels.
const pickM2 = () => fireEvent.click(screen.getByRole('radio', { name: 'm2' }));
/// antd inserts a hair space between the two CJK glyphs of a two-character
/// button ("确 定"), so the OK button is matched by a whitespace-tolerant name.
const submit = () => act(async () => {
  fireEvent.click(screen.getByRole('button', { name: /确\s*定/ }));
});

describe('ModelModal', () => {
  it('an idle switch ({ok, model}) toasts 模型已切换 and closes the modal', async () => {
    const { onNotice, onClose } = await mount();
    pickM2();
    await submit();
    expect(apiPostMock).toHaveBeenCalledWith('/api/sessions/s1/model', { value: 'm2' });
    expect(onNotice).toHaveBeenCalledTimes(1);
    expect(onNotice.mock.calls[0][0]).toEqual({ type: 'success', text: '模型已切换: m2' });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('a queued pick ({ok, queued:true}) toasts 模型将在下一次请求生效 with the model id', async () => {
    apiPostMock.mockResolvedValue({ ok: true, model: 'm2', queued: true });
    const { onNotice, onClose } = await mount();
    pickM2();
    await submit();
    expect(onNotice).toHaveBeenCalledTimes(1);
    const notice = onNotice.mock.calls[0][0];
    expect(notice.type).toBe('success');
    expect(notice.text).toContain('模型将在下一次请求生效');
    expect(notice.text).toContain('m2');
    expect(notice.text).not.toContain('模型已切换');
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('a refused POST (409) toasts a red error and keeps the modal open', async () => {
    apiPostMock.mockRejectedValue(new Error('HTTP 409: model is not available'));
    const { onNotice, onClose } = await mount();
    pickM2();
    await submit();
    expect(onNotice).toHaveBeenCalledTimes(1);
    const notice = onNotice.mock.calls[0][0];
    expect(notice.type).toBe('error');
    expect(notice.text).toContain('切换模型失败');
    expect(notice.text).toContain('409');
    expect(onClose).not.toHaveBeenCalled();
  });

  it('renders as a bottom Drawer on narrow screens and filters models via the search input', async () => {
    const spy = vi.spyOn(window, 'matchMedia').mockImplementation((query) => ({
      matches: query === NARROW_SCREEN_QUERY,
      media: query,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
    }));
    apiGetMock.mockResolvedValue({ models: ['openai/gpt-5', 'anthropic/claude-sonnet', 'deepseek/r1'], default: 'openai/gpt-5' });
    apiPostMock.mockResolvedValue({ ok: true, model: 'anthropic/claude-sonnet' });
    const onNotice = vi.fn();
    const onClose = vi.fn();
    render(<ModelModal open sessionId="s1" onClose={onClose} onNotice={onNotice} />);

    expect(await screen.findByRole('radio', { name: 'anthropic/claude-sonnet' })).toBeTruthy();
    expect(document.querySelector('.oc-chat-bottom-sheet.ant-drawer')).toBeTruthy();
    expect(document.querySelector('.ant-modal')).toBeNull();

    fireEvent.change(screen.getByLabelText('搜索模型'), { target: { value: 'claude' } });
    expect(screen.getByRole('radio', { name: 'anthropic/claude-sonnet' })).toBeTruthy();
    expect(screen.queryByRole('radio', { name: 'openai/gpt-5' })).toBeNull();

    fireEvent.click(screen.getByRole('radio', { name: 'anthropic/claude-sonnet' }));
    await submit();
    expect(apiPostMock).toHaveBeenCalledWith('/api/sessions/s1/model', { value: 'anthropic/claude-sonnet' });
    expect(onClose).toHaveBeenCalledTimes(1);
    spy.mockRestore();
  });
});
