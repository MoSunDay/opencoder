// @vitest-environment jsdom
import '../test/setup-dom.js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, renderHook } from '@testing-library/react';

const { mockApiGet, mockNotModified } = vi.hoisted(() => ({
  mockApiGet: vi.fn(),
  mockNotModified: Symbol.for('opencoder.http.not_modified'),
}));
vi.mock('../api.js', () => ({
  apiGet: mockApiGet,
  NOT_MODIFIED: mockNotModified,
}));
import { OVERVIEW_SUMMARY_PATH, useOverview } from './useOverview.js';
import { invalidateRecordDetail, useRecordDetail } from './useRecordDetail.js';

const snapshotA = () => ({
  goals: [{ id: 'g1', title: 'Project A', status: 'active', updated_at: 100, has_detail_md: true, detail_md_len: 120, initiatives: [] }],
  standalone_initiatives: [],
  backlog: [],
  tags: [],
});
const snapshotB = () => ({
  goals: [{ id: 'g1', title: 'Project B', status: 'active', updated_at: 200, has_detail_md: true, detail_md_len: 240, initiatives: [] }],
  standalone_initiatives: [],
  backlog: [],
  tags: [],
});

beforeEach(() => {
  vi.useFakeTimers();
  vi.resetAllMocks();
  Object.defineProperty(document, 'hidden', { configurable: true, get: () => false });
});

afterEach(() => {
  vi.useRealTimers();
});

describe('useOverview', () => {
  it('fetches ?view=summary with If-None-Match and skips setState on 304 without JSON.stringify', async () => {
    const stringifySpy = vi.spyOn(JSON, 'stringify');
    let resolveFirst;
    mockApiGet.mockImplementationOnce((_path, opts) => new Promise((resolve) => {
      resolveFirst = () => {
        opts?.onEtag?.('"ov-1-0-summary"');
        resolve(snapshotA());
      };
    }));

    const view = renderHook(() => useOverview());
    expect(view.result.current.loading).toBe(true);
    expect(view.result.current.overview).toBeNull();
    expect(mockApiGet).toHaveBeenCalledWith(OVERVIEW_SUMMARY_PATH, expect.any(Object));

    await act(async () => { resolveFirst(); });
    expect(view.result.current.loading).toBe(false);
    const firstOverview = view.result.current.overview;
    const firstUpdated = view.result.current.updated;
    expect(firstOverview.goals[0].title).toBe('Project A');

    // Unchanged 8s poll sends If-None-Match and handles 304 NOT_MODIFIED with zero state churn.
    mockApiGet.mockImplementationOnce(async (_path, opts) => {
      expect(opts.ifNoneMatch).toBe('"ov-1-0-summary"');
      opts?.onEtag?.('"ov-1-0-summary"');
      return mockNotModified;
    });
    await act(async () => { await vi.advanceTimersByTimeAsync(8000); });
    expect(mockApiGet).toHaveBeenCalledTimes(2);
    expect(view.result.current.overview).toBe(firstOverview);
    expect(view.result.current.updated).toBe(firstUpdated);
    expect(stringifySpy).not.toHaveBeenCalled();

    // Changed ETag updates overview cleanly.
    mockApiGet.mockImplementationOnce(async (_path, opts) => {
      expect(opts.ifNoneMatch).toBe('"ov-1-0-summary"');
      opts?.onEtag?.('"ov-2-0-summary"');
      return snapshotB();
    });
    await act(async () => { await vi.advanceTimersByTimeAsync(8000); });
    expect(view.result.current.overview.goals[0].title).toBe('Project B');
    expect(stringifySpy).not.toHaveBeenCalled();
    stringifySpy.mockRestore();
  });

  it('pauses polling while document.hidden and refreshes on visibilitychange', async () => {
    let hidden = false;
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });
    mockApiGet.mockResolvedValue(snapshotA());
    renderHook(() => useOverview());
    await act(async () => {});
    expect(mockApiGet).toHaveBeenCalledTimes(1);

    hidden = true;
    await act(async () => {
      document.dispatchEvent(new Event('visibilitychange'));
      await vi.advanceTimersByTimeAsync(24000);
    });
    expect(mockApiGet).toHaveBeenCalledTimes(1);

    hidden = false;
    await act(async () => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    expect(mockApiGet).toHaveBeenCalledTimes(2);
  });

  it('ignores stale earlier responses superseded by an explicit refresh', async () => {
    let resolveInitial;
    let resolveRefresh;
    mockApiGet
      .mockImplementationOnce(() => new Promise((resolve) => { resolveInitial = resolve; }))
      .mockImplementationOnce((_path, opts) => new Promise((resolve) => {
        resolveRefresh = () => {
          opts?.onEtag?.('"ov-5-0-summary"');
          resolve(snapshotB());
        };
      }));

    const view = renderHook(() => useOverview());
    let refreshPromise;
    await act(async () => { refreshPromise = view.result.current.refresh(); });
    await act(async () => { resolveInitial(snapshotA()); });
    expect(view.result.current.overview).toBeNull();
    expect(view.result.current.loading).toBe(true);

    await act(async () => { resolveRefresh(); await refreshPromise; });
    expect(view.result.current.overview.goals[0].title).toBe('Project B');
    expect(view.result.current.loading).toBe(false);
  });
});

describe('useRecordDetail', () => {
  it('lazily fetches and caches summary-stripped todo draft and invalidates on save', async () => {
    invalidateRecordDetail('todos', 'pt-1');
    mockApiGet.mockResolvedValueOnce({ id: 'pt-1', draft: '# Full Draft Body' });
    const base = { id: 'pt-1', title: 'Task', updated_at: 10, has_draft: true, draft_len: 17 };

    const { result, unmount } = renderHook(() => useRecordDetail({
      collection: 'todos',
      id: 'pt-1',
      record: base,
      needsFetch: true,
    }));
    await act(async () => {});
    expect(mockApiGet).toHaveBeenCalledWith('/api/project/todos/pt-1', expect.objectContaining({ signal: expect.any(AbortSignal) }));
    expect(result.current.record.draft).toBe('# Full Draft Body');
    unmount();

    // Second open hits bounded cache (zero extra fetch).
    const second = renderHook(() => useRecordDetail({
      collection: 'todos',
      id: 'pt-1',
      record: base,
      needsFetch: true,
    }));
    expect(mockApiGet).toHaveBeenCalledTimes(1);
    expect(second.result.current.record.draft).toBe('# Full Draft Body');
    second.unmount();

    // Invalidation forces fresh fetch on next open.
    invalidateRecordDetail('todos', 'pt-1');
    mockApiGet.mockResolvedValueOnce({ id: 'pt-1', draft: '# Updated Draft' });
    const third = renderHook(() => useRecordDetail({
      collection: 'todos',
      id: 'pt-1',
      record: base,
      needsFetch: true,
    }));
    await act(async () => {});
    expect(mockApiGet).toHaveBeenCalledTimes(2);
    expect(third.result.current.record.draft).toBe('# Updated Draft');
  });
});
