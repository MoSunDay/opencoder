/**
 * Module-level read cache for ontology catalog resources.
 *
 * Keys are `${env}:${name}[:flags]`. Values are shared across pages; writes
 * invalidate by prefix. A failed fetch is never cached, and an invalidated
 * in-flight request cannot write its stale result back.
 */
const resolved = new Map<string, { value: unknown }>();
const inflight = new Map<string, Promise<unknown>>();
const versions = new Map<string, number>();

export type LoadOptions = { force?: boolean };

export const resourceKey = (env: string, name: string, ...flags: (string | number | boolean)[]) => [env, name, ...flags].join(":");

/** Return the cached value without starting a request. */
export function peekResource<T>(key: string): T | undefined {
  return resolved.get(key)?.value as T | undefined;
}

/**
 * Load a resource: join an in-flight request, else reuse the cached value
 * unless `force` is set. Concurrent callers therefore share one request.
 */
export function loadResource<T>(key: string, fetcher: () => Promise<T>, options: LoadOptions = {}): Promise<T> {
  const pending = inflight.get(key);
  if (pending) return pending as Promise<T>;
  if (!options.force) {
    const cached = resolved.get(key);
    if (cached) return Promise.resolve(cached.value as T);
  }
  const version = versions.get(key) ?? 0;
  const request = fetcher().then(
    (value) => {
      if ((versions.get(key) ?? 0) === version) resolved.set(key, { value });
      return value;
    },
    (reason: unknown) => { throw reason; },
  );
  inflight.set(key, request);
  const clear = () => { if (inflight.get(key) === request) inflight.delete(key); };
  void request.then(clear, clear);
  return request;
}

/** Drop every cached or in-flight entry whose key starts with the prefix. */
export function invalidateResource(prefix: string) {
  for (const key of [...new Set([...resolved.keys(), ...inflight.keys()])]) {
    if (!key.startsWith(prefix)) continue;
    resolved.delete(key);
    inflight.delete(key);
    versions.set(key, (versions.get(key) ?? 0) + 1);
  }
}

/** Invalidate the named resources of one environment, ignoring flags. */
export function invalidateEnv(env: string, ...names: string[]) {
  for (const name of names) invalidateResource(`${env}:${name}`);
}

/** Drop all cached resources of one environment. */
export function clearEnv(env: string) {
  invalidateResource(`${env}:`);
}

/** Test seam: drop every entry regardless of environment. */
export function clearResourceCache() {
  resolved.clear();
  inflight.clear();
  versions.clear();
}
