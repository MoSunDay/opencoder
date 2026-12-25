import { describe, expect, it } from 'vitest';
import {
  clearTaskSummaryCache,
  isPlainSummaryText,
  taskSummary,
  taskSummaryCacheSize,
  taskSummaryUncached,
} from './summary.js';

describe('board taskSummary fast path & bounded LRU cache (10-2)', () => {
  it('matches uncached marked.lexer output across plain and Markdown inputs', () => {
    clearTaskSummaryCache();
    const cases = [
      '',
      null,
      undefined,
      '普通纯文本说明，包含中文、数字 42 和标点：已完成验证。',
      'Simple plain card summary with hyphenated-word and https://example.com/a?b=1',
      'Line one\nLine two with   extra   spaces',
      '- [x] **接口完成**\n- [ ] [界面验收](https://example.com)',
      '| 目标 | 结果 |\n| --- | --- |\n| 前端 | 可验收 |',
      '<script>alert(1)</script>\n\n正常说明',
      '## 标题\n\n包含 `code` 与 **强调** 以及 > 引用',
      '1. 第一步\n2. 第二步',
      '长内容'.repeat(200),
    ];
    for (const sample of cases) {
      expect(taskSummary(sample)).toBe(taskSummaryUncached(sample));
      // Second call hits LRU cache and stays identical.
      expect(taskSummary(sample)).toBe(taskSummaryUncached(sample));
    }
    expect(isPlainSummaryText('Simple plain card with hyphenated-word.')).toBe(true);
    expect(isPlainSummaryText('## Heading')).toBe(false);
    expect(isPlainSummaryText('- bullet')).toBe(false);
    expect(isPlainSummaryText('1. ordered')).toBe(false);
    expect(isPlainSummaryText('plain &amp; entity')).toBe(false);
  });

  it('bounds LRU cache at 512 entries and skips oversized (>64KB) strings', () => {
    clearTaskSummaryCache();
    for (let i = 0; i < 600; i += 1) {
      const card = `## TODO ${i}\n\n- 完成 **任务 ${i}** 并验证 \`metric_${i}\``;
      expect(taskSummary(card)).toBe(taskSummaryUncached(card));
    }
    expect(taskSummaryCacheSize()).toBe(512);
    const huge = `## Big\n${'word '.repeat(20000)}`;
    expect(taskSummary(huge)).toBe(taskSummaryUncached(huge));
    expect(taskSummaryCacheSize()).toBe(512);
  });
});
