//! Shared snapshot and pure O(N) progress projection for standalone Web and control.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use crate::{ProjectGoalRecord, ProjectInitiativeRecord, ProjectStore};

/// Controls whether large markdown body fields (`draft`, `plan_md`, `detail_md`)
/// are included in the overview snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OverviewViewMode {
    /// Full payload (100% backward-compatible default for CLI and legacy callers).
    #[default]
    Full,
    /// Lean board/list projection omitting multi-KB markdown bodies in favor of
    /// presence/length metadata (`has_draft`, `draft_len`, `has_detail_md`).
    Summary,
}

/// Overview JSON paired with the already-fetched goal/initiative records so
/// callers (such as Ontology summary attachment) can reuse them without
/// re-querying the database.
#[derive(Debug, Clone)]
pub struct LoadedOverview {
    pub overview: Value,
    pub goals: Vec<ProjectGoalRecord>,
    pub initiatives: Vec<ProjectInitiativeRecord>,
}

fn progress_json(total: usize, done: usize) -> Value {
    let mut map = serde_json::Map::with_capacity(2);
    map.insert("total".into(), Value::from(total));
    map.insert("done".into(), Value::from(done));
    Value::Object(map)
}

fn serialize_goal(goal: &ProjectGoalRecord, mode: OverviewViewMode) -> Value {
    match mode {
        OverviewViewMode::Full => json!(goal),
        OverviewViewMode::Summary => {
            let detail_len = goal.detail_md.as_deref().map_or(0, str::len);
            let mut stripped = goal.clone();
            stripped.detail_md = None;
            let mut val = json!(stripped);
            if let Some(obj) = val.as_object_mut() {
                obj.remove("detail_md");
                obj.insert("has_detail_md".into(), json!(detail_len > 0));
                obj.insert("detail_md_len".into(), json!(detail_len));
            }
            val
        }
    }
}

fn serialize_initiative(init: &ProjectInitiativeRecord, mode: OverviewViewMode) -> Value {
    match mode {
        OverviewViewMode::Full => json!(init),
        OverviewViewMode::Summary => {
            let detail_len = init.detail_md.as_deref().map_or(0, str::len);
            let mut stripped = init.clone();
            stripped.detail_md = None;
            let mut val = json!(stripped);
            if let Some(obj) = val.as_object_mut() {
                obj.remove("detail_md");
                obj.insert("has_detail_md".into(), json!(detail_len > 0));
                obj.insert("detail_md_len".into(), json!(detail_len));
            }
            val
        }
    }
}

/// Pure O(G + I + T) overview builder consuming owned TODO `Value`s with zero
/// extra deep-cloning of TODO payloads.
pub fn overview_owned(
    goals: &[ProjectGoalRecord],
    initiatives: &[ProjectInitiativeRecord],
    todos: Vec<Value>,
    mode: OverviewViewMode,
) -> Value {
    let known_goals: HashSet<&str> = goals.iter().map(|g| g.id.as_str()).collect();
    let known_inits: HashSet<&str> = initiatives.iter().map(|i| i.id.as_str()).collect();

    // Bucket todos by initiative_id in a single O(T) pass (moving ownership).
    let mut todos_by_init: HashMap<String, (Vec<Value>, usize)> =
        HashMap::with_capacity(initiatives.len());
    let mut backlog: Vec<Value> = Vec::new();

    for mut todo in todos {
        let matched_init = todo
            .get("initiative_id")
            .and_then(Value::as_str)
            .filter(|id| known_inits.contains(*id))
            .map(str::to_owned);
        if let Some(init_id) = matched_init {
            let is_done = todo.get("board_status").and_then(Value::as_str) == Some("done");
            let entry = todos_by_init.entry(init_id).or_default();
            if is_done {
                entry.1 += 1;
            }
            entry.0.push(todo);
        } else {
            todo["initiative_id"] = Value::Null;
            backlog.push(todo);
        }
    }

    // Group initiatives by goal_id in a single O(I) pass.
    let mut inits_by_goal: HashMap<&str, (Vec<Value>, usize, usize)> =
        HashMap::with_capacity(goals.len());
    let mut standalone_initiatives: Vec<Value> = Vec::new();

    for init in initiatives {
        let (rows, done) = todos_by_init.remove(init.id.as_str()).unwrap_or_default();
        let total = rows.len();
        let mut value = serialize_initiative(init, mode);
        value["progress"] = progress_json(total, done);
        value["todos"] = Value::Array(rows);

        if let Some(gid) = init
            .goal_id
            .as_deref()
            .filter(|id| known_goals.contains(*id))
        {
            let entry = inits_by_goal.entry(gid).or_default();
            entry.0.push(value);
            entry.1 += total;
            entry.2 += done;
        } else {
            standalone_initiatives.push(value);
        }
    }

    // Assemble goals in O(G) using pre-aggregated (total, done) counts (0 clones).
    let mut nested_goals = Vec::with_capacity(goals.len());
    for goal in goals {
        let (groups, total, done) = inits_by_goal.remove(goal.id.as_str()).unwrap_or_default();
        let mut value = serialize_goal(goal, mode);
        value["progress"] = progress_json(total, done);
        value["initiatives"] = Value::Array(groups);
        nested_goals.push(value);
    }

    let mut root = serde_json::Map::with_capacity(4);
    root.insert("goals".into(), Value::Array(nested_goals));
    root.insert(
        "standalone_initiatives".into(),
        Value::Array(standalone_initiatives),
    );
    root.insert("backlog".into(), Value::Array(backlog));
    Value::Object(root)
}

