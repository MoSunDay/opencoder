// Pure-functional on-demand detail loader for records stripped by
// `/api/project/overview?view=summary` (`draft` on todos, `detail_md` on
// goals/initiatives). Keeps a bounded in-memory cache keyed by record version.

import { useEffect, useState } from 'react';
import { apiGet } from '../api.js';

const MAX_CACHE_ENTRIES = 128;
const detailCache = new Map();

function cacheKey(collection, id, updatedAt) {
  return `${collection}:${id}:${updatedAt ?? ''}`;
}

function writeCache(key, value) {
  if (detailCache.has(key)) detailCache.delete(key);
  detailCache.set(key, value);
  while (detailCache.size > MAX_CACHE_ENTRIES) {
    const oldest = detailCache.keys().next().value;
    detailCache.delete(oldest);
  }
}

export function invalidateRecordDetail(collection, id) {
  const prefix = `${collection}:${id}:`;
  for (const key of [...detailCache.keys()]) {
    if (key.startsWith(prefix)) detailCache.delete(key);
  }
}

export function useRecordDetail({ collection, id, record, needsFetch }) {
  const key = id && record ? cacheKey(collection, id, record.updated_at) : '';
  const cached = key && needsFetch ? detailCache.get(key) : null;
  const [fetched, setFetched] = useState(null);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    if (!id || !record || !needsFetch) {
      setFetched(null);
      setLoading(false);
      return undefined;
    }
    const hit = detailCache.get(key);
    if (hit) {
      setFetched({ key, data: hit });
      setLoading(false);
      return undefined;
    }
    const ctrl = new AbortController();
    let active = true;
    setLoading(true);
    apiGet(`/api/project/${collection}/${encodeURIComponent(id)}`, { signal: ctrl.signal })
      .then((data) => {
        if (!active || !data) return;
        writeCache(key, data);
        setFetched({ key, data });
      })
      .catch(() => {})
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
      ctrl.abort();
    };
  }, [collection, id, key, needsFetch]);

  if (!record) return { record: null, loading: false };
  if (!needsFetch) return { record, loading: false };
  const extra = cached || (fetched && fetched.key === key ? fetched.data : null);
  return {
    record: extra ? { ...record, ...extra } : record,
    loading: loading && !extra,
  };
}
