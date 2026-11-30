import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../api";
import { loadResource, resourceKey } from "../../cache/resourceCache";
import { appendEntities } from "../../entityList";
import type { Entity, EntityType, GraphResponse } from "../../types";
import {
  correctSelection, correctSelectionTypes, initialSelection, type ObservationSelection, type SelectionMetadata,
} from "./observationSelection";

export type ObservationMetadata = SelectionMetadata;
const EMPTY_METADATA: SelectionMetadata = { entities: [], entityTypes: [], relationships: [], relationshipTypes: [] };
const EMPTY_GRAPH: GraphResponse = { nodes: [], edges: [], available_relationship_type_ids: [] };
const FIRST_PAGE = 100;
const PAGE_SIZE = 500;
const message = (reason: unknown, fallback: string) => (reason instanceof Error ? reason.message : fallback);

/** Entity types come from the shared cache so the type filters render on the first frame. */
function requestEntityTypes(env: string, force: boolean): Promise<EntityType[]> {
  return loadResource(resourceKey(env, "entity-types", true), () => api.entityTypes(env, true), { force })
    .then((result) => result.items.filter((item) => !item.is_deleted));
}

/** Publish every entity page as it arrives so a large catalog can be browsed before its last page. */
async function requestEntities(env: string, publish: (items: Entity[]) => void, current: () => boolean): Promise<Entity[]> {
  let items: Entity[] = [];
  // The server applies LIMIT/OFFSET, so the cursor advances by what the page actually held;
  // stepping by PAGE_SIZE after the shorter first page would skip rows 100..499.
  for (let offset = 0; ; ) {
    const limit = offset === 0 ? FIRST_PAGE : PAGE_SIZE;
    const page = await api.entityPage(env, { offset, limit });
    items = appendEntities(items, page.items);
    if (page.items.length && current()) publish(page.items);
    if (page.items.length < limit) return items;
    offset += page.items.length;
  }
}

/**
 * The owning component is keyed by ENV; no cache or selection crosses that boundary.
 *
 * Phase A loads the entity types (shared cache) and marks `metadataReady`, which is enough to
 * restore a saved scope and request the topology. Phase B appends every entity page plus the
 * relationships and relationship types; once `catalogReady`, the selection is corrected against
 * the complete catalog. Topology requests never wait for phase B. Every loader is callable
 * directly (not only from effects), so `await refresh()` resolves inside an async `act`.
 */
