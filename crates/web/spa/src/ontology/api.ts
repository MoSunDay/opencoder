import { apiJson } from "../api.js";
import { appendEntities } from "./entityList";
import type { AttributeDefinition, CatalogManagement, Directory, Entity, EntityType, EntityTypeAction, FreshnessPolicy, FreshnessReview, FreshnessRun, FreshnessReviewOutcome, GraphAspect, GraphResponse, Relationship, RelationshipType, RelationshipTypeCreate, RelationshipTypeUpdate, Session } from "./types";

const ROOT = "/api/ontology";
export class ApiError extends Error { constructor(message: string, readonly status: number, readonly code: string) { super(message); } }
async function request<T>(path: string, init?: RequestInit): Promise<T> {
  try {
    return await apiJson(init?.method ?? "GET", `${ROOT}${path}`, init?.body ? JSON.parse(String(init.body)) : undefined) as T;
  } catch (error) {
    const failure = error as Error & { status?: number; body?: { code?: string } };
    throw new ApiError(failure.message, failure.status ?? 0, failure.body?.code ?? "request_failed");
  }
}
const envPath = (env: string) => `/envs/${encodeURIComponent(env)}`;
export type GraphQuery = {
  centerIds?: string[];
  depth?: number;
  upstreamDepth?: number;
  downstreamDepth?: number;
  entityTypeIds?: string[];
  relationshipTypeIds?: string[];
  expandNeighbors?: boolean;
};
export const graphPath = (env: string, query: GraphQuery = {}) => {
  const params = new URLSearchParams();
  for (const id of new Set(query.centerIds ?? [])) params.append("center", id);
  if (query.depth !== undefined) params.set("depth", String(query.depth));
  if (query.upstreamDepth !== undefined) params.set("upstream_depth", String(query.upstreamDepth));
  if (query.downstreamDepth !== undefined) params.set("downstream_depth", String(query.downstreamDepth));
  for (const id of query.entityTypeIds ?? []) params.append("entity_type_id", id);
  for (const id of query.relationshipTypeIds ?? []) params.append("relationship_type_id", id);
  if (query.expandNeighbors) params.set("expand_neighbors", "true");
  return `${envPath(env)}/graph?${params}`;
};
export type FreshnessRunsQuery = { includeDeleted?: boolean; offset?: number; limit?: number; policyId?: string };
export const freshnessRunsPath = (env: string, query: FreshnessRunsQuery = {}) => {
  const params = new URLSearchParams();
  if (query.includeDeleted) params.set("include_deleted", "true");
  if (query.offset !== undefined) params.set("offset", String(query.offset));
  if (query.limit !== undefined) params.set("limit", String(query.limit));
  if (query.policyId) params.set("policy_id", query.policyId);
  const suffix = params.toString();
  return `${envPath(env)}/freshness/runs${suffix ? `?${suffix}` : ""}`;
};
export const api = {
  session: () => request<Session>("/session"),
  entityTypes: (env: string, includeDeleted = false) => request<{ items: EntityType[] }>(`${envPath(env)}/entity-types?include_deleted=${includeDeleted}`),
  createEntityType: (env: string, value: object) => request<{ item: EntityType }>(`${envPath(env)}/entity-types`, { method: "POST", body: JSON.stringify(value) }),
  updateEntityType: (env: string, id: string, value: object) => request(`${envPath(env)}/entity-types/${id}`, { method: "PATCH", body: JSON.stringify(value) }),
  attributes: (env: string, typeId: string) => request<{ items: AttributeDefinition[] }>(`${envPath(env)}/entity-types/${typeId}/attributes`),
  createAttribute: (env: string, typeId: string, value: object) => request<{ item: AttributeDefinition }>(`${envPath(env)}/entity-types/${typeId}/attributes`, { method: "POST", body: JSON.stringify(value) }),
  updateAttribute: (env: string, id: string, value: object) => request(`${envPath(env)}/attributes/${id}`, { method: "PATCH", body: JSON.stringify(value) }),
  actions: (env: string, typeId: string, includeDeleted = false) => request<{ items: EntityTypeAction[] }>(`${envPath(env)}/entity-types/${typeId}/actions?include_deleted=${includeDeleted}`),
  createAction: (env: string, typeId: string, value: object) => request<{ item: EntityTypeAction }>(`${envPath(env)}/entity-types/${typeId}/actions`, { method: "POST", body: JSON.stringify(value) }),
  updateAction: (env: string, id: string, value: object) => request<{ item: EntityTypeAction }>(`${envPath(env)}/actions/${id}`, { method: "PATCH", body: JSON.stringify(value) }),
  relationshipTypes: (env: string, includeDeleted = false) => request<{ items: RelationshipType[] }>(`${envPath(env)}/relationship-types?include_deleted=${includeDeleted}`),
  createRelationshipType: (env: string, value: RelationshipTypeCreate) => request<{ item: RelationshipType }>(`${envPath(env)}/relationship-types`, { method: "POST", body: JSON.stringify(value) }),
  updateRelationshipType: (env: string, id: string, value: RelationshipTypeUpdate) => request(`${envPath(env)}/relationship-types/${id}`, { method: "PATCH", body: JSON.stringify(value) }),
  graphAspects: (env: string, includeDeleted = false) => request<{ items: GraphAspect[] }>(`${envPath(env)}/graph-aspects?include_deleted=${includeDeleted}`),
  createGraphAspect: (env: string, value: object) => request<{ item: GraphAspect }>(`${envPath(env)}/graph-aspects`, { method: "POST", body: JSON.stringify(value) }),
  updateGraphAspect: (env: string, id: string, value: object) => request<{ item: GraphAspect }>(`${envPath(env)}/graph-aspects/${id}`, { method: "PATCH", body: JSON.stringify(value) }),
  deleteGraphAspect: (env: string, id: string, expectedRevision: number) => request<{ item: GraphAspect }>(`${envPath(env)}/graph-aspects/${id}?expected_revision=${expectedRevision}`, { method: "DELETE" }),
  entityPage: (env: string, query: { offset?: number; limit?: number; includeDeleted?: boolean } = {}) => {
    const params = new URLSearchParams();
    params.set("limit", String(query.limit ?? 500));
    params.set("offset", String(query.offset ?? 0));
    params.set("include_deleted", String(query.includeDeleted ?? false));
    return request<{ items: Entity[] }>(`${envPath(env)}/entities?${params}`);
  },
  entities: async (env: string, includeDeleted = false) => {
    let items: Entity[] = [];
    for (let offset = 0; ; offset += 500) {
      const page = await api.entityPage(env, { offset, limit: 500, includeDeleted });
      items = appendEntities(items, page.items);
      if (page.items.length < 500) return { items };
    }
  },
  entity: (env: string, id: string) => request<{ item: Entity; attribute_definitions?: AttributeDefinition[]; structured_attributes: unknown[]; text_attributes?: { definition: AttributeDefinition; current?: { content_path?: string; format?: string; revision?: number; bytes?: number } }[]; actions?: EntityTypeAction[]; needs_completion?: boolean; management?: CatalogManagement | null }>(`${envPath(env)}/entities/${id}`),
  createEntity: (env: string, value: object) => request<{ item: Entity }>(`${envPath(env)}/entities`, { method: "POST", body: JSON.stringify(value) }),
  updateEntity: (env: string, id: string, value: object) => request<{ item: Entity }>(`${envPath(env)}/entities/${id}`, { method: "PATCH", body: JSON.stringify(value) }),
  setAttribute: (env: string, entity: string, attribute: string, value: object) => request(`${envPath(env)}/entities/${entity}/attributes/${attribute}`, { method: "PUT", body: JSON.stringify(value) }),
  relationships: (env: string, includeDeleted = false) => request<{ items: Relationship[] }>(`${envPath(env)}/relationships?include_deleted=${includeDeleted}`),
  createRelationship: (env: string, value: object) => request<{ item: Relationship }>(`${envPath(env)}/relationships`, { method: "POST", body: JSON.stringify(value) }),
  updateRelationship: (env: string, id: string, value: object) => request<{ item: Relationship }>(`${envPath(env)}/relationships/${id}`, { method: "PATCH", body: JSON.stringify(value) }),
  graph: (env: string, query: GraphQuery = {}) => request<GraphResponse>(graphPath(env, query)),
  setText: (env: string, entity: string, attribute: string, value: object) => request<{ revision: number }>(`${envPath(env)}/entities/${entity}/attributes/${attribute}/text`, { method: "PUT", body: JSON.stringify(value) }),
  textHistory: (env: string, entity: string, attribute: string) => request<{ items: Record<string, unknown>[] }>(`${envPath(env)}/entities/${entity}/attributes/${attribute}/text`),
  textContent: (env: string, entity: string, attribute: string, revision: number) => request<{ format: "md" | "html" | "nfs_path"; content: string; revision: number }>(`${envPath(env)}/entities/${entity}/attributes/${attribute}/text/${revision}`),
  setNfsPath: (env: string, entity: string, attribute: string, value: object) => request<{ revision: number }>(`${envPath(env)}/entities/${entity}/attributes/${attribute}/nfs-path`, { method: "PUT", body: JSON.stringify(value) }),
  directoriesTree: (env: string) => request<{ items: Directory[]; root_id: string }>(`${envPath(env)}/directories/tree?include_deleted=false`),
  createDirectory: (env: string, value: object) => request<{ item: Entity }>(`${envPath(env)}/directories/tree`, { method: "POST", body: JSON.stringify(value) }),
  updateDirectory: (env: string, id: string, value: object) => request<{ item: Entity }>(`${envPath(env)}/directories/${id}`, { method: "PATCH", body: JSON.stringify(value) }),
  moveDirectory: (env: string, id: string, parentId: string) => request<{ relationship: Relationship }>(`${envPath(env)}/directories/${id}/move`, { method: "PATCH", body: JSON.stringify({ parent_id: parentId }) }),
  freshnessPolicies: (env: string, includeDeleted = false) => request<{ items: FreshnessPolicy[] }>(`${envPath(env)}/freshness/policies?include_deleted=${includeDeleted}`),
  freshnessPolicy: (env: string, id: string) => request<{ item: FreshnessPolicy }>(`${envPath(env)}/freshness/policies/${id}`),
  createFreshnessPolicy: (env: string, value: object) => request<{ item: FreshnessPolicy }>(`${envPath(env)}/freshness/policies`, { method: "POST", body: JSON.stringify(value) }),
  updateFreshnessPolicy: (env: string, id: string, value: object) => request<{ revision: number }>(`${envPath(env)}/freshness/policies/${id}`, { method: "PATCH", body: JSON.stringify(value) }),
  triggerFreshnessRun: (env: string, policyId: string) => request<{ item: FreshnessRun }>(`${envPath(env)}/freshness/policies/${policyId}/runs`, { method: "POST" }),
  freshnessRuns: (env: string, query: FreshnessRunsQuery = {}) => request<{ items: FreshnessRun[] }>(freshnessRunsPath(env, query)),
  freshnessRun: (env: string, id: string) => request<{ item: FreshnessRun }>(`${envPath(env)}/freshness/runs/${id}`),
  freshnessReviews: (env: string, runId?: string) => request<{ items: FreshnessReview[] }>(`${envPath(env)}/freshness/reviews${runId ? `?run_id=${encodeURIComponent(runId)}` : ""}`),
  createFreshnessReview: (env: string, value: object) => request<FreshnessReviewOutcome>(`${envPath(env)}/freshness/reviews`, { method: "POST", body: JSON.stringify(value) }),
};
