import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearResourceCache, invalidateEnv, invalidateResource, loadResource, peekResource, resourceKey } from "./resourceCache";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

beforeEach(clearResourceCache);

describe("resource cache", () => {
  it("shares one in-flight request and reuses the resolved value", async () => {
    const fetcher = vi.fn(async () => ({ items: [1] }));
    const [first, second] = await Promise.all([loadResource("debug:entity-types", fetcher), loadResource("debug:entity-types", fetcher)]);
    expect(first).toEqual(second);
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(await loadResource("debug:entity-types", fetcher)).toEqual({ items: [1] });
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(peekResource<{ items: number[] }>("debug:entity-types")).toEqual({ items: [1] });
  });

  it("forces a fresh fetch while still joining an in-flight request", async () => {
    const fetcher = vi.fn(async () => ({ revision: 1 }));
    await loadResource("debug:entity-types", fetcher);
    expect(await loadResource("debug:entity-types", async () => ({ revision: 2 }), { force: true })).toEqual({ revision: 2 });
    const pending = deferred<{ revision: number }>();
    const fetch = vi.fn(() => pending.promise);
    const first = loadResource("debug:entity-types", fetch, { force: true });
    const second = loadResource("debug:entity-types", fetch, { force: true });
    expect(fetch).toHaveBeenCalledTimes(1);
    pending.resolve({ revision: 3 });
    expect(await first).toEqual(await second);
  });

  it("does not cache failures and lets the next call retry", async () => {
    const failing = vi.fn(async () => { throw new Error("boom"); });
    await expect(loadResource("debug:entity-types", failing)).rejects.toThrow("boom");
    expect(peekResource("debug:entity-types")).toBeUndefined();
    expect(await loadResource("debug:entity-types", async () => "ok")).toBe("ok");
    expect(failing).toHaveBeenCalledTimes(1);
  });

  it("invalidates by prefix and environment without touching other keys", async () => {
    await loadResource(resourceKey("debug", "entity-types", true), async () => "a");
    await loadResource(resourceKey("debug", "entity-types", false), async () => "b");
    await loadResource(resourceKey("other", "entity-types", true), async () => "c");
    invalidateResource("debug:entity-types");
    expect(peekResource("debug:entity-types:true")).toBeUndefined();
    expect(peekResource("debug:entity-types:false")).toBeUndefined();
    expect(peekResource("other:entity-types:true")).toBe("c");
    await loadResource("debug:relationship-types", async () => "r");
    invalidateEnv("debug", "relationship-types");
    expect(peekResource("debug:relationship-types")).toBeUndefined();
  });

  it("does not write back an in-flight value that was invalidated", async () => {
    const pending = deferred<string>();
    const request = loadResource("debug:entities", () => pending.promise);
    invalidateResource("debug:entities");
    pending.resolve("stale");
    expect(await request).toBe("stale");
    expect(peekResource("debug:entities")).toBeUndefined();
  });
});
