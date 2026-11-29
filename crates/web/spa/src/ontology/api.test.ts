import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "./api";
import type { Entity } from "./types";

const json = vi.hoisted(() => vi.fn<(method: string, path: string, body?: unknown) => Promise<unknown>>());
vi.mock("../api.js", () => ({ apiJson: json }));

const entity = (index: number): Entity => ({ id: `e${index}`, env_num: 1, entity_type_id: "type", name: `实体 ${index}`, description: "", revision: 1, is_deleted: false });
const firstPage = Array.from({ length: 500 }, (_, index) => entity(index));
const paths = () => json.mock.calls.map((call) => call[1]);

describe("api.entities", () => {
  beforeEach(() => { json.mockReset(); });

  it("merges every page and drops duplicate ids", async () => {
    json
      .mockResolvedValueOnce({ items: firstPage })
      .mockResolvedValueOnce({ items: [entity(0), entity(500)] });

    const { items } = await api.entities("debug", true);

    expect(items).toHaveLength(501);
    expect(items.map((item) => item.id)).toEqual([...firstPage.map((item) => item.id), "e500"]);
    expect(json).toHaveBeenCalledTimes(2);
    expect(json.mock.calls.map((call) => call[0])).toEqual(["GET", "GET"]);
    expect(paths()).toEqual([
      "/api/ontology/envs/debug/entities?limit=500&offset=0&include_deleted=true",
      "/api/ontology/envs/debug/entities?limit=500&offset=500&include_deleted=true",
    ]);
  });

  it("stops on a short page and honours the deleted flag", async () => {
    json.mockResolvedValueOnce({ items: [entity(1)] });

    expect((await api.entities("debug")).items.map((item) => item.id)).toEqual(["e1"]);
    expect(json).toHaveBeenCalledTimes(1);
    expect(paths()).toEqual(["/api/ontology/envs/debug/entities?limit=500&offset=0&include_deleted=false"]);
  });

  it("encodes the environment segment", async () => {
    json.mockResolvedValueOnce({ items: [] });

    expect((await api.entities("a b")).items).toEqual([]);
    expect(paths()).toEqual(["/api/ontology/envs/a%20b/entities?limit=500&offset=0&include_deleted=false"]);
  });
});
