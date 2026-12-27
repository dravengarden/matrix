//! One request path for all clients. No retry on a lost answer.
use crate::{
    PATH,
    generated::{Problem, Request, Response},
    problem,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::StatusCode,
    routing::post,
};
use std::sync::Arc;

pub trait Backend: Send + Sync + 'static {
    fn execute(&self, request: Request) -> impl Future<Output = Result<Response, Problem>> + Send;
}

pub fn router<B: Backend>(backend: B) -> Router {
    Router::new()
        .route(PATH, post(command::<B>))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(Arc::new(backend))
}

async fn command<B: Backend>(
    State(backend): State<Arc<B>>,
    body: Result<Json<Request>, JsonRejection>,
) -> (StatusCode, Json<Response>) {
    let request = match body {
        Ok(Json(request)) => request,
        Err(err) => {
            return (
                err.status(),
                Json(Response::Problem(problem(
                    "body",
                    "expected a JSON Request matching contract.tsp",
                    &err.body_text(),
                ))),
            );
        }
    };
    if let Err(error) = request.validate() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(Response::Problem(error)),
        );
    }
    match backend.execute(request.clone()).await {
        Ok(response)
            if response.matches_request(&request) && !matches!(response, Response::Problem(_)) =>
        {
            (StatusCode::OK, Json(response))
        }
        Err(error) => (StatusCode::CONFLICT, Json(Response::Problem(error))),
        Ok(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(Response::Problem(problem(
                "response",
                "outcome unknown, inspect history before acting",
                "unmatched reply",
            ))),
        ),
    }
}
