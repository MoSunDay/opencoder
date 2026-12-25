// Shared project snapshot. Polls `/api/project/overview?view=summary` with
// `If-None-Match` so unchanged polls resolve as 304 (0 bytes, zero JSON parse,
// zero JSON.stringify) and keeps overview reference identity stable.

import { useCallback, useEffect, useRef, useState } from 'react';
import { apiGet } from '../api.js';

const NOT_MODIFIED = Symbol.for('opencoder.http.not_modified');
import { usePoll } from '../ui/usePoll.js';

const POLL_IDLE_MS = 8000;
export const OVERVIEW_SUMMARY_PATH = '/api/project/overview?view=summary';
const EMPTY_OVERVIEW = { goals: [], standalone_initiatives: [], backlog: [] };

function todoDigest(t) {
  return [
    t?.id,
    t?.title,
    t?.board_status,
    t?.status,
    t?.updated_at,
    t?.initiative_id,
    t?.draft_len ?? t?.draft?.length ?? 0,
    t?.current_summary?.length ?? 0,
    t?.capability_id,
    t?.owner_user_name,
    Array.isArray(t?.tag_ids) ? t.tag_ids.join(',') : '',
    Array.isArray(t?.follower_user_names) ? t.follower_user_names.join(',') : '',
    t?.latest_run?.id,
    t?.latest_run?.status,
  ].join('\x1f');
}

function initiativeDigest(init) {
  const todos = Array.isArray(init?.todos) ? init.todos.map(todoDigest).join('\x1e') : '';
  return [
    init?.id,
    init?.title,
    init?.status,
    init?.updated_at,
    init?.goal_id,
    init?.detail_md_len ?? init?.detail_md?.length ?? 0,
    init?.current_summary?.length ?? 0,
    init?.ontology_summary?.conflict_count ?? '',
    todos,
  ].join('\x1d');
}

function goalDigest(goal) {
  const inits = Array.isArray(goal?.initiatives)
    ? goal.initiatives.map(initiativeDigest).join('\x1c')
    : '';
  return [
    goal?.id,
    goal?.title,
    goal?.status,
    goal?.updated_at,
    goal?.detail_md_len ?? goal?.detail_md?.length ?? 0,
    goal?.current_summary?.length ?? 0,
    goal?.ontology_summary?.conflict_count ?? '',
    inits,
  ].join('\x1b');
}

/// Lightweight structural digest used ONLY as a fallback when a server/mock
/// omits the HTTP ETag header. Never calls `JSON.stringify` on large blobs.
function overviewDigest(ov) {
  if (!ov || typeof ov !== 'object') return '';
  const goals = Array.isArray(ov.goals) ? ov.goals.map(goalDigest).join('|') : '';
  const standalone = Array.isArray(ov.standalone_initiatives)
    ? ov.standalone_initiatives.map(initiativeDigest).join('|')
    : '';
  const backlog = Array.isArray(ov.backlog) ? ov.backlog.map(todoDigest).join('|') : '';
  const tags = Array.isArray(ov.tags)
    ? ov.tags.map((t) => `${t?.id}:${t?.name}:${t?.color}:${t?.goal_id ?? ''}`).join('|')
    : '';
  return `${goals}#${standalone}#${backlog}#${tags}`;
}

export function useOverview({ onNotice } = {}) {
  const [overview, setOverview] = useState(null);
  const [error, setError] = useState('');
  const [updated, setUpdated] = useState(null);
  const serial = useRef(0);
  const inFlight = useRef(0);
  const etagRef = useRef('');
  const digestRef = useRef('');
  const [loading, setLoading] = useState(true);
  const alive = useRef(true);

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
      let responseEtag = '';
      const opts = etagRef.current
        ? {
            ifNoneMatch: etagRef.current,
            onEtag: (tag) => {
              if (tag) responseEtag = tag;
            },
          }
        : {
            onEtag: (tag) => {
              if (tag) responseEtag = tag;
            },
          };
      const result = await apiGet(OVERVIEW_SUMMARY_PATH, opts);
      if (alive.current && request === serial.current) {
        if (result === NOT_MODIFIED) {
          if (responseEtag) etagRef.current = responseEtag;
          setError('');
          return;
        }
        const next = result || EMPTY_OVERVIEW;
        if (responseEtag) {
          if (responseEtag !== etagRef.current) {
            etagRef.current = responseEtag;
            digestRef.current = '';
            setOverview(next);
            setUpdated(Date.now());
          }
        } else {
          const nextDigest = overviewDigest(next);
          if (nextDigest !== digestRef.current) {
            digestRef.current = nextDigest;
            setOverview(next);
            setUpdated(Date.now());
          }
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
    return () => {
      alive.current = false;
    };
  }, []);

  usePoll({
    first: () => load(false),
    poll: () => load(true, { skipIfBusy: true }),
    intervalMs: POLL_IDLE_MS,
  });

  const refresh = useCallback(() => load(true), [load]);
  return { overview, loading, refresh, error, updated };
}
