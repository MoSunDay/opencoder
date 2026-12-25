use std::collections::HashMap;

use crate::{
    api::{
        graph::cache::{etag_matches, format_dir_etag, DirectoryItem},
        resolve_env, ListQuery,
    },
    auth::Actor,
    domain::validate_directory_move,
    error::AppError,
    http::AppState,
};
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, patch},
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

pub(crate) const DIRECTORY_TYPE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001);
pub(crate) const BELONGS_TO: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0010);
pub(crate) const ROOT_DIRECTORY: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0002);

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/envs/:env/directories/tree",
            get(directory_tree).post(create_directory),
        )
        .route("/envs/:env/directories/:id/move", patch(move_directory))
        .route("/envs/:env/directories/:id", patch(update_directory))
}

fn with_etag_headers(mut resp: Response, etag: &str) -> Response {
    if let Ok(val) = HeaderValue::from_str(etag) {
        resp.headers_mut().insert(header::ETAG, val);
    }
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    resp
}

async fn directory_tree(
    State(state): State<AppState>,
    Path(env): Path<String>,
    Query(query): Query<ListQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let env = resolve_env(&state, &env).await?;
    let rev = state.database.graph_revision();
    let etag = format_dir_etag(env.env_num, rev, query.include_deleted);
    if etag_matches(&headers, &etag) {
        return Ok(with_etag_headers(
            StatusCode::NOT_MODIFIED.into_response(),
            &etag,
        ));
    }

    if !query.include_deleted {
        let db = state.database.clone();
        let env_num = env.env_num;
        let cached = state
            .graph_cache
            .get_or_load(
                env_num,
                || db.graph_revision(),
                || async {
                    let store = db.store().await;
                    tokio::try_join!(
                        store.all_entities(env_num),
                        store.relationships(env_num, None, false),
                    )
                },
            )
            .await?;
        let final_etag = format_dir_etag(env_num, cached.rev, false);
        let mut resp = Response::new(Body::from(cached.directories_json.clone()));
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        return Ok(with_etag_headers(resp, &final_etag));
    }

    let store = state.database.store().await;
    let (mut entities, relationships) = tokio::try_join!(
        store.all_entities_including_deleted(env.env_num),
        store.relationships(env.env_num, None, true),
    )?;
    entities.retain(|e| e.entity_type_id == DIRECTORY_TYPE);
    let parents = relationships
        .into_iter()
        .filter(|e| e.relationship_type_id == BELONGS_TO)
        .map(|e| (e.source_entity_id, e.target_entity_id))
        .collect::<HashMap<_, _>>();
    let items: Vec<DirectoryItem> = entities
        .into_iter()
        .map(|e| DirectoryItem {
            id: e.id,
            name: e.name,
            description: e.description,
            parent_id: parents.get(&e.id).copied(),
            revision: e.revision,
            is_deleted: e.is_deleted,
        })
        .collect();
    let resp = Json(serde_json::json!({"items": items, "root_id": ROOT_DIRECTORY})).into_response();
    Ok(with_etag_headers(resp, &etag))
}

#[derive(Deserialize)]
struct DirectoryCreate {
    name: String,
    #[serde(default)]
    description: String,
    parent_id: Option<Uuid>,
}
async fn create_directory(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(env): Path<String>,
    Json(body): Json<DirectoryCreate>,
) -> Result<Json<Value>, AppError> {
    actor.require_manage()?;
    let env = resolve_env(&state, &env).await?;
    let store = state.database.store().await;
    let item = store
        .create_entity(
            env.env_num,
            DIRECTORY_TYPE,
            &body.name,
            &body.description,
            &actor.external_id,
        )
        .await?;
    let parent = body.parent_id.unwrap_or(ROOT_DIRECTORY);
    validate_membership(&store, env.env_num, item.id, parent, false).await?;
    store
        .create_relationship(
            env.env_num,
            BELONGS_TO,
            item.id,
            parent,
            "目录归属",
            &actor.external_id,
        )
        .await?;
    Ok(Json(serde_json::json!({"item":item})))
}

#[derive(Deserialize)]
struct Move {
    parent_id: Uuid,
}
async fn move_directory(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path((env, id)): Path<(String, Uuid)>,
    Json(body): Json<Move>,
) -> Result<Json<Value>, AppError> {
    actor.require_manage()?;
    if id == ROOT_DIRECTORY {
        return Err(AppError::invalid("root directory cannot be moved"));
    }
    let env = resolve_env(&state, &env).await?;
    let store = state.database.store().await;
    if store.entity(env.env_num, id).await?.entity_type_id != DIRECTORY_TYPE {
        return Err(AppError::NotFound);
    }
    validate_membership(&store, env.env_num, id, body.parent_id, true).await?;
    let old = store
        .relationships(env.env_num, Some(id), false)
        .await?
        .into_iter()
        .find(|r| r.relationship_type_id == BELONGS_TO && r.source_entity_id == id)
        .ok_or_else(|| AppError::dependency("directory membership is missing"))?;
    store
        .update_relationship(
            env.env_num,
            old.id,
            crate::database::model::inputs::RelationshipUpdate {
                description: &old.description,
                deleted: true,
                pinned: None,
                expected: old.revision,
            },
            &actor.external_id,
        )
        .await?;
    let relation = store
        .create_relationship(
            env.env_num,
            BELONGS_TO,
            id,
            body.parent_id,
            "目录归属",
            &actor.external_id,
        )
        .await?;
    Ok(Json(serde_json::json!({"relationship":relation})))
}

