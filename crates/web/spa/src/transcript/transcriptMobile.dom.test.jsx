// @vitest-environment jsdom
import '../test/setup-dom.js';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TranscriptView } from '../transcript.jsx';

const LONG_CODE = 'const longLine = "' + 'x'.repeat(140) + '";';
const LONG_URL = 'https://example.invalid/' + 'segment/'.repeat(20) + 'endpoint';
const WIDE_TABLE = [
  '| Col1 | Col2 | Col3 | Col4 | Col5 |',
  '| --- | --- | --- | --- | --- |',
  '| alpha | beta | gamma | delta | epsilon |',
].join('\n');

const MD_TURN = [
  '## 排查结论',
  '',
  '```js',
  LONG_CODE,
  '```',
  '',
  WIDE_TABLE,
  '',
  `参考链接：${LONG_URL}`,
].join('\n');

let writeTextSpy;

beforeEach(() => {
  writeTextSpy = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: writeTextSpy } });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('Transcript mobile typography, copy actions, and touch step folding', () => {
  it('wraps fenced code blocks with copy button + wide tables in scroll wrapper, and copies assistant message', async () => {
    const { container } = render(
      <TranscriptView
        turns={[{ kind: 'text', role: 'assistant', text: MD_TURN, open: false }]}
        usage={null}
        status="done"
      />,
    );

    expect(container.querySelector('.oc-transcript-root')).toBeTruthy();
    expect(container.querySelector('.oc-md-table-wrap table')).toBeTruthy();
    expect(container.querySelector('.oc-md-code-block .oc-md-code-lang')?.textContent).toBe('js');

    // Click code-block copy button -> copies exact code text & shows 已复制 feedback.
    const codeCopyBtn = await screen.findByRole('button', { name: '复制代码' });
    fireEvent.click(codeCopyBtn);
    await waitFor(() => expect(writeTextSpy).toHaveBeenCalledWith(expect.stringContaining(LONG_CODE)));
    expect(codeCopyBtn.textContent).toBe('已复制');

    // Click message copy button -> copies full assistant markdown & shows 已复制 feedback.
    const msgCopyBtn = screen.getByRole('button', { name: '复制消息' });
    fireEvent.click(msgCopyBtn);
    await waitFor(() => expect(writeTextSpy).toHaveBeenCalledWith(MD_TURN));
    await waitFor(() => expect(msgCopyBtn.textContent).toContain('已复制'));
  });

  it('keeps Step ladder collapse-all control and tool overflow containers working cleanly', async () => {
    const turns = [
      {
        kind: 'steps',
        role: 'assistant',
        steps: [
          {
            number: 1,
            thinking: '分析中',
            calls: [
              {
                kind: 'tool',
                id: 'c1',
                name: 'bash',
                input: JSON.stringify({ cmd: 'echo ' + 'a'.repeat(130) }),
                output: 'output-' + 'b'.repeat(130),
                durationMs: 120,
                isError: false,
              },
            ],
          },
        ],
      },
      { kind: 'text', role: 'assistant', text: '执行完毕', open: false },
    ];
    const { container } = render(<TranscriptView turns={turns} usage={null} status="done" />);

    const collapseAll = container.querySelector('.oc-transcript-collapse-all');
    expect(collapseAll).toBeTruthy();
    expect(collapseAll.textContent).toContain('⤒ 收起');

    // Drill down L0 -> L1 -> L2 -> L3 and verify tool output carries overflow-safe class, then collapse all.
    fireEvent.click(screen.getByText(/1 step/i));
    fireEvent.click(screen.getByText(/Step\(1\)/));
    fireEvent.click(screen.getByText(/1 Function call/i));
    fireEvent.click(screen.getByText('bash'));
    expect(container.querySelector('.oc-tui-tool-summary').textContent).toContain('echo ');
    expect(container.querySelectorAll('.oc-tool-block-pre').length).toBe(1);
    fireEvent.click(collapseAll);
    expect(screen.queryByText(/Step\(1\)/)).toBeNull();
  });
});
