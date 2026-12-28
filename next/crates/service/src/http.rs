//! One request path for all clients. No retry on a lost answer.
use crate::{
    PATH,
    generated::{Problem, Request, Response},
    problem,
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use std::sync::Arc;

pub(crate) const COMMAND_LIMIT: usize = 2 * 1024 * 1024;
/// The newer fields of a session row which the caller can read. An earlier page
/// that is still open refuses a row with a field it does not know.
pub const READS: &str = "matrix-reads";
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
    slot: Option<Extension<Arc<tokio::sync::OwnedSemaphorePermit>>>,
    headers: HeaderMap,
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
        match tokio::spawn(async move {
            let _slot = slot;
            backend.execute(caller, input).await
        })
        .await
        {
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
    let outcome = outcome.map(|mut response| {
        readable(&mut response, &headers);
        crate::presentation::bounded(response)
    });
    match outcome {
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

fn readable(response: &mut Response, headers: &HeaderMap) {
    let named = headers.get(READS).and_then(|v| v.to_str().ok());
    let reads = |field| named.is_some_and(|v| v.split(',').any(|name| name == field));
    if !reads("drafts") {
        let items = match response {
            Response::RecordPage(page) => page.items.as_mut_slice(),
            Response::LookupResult(found) => found.record.items.as_mut_slice(),
            _ => &mut [],
        };
        for item in items {
            item.moved = None;
        }
    }
    if !reads("trash_kept")
        && let Response::Stored(stored) = response
    {
        stored.trash_version = None;
    }
    let rows = match response {
        Response::Listing(list) => list.sessions.as_mut_slice(),
        Response::RecordPage(page) => std::slice::from_mut(&mut page.summary),
        Response::LookupResult(found) => std::slice::from_mut(&mut found.record.summary),
        _ => return,
    };
    for row in rows {
        if !reads("memory_notice") {
            row.memory_notice = None;
        }
        if !reads("automatic") {
            row.automatic = None;
        }
        if !reads("update") {
            row.update = None;
        }
        if !reads("login_scope") {
            row.login_scope = None;
        }
        if !reads("files") {
            row.files = None;
        }
        if !reads("tree") {
            row.tree = None;
            row.folder = None;
        }
        if !reads("selection")
            && let Some(call) = &mut row.call
        {
            call.selection = None;
        }
        if !reads("pulls") {
            row.pulls = None;
        }
        if !reads("extensions") {
            row.extensions = None;
        }
        if !reads("repository") {
            row.repository = None;
            row.worktree = None;
        }
        if !reads("changes") {
            row.changes = None;
        }
        if !reads("calls") {
            row.calls = None;
        }
        if !reads("commands") {
            row.commands = None;
        }
        if !reads("muted") {
            row.muted = None;
        }
        if !reads("paused") {
            row.paused = None;
        }
        if !reads("drafts") {
            row.drafts = None;
        }
        if !reads("clear") {
            row.clear = None;
        }
        if !reads("trash_kept") {
            row.trash_kept = None;
            row.trash_version = None;
            row.trash_waited_ms = None;
        }
        if !reads("handoff") {
            row.continued_from = None;
            row.handoff_resumed = None;
            row.fork_account = None;
            row.handoff_version = None;
        }
        if !reads("delivery") {
            row.wrap = None;
        }
        if !reads("delivery")
            && let Some(steer) = &mut row.steer
        {
            steer.target = None;
            steer.checkpoint = None;
        }
        if !reads("agent") {
            row.agent = None;
        }
        if !reads("forked") {
            row.forked = None;
        }
    }
}
