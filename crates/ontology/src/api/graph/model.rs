#[cfg(test)]
use std::collections::HashMap;
use std::collections::{BTreeSet, HashSet, VecDeque};

use crate::domain::{Entity, Relationship};
use serde::Serialize;
use uuid::Uuid;

use super::{cache::CachedEnvGraph, query::GraphQuery};

#[derive(Serialize, Debug)]
pub(super) struct GraphResponse {
    pub nodes: Vec<Entity>,
    pub edges: Vec<Relationship>,
    pub available_relationship_type_ids: Vec<Uuid>,
}

#[cfg(test)]
type Neighbors = HashMap<Uuid, Vec<Uuid>>;

#[cfg(test)]
fn adjacency(edges: &[Relationship], upstream: bool, bidirectional: bool) -> Neighbors {
    let mut neighbors = Neighbors::new();
    for edge in edges {
        let (source, target) = if upstream {
            (edge.target_entity_id, edge.source_entity_id)
        } else {
            (edge.source_entity_id, edge.target_entity_id)
        };
        neighbors.entry(source).or_default().push(target);
        if bidirectional {
            neighbors.entry(target).or_default().push(source);
        }
    }
    neighbors
}

#[cfg(test)]
fn reachable(centers: &HashSet<Uuid>, depth: u8, neighbors: &Neighbors) -> HashSet<Uuid> {
    let mut seen = centers.clone();
    let mut queue = centers.iter().map(|id| (*id, 0)).collect::<VecDeque<_>>();
    while let Some((node, level)) = queue.pop_front() {
        if level >= depth.min(9) {
            continue;
        }
        for neighbor in neighbors.get(&node).into_iter().flatten() {
            if seen.insert(*neighbor) {
                queue.push_back((*neighbor, level + 1));
            }
        }
    }
    seen
}

