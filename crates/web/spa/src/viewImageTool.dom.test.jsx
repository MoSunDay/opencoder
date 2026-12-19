// @vitest-environment jsdom
import './test/setup-dom.js';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { emptyStream, reduceFrame, turnsFromMessages } from './reduce.js';
import { ToolContent } from './stepsBlock.jsx';
import { safeImagesOf } from './ui/imageSrc.js';

const PNG = 'data:image/png;base64,iVBORw0KGgo=';
const SVG = 'data:image/svg+xml;base64,PHN2Zy8+';

describe('view_image tool image parity in SPA reducer and ToolContent', () => {
  it('filters unsafe image sources in safeImagesOf', () => {
    expect(safeImagesOf([PNG, SVG, 'javascript:alert(1)', 'https://example.test/a.png'])).toEqual([
      PNG,
      'https://example.test/a.png',
    ]);
  });

  it('preserves safe tool_end images in live stream reduction and omits empty lists', () => {
    let s = emptyStream();
    s = reduceFrame(s, { event: 'tool_start', data: { id: 'vi-1', name: 'view_image', input: { path: 'pelican.png' } } }, 10);
    s = reduceFrame(s, {
      event: 'tool_end',
      data: { id: 'vi-1', name: 'view_image', output: 'Loaded image: pelican.png', is_error: false, images: [PNG, SVG] },
    }, 20);
    const call = s.turns[0].steps[0].calls[0];
    expect(call.name).toBe('view_image');
    expect(call.images).toEqual([PNG]);
  });

  it('preserves safe tool_result images during snapshot replay', () => {
    const turns = turnsFromMessages([
      { role: 'user', blocks: [{ kind: 'text', text: 'check pelican.png' }] },
      { role: 'assistant', blocks: [{ kind: 'tool_use', id: 'vi-2', name: 'view_image', input: { path: 'pelican.png' } }] },
      { role: 'tool', blocks: [{ kind: 'tool_result', tool_use_id: 'vi-2', content: 'Loaded image: pelican.png', is_error: false, images: [PNG, SVG] }] },
    ]);
    const steps = turns.find((t) => t.kind === 'steps');
    expect(steps.steps[0].calls[0].images).toEqual([PNG]);
  });

  it('renders tool-returned images inside expanded ToolContent with lightbox preview', async () => {
    const { container } = render(
      <ToolContent
        turn={{
          kind: 'tool',
          id: 'vi-3',
          name: 'view_image',
          input: '{"path":"pelican.png"}',
          output: 'Loaded image: pelican.png (image/png, 400x300, 1.0 KiB)',
          isError: false,
          durationMs: 12,
          images: [PNG],
        }}
      />,
    );
    fireEvent.click(screen.getByText('view_image'));
    const img = await waitFor(() => container.querySelector('img.oc-chat-image'));
    expect(img).toBeTruthy();
    expect(img.getAttribute('src')).toBe(PNG);
    fireEvent.click(img);
    expect(await screen.findByRole('dialog', { name: '图片大图预览' })).toBeTruthy();
  });
});
