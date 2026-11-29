import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../api";
import { appendEntities } from "../../entityList";
import { loadResource, resourceKey } from "../../cache/resourceCache";
import type { Directory, Entity, EntityType, Relationship, RelationshipType } from "../../types";

const FIRST_PAGE = 100;
const PAGE_SIZE = 500;
const EMPTY_CATALOG = { relationships: [], relationshipTypes: [], directories: [], rootId: "" };
type Catalog = { relationships: Relationship[]; relationshipTypes: RelationshipType[]; directories: Directory[]; rootId: string };
const message = (reason: unknown, fallback: string) => (reason instanceof Error ? reason.message : fallback);

export type EntitiesProgressive = {
  items: Entity[]; types: EntityType[]; relationships: Relationship[]; relationshipTypes: RelationshipType[];
  directories: Directory[]; rootId: string; loading: boolean; loadingMore: boolean; catalogReady: boolean;
  error: string; moreError: string; catalogError: string; hasMore: boolean;
  reload: () => Promise<void>; resume: () => void; retryCatalog: () => void;
};

/**
 * Phase A renders the first entity page as soon as the type table resolves;
 * phase B appends the remaining pages and loads relationships + directories in
 * the background. A failed later page keeps the rows already shown.
 * A reload keeps the displayed rows, types and catalog until the first page
 * arrives and replaces them; a failed reload keeps the old rows and shows the Alert.
 */
export function useEntitiesProgressive(env: string): EntitiesProgressive {
  const [items, setItems] = useState<Entity[]>([]);
  const [types, setTypes] = useState<EntityType[]>([]);
  const [catalog, setCatalog] = useState<Catalog>(EMPTY_CATALOG);
  const [catalogReady, setCatalogReady] = useState(false);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState("");
  const [moreError, setMoreError] = useState("");
  const [catalogError, setCatalogError] = useState("");
  const [hasMore, setHasMore] = useState(false);
  const generation = useRef(0);
  const offset = useRef(FIRST_PAGE);

  const loadRest = useCallback(async (request: number) => {
    const current = () => generation.current === request;
    setLoadingMore(true); setMoreError("");
    try {
      let cursor = offset.current;
      while (current()) {
        const page = await api.entityPage(env, { offset: cursor, limit: PAGE_SIZE, includeDeleted: true });
        if (!current()) return;
        setItems((previous) => appendEntities(previous, page.items));
        offset.current = cursor + page.items.length;
        if (page.items.length < PAGE_SIZE) { setHasMore(false); break; }
        cursor += PAGE_SIZE;
      }
    } catch (reason) {
      if (current()) setMoreError(message(reason, "其余实体加载失败"));
    } finally { if (current()) setLoadingMore(false); }
  }, [env]);

  const loadCatalog = useCallback(async (request: number, force: boolean) => {
    const current = () => generation.current === request;
    setCatalogError("");
    try {
      const [relationships, relationshipTypes, directories] = await Promise.all([
        api.relationships(env),
        loadResource(resourceKey(env, "relationship-types", true), () => api.relationshipTypes(env, true), { force }),
        loadResource(resourceKey(env, "directories"), () => api.directoriesTree(env), { force }),
      ]);
      if (!current()) return;
      setCatalog({ relationships: relationships.items, relationshipTypes: relationshipTypes.items, directories: directories.items, rootId: directories.root_id });
      setCatalogReady(true);
    } catch (reason) {
      if (current()) setCatalogError(message(reason, "目录信息加载失败"));
    }
  }, [env]);

  /** One generation per run; a reload or an unmount invalidates every pending continuation. */
  const load = useCallback(async (force: boolean) => {
    const request = ++generation.current;
    const current = () => generation.current === request;
    setLoading(true); setError(""); setMoreError(""); setCatalogError(""); setHasMore(false);
    setCatalogReady(false); offset.current = FIRST_PAGE;
    const catalogRequest = loadCatalog(request, force);
    try {
      const [typeResult, first] = await Promise.all([
        loadResource(resourceKey(env, "entity-types", true), () => api.entityTypes(env, true), { force }),
        api.entityPage(env, { offset: 0, limit: FIRST_PAGE, includeDeleted: true }),
      ]);
      if (!current()) return;
      setTypes(typeResult.items); setItems(first.items); setLoading(false);
      if (first.items.length < FIRST_PAGE) { await catalogRequest; return; }
      setHasMore(true);
      await Promise.all([loadRest(request), catalogRequest]);
    } catch (reason) {
      if (current()) { setError(message(reason, "实体加载失败")); setLoading(false); }
    }
  }, [env, loadCatalog, loadRest]);

  useEffect(() => {
    void load(false);
    return () => { generation.current += 1; };
  }, [load]);

  const reload = useCallback(() => load(true), [load]);
  const resume = useCallback(() => { void loadRest(generation.current); }, [loadRest]);
  const retryCatalog = useCallback(() => { void loadCatalog(generation.current, true); }, [loadCatalog]);

  return {
    items, types, relationships: catalog.relationships, relationshipTypes: catalog.relationshipTypes,
    directories: catalog.directories, rootId: catalog.rootId, loading, loadingMore, catalogReady,
    error, moreError, catalogError, hasMore, reload, resume, retryCatalog,
  };
}