pub(super) async fn validate_membership(
    store: &crate::database::Store,
    env: i64,
    source: Uuid,
    target: Uuid,
    allow_existing: bool,
) -> Result<(), AppError> {
    let target_entity = store.entity(env, target).await?;
    if target_entity.entity_type_id != DIRECTORY_TYPE || target_entity.is_deleted {
        return Err(AppError::invalid(
            "membership target must be an active directory",
        ));
    }
    let source_entity = store.entity(env, source).await?;
    let memberships = store
        .relationships(env, Some(source), false)
        .await?
        .into_iter()
        .filter(|r| r.relationship_type_id == BELONGS_TO && r.source_entity_id == source)
        .collect::<Vec<_>>();
    if source_entity.entity_type_id == DIRECTORY_TYPE {
        if !allow_existing && !memberships.is_empty() {
            return Err(AppError::Conflict(
                "directory already has a parent directory".into(),
            ));
        }
        let parents: HashMap<Uuid, Uuid> = store
            .relationships(env, None, false)
            .await?
            .into_iter()
            .filter(|r| r.relationship_type_id == BELONGS_TO)
            .map(|r| (r.source_entity_id, r.target_entity_id))
            .collect();
        validate_directory_move(source, target, &parents)?;
    } else if memberships.iter().any(|r| r.target_entity_id == target) {
        return Err(AppError::Conflict(
            "entity already belongs to this directory".into(),
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
struct DirectoryUpdate {
    name: String,
    #[serde(default)]
    description: String,
    is_deleted: bool,
    expected_revision: i64,
}
async fn update_directory(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path((env, id)): Path<(String, Uuid)>,
    Json(body): Json<DirectoryUpdate>,
) -> Result<Json<Value>, AppError> {
    actor.require_manage()?;
    if id == ROOT_DIRECTORY && body.is_deleted {
        return Err(AppError::invalid("root directory cannot be deleted"));
    }
    let env = resolve_env(&state, &env).await?;
    let store = state.database.store().await;
    let item = store.entity(env.env_num, id).await?;
    if item.entity_type_id != DIRECTORY_TYPE {
        return Err(AppError::NotFound);
    }
    let has_children = store
        .relationships(env.env_num, Some(id), false)
        .await?
        .iter()
        .any(|relation| {
            relation.relationship_type_id == BELONGS_TO && relation.target_entity_id == id
        });
    if body.is_deleted && has_children {
        return Err(AppError::Conflict(
            "non-empty directory cannot be deleted".into(),
        ));
    }
    let item = store
        .update_entity(
            env.env_num,
            id,
            crate::database::model::inputs::EntityUpdate {
                title: &body.name,
                description: &body.description,
                deleted: body.is_deleted,
                expected: body.expected_revision,
            },
            &actor.external_id,
        )
        .await?;
    Ok(Json(serde_json::json!({"item":item})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::graph::cache::{etag_matches, CachedEnvGraph};
    use crate::domain::{Entity, Relationship};

    fn make_entity(id: Uuid, entity_type_id: Uuid, name: &str, is_deleted: bool) -> Entity {
        Entity {
            id,
            env_num: 1,
            entity_type_id,
            name: name.into(),
            description: format!("desc:{name}"),
            data_level: crate::domain::DataLevel::default(),
            revision: 1,
            is_deleted,
        }
    }

    #[test]
    fn cached_graph_indexes_directories_and_parents_identically() {
        let child_id = Uuid::from_u128(0x1111);
        let non_dir_id = Uuid::from_u128(0x2222);
        let deleted_dir_id = Uuid::from_u128(0x3333);
        let other_type = Uuid::from_u128(0x9999);

        let entities = vec![
            make_entity(ROOT_DIRECTORY, DIRECTORY_TYPE, "Root", false),
            make_entity(child_id, DIRECTORY_TYPE, "Child", false),
            make_entity(non_dir_id, other_type, "Service", false),
            make_entity(deleted_dir_id, DIRECTORY_TYPE, "Gone", true),
        ];
        let rels = vec![Relationship {
            id: Uuid::from_u128(0xaaaa),
            env_num: 1,
            relationship_type_id: BELONGS_TO,
            source_entity_id: child_id,
            target_entity_id: ROOT_DIRECTORY,
            description: "membership".into(),
            is_pinned: false,
            revision: 1,
            is_deleted: false,
        }];

        let cached = CachedEnvGraph::build(7, entities, rels);
        let parsed: serde_json::Value =
            serde_json::from_slice(&cached.directories_json).expect("valid directories json");
        assert_eq!(parsed["root_id"], serde_json::json!(ROOT_DIRECTORY));
        assert_eq!(parsed["items"].as_array().map(Vec::len), Some(2));
        assert_eq!(parsed["items"][0]["id"], serde_json::json!(ROOT_DIRECTORY));
        assert_eq!(parsed["items"][0]["parent_id"], serde_json::Value::Null);
        assert_eq!(parsed["items"][1]["id"], serde_json::json!(child_id));
        assert_eq!(
            parsed["items"][1]["parent_id"],
            serde_json::json!(ROOT_DIRECTORY)
        );

        let etag_active = format_dir_etag(1, 7, false);
        let etag_deleted = format_dir_etag(1, 7, true);
        assert_ne!(etag_active, etag_deleted);
        let mut h = HeaderMap::new();
        h.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&etag_active).unwrap(),
        );
        assert!(etag_matches(&h, &etag_active));
        assert!(!etag_matches(&h, &etag_deleted));
    }
}
