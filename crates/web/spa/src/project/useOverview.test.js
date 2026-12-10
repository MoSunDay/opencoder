// @vitest-environment jsdom
import '../test/setup-dom.js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, renderHook } from '@testing-library/react';

vi.mock('../api.js', () => ({ apiGet: vi.fn() }));
import { apiGet } from '../api.js';
import { useOverview } from './useOverview.js';

const snapshotA = () => ({
  goals: [{ id: 'g1', title: 'Project A', status: 'active', initiatives: [] }],
  standalone_initiatives: [],
  backlog: [],
  tags: [],
});
const snapshotB = () => ({
  goals: [{ id: 'g1', title: 'Project B', status: 'active', initiatives: [] }],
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
  it('starts in loading state and keeps overview identity stable across unchanged polls', async () => {
    let resolveFirst;
    apiGet.mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve; }));
    const view = renderHook(() => useOverview());
    expect(view.result.current.loading).toBe(true);
    expect(view.result.current.overview).toBeNull();
    expect(apiGet).toHaveBeenCalledTimes(1);
    expect(apiGet).toHaveBeenCalledWith('/api/project/overview');

    await act(async () => { resolveFirst(snapshotA()); });
    expect(view.result.current.loading).toBe(false);
    const firstOverview = view.result.current.overview;
    const firstUpdated = view.result.current.updated;
    expect(firstOverview.goals[0].title).toBe('Project A');

    // Unchanged 8s poll must not replace the overview reference or bump updated.
    apiGet.mockResolvedValueOnce(snapshotA());
    await act(async () => { await vi.advanceTimersByTimeAsync(8000); });
    expect(apiGet).toHaveBeenCalledTimes(2);
    expect(view.result.current.overview).toBe(firstOverview);
    expect(view.result.current.updated).toBe(firstUpdated);

    // Changed 8s poll publishes the new snapshot.
    apiGet.mockResolvedValueOnce(snapshotB());
    await act(async () => { await vi.advanceTimersByTimeAsync(8000); });
    expect(apiGet).toHaveBeenCalledTimes(3);
    expect(view.result.current.overview).not.toBe(firstOverview);
    expect(view.result.current.overview.goals[0].title).toBe('Project B');
  });

  it('skips overlapping background polls while in flight but allows explicit refresh to supersede initial load', async () => {
    let resolveInitial;
    let resolveRefresh;
    apiGet
      .mockImplementationOnce(() => new Promise((resolve) => { resolveInitial = resolve; }))
      .mockImplementationOnce(() => new Promise((resolve) => { resolveRefresh = resolve; }));

    const view = renderHook(() => useOverview());
    expect(apiGet).toHaveBeenCalledTimes(1);

    // Background poll while initial request is still in flight is skipped.
    await act(async () => { await vi.advanceTimersByTimeAsync(8000); });
    expect(apiGet).toHaveBeenCalledTimes(1);

    // Explicit refresh runs even while initial load is in flight.
    let refreshPromise;
    await act(async () => { refreshPromise = view.result.current.refresh(); });
    expect(apiGet).toHaveBeenCalledTimes(2);

    // Superseded initial load must not overwrite or prematurely clear loading.
    await act(async () => { resolveInitial(snapshotA()); });
    expect(view.result.current.overview).toBeNull();
    expect(view.result.current.loading).toBe(true);

    // Winning refresh populates overview and clears loading.
    await act(async () => { resolveRefresh(snapshotB()); await refreshPromise; });
    expect(view.result.current.overview.goals[0].title).toBe('Project B');
    expect(view.result.current.loading).toBe(false);
  });
});
