import { useCallback, useEffect, useRef, useState } from 'react';
import { apiGet } from '../../api.js';
import { usePoll } from '../../ui/usePoll.js';

const hashBody = (text) => {
  let h = 2166136261;
  const s = String(text ?? '');
  for (let i = 0; i < s.length; i += 1) {
    h = Math.imul(h ^ s.charCodeAt(i), 16777619);
  }
  return `${s.length}:${h >>> 0}`;
};

export const commentsDigest = (list) => list.map((row) => (
  `${row.seq}|${row.revision ?? ''}|${row.updated_at ?? row.created_at ?? ''}|${row.author ?? ''}|${hashBody(row.body_md)}`
)).join('');

export function useComments(todoId, active) {
  const path = `/api/project/todos/${encodeURIComponent(todoId)}/comments`;
  const [rows, setRows] = useState([]);
  const [loading, setLoading] = useState(true);
  const [older, setOlder] = useState(false);
  const [error, setError] = useState('');
  const [revision, setRevision] = useState(0);
  const [added, setAdded] = useState(0);
  const records = useRef([]);
  const rowsKey = useRef('');
  const loaded = useRef(false);
  const mutation = useRef(0);
  const polling = useRef(false);
  const requests = useRef(new Set());
  const generation = useRef(0);
  const merge = useCallback((items) => {
    mutation.current += 1;
    const combined = new Map(records.current.map((row) => [row.seq, row]));
    items.forEach((row) => combined.set(row.seq, row));
    records.current = [...combined.values()].sort((a, b) => a.seq - b.seq);
    rowsKey.current = commentsDigest(records.current);
    setRows(records.current);
  }, []);
  const remove = useCallback((seq) => {
    mutation.current += 1;
    records.current = records.current.filter((row) => row.seq !== seq);
    rowsKey.current = commentsDigest(records.current);
    setRows(records.current);
  }, []);
  useEffect(() => {
    records.current = [];
    rowsKey.current = '';
    loaded.current = false;
    setRows([]);
    setOlder(false);
    setAdded(0);
    setLoading(true);
  }, [path]);
  const read = useCallback(async (query = '') => {
    const request = new AbortController(); requests.current.add(request);
    try {
      const page = await apiGet(path + query, { signal: request.signal });
      if (request.signal.aborted) return null;
      if (!Array.isArray(page.comments) || typeof page.has_more !== 'boolean'
        || page.comments.some((row) => !Number.isSafeInteger(row.seq) || typeof row.body_md !== 'string')) throw new Error('评论列表格式错误');
      setError(''); return page;
    } catch (failure) { if (!request.signal.aborted) setError(failure.message); return null; }
    finally { requests.current.delete(request); }
  }, [path]);
  const loadOlder = async () => {
    if (polling.current || !records.current.length) return;
    polling.current = true; setLoading(true);
    const epoch = generation.current;
    try {
      const page = await read(`?before_seq=${records.current[0].seq}`);
      if (page && epoch === generation.current) { merge(page.comments); setOlder(page.has_more); }
    } finally { if (epoch === generation.current) { polling.current = false; setLoading(false); } }
  };
  const pollComments = useCallback(async (loud = false) => {
    if (polling.current) return;
    const epoch = generation.current;
    polling.current = true;
    if (loud) setLoading(true);
    const version = mutation.current;
    const first = records.current[0]?.seq;
    const last = records.current.at(-1)?.seq;
    try {
      let page = await read();
      if (!page || epoch !== generation.current) return;
      let snapshot = page.comments;
      while (page.has_more && first && snapshot[0]?.seq > first && epoch === generation.current) {
        const before = snapshot[0].seq;
        page = await read(`?before_seq=${before}`);
        if (!page || epoch !== generation.current) return;
        if (!page.comments.length || page.comments[0].seq >= before) throw new Error('评论分页未前进');
        snapshot = [...page.comments, ...snapshot];
      }
      if (epoch === generation.current && version === mutation.current) {
        loaded.current = true;
        const count = last ? snapshot.filter((row) => row.seq > last).length : 0;
        const nextKey = commentsDigest(snapshot);
        if (nextKey !== rowsKey.current) {
          records.current = snapshot;
          rowsKey.current = nextKey;
          setRows(snapshot);
        }
        setOlder(page.has_more);
        if (count) setAdded((old) => old + count);
      }
    } catch (failure) { if (epoch === generation.current) setError(failure.message); }
    finally {
      if (epoch === generation.current) {
        polling.current = false;
        setLoading(false);
      }
    }
  }, [read]);
  useEffect(() => {
    if (!active) return undefined;
    generation.current += 1;
    return () => {
      generation.current += 1;
      polling.current = false;
      requests.current.forEach((request) => request.abort());
    };
  }, [active, revision, path]);
  usePoll({
    enabled: active,
    intervalMs: 5000,
    deps: [path, revision],
    first: () => pollComments(!loaded.current),
    poll: () => pollComments(false),
  });
  const reload = useCallback(() => {
    loaded.current = false;
    setRevision((v) => v + 1);
  }, []);
  return { rows, loading: active && loading, older, error, added, loadOlder, merge, remove, reload };
}
