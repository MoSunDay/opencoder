// @vitest-environment jsdom
// ChatPanel attachment flow against the mocked API: the create lane carries
// the first prompt + images, an image-only draft posts `prompt: ''` with the
// data URI, an existing session posts images through /prompt, and a failed
// send keeps both the draft and the attachments.
import '../test/setup-dom.js';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatPanel } from '../chat.jsx';
import { TranscriptView } from '../transcript.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

const nodes = [{ id: 'n1', name: 'n1', online: true, kinds: ['agent', 'operator'], snapshot: { ready: true } }];

const pngFile = () => new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], 'shot.png', { type: 'image/png' });

const pick = async (name) => {
  fireEvent.mouseDown(screen.getByLabelText('选择 Operator').closest('.ant-select'));
  const el = await waitFor(() => {
    const hit = document.querySelector(`.oc-op-option[data-node-name="${name}"], .oc-op-option[data-node-id="${name}"]`);
    if (!hit) throw new Error('wait option ' + name);
    return hit.closest('.ant-select-item-option');
  });
  fireEvent.click(el);
};

const attach = async (container) => {
  fireEvent.change(screen.getByTestId('attach-image-input'), { target: { files: [pngFile()] } });
  await waitFor(() => expect(container.querySelectorAll('.oc-chat-attachment img')).toHaveLength(1));
};

const pressEnter = async (container, prompt) => {
  const input = container.querySelector('textarea.ant-sender-input');
  await waitFor(() => expect(input.disabled).toBe(false));
  if (prompt) fireEvent.change(input, { target: { value: prompt } });
  fireEvent.keyDown(input, { key: 'Enter', keyCode: 13 });
};

const createCalls = () => apiPost.mock.calls.filter(([path]) => path === '/api/sessions');

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  setState({ nodes: [] });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs: [] };
    if (path === '/api/agents') return { agents: [] };
    if (path.endsWith('/seq')) return { seq: 0 };
    if (/^\/api\/sessions\/[^/]+$/.test(path)) return { meta: { agent: 'act' }, messages: [] };
    return {};
  });
  apiPost.mockImplementation(async (path) => (path === '/api/sessions' ? { id: 's1' } : { ok: true }));
});

describe('chat attachment flow', () => {
  it('carries the first prompt and images on the create request', async () => {
    const { container } = render(<ChatPanel />);
    await pick('n1');
    await attach(container);
    await pressEnter(container, '看这张图');
    await waitFor(() => expect(createCalls()).toHaveLength(1));
    const [, body] = createCalls()[0];
    expect(body).toMatchObject({ prompt: '看这张图' });
    expect(body.images).toHaveLength(1);
    expect(body.images[0]).toMatch(/^data:image\/png;base64,/);
  });

  it('sends an image-only draft as prompt "" with images', async () => {
    const { container } = render(<ChatPanel />);
    await pick('n1');
    await attach(container);
    await pressEnter(container, '');
    await waitFor(() => expect(createCalls()).toHaveLength(1));
    const [, body] = createCalls()[0];
    expect(body.prompt).toBe('');
    expect(body.images).toHaveLength(1);
    expect(body.images[0]).toMatch(/^data:image\/png;base64,/);
  });

  it('posts images through /prompt for an existing session', async () => {
    const { container } = render(<ChatPanel />);
    await pick('n1');
    await pressEnter(container, '第一轮');
    await waitFor(() => expect(createCalls()).toHaveLength(1));
    await waitFor(() => expect(container.querySelector('textarea.ant-sender-input')).toBeTruthy());
    await attach(container);
    await pressEnter(container, '第二轮');
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith(
      '/api/sessions/s1/prompt',
      expect.objectContaining({ prompt: '第二轮', images: [expect.stringMatching(/^data:image\/png;base64,/)] }),
    ));
  });

  it('keeps the draft and attachments when the send fails', async () => {
    apiPost.mockImplementation(async (path) => {
      if (path === '/api/sessions') throw new Error('服务不可用');
      return { ok: true };
    });
    const { container } = render(<ChatPanel />);
    await pick('n1');
    await attach(container);
    await pressEnter(container, '重试我');
    await waitFor(() => expect(createCalls()).toHaveLength(1));
    await waitFor(() => expect(container.querySelector('textarea.ant-sender-input').value).toBe('重试我'));
    expect(container.querySelectorAll('.oc-chat-attachment img')).toHaveLength(1);
  });

  it('auto-compresses >4 MiB photos, shows compression hint, and opens fullscreen lightbox on thumbnail click', async () => {
    const origBitmap = globalThis.createImageBitmap;
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    const origToBlob = HTMLCanvasElement.prototype.toBlob;

    globalThis.createImageBitmap = vi.fn(async () => ({ width: 4032, height: 3024, close: vi.fn() }));
    HTMLCanvasElement.prototype.getContext = vi.fn(() => ({ drawImage: vi.fn() }));
    HTMLCanvasElement.prototype.toBlob = vi.fn(function toBlob(cb, mime) {
      cb(new Blob([new Uint8Array([0xff, 0xd8, 0xff, 0xe0])], { type: mime || 'image/jpeg' }));
    });

    try {
      const { container } = render(<ChatPanel />);
      await pick('n1');
      const hugePhoto = new File([new Uint8Array(64)], 'camera.jpg', { type: 'image/jpeg' });
      Object.defineProperty(hugePhoto, 'size', { value: Math.round(7.5 * 1024 * 1024) });

      fireEvent.change(screen.getByTestId('attach-image-input'), { target: { files: [hugePhoto] } });
      await waitFor(() => expect(container.querySelectorAll('.oc-chat-attachment img')).toHaveLength(1));
      expect(screen.getByText(/已自动压缩 7\.5 MiB →/)).toBeTruthy();

      // Click pending thumbnail -> fullscreen ImageLightbox opens with zoom & close controls.
      fireEvent.click(container.querySelector('.oc-chat-attachment img'));
      const dialog = await screen.findByRole('dialog', { name: '图片大图预览' });
      expect(within(dialog).getByRole('button', { name: '重置缩放' }).textContent).toBe('100%');
      fireEvent.click(within(dialog).getByRole('button', { name: '放大图片' }));
      expect(within(dialog).getByRole('button', { name: '重置缩放' }).textContent).toBe('150%');
      fireEvent.click(within(dialog).getByRole('button', { name: '关闭图片预览' }));
      await waitFor(() => expect(screen.queryByRole('dialog', { name: '图片大图预览' })).toBeNull());
    } finally {
      globalThis.createImageBitmap = origBitmap;
      HTMLCanvasElement.prototype.getContext = origGetContext;
      HTMLCanvasElement.prototype.toBlob = origToBlob;
    }
  });

  it('opens fullscreen lightbox when clicking a persisted transcript image and closes on Escape', async () => {
    const PNG = 'data:image/png;base64,iVBORw0KGgo=';
    const { container } = render(
      <TranscriptView
        turns={[{ kind: 'text', role: 'user', image: true, url: PNG }]}
        usage={null}
        status="idle"
      />,
    );
    const img = container.querySelector('img.oc-chat-image');
    expect(img).toBeTruthy();
    fireEvent.click(img);
    expect(await screen.findByRole('dialog', { name: '图片大图预览' })).toBeTruthy();
    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '图片大图预览' })).toBeNull());
  });
});
