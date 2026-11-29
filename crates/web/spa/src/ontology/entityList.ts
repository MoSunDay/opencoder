import type { Entity } from "./types";

/** Append unseen entities in order; pages may overlap when records shift between requests. */
export function appendEntities(previous: Entity[], incoming: Entity[]): Entity[] {
  if (!incoming.length) return previous;
  const seen = new Set(previous.map((item) => item.id));
  return [...previous, ...incoming.filter((item) => !seen.has(item.id))];
}
