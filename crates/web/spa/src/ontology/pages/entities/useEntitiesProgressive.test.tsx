// @vitest-environment jsdom
import "../../testSetup";
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearResourceCache } from "../../cache/resourceCache";
import type { Entity, EntityType } from "../../types";
import { useEntitiesProgressive } from "./useEntitiesProgressive";

const apiMock = vi.hoisted(() => ({
  entityPage: vi.fn(), entityTypes: vi.fn(), relationships: vi.fn(), relationshipTypes: vi.fn(), directoriesTree: vi.fn(),
}));
vi.mock("../../api", () => ({ api: apiMock }));

const entity = (id: string): Entity => ({ id, env_num: 1, entity_type_id: "type", name: id, description: "", revision: 1, is_deleted: false });
const entityType: EntityType = { id: "type", env_num: 1, type_key: "type", name: "能力", description: "", is_system: false, revision: 1, is_deleted: false };
const ids = (items: Entity[]) => items.map((item) => item.id);

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

async function loaded() {
  const hook = renderHook(() => useEntitiesProgressive("debug"));
  await waitFor(() => expect(hook.result.current.catalogReady).toBe(true));
  expect(hook.result.current.loading).toBe(false);
  return hook;
}

describe("useEntitiesProgressive reload", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    clearResourceCache();
    apiMock.entityPage.mockResolvedValue({ items: [entity("old-1"), entity("old-2")] });
    apiMock.entityTypes.mockResolvedValue({ items: [entityType] });
    apiMock.relationships.mockResolvedValue({ items: [] });
    apiMock.relationshipTypes.mockResolvedValue({ items: [] });
    apiMock.directoriesTree.mockResolvedValue({ root_id: "root", items: [] });
  });

  it("keeps the displayed rows while the new first page is pending, then replaces them", async () => {
    const hook = await loaded();
    expect(ids(hook.result.current.items)).toEqual(["old-1", "old-2"]);

    const next = deferred<{ items: Entity[] }>();
    apiMock.entityPage.mockReturnValueOnce(next.promise);
    let pending!: Promise<void>;
    await act(async () => { pending = hook.result.current.reload(); });

    expect(hook.result.current.loading).toBe(true);
    expect(ids(hook.result.current.items)).toEqual(["old-1", "old-2"]);
    expect(hook.result.current.types).toEqual([entityType]);

    await act(async () => { next.resolve({ items: [entity("new-1")] }); await pending; });

    expect(hook.result.current.loading).toBe(false);
    expect(ids(hook.result.current.items)).toEqual(["new-1"]);
    expect(hook.result.current.error).toBe("");
  });

  it("keeps the old rows and reports the error when the reload fails", async () => {
    const hook = await loaded();
    apiMock.entityPage.mockRejectedValueOnce(new Error("实体服务暂不可用"));

    await act(async () => { await hook.result.current.reload(); });

    expect(hook.result.current.loading).toBe(false);
    expect(ids(hook.result.current.items)).toEqual(["old-1", "old-2"]);
    expect(hook.result.current.error).toBe("实体服务暂不可用");
  });
});
