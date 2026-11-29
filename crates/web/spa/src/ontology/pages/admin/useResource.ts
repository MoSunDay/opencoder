import { useCallback, useEffect, useRef, useState } from "react";
import { loadResource, peekResource } from "../../cache/resourceCache";

export type ResourceOptions = { cacheKey?: string };

/**
 * A failed refresh retains the last successful value; stale and unmounted requests cannot publish.
 * With a `cacheKey`, a cached value is returned on the first frame and revalidated in the
 * background (`refreshing`); `reload()` always forces a fresh request and writes the cache back.
 */
export function useResource<T>(scope: string, loader: () => Promise<T>, options: ResourceOptions = {}) {
  const { cacheKey } = options;
  const source = useRef(loader); source.current = loader;
  const generation = useRef(0);
  const [data, setData] = useState<T | undefined>(() => (cacheKey ? peekResource<T>(cacheKey) : undefined));
  const [loading, setLoading] = useState(() => (cacheKey ? peekResource<T>(cacheKey) === undefined : true));
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState("");

  const run = useCallback(async (background: boolean) => {
    const request = ++generation.current;
    const current = () => request === generation.current;
    if (background) setRefreshing(true);
    else { setLoading(true); setError(""); }
    try {
      const result = cacheKey
        ? await loadResource(cacheKey, source.current, { force: true })
        : await source.current();
      if (!current()) return;
      setData(result); setError("");
    } catch (reason) {
      if (current()) setError(reason instanceof Error ? reason.message : "加载失败");
    } finally {
      if (current()) { setLoading(false); setRefreshing(false); }
    }
  }, [cacheKey, scope]);

  const reload = useCallback(() => run(false), [run]);

  useEffect(() => {
    const cached = cacheKey ? peekResource<T>(cacheKey) : undefined;
    if (cached !== undefined) {
      setData(cached); setLoading(false);
      void run(true);
    } else {
      setData(undefined); setLoading(true); setError("");
      void run(false);
    }
    return () => { generation.current += 1; };
  }, [cacheKey, run]);
  return { data, loading, refreshing, error, reload };
}
