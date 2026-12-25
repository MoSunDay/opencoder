//! Pure scope resolution shared by all project storage backends.
use crate::{ProjectInitiativeRecord, ProjectTodoRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};

/// Fast non-cryptographic FNV-1a hasher for internal trusted-key tag lookup maps.
#[derive(Default)]
struct FastHasher(u64);

impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = if self.0 == 0 {
            0xcbf29ce484222325
        } else {
            self.0
        };
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        self.0 = h;
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectTag {
    pub id: String,
    pub scope_type: String,
    pub scope_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectTodoTag {
    pub todo_id: String,
    pub tag_id: String,
}

#[derive(Debug, thiserror::Error)]
pub enum TagError {
    #[error("tag name already exists in this scope")]
    Duplicate,
    #[error("tag is not available for this TODO")]
    InvalidScope,
}

fn in_scope_ref(tag: &ProjectTag, initiative_id: Option<&str>, goal_id: Option<&str>) -> bool {
    match tag.scope_type.as_str() {
        "global" => tag.scope_id.is_empty(),
        "project" => goal_id == Some(tag.scope_id.as_str()),
        "initiative" => initiative_id == Some(tag.scope_id.as_str()),
        _ => false,
    }
}

fn in_scope(tag: &ProjectTag, initiative: Option<&ProjectInitiativeRecord>) -> bool {
    in_scope_ref(
        tag,
        initiative.map(|i| i.id.as_str()),
        initiative.and_then(|i| i.goal_id.as_deref()),
    )
}

/// Flat indexed scope lookup built in O(G) with 4 flat maps (zero nested map allocations).
struct TagScopeIndex<'a> {
    by_id: FastMap<&'a str, &'a ProjectTag>,
    global_by_name: FastMap<&'a str, &'a ProjectTag>,
    project_by_goal_name: FastMap<(&'a str, &'a str), &'a ProjectTag>,
    initiative_by_id_name: FastMap<(&'a str, &'a str), &'a ProjectTag>,
}

impl<'a> TagScopeIndex<'a> {
    fn build(tags: &'a [ProjectTag]) -> Self {
        let mut by_id = FastMap::with_capacity_and_hasher(tags.len(), Default::default());
        let mut global_by_name = FastMap::default();
        let mut project_by_goal_name = FastMap::default();
        let mut initiative_by_id_name = FastMap::default();
        for tag in tags {
            by_id.insert(tag.id.as_str(), tag);
            match tag.scope_type.as_str() {
                "global" if tag.scope_id.is_empty() => {
                    global_by_name.insert(tag.name.as_str(), tag);
                }
                "project" => {
                    project_by_goal_name.insert((tag.scope_id.as_str(), tag.name.as_str()), tag);
                }
                "initiative" => {
                    initiative_by_id_name.insert((tag.scope_id.as_str(), tag.name.as_str()), tag);
                }
                _ => {}
            }
        }
        Self {
            by_id,
            global_by_name,
            project_by_goal_name,
            initiative_by_id_name,
        }
    }

    #[inline]
    fn resolve_name(
        &self,
        name: &str,
        initiative_id: Option<&str>,
        goal_id: Option<&str>,
    ) -> Option<&'a ProjectTag> {
        initiative_id
            .and_then(|iid| self.initiative_by_id_name.get(&(iid, name)))
            .or_else(|| goal_id.and_then(|gid| self.project_by_goal_name.get(&(gid, name))))
            .or_else(|| self.global_by_name.get(name))
            .copied()
    }
}

pub fn available_tags<'a>(
    tags: &'a [ProjectTag],
    initiative: Option<&ProjectInitiativeRecord>,
) -> Vec<&'a ProjectTag> {
    let mut names = BTreeMap::new();
    for scope in ["global", "project", "initiative"] {
        for tag in tags {
            if tag.scope_type == scope && in_scope(tag, initiative) {
                names.insert(tag.name.as_str(), tag);
            }
        }
    }
    names.into_values().collect()
}