/// Backward-compatible borrowed-slice overview projection (Full mode).
pub fn overview(
    goals: &[ProjectGoalRecord],
    initiatives: &[ProjectInitiativeRecord],
    todos: &[Value],
) -> Value {
    overview_owned(goals, initiatives, todos.to_vec(), OverviewViewMode::Full)
}

/// Load the project overview concurrently via `tokio::try_join!` and assemble
/// in O(G + I + T + L + A), returning both the JSON projection and the raw
/// goal/initiative records for downstream reuse.
pub async fn load_with_records(
    store: &dyn ProjectStore,
    mode: OverviewViewMode,
) -> anyhow::Result<LoadedOverview> {
    let (goals, initiatives, tags, links, assignments, raw_todos) = tokio::try_join!(
        store.list_goals(),
        store.list_initiatives(None),
        store.list_tags(),
        store.list_todo_tags(),
        store.latest_todo_assignments(),
        store.list_todos(None),
    )?;

    let mut tags_by_todo: HashMap<&str, Vec<&str>> = HashMap::with_capacity(links.len());
    for link in &links {
        tags_by_todo
            .entry(link.todo_id.as_str())
            .or_default()
            .push(link.tag_id.as_str());
    }

    let mut assignment_by_todo: HashMap<&str, _> = HashMap::with_capacity(assignments.len());
    for assignment in &assignments {
        assignment_by_todo
            .entry(assignment.todo_id.as_str())
            .or_insert(assignment);
    }

    let mut todos = Vec::with_capacity(raw_todos.len());
    for mut todo in raw_todos {
        let todo_id = todo.id.clone();
        let mut value = match mode {
            OverviewViewMode::Full => json!(todo),
            OverviewViewMode::Summary => {
                let draft_len = todo.draft.len();
                let has_plan_md = todo.plan_md.as_deref().is_some_and(|s| !s.is_empty());
                todo.draft.clear();
                todo.plan_md = None;
                let mut val = json!(todo);
                if let Some(obj) = val.as_object_mut() {
                    obj.remove("draft");
                    obj.remove("plan_md");
                    obj.insert("has_draft".into(), json!(draft_len > 0));
                    obj.insert("draft_len".into(), json!(draft_len));
                    obj.insert("has_plan_md".into(), json!(has_plan_md));
                }
                val
            }
        };
        let tag_ids = tags_by_todo
            .get(todo_id.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        value["tag_ids"] = json!(tag_ids);
        if let Some(assignment) = assignment_by_todo.get(todo_id.as_str()) {
            value["latest_assignment"] = json!(assignment);
        }
        todos.push(value);
    }

    let mut result = overview_owned(&goals, &initiatives, todos, mode);
    result["tags"] = json!(tags);
    Ok(LoadedOverview {
        overview: result,
        goals,
        initiatives,
    })
}

pub async fn load_view(store: &dyn ProjectStore, mode: OverviewViewMode) -> anyhow::Result<Value> {
    Ok(load_with_records(store, mode).await?.overview)
}

pub async fn load(store: &dyn ProjectStore) -> anyhow::Result<Value> {
    load_view(store, OverviewViewMode::Full).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_uses_manual_board_completion() {
        let i = ProjectInitiativeRecord {
            summary: Default::default(),
            people: Default::default(),
            id: "i".into(),
            goal_id: None,
            title: "I".into(),
            detail_md: None,
            sort: 0,
            created_at: 0,
            updated_at: 0,
        };
        let todos = vec![
            json!({"initiative_id":"i","board_status":"todo","status":"done"}),
            json!({"initiative_id":"i","board_status":"done","status":"draft"}),
        ];
        let result = overview(&[], &[i], &todos);
        assert_eq!(
            result["standalone_initiatives"][0]["progress"],
            json!({"total":2,"done":1})
        );
        assert_eq!(overview(&[], &[], &[])["backlog"], json!([]));
    }
}
