// Shared project snapshot. TODO status is user-managed, not execution-driven.

import { useCallback, useEffect, useRef, useState } from 'react';
import { apiGet } from '../api.js';
import { usePoll } from '../ui/usePoll.js';
const POLL_IDLE_MS = 8000;
const EMPTY_OVERVIEW = { goals: [], standalone_initiatives: [], backlog: [] };

/// useOverview({ onNotice }) → { overview, loading, refresh }
/// - overview: latest snapshot; null before the first load lands, and the
///   canonical empty catalog shape for empty payloads.
/// - loading: true during the initial loud load — panels pass this to
///   tableLoading / Spin so the first paint never flashes an empty table.
/// - refresh(): SILENT reload handed to tabs/drawers so every write converges
///   into this one snapshot without flickering the spinner.
export function useOverview({ onNotice } = {}) {
  const [overview, setOverview] = useState(null);
  const [error, setError] = useState('');
  const [updated, setUpdated] = useState(null);
  const serial = useRef(0);
  const inFlight = useRef(0);
  const snapshotKey = useRef('');
  const [loading, setLoading] = useState(true);
  const alive = useRef(true);

  // Keep `load` identity STABLE regardless of the onNotice prop identity: a
  // caller passing a fresh inline arrow (tests, memo boundaries) must not
  // re-arm the mount effect into a fetch→setState→render loop.
  const noticeRef = useRef(onNotice);
  useEffect(() => {
    noticeRef.current = onNotice;
  }, [onNotice]);

  const load = useCallback(async (silent, { skipIfBusy = false } = {}) => {
    if (skipIfBusy && inFlight.current > 0) return;
    const request = ++serial.current;
    inFlight.current += 1;
    if (!silent) {
      setLoading(true);
    }
    try {
      const j = await apiGet('/api/project/overview');
      if (alive.current && request === serial.current) {
        const next = j || EMPTY_OVERVIEW;
        const nextKey = JSON.stringify(next);
        if (nextKey !== snapshotKey.current) {
          snapshotKey.current = nextKey;
          setOverview(next);
          setUpdated(Date.now());
        }
        setError('');
      }
    } catch (e) {
      if (alive.current && request === serial.current) setError(`获取项目总览失败: ${e.message}`);
      if (!silent && alive.current && request === serial.current) {
        const notify = noticeRef.current;
        if (notify) {
          notify('获取项目总览失败: ' + (e && e.message));
        }
      }
    } finally {
      inFlight.current = Math.max(0, inFlight.current - 1);
      if (alive.current && request === serial.current) {
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  usePoll({
    first: () => load(false),
    poll: () => load(true, { skipIfBusy: true }),
    intervalMs: POLL_IDLE_MS,
  });

  const refresh = useCallback(() => load(true), [load]);
  return { overview, loading, refresh, error, updated };
}
