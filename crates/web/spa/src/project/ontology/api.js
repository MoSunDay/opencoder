import { apiDel, apiGet, apiPost, apiPut } from '../../api.js';

function scopePath(collection, id) {
  return `/api/project/${encodeURIComponent(collection)}/${encodeURIComponent(id)}/ontology-changes`;
}

function queryString(params) {
  const qs = new URLSearchParams();
  Object.entries(params).forEach(([key, value]) => {
    if (value !== undefined && value !== null && value !== '') {
      qs.set(key, String(value));
    }
  });
  const text = qs.toString();
  return text ? `?${text}` : '';
}

export function fetchScopeOntologyChanges(
  collection,
  id,
  { includeArchived = false, includeAdjacent = true, signal } = {},
) {
  const qs = queryString({
    include_archived: includeArchived ? 'true' : 'false',
    include_adjacent: includeAdjacent ? 'true' : 'false',
  });
  return apiGet(`${scopePath(collection, id)}${qs}`, { signal });
}

export function recordScopeOntologyChanges(collection, id, body) {
  return apiPost(scopePath(collection, id), body);
}

export function deleteScopeOntologyChange(collection, id, changeId) {
  return apiDel(`${scopePath(collection, id)}/${encodeURIComponent(changeId)}`);
}

export function setScopeOntologyStatus(collection, id, { skipped, note = '' }) {
  return apiPut(
    `/api/project/${encodeURIComponent(collection)}/${encodeURIComponent(id)}/ontology-status`,
    { skipped: Boolean(skipped), note },
  );
}

export function fetchGlobalOntologyConflicts({
  goalId,
  initiativeId,
  envKey,
  includeArchived = false,
  includeAdjacent = true,
  signal,
} = {}) {
  const qs = queryString({
    goal_id: goalId,
    initiative_id: initiativeId,
    env_key: envKey,
    include_archived: includeArchived ? 'true' : 'false',
    include_adjacent: includeAdjacent ? 'true' : 'false',
  });
  return apiGet(`/api/project/ontology-conflicts${qs}`, { signal });
}

export function preflightOntologyConflicts(body) {
  return apiPost('/api/project/ontology-conflicts/check', body);
}

export async function fetchOntologyCatalogChoices(envKey = 'debug', { signal } = {}) {
  const base = `/api/ontology/envs/${encodeURIComponent(envKey)}`;
  const [entityTypesResp, relTypesResp, relsResp] = await Promise.all([
    apiGet(`${base}/entity-types`, { signal }),
    apiGet(`${base}/relationship-types`, { signal }),
    apiGet(`${base}/relationships`, { signal }),
  ]);
  const entities = [];
  let offset = 0;
  const limit = 500;
  for (let page = 0; page < 20; page += 1) {
    const resp = await apiGet(`${base}/entities?offset=${offset}&limit=${limit}`, { signal });
    const items = Array.isArray(resp?.items) ? resp.items : [];
    entities.push(...items);
    if (items.length < limit) break;
    offset += items.length;
  }
  return {
    entityTypes: Array.isArray(entityTypesResp?.items) ? entityTypesResp.items : [],
    relationshipTypes: Array.isArray(relTypesResp?.items) ? relTypesResp.items : [],
    entities,
    relationships: Array.isArray(relsResp?.items) ? relsResp.items : [],
  };
}
