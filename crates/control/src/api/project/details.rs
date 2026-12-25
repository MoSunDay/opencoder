//! Single-record reads used by the CLI and the project workbench.
use super::*;

pub async fn goal(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state.projects.get_goal(&id).await {
        Ok(Some(row)) => response(RpcReply::ok(json!(row))),
        Ok(None) => response(RpcReply::error(404, "project not found")),
        Err(error) => error_500(error.to_string()),
    }
}

pub async fn initiative(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state.projects.get_initiative(&id).await {
        Ok(Some(row)) => response(RpcReply::ok(json!(row))),
        Ok(None) => response(RpcReply::error(404, "initiative not found")),
        Err(error) => error_500(error.to_string()),
    }
}

pub async fn todo(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state.projects.get_todo(&id).await {
        Ok(Some(todo)) => match state.projects.list_tags_for_todo(&id).await {
            Ok(tag_ids) => {
                let mut body = json!(todo);
                body["tag_ids"] = json!(tag_ids);
                response(RpcReply::ok(body))
            }
            Err(error) => error_500(error.to_string()),
        },
        Ok(None) => response(RpcReply::error(404, "todo not found")),
        Err(error) => error_500(error.to_string()),
    }
}
