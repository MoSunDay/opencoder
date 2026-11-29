// @vitest-environment jsdom
import "../../../testSetup";
import { beforeEach, expect, it } from "vitest";
import type { EntityType } from "../../../types";
import { readObservation, writeObservation, validSelectionTypes } from "./observationMemory";
import { initialSelection } from "../observationSelection";

beforeEach(() => localStorage.clear());
it("isolates observation memory by ENV and rejects malformed state", () => {
  const selection = { ...initialSelection(), entityTypeIds: ["type"], centerIds: ["node"] };
  writeObservation("jy-hub", { mode: "aspect-test", selection });
  expect(readObservation("jy-hub")?.selection).toEqual(selection);
  expect(readObservation("debug")).toBeUndefined();
  localStorage.setItem("oc_ontology_observation:jy-hub", JSON.stringify({ mode: "aspect-test", selection: { ...selection, upstreamDepth: 99 } }));
  expect(readObservation("jy-hub")).toBeUndefined();
});
const entityType = (id: string, is_deleted = false): EntityType => ({ id, env_num: 1, type_key: id, name: id, description: "", is_system: false, revision: 1, is_deleted });
it("restores a saved scope from entity types alone and rejects deleted or unknown types", () => {
  expect(validSelectionTypes({ ...initialSelection(), entityTypeIds: ["type"], centerIds: ["node"], relationshipTypeIds: ["missing"] }, [entityType("type")])).toBe(true);
  expect(validSelectionTypes({ ...initialSelection(), entityTypeIds: ["deleted"] }, [entityType("deleted", true)])).toBe(false);
  expect(validSelectionTypes({ ...initialSelection(), entityTypeIds: ["gone"] }, [entityType("type")])).toBe(false);
  expect(validSelectionTypes(initialSelection(), [entityType("type")])).toBe(false);
});
