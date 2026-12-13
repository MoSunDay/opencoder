pub mod admission;
pub mod brain;
pub(crate) mod brain_dispatch;
pub mod brain_runs;
pub mod catalog;
pub mod executions;
pub mod operators;
pub mod process_metrics;
pub mod project;
pub mod project_links;
pub mod project_util;
pub mod scheduler_metrics;
pub mod schedules;
pub mod session;
pub mod settings;
pub mod stream;
pub mod streaming;
pub mod users;

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use opencoder_core::fleet::RpcReply;
pub fn response(reply: RpcReply) -> Response {
    (
        StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        Json(reply.body),
    )
        .into_response()
}
pub fn error_400(msg: impl Into<String>) -> Response {
    response(RpcReply::error(400, msg))
}
pub fn error_404(msg: impl Into<String>) -> Response {
    response(RpcReply::error(404, msg))
}
pub fn error_409(msg: impl Into<String>) -> Response {
    response(RpcReply::error(409, msg))
}
pub fn error_500(msg: impl Into<String>) -> Response {
    response(RpcReply::error(500, msg))
}

pub mod compat;

mod template;

pub mod resource_admission;
