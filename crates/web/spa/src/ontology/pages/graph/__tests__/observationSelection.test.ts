// @vitest-environment jsdom
import "../../../testSetup";
import { describe, expect, it } from "vitest";
import type { Entity, EntityType, GraphResponse, RelationshipType } from "../../../types";
import { centersDisconnected, correctSelection, correctSelectionTypes, initialSelection, type SelectionMetadata } from "../observationSelection";

const graph = (ids: string[], pairs: Array<[string, string]>) => ({
  nodes: ids.map((id) => ({ id, env_num: 1, entity_type_id: "type", name: id,
    description: "", revision: 1, is_deleted: false })),
  edges: pairs.map(([source_entity_id, target_entity_id], index) => ({
    id: String(index), env_num: 1, relationship_type_id: "link", source_entity_id, target_entity_id,
    description: "", revision: 1, is_deleted: false, is_pinned: false,
  })),
  available_relationship_type_ids: [],
}) satisfies GraphResponse;

describe("centersDisconnected", () => {
  it("finds connected centers through visible intermediate nodes", () => {
    expect(centersDisconnected(graph(["a", "b", "c"], [["a", "b"], ["b", "c"]]), ["a", "c"])).toBe(false);
  });

  it("reports distinct visible components, including centers with no visible edges", () => {
    expect(centersDisconnected(graph(["a", "b", "c"], [["a", "b"]]), ["a", "c"])).toBe(true);
    expect(centersDisconnected(graph(["a", "c"], []), ["a", "c"])).toBe(true);
  });

  it("does not count directory containment as a platform path", () => {
    const data = graph(["root", "a", "b"], [["root", "a"], ["root", "b"]]);
    data.edges.forEach((edge) => { edge.relationship_type_id = "contains"; });
    expect(centersDisconnected(data, ["a", "b"])).toBe(false);
    expect(centersDisconnected(data, ["a", "b"], new Set(["contains"]))).toBe(true);
  });

  it("does not claim a path is missing for one or absent centers", () => {
    expect(centersDisconnected(graph(["a"], []), ["a"])).toBe(false);
    expect(centersDisconnected(graph(["a"], []), ["a", "missing"])).toBe(false);
  });
});

const entityType = (id: string): EntityType => ({ id, env_num: 1, type_key: id, name: id, description: "", is_system: false, revision: 1, is_deleted: false });
const entity = (id: string, entity_type_id: string): Entity => ({ id, env_num: 1, entity_type_id, name: id, description: "", revision: 1, is_deleted: false });
const relationshipType = (id: string, source_entity_type_id?: string, target_entity_type_ids: string[] = []): RelationshipType => ({
  id, env_num: 1, type_key: id, name: id, description: "", is_directory_membership: false, is_system: false,
  source_entity_type_id, target_entity_type_ids, revision: 1, is_deleted: false,
});
const metadata: SelectionMetadata = {
  entities: [entity("a", "service"), entity("b", "service")], entityTypes: [entityType("service")], relationships: [],
  relationshipTypes: [relationshipType("calls", "service", ["service"]), relationshipType("depends", "other", ["other"])],
};

describe("selection correction", () => {
  it("keeps the reference while nothing became invalid", () => {
    const selection = { ...initialSelection(), entityTypeIds: ["service"], centerIds: ["a"], relationshipTypeIds: ["calls"] };
    expect(correctSelectionTypes(selection, metadata.entityTypes)).toBe(selection);
    expect(correctSelection(selection, metadata, false)).toBe(selection);
  });

  it("phase A prunes only entity types and keeps centers and relationship types", () => {
    const selection = { ...initialSelection(), entityTypeIds: ["service", "gone"], centerIds: ["a"], relationshipTypeIds: ["calls"] };
    expect(correctSelectionTypes(selection, metadata.entityTypes)).toEqual({ ...selection, entityTypeIds: ["service"] });
  });

  it("phase B prunes centers of unselected types and relationship types that are no longer candidates", () => {
    const selection = { ...initialSelection(), entityTypeIds: ["service"], centerIds: ["a", "missing"], relationshipTypeIds: ["calls", "depends"] };
    expect(correctSelection(selection, metadata, false)).toEqual({ ...selection, centerIds: ["a"], relationshipTypeIds: ["calls"] });
  });

  it("keeps every existing relationship type while expanding neighbors", () => {
    const selection = { ...initialSelection(), entityTypeIds: ["service"], centerIds: ["a"], relationshipTypeIds: ["depends"] };
    expect(correctSelection(selection, metadata, true)).toBe(selection);
  });
});