export function useGraphObservation(env: string, expandNeighbors = false, active = true) {
  const [selection, setSelection] = useState(initialSelection);
  const [metadata, setMetadata] = useState<SelectionMetadata>(EMPTY_METADATA);
  const [data, setData] = useState(EMPTY_GRAPH);
  const [appliedSelection, setAppliedSelection] = useState<ObservationSelection>();
  const [metadataReady, setMetadataReady] = useState(false);
  const [catalogReady, setCatalogReady] = useState(false);
  const [catalogLoading, setCatalogLoading] = useState(true);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [metadataError, setMetadataError] = useState("");
  const typesRef = useRef<Promise<EntityType[]>>();
  /** Synchronous mirror of `metadata` for async code that runs before React re-renders. */
  const catalogRef = useRef<SelectionMetadata>(EMPTY_METADATA);
  const catalogGeneration = useRef(0);
  const requestRef = useRef(0);
  const mountedRef = useRef(false);
  const latest = useRef({ selection, metadataReady });
  latest.current = { selection, metadataReady };

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; requestRef.current += 1; catalogGeneration.current += 1; };
  }, []);

  const loadCatalog = useCallback(async (force: boolean): Promise<SelectionMetadata | undefined> => {
    const request = ++catalogGeneration.current;
    const current = () => mountedRef.current && request === catalogGeneration.current;
    setCatalogReady(false); setCatalogLoading(true); setMetadataError("");
    try {
      typesRef.current = requestEntityTypes(env, force);
      const entityTypes = await typesRef.current;
      if (!current()) return undefined;
      catalogRef.current = { ...catalogRef.current, entityTypes };
      setMetadata(catalogRef.current);
      setMetadataReady(true);
      const publish = (items: Entity[]) => {
        if (!current()) return;
        catalogRef.current = { ...catalogRef.current, entities: appendEntities(catalogRef.current.entities, items) };
        setMetadata(catalogRef.current);
      };
      const [entities, relationships, relationshipTypes] = await Promise.all([
        requestEntities(env, publish, current),
        api.relationships(env),
        loadResource(resourceKey(env, "relationship-types"), () => api.relationshipTypes(env), { force }),
      ]);
      if (!current()) return undefined;
      catalogRef.current = { entities, entityTypes, relationships: relationships.items, relationshipTypes: relationshipTypes.items };
      setMetadata(catalogRef.current);
      setCatalogReady(true);
      return catalogRef.current;
    } catch (reason) {
      if (current()) setMetadataError(message(reason, "观测范围加载失败"));
      return undefined;
    } finally {
      if (current()) setCatalogLoading(false);
    }
  }, [env]);

  useEffect(() => { void loadCatalog(false); }, [loadCatalog]);

  /** Phase B may finish after the user already changed the scope: correct it against the full catalog. */
  useEffect(() => {
    if (!catalogReady) return;
    const next = correctSelection(latest.current.selection, catalogRef.current, expandNeighbors);
    if (next === latest.current.selection) return;
    requestRef.current += 1;
    setSelection(next);
  }, [catalogReady, expandNeighbors]);

  const reload = useCallback(async () => {
    if (!mountedRef.current) return;
    const request = ++requestRef.current;
    const current = () => mountedRef.current && request === requestRef.current;
    let correcting = false;
    setLoading(true); setError("");
    try {
      if (!active || !typesRef.current) return;
      const next = correctSelectionTypes(latest.current.selection, await typesRef.current);
      if (!current()) return;
      if (next !== latest.current.selection) { correcting = true; setSelection(next); return; }
      if (!next.entityTypeIds.length || !next.centerIds.length) { setData(EMPTY_GRAPH); return; }
      const graph = await api.graph(env, {
        entityTypeIds: next.entityTypeIds, centerIds: next.centerIds, upstreamDepth: next.upstreamDepth, downstreamDepth: next.downstreamDepth,
        ...(expandNeighbors ? { expandNeighbors: true } : {}),
        ...(next.relationshipTypeIds.length ? { relationshipTypeIds: next.relationshipTypeIds } : {}),
      });
      if (!current()) return;
      setData(graph);
      setAppliedSelection({ ...next });
    } catch (reason) {
      if (!current()) return;
      if (latest.current.metadataReady) setError(message(reason, "拓扑加载失败"));
      else setMetadataError(message(reason, "观测范围加载失败"));
    } finally {
      if (current() && !correcting) setLoading(false);
    }
  }, [env, selection, expandNeighbors, active]);

  useEffect(() => {
    void reload();
    return () => { requestRef.current += 1; };
  }, [reload]);

  /**
   * Force both phases and the topology. Resolves once the catalog has been reloaded
   * and the topology re-requested; when the selection had to be corrected, the
   * effect triggered by `setSelection` performs that request after `refresh` returns.
   */
  const refresh = useCallback(async () => {
    const catalog = await loadCatalog(true);
    if (!catalog) return;
    const previous = latest.current.selection;
    const next = correctSelection(previous, catalog, expandNeighbors);
    if (next !== previous) { requestRef.current += 1; setSelection(next); return; }
    await reload();
  }, [loadCatalog, reload, expandNeighbors]);

  const changeSelection = (patch: Partial<ObservationSelection>) => {
    requestRef.current += 1;
    setLoading(true);
    setSelection((previous) => {
      const next = { ...previous, ...patch };
      const known = catalogRef.current;
      // Before the type table arrives nothing can be validated; keep the choice instead of clearing it.
      if (!patch.entityTypeIds || !known.entityTypes.length) return next;
      return catalogReady ? correctSelection(next, known, expandNeighbors) : correctSelectionTypes(next, known.entityTypes);
    });
  };
  return { ...metadata, selection, appliedSelection, metadataReady, catalogReady, catalogLoading, data, loading, error, metadataError, refresh, changeSelection };
}