/// O(T + I + G + L log L) reconciliation over lightweight `(id, parent_id)` projections
/// with flat single-pass link resolution and zero per-TODO Vec allocations.
pub fn reconcile_links_projected(
    previous_tags: &[ProjectTag],
    tags: &[ProjectTag],
    initiatives: &[(&str, Option<&str>)],
    todos: &[(&str, Option<&str>)],
    links: &[ProjectTodoTag],
) -> Vec<ProjectTodoTag> {
    if links.is_empty() || todos.is_empty() || tags.is_empty() {
        return Vec::new();
    }
    let scope_index = TagScopeIndex::build(tags);
    let mut prev_by_id = FastMap::with_capacity_and_hasher(previous_tags.len(), Default::default());
    for tag in previous_tags {
        prev_by_id.insert(tag.id.as_str(), tag);
    }
    let mut init_goal = FastMap::with_capacity_and_hasher(initiatives.len(), Default::default());
    for &(id, goal_id) in initiatives {
        init_goal.insert(id, goal_id);
    }
    let mut todo_scope: FastMap<&str, (Option<&str>, Option<&str>)> =
        FastMap::with_capacity_and_hasher(todos.len(), Default::default());
    for &(todo_id, raw_init_id) in todos {
        let resolved = match raw_init_id.and_then(|iid| init_goal.get(iid).map(|g| (iid, *g))) {
            Some((iid, gid)) => (Some(iid), gid),
            None => (None, None),
        };
        todo_scope.insert(todo_id, resolved);
    }

    let mut pairs: Vec<(&str, &str)> = Vec::with_capacity(links.len());
    for link in links {
        let Some(&(init_id, goal_id)) = todo_scope.get(link.todo_id.as_str()) else {
            continue;
        };
        let source = scope_index
            .by_id
            .get(link.tag_id.as_str())
            .copied()
            .or_else(|| prev_by_id.get(link.tag_id.as_str()).copied());
        if let Some(resolved) =
            source.and_then(|src| scope_index.resolve_name(&src.name, init_id, goal_id))
        {
            pairs.push((link.todo_id.as_str(), resolved.id.as_str()));
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs
        .into_iter()
        .map(|(todo_id, tag_id)| ProjectTodoTag {
            todo_id: todo_id.to_owned(),
            tag_id: tag_id.to_owned(),
        })
        .collect()
}

pub fn reconcile_links(
    previous_tags: &[ProjectTag],
    tags: &[ProjectTag],
    initiatives: &[ProjectInitiativeRecord],
    todos: &[ProjectTodoRecord],
    links: &[ProjectTodoTag],
) -> Vec<ProjectTodoTag> {
    let init_proj: Vec<(&str, Option<&str>)> = initiatives
        .iter()
        .map(|i| (i.id.as_str(), i.goal_id.as_deref()))
        .collect();
    let todo_proj: Vec<(&str, Option<&str>)> = todos
        .iter()
        .map(|t| (t.id.as_str(), t.initiative_id.as_deref()))
        .collect();
    reconcile_links_projected(previous_tags, tags, &init_proj, &todo_proj, links)
}

/// Validate and canonicalize an explicit single-TODO tag selection without scanning other TODOs.
pub fn reconcile_single_todo_selection(
    tags: &[ProjectTag],
    initiative_id: Option<&str>,
    goal_id: Option<&str>,
    ids: &[String],
) -> anyhow::Result<Vec<String>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let scope_index = TagScopeIndex::build(tags);
    let mut resolved = Vec::with_capacity(ids.len());
    for id in ids {
        let tag = scope_index
            .by_id
            .get(id.as_str())
            .copied()
            .ok_or(TagError::InvalidScope)?;
        anyhow::ensure!(
            in_scope_ref(tag, initiative_id, goal_id),
            TagError::InvalidScope
        );
        let winner = scope_index
            .resolve_name(&tag.name, initiative_id, goal_id)
            .ok_or(TagError::InvalidScope)?;
        resolved.push(winner.id.clone());
    }
    resolved.sort_unstable();
    resolved.dedup();
    Ok(resolved)
}

/// Re-resolve a single TODO's existing tags after moving it to a new initiative/backlog.
pub fn reconcile_single_todo_existing(
    tags: &[ProjectTag],
    initiative_id: Option<&str>,
    goal_id: Option<&str>,
    current_tag_ids: &[String],
) -> Vec<String> {
    if current_tag_ids.is_empty() {
        return Vec::new();
    }
    let scope_index = TagScopeIndex::build(tags);
    let mut resolved = Vec::with_capacity(current_tag_ids.len());
    for tag_id in current_tag_ids {
        if let Some(winner) = scope_index
            .by_id
            .get(tag_id.as_str())
            .copied()
            .and_then(|src| scope_index.resolve_name(&src.name, initiative_id, goal_id))
        {
            resolved.push(winner.id.clone());
        }
    }
    resolved.sort_unstable();
    resolved.dedup();
    resolved
}

pub fn validate_selection(
    tags: &[ProjectTag],
    initiative: Option<&ProjectInitiativeRecord>,
    ids: &[String],
) -> anyhow::Result<()> {
    let scope_index = TagScopeIndex::build(tags);
    let init_id = initiative.map(|i| i.id.as_str());
    let goal_id = initiative.and_then(|i| i.goal_id.as_deref());
    for id in ids {
        let tag = scope_index
            .by_id
            .get(id.as_str())
            .copied()
            .ok_or(TagError::InvalidScope)?;
        anyhow::ensure!(
            in_scope_ref(tag, init_id, goal_id)
                && scope_index
                    .resolve_name(&tag.name, init_id, goal_id)
                    .is_some(),
            TagError::InvalidScope
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_catalog_rejects_unknown_selections() {
        assert!(available_tags(&[], None).is_empty());
        assert!(validate_selection(&[], None, &["missing".into()]).is_err());
    }

    #[test]
    fn unassigned_todos_can_only_select_well_formed_global_tags() {
        let tags: Vec<ProjectTag> = serde_json::from_value(serde_json::json!([
            {"id":"global","scope_type":"global","scope_id":"","name":"通用"},
            {"id":"bad","scope_type":"global","scope_id":"owner","name":"错误"},
            {"id":"project","scope_type":"project","scope_id":"p","name":"项目"}
        ]))
        .unwrap();
        assert_eq!(available_tags(&tags, None), vec![&tags[0]]);
        assert!(validate_selection(&tags, None, &["global".into()]).is_ok());
        for id in ["bad", "project", "missing"] {
            assert!(validate_selection(&tags, None, &[id.into()]).is_err());
        }
    }

    #[test]
    fn single_todo_fast_path_matches_full_reconcile_for_shadowing_and_moves() {
        let tags: Vec<ProjectTag> = serde_json::from_value(serde_json::json!([
            {"id":"g-p0","scope_type":"global","scope_id":"","name":"P0"},
            {"id":"p-p0","scope_type":"project","scope_id":"goal-1","name":"P0"},
            {"id":"i-p0","scope_type":"initiative","scope_id":"init-1","name":"P0"},
            {"id":"i-only","scope_type":"initiative","scope_id":"init-1","name":"Local"},
            {"id":"g-bug","scope_type":"global","scope_id":"","name":"Bug"}
        ]))
        .unwrap();
        let selected = reconcile_single_todo_selection(
            &tags,
            Some("init-1"),
            Some("goal-1"),
            &[
                "g-p0".into(),
                "p-p0".into(),
                "g-bug".into(),
                "i-only".into(),
            ],
        )
        .unwrap();
        assert_eq!(selected, vec!["g-bug", "i-only", "i-p0"]);

        let moved_same_goal =
            reconcile_single_todo_existing(&tags, Some("init-2"), Some("goal-1"), &selected);
        assert_eq!(moved_same_goal, vec!["g-bug", "p-p0"]);

        let moved_backlog = reconcile_single_todo_existing(&tags, None, None, &selected);
        assert_eq!(moved_backlog, vec!["g-bug", "g-p0"]);
    }
}
