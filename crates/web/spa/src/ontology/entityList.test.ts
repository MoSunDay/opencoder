import { describe, expect, it } from "vitest";
import { appendEntities } from "./entityList";
import type { Entity } from "./types";

const entity = (id: string): Entity => ({ id, env_num: 1, entity_type_id: "type", name: id, description: "", revision: 1, is_deleted: false });
const ids = (items: Entity[]) => items.map((item) => item.id);

describe("appendEntities", () => {
  it("appends unseen entities in order and drops ids already shown", () => {
    const previous = [entity("a"), entity("b")];
    const merged = appendEntities(previous, [entity("b"), entity("c"), entity("a"), entity("d")]);
    expect(ids(merged)).toEqual(["a", "b", "c", "d"]);
    expect(merged.slice(0, 2)).toEqual(previous);
    expect(ids(previous)).toEqual(["a", "b"]);
  });

  it("returns the previous reference when nothing is incoming", () => {
    const previous = [entity("a")];
    expect(appendEntities(previous, [])).toBe(previous);
    expect(appendEntities([], [])).toEqual([]);
  });

  it("keeps the previous rows when every incoming id was already shown", () => {
    const previous = [entity("a"), entity("b")];
    expect(ids(appendEntities(previous, [entity("b"), entity("a")]))).toEqual(["a", "b"]);
  });
});
