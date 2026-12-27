//! One request path for all clients. No retry on a lost answer.
use crate::{
    PATH,
    generated::{Problem, Request, Response},
    problem,
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::StatusCode,
    routing::post,
};
use std::sync::Arc;

pub(crate) const COMMAND_LIMIT: usize = 2 * 1024 * 1024;
pub(crate) const IN_PROGRESS: &str = "still in progress";

/// Installed per request by trusted sign-in middleware only. No wire decoder.
/// An agent remains a program even when acting on behalf of a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    Person { subject: String },
    AgentSession { session: String },
}

impl Caller {
    fn valid(&self) -> bool {
        match self {
            Self::Person { subject } => !subject.trim().is_empty() && subject.len() <= 512,
            Self::AgentSession { session } => crate::id("session", session).is_ok(),
        }
    }
}

pub trait Backend: Send + Sync + 'static {
    fn execute(
        &self,
        caller: Caller,
        request: Request,
    ) -> impl Future<Output = Result<Response, Problem>> + Send;
}

pub fn router<B: Backend>(backend: B) -> Router {
    Router::new()
        .route(PATH, post(command::<B>))
        .layer(DefaultBodyLimit::max(COMMAND_LIMIT))
        .with_state(Arc::new(backend))
}

async fn command<B: Backend>(
    State(backend): State<Arc<B>>,
    identity: Option<Extension<Caller>>,
    body: Result<Json<Request>, JsonRejection>,
) -> (StatusCode, Json<Response>) {
    let Some(Extension(caller)) = identity.filter(|c| c.valid()) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(Response::Problem(problem(
                "caller",
                "sign-in required",
                "unverified",
            ))),
        );
    };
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
    // Once dispatched, the turn has its own lifetime. Losing the socket
    // cannot cancel it. A failed task gives no evidence of a refusal.
    let input = request.clone();
    let outcome = if request.key().is_some() {
        match tokio::spawn(async move { backend.execute(caller, input).await }).await {
            Ok(response) => response,
            Err(_) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(Response::Problem(problem(
                        "operation",
                        "outcome unknown, inspect history before acting",
                        "",
                    ))),
                );
            }
        }
    } else {
        backend.execute(caller, input).await
    };
    match outcome.map(crate::presentation::bounded) {
        Ok(response)
            if response.matches_request(&request) && !matches!(response, Response::Problem(_)) =>
        {
            (StatusCode::OK, Json(response))
        }
        Err(error) if error.rule == IN_PROGRESS => {
            (StatusCode::CONFLICT, Json(Response::Problem(error)))
        }
        Err(error) if request.key().is_some() && !error.rule.starts_with("not accepted: ") => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(Response::Problem(problem(
                "operation",
                "outcome unknown, look up the same operation ID before acting",
                "",
            ))),
        ),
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