#[cfg(test)]
pub(super) fn observe(
    mut nodes: Vec<Entity>,
    mut edges: Vec<Relationship>,
    query: &GraphQuery,
) -> GraphResponse {
    if query.expand_neighbors {
        return observe_expanded(nodes, edges, query);
    }
    let type_ids = query
        .entity_type_ids
        .iter()
        .copied()
        .collect::<HashSet<_>>();
    let mut node_ids = HashSet::new();
    nodes.retain(|node| {
        !node.is_deleted
            && (type_ids.is_empty() || type_ids.contains(&node.entity_type_id))
            && node_ids.insert(node.id)
    });
    let mut edge_ids = HashSet::new();
    edges.retain(|edge| {
        !edge.is_deleted
            && node_ids.contains(&edge.source_entity_id)
            && node_ids.contains(&edge.target_entity_id)
            && (!query.pinned_only || edge.is_pinned)
            && edge_ids.insert(edge.id)
    });
    let centers = query
        .centers
        .iter()
        .copied()
        .filter(|id| node_ids.contains(id))
        .collect::<HashSet<_>>();
    if !query.centers.is_empty() {
        let visible = if query.upstream_depth.is_some() || query.downstream_depth.is_some() {
            let mut ids = reachable(
                &centers,
                query.upstream_depth.unwrap_or(1),
                &adjacency(&edges, true, false),
            );
            ids.extend(reachable(
                &centers,
                query.downstream_depth.unwrap_or(1),
                &adjacency(&edges, false, false),
            ));
            ids
        } else {
            reachable(
                &centers,
                query.depth.unwrap_or(2),
                &adjacency(&edges, false, true),
            )
        };
        nodes.retain(|node| visible.contains(&node.id));
        edges.retain(|edge| {
            visible.contains(&edge.source_entity_id) && visible.contains(&edge.target_entity_id)
        });
    }

    // Candidates describe the complete observation range, independent of the selected types.
    let available_relationship_type_ids = edges
        .iter()
        .map(|edge| edge.relationship_type_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !query.relationship_type_ids.is_empty() {
        let selected = query
            .relationship_type_ids
            .iter()
            .copied()
            .collect::<HashSet<_>>();
        edges.retain(|edge| selected.contains(&edge.relationship_type_id));
    }
    if query.pinned_only || !query.relationship_type_ids.is_empty() {
        let mut visible = centers;
        visible.extend(
            edges
                .iter()
                .flat_map(|edge| [edge.source_entity_id, edge.target_entity_id]),
        );
        nodes.retain(|node| visible.contains(&node.id));
    }
    GraphResponse {
        nodes,
        edges,
        available_relationship_type_ids,
    }
}

#[cfg(test)]
fn observe_expanded(
    mut nodes: Vec<Entity>,
    mut edges: Vec<Relationship>,
    query: &GraphQuery,
) -> GraphResponse {
    let mut node_ids = HashSet::new();
    nodes.retain(|node| !node.is_deleted && node_ids.insert(node.id));
    let mut edge_ids = HashSet::new();
    edges.retain(|edge| {
        !edge.is_deleted
            && node_ids.contains(&edge.source_entity_id)
            && node_ids.contains(&edge.target_entity_id)
            && (!query.pinned_only || edge.is_pinned)
            && edge_ids.insert(edge.id)
    });
    let selected_types = query
        .entity_type_ids
        .iter()
        .copied()
        .collect::<HashSet<_>>();
    let seeds = if query.centers.is_empty() {
        nodes
            .iter()
            .filter(|node| {
                selected_types.is_empty() || selected_types.contains(&node.entity_type_id)
            })
            .map(|node| node.id)
            .collect::<HashSet<_>>()
    } else {
        query
            .centers
            .iter()
            .copied()
            .filter(|id| {
                nodes.iter().any(|node| {
                    node.id == *id
                        && (selected_types.is_empty()
                            || selected_types.contains(&node.entity_type_id))
                })
            })
            .collect::<HashSet<_>>()
    };
    let up = query.upstream_depth.unwrap_or(1);
    let down = query.downstream_depth.unwrap_or(1);
    let range = |candidate_edges: &[Relationship]| {
        let mut visible = reachable(&seeds, up, &adjacency(candidate_edges, true, false));
        visible.extend(reachable(
            &seeds,
            down,
            &adjacency(candidate_edges, false, false),
        ));
        visible
    };
    let all_visible = range(&edges);
    let available_relationship_type_ids = edges
        .iter()
        .filter(|edge| {
            all_visible.contains(&edge.source_entity_id)
                && all_visible.contains(&edge.target_entity_id)
        })
        .map(|edge| edge.relationship_type_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !query.relationship_type_ids.is_empty() {
        let selected = query
            .relationship_type_ids
            .iter()
            .copied()
            .collect::<HashSet<_>>();
        edges.retain(|edge| selected.contains(&edge.relationship_type_id));
    }
    let visible = range(&edges);
    nodes.retain(|node| visible.contains(&node.id));
    edges.retain(|edge| {
        visible.contains(&edge.source_entity_id) && visible.contains(&edge.target_entity_id)
    });
    GraphResponse {
        nodes,
        edges,
        available_relationship_type_ids,
    }
}

#[derive(Clone, Copy)]
enum BfsDir {
    Upstream,
    Downstream,
    Both,
}

fn reachable_cached(
    graph: &CachedEnvGraph,
    seeds: &[usize],
    depth: u8,
    dir: BfsDir,
    allow_edge: impl Fn(usize, usize) -> bool,
) -> HashSet<usize> {
    let max_depth = depth.min(9);
    let mut seen: HashSet<usize> = seeds.iter().copied().collect();
    let mut queue: VecDeque<(usize, u8)> = seeds.iter().map(|&idx| (idx, 0)).collect();
    while let Some((node, level)) = queue.pop_front() {
        if level >= max_depth {
            continue;
        }
        if matches!(dir, BfsDir::Upstream | BfsDir::Both) {
            for &(e_idx, prev) in &graph.in_adj[node] {
                if allow_edge(e_idx, prev) && seen.insert(prev) {
                    queue.push_back((prev, level + 1));
                }
            }
        }
        if matches!(dir, BfsDir::Downstream | BfsDir::Both) {
            for &(e_idx, next) in &graph.out_adj[node] {
                if allow_edge(e_idx, next) && seen.insert(next) {
                    queue.push_back((next, level + 1));
                }
            }
        }
    }
    seen
}

/// Evaluate `GraphQuery` directly over a prebuilt [`CachedEnvGraph`].
/// When `query.centers` is non-empty, executes in `O(|V_vis| + |E_vis|)` without scanning
/// the full graph or rebuilding adjacency maps, producing output identical to [`observe`].
pub(super) fn observe_cached(graph: &CachedEnvGraph, query: &GraphQuery) -> GraphResponse {
    if query.expand_neighbors {
        return observe_cached_expanded(graph, query);
    }
    let type_ids: HashSet<Uuid> = query.entity_type_ids.iter().copied().collect();
    let node_allowed = |idx: usize| -> bool {
        type_ids.is_empty() || type_ids.contains(&graph.entities[idx].entity_type_id)
    };
    let rel_selected: HashSet<Uuid> = query.relationship_type_ids.iter().copied().collect();

    if !query.centers.is_empty() {
        let mut center_idxs: Vec<usize> = query
            .centers
            .iter()
            .filter_map(|id| graph.entity_idx.get(id).copied())
            .filter(|&idx| node_allowed(idx))
            .collect();
        center_idxs.sort_unstable();
        center_idxs.dedup();
        if center_idxs.is_empty() {
            return GraphResponse {
                nodes: Vec::new(),
                edges: Vec::new(),
                available_relationship_type_ids: Vec::new(),
            };
        }

        let allow_edge = |e_idx: usize, next_idx: usize| -> bool {
            (!query.pinned_only || graph.relationships[e_idx].is_pinned) && node_allowed(next_idx)
        };
        let visible = if query.upstream_depth.is_some() || query.downstream_depth.is_some() {
            let mut ids = reachable_cached(
                graph,
                &center_idxs,
                query.upstream_depth.unwrap_or(1),
                BfsDir::Upstream,
                allow_edge,
            );
            ids.extend(reachable_cached(
                graph,
                &center_idxs,
                query.downstream_depth.unwrap_or(1),
                BfsDir::Downstream,
                allow_edge,
            ));
            ids
        } else {
            reachable_cached(
                graph,
                &center_idxs,
                query.depth.unwrap_or(2),
                BfsDir::Both,
                allow_edge,
            )
        };

        let mut candidate_edges: Vec<usize> = Vec::new();
        for &u in &visible {
            for &(e_idx, v) in &graph.out_adj[u] {
                if visible.contains(&v)
                    && (!query.pinned_only || graph.relationships[e_idx].is_pinned)
                {
                    candidate_edges.push(e_idx);
                }
            }
        }
        candidate_edges.sort_unstable();

        let available_relationship_type_ids: Vec<Uuid> = candidate_edges
            .iter()
            .map(|&e_idx| graph.relationships[e_idx].relationship_type_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        if !rel_selected.is_empty() {
            candidate_edges.retain(|&e_idx| {
                rel_selected.contains(&graph.relationships[e_idx].relationship_type_id)
            });
        }

        let mut final_node_idxs: Vec<usize> =
            if query.pinned_only || !query.relationship_type_ids.is_empty() {
                let mut set: HashSet<usize> = center_idxs.into_iter().collect();
                for &e_idx in &candidate_edges {
                    let edge = &graph.relationships[e_idx];
                    if let Some(&s) = graph.entity_idx.get(&edge.source_entity_id) {
                        set.insert(s);
                    }
                    if let Some(&t) = graph.entity_idx.get(&edge.target_entity_id) {
                        set.insert(t);
                    }
                }
                set.into_iter().collect()
            } else {
                visible.into_iter().collect()
            };
        final_node_idxs.sort_unstable();

        return GraphResponse {
            nodes: final_node_idxs
                .into_iter()
                .map(|i| graph.entities[i].clone())
                .collect(),
            edges: candidate_edges
                .into_iter()
                .map(|i| graph.relationships[i].clone())
                .collect(),
            available_relationship_type_ids,
        };
    }

    let mut candidate_edges: Vec<usize> = Vec::new();
    for (e_idx, edge) in graph.relationships.iter().enumerate() {
        if query.pinned_only && !edge.is_pinned {
            continue;
        }
        if !type_ids.is_empty() {
            let Some(&s) = graph.entity_idx.get(&edge.source_entity_id) else {
                continue;
            };
            let Some(&t) = graph.entity_idx.get(&edge.target_entity_id) else {
                continue;
            };
            if !node_allowed(s) || !node_allowed(t) {
                continue;
            }
        }
        candidate_edges.push(e_idx);
    }
    let available_relationship_type_ids: Vec<Uuid> = candidate_edges
        .iter()
        .map(|&e_idx| graph.relationships[e_idx].relationship_type_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !rel_selected.is_empty() {
        candidate_edges.retain(|&e_idx| {
            rel_selected.contains(&graph.relationships[e_idx].relationship_type_id)
        });
    }
    let nodes: Vec<Entity> = if query.pinned_only || !query.relationship_type_ids.is_empty() {
        let mut kept: HashSet<usize> = HashSet::new();
        for &e_idx in &candidate_edges {
            let edge = &graph.relationships[e_idx];
            if let Some(&s) = graph.entity_idx.get(&edge.source_entity_id) {
                kept.insert(s);
            }
            if let Some(&t) = graph.entity_idx.get(&edge.target_entity_id) {
                kept.insert(t);
            }
        }
        let mut idxs: Vec<usize> = kept.into_iter().collect();
        idxs.sort_unstable();
        idxs.into_iter()
            .map(|i| graph.entities[i].clone())
            .collect()
    } else if type_ids.is_empty() {
        graph.entities.to_vec()
    } else {
        graph
            .entities
            .iter()
            .filter(|n| type_ids.contains(&n.entity_type_id))
            .cloned()
            .collect()
    };
    GraphResponse {
        nodes,
        edges: candidate_edges
            .into_iter()
            .map(|i| graph.relationships[i].clone())
            .collect(),
        available_relationship_type_ids,
    }
}

fn observe_cached_expanded(graph: &CachedEnvGraph, query: &GraphQuery) -> GraphResponse {
    let selected_types: HashSet<Uuid> = query.entity_type_ids.iter().copied().collect();
    let mut seeds: Vec<usize> = if query.centers.is_empty() {
        graph
            .entities
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                selected_types.is_empty() || selected_types.contains(&n.entity_type_id)
            })
            .map(|(idx, _)| idx)
            .collect()
    } else {
        query
            .centers
            .iter()
            .filter_map(|id| graph.entity_idx.get(id).copied())
            .filter(|&idx| {
                selected_types.is_empty()
                    || selected_types.contains(&graph.entities[idx].entity_type_id)
            })
            .collect()
    };
    seeds.sort_unstable();
    seeds.dedup();
    let up = query.upstream_depth.unwrap_or(1);
    let down = query.downstream_depth.unwrap_or(1);
    let pinned_ok =
        |e_idx: usize, _: usize| !query.pinned_only || graph.relationships[e_idx].is_pinned;

    let mut all_visible = reachable_cached(graph, &seeds, up, BfsDir::Upstream, pinned_ok);
    all_visible.extend(reachable_cached(
        graph,
        &seeds,
        down,
        BfsDir::Downstream,
        pinned_ok,
    ));

    let mut avail_types = BTreeSet::new();
    for &u in &all_visible {
        for &(e_idx, v) in &graph.out_adj[u] {
            if all_visible.contains(&v)
                && (!query.pinned_only || graph.relationships[e_idx].is_pinned)
            {
                avail_types.insert(graph.relationships[e_idx].relationship_type_id);
            }
        }
    }
    let available_relationship_type_ids: Vec<Uuid> = avail_types.into_iter().collect();

    let rel_selected: HashSet<Uuid> = query.relationship_type_ids.iter().copied().collect();
    let visible = if rel_selected.is_empty() {
        all_visible
    } else {
        let edge_ok = |e_idx: usize, _: usize| {
            let rel = &graph.relationships[e_idx];
            (!query.pinned_only || rel.is_pinned)
                && rel_selected.contains(&rel.relationship_type_id)
        };
        let mut vis = reachable_cached(graph, &seeds, up, BfsDir::Upstream, edge_ok);
        vis.extend(reachable_cached(
            graph,
            &seeds,
            down,
            BfsDir::Downstream,
            edge_ok,
        ));
        vis
    };

    let mut edge_idxs: Vec<usize> = Vec::new();
    for &u in &visible {
        for &(e_idx, v) in &graph.out_adj[u] {
            let rel = &graph.relationships[e_idx];
            if visible.contains(&v)
                && (!query.pinned_only || rel.is_pinned)
                && (rel_selected.is_empty() || rel_selected.contains(&rel.relationship_type_id))
            {
                edge_idxs.push(e_idx);
            }
        }
    }
    edge_idxs.sort_unstable();

    let mut node_idxs: Vec<usize> = visible.into_iter().collect();
    node_idxs.sort_unstable();
    GraphResponse {
        nodes: node_idxs
            .into_iter()
            .map(|i| graph.entities[i].clone())
            .collect(),
        edges: edge_idxs
            .into_iter()
            .map(|i| graph.relationships[i].clone())
            .collect(),
        available_relationship_type_ids,
    }
}
