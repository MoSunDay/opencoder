pub(crate) mod cache;
mod model;
mod query;
#[cfg(test)]
mod tests;

pub(crate) use cache::GraphSnapshotCache;

use crate::{api::resolve_env, error::AppError, http::AppState};
use axum::{
    extract::{Path, RawQuery, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use cache::{etag_matches, format_etag};
use model::observe_cached;
use query::GraphQuery;

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/envs/:env/graph", get(graph))
}

async fn graph(
    State(state): State<AppState>,
    Path(env): Path<String>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let query = GraphQuery::parse(raw.as_deref().unwrap_or(""))?;
    let env = resolve_env(&state, &env).await?;
    let rev = state.database.graph_revision();
    let etag = format_etag(env.env_num, rev, query.canonical_hash());
    if etag_matches(&headers, &etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(val) = HeaderValue::from_str(&etag) {
            resp.headers_mut().insert(header::ETAG, val);
        }
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        return Ok(resp);
    }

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

    let final_etag = format_etag(env_num, cached.rev, query.canonical_hash());
    let mut resp = Json(observe_cached(&cached, &query)).into_response();
    if let Ok(val) = HeaderValue::from_str(&final_etag) {
        resp.headers_mut().insert(header::ETAG, val);
    }
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(resp)
}
