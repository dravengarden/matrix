//! One request path for all clients. No retry on a lost answer.
use crate::{
    PATH,
    generated::{Close, CloseResult, Problem, Request, Response},
    problem,
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct Browser(pub Arc<dyn Fn() -> bool + Send + Sync>);

tokio::task_local! {
    pub(crate) static RECENT: Option<String>;
    pub(crate) static BROWSER: Option<(Browser, Request)>;
}

pub(crate) fn action(request: &Request) -> Option<Browser> {
    BROWSER
        .try_with(|entry| {
            let (browser, original) = entry.as_ref()?;
            (original == request && (browser.0)()).then(|| browser.clone())
        })
        .ok()
        .flatten()
}

pub(crate) const COMMAND_LIMIT: usize = 2 * 1024 * 1024;
/// The newer fields of a session row which the caller can read. An earlier page
/// that is still open refuses a row with a field it does not know.
pub const READS: &str = "matrix-reads";
/// Whether the page that asks can read this newer field.
pub(crate) fn reads(headers: &HeaderMap, field: &str) -> bool {
    let named = headers.get(READS).and_then(|v| v.to_str().ok());
    named.is_some_and(|v| v.split(',').any(|name| name == field))
}
/// The number of the count of notices at which the read of a list began.
pub(crate) const BEGAN: &str = "matrix-began";
pub(crate) const LEDGER_HEADER: &str = "matrix-ledger";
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

tokio::task_local! {
    pub(crate) static RETRY: Option<String>;
}
const MARK: &str = "matrix-prompt-fence";
#[derive(Clone)]
struct Retry;

// The browser receives only a domain-separated digest. It is neither a
// credential nor accepted in place of the host's normal authentication.
fn browser_mark(headers: &HeaderMap, fence: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"matrix-prompt-fence-v1");
    hash.update(fence);
    let mut cookies = headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .peekable();
    cookies.peek()?;
    for value in cookies {
        hash.update(value.as_bytes());
        hash.update([0]);
    }
    Some(format!("{:x}", hash.finalize()))
}

pub trait Backend: Send + Sync + 'static {
    fn retry_fence(&self, _: &Request) -> Option<String> {
        None
    }
    fn hold_mark(&self, _request: &Request) -> Option<String> {
        None
    }
    /// Every state with a higher number has what was done before this call.
    fn order(&self) -> Option<u64> {
        None
    }
    fn ledger_mark(&self) -> Option<String> {
        None
    }
    fn close(&self, _caller: Caller, _request: Close) -> Result<CloseResult, Problem> {
        Err(problem("operation", "close unavailable", ""))
    }
    fn execute(
        &self,
        caller: Caller,
        request: Request,
    ) -> impl Future<Output = Result<Response, Problem>> + Send;
}

pub fn router<B: Backend>(backend: B) -> Router {
    let mark = backend.ledger_mark();
    let routes = commands(backend);
    match mark {
        Some(value) => marked(routes, value),
        None => routes,
    }
}

pub(crate) fn commands<B: Backend>(backend: B) -> Router {
    Router::new()
        .route(PATH, post(command::<B>))
        // A predecessor must never mistake a conditional send for a plain one.
        .route(
            "/v1/commands/retry",
            post(command::<B>).layer(Extension(Retry)),
        )
        .layer(DefaultBodyLimit::max(COMMAND_LIMIT))
        .with_state(Arc::new(backend))
}

type CommandCapacity = (
    Option<Extension<Arc<tokio::sync::OwnedSemaphorePermit>>>,
    Option<Extension<ReceiptOnly>>,
);

// The installed clients exhaustively match Request and Response. Dispatch
// the separate TypeSpec Close exchange here without extending those unions.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Exchange {
    Close(Close),
    Command(Box<Request>),
}

// Only the typed command handler may opt a command into packing. Never
// infer eligibility from the serialized tag or a client's capability list.
#[derive(Clone)]
struct ReadOnly;

fn packable(request: &Request, outcome: &Result<Response, Problem>) -> bool {
    match (request, outcome) {
        (Request::ListSessions(_), Ok(Response::Listing(_))) => true,
        (Request::History(_), Ok(Response::RecordPage(page))) => [&page.queue, &page.stopped_queue]
            .into_iter()
            .flatten()
            .all(|queue| queue.editing.is_none()),
        _ => false,
    }
}

#[derive(Clone)]
pub(crate) enum Packing {
    Plain,
    Read(Browser, Option<Arc<tokio::sync::OwnedSemaphorePermit>>),
}

// Installed inside the sign-in boundary. A release runs offline, so the
// mark cannot change for the lifetime of the router. Old clients omit it.
pub(crate) fn marked(routes: Router, mark: String) -> Router {
    use axum::{
        extract::Request as HttpRequest,
        middleware::{self, Next},
    };
    routes.layer(middleware::from_fn(move |req: HttpRequest, next: Next| {
        let mark = mark.clone();
        async move {
            let transcript = req.uri().path() == "/v1/transcript";
            let browser = req.extensions().get::<Browser>().cloned();
            let slot = req
                .extensions()
                .get::<Arc<tokio::sync::OwnedSemaphorePermit>>()
                .cloned();
            let mut response = if !req.method().is_safe()
                && req
                    .headers()
                    .get_all(LEDGER_HEADER)
                    .iter()
                    .any(|v| v != mark.as_str())
            {
                (
                    StatusCode::CONFLICT,
                    Json(Response::Problem(problem(
                        "ledger",
                        "restored, check first",
                        "",
                    ))),
                )
                    .into_response()
            } else {
                next.run(req).await
            };
            let read = transcript || response.extensions_mut().remove::<ReadOnly>().is_some();
            response.extensions_mut().insert(match browser {
                Some(check) if read => Packing::Read(check, slot),
                _ => Packing::Plain,
            });
            response
                .headers_mut()
                .insert(LEDGER_HEADER, mark.parse().expect("ledger digest"));
            response
        }
    }))
}

/// The number of the newest change that a page has seen. It sends the highest
/// one that any answer told, so that no host shows it an older state.
pub(crate) const SEEN: &str = "matrix-seen";

pub(crate) fn seen(routes: Router, notices: crate::join::order::Notices) -> Router {
    routes.layer(axum::middleware::map_response(
        move |mut answer: axum::response::Response| {
            // After the state was read: it has no change that is newer.
            answer.headers_mut().insert(SEEN, notices.told().into());
            std::future::ready(answer)
        },
    ))
}

async fn command<B: Backend>(
    State(backend): State<Arc<B>>,
    identity: Option<Extension<Caller>>,
    retry: Option<Extension<Retry>>,
    browser: Option<Extension<Browser>>,
    (slot, reserve): CommandCapacity,
    headers: HeaderMap,
    body: Result<Json<Exchange>, JsonRejection>,
) -> axum::response::Response {
    let Some(Extension(caller)) = identity.filter(|c| c.valid()) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(Response::Problem(problem(
                "caller",
                "sign-in required",
                "unverified",
            ))),
        )
            .into_response();
    };
    let request = match body {
        Ok(Json(Exchange::Command(request))) => *request,
        Ok(Json(Exchange::Close(q))) => {
            if retry.is_some() {
                return StatusCode::PRECONDITION_FAILED.into_response();
            }
            if reserve.is_some() {
                return StatusCode::TOO_MANY_REQUESTS.into_response();
            }
            let response = match backend.close(caller, q) {
                Ok(body) => (StatusCode::OK, body),
                Err(e) if e.rule.starts_with("not accepted: ") => {
                    (StatusCode::CONFLICT, CloseResult::Problem(e))
                }
                Err(e) => (StatusCode::SERVICE_UNAVAILABLE, CloseResult::Problem(e)),
            };
            return (response.0, Json(response.1)).into_response();
        }
        Err(err) => {
            return (
                err.status(),
                Json(Response::Problem(problem(
                    "body",
                    "expected a JSON Request matching contract.tsp",
                    &err.body_text(),
                ))),
            )
                .into_response();
        }
    };
    if reserve.is_some() && !matches!(request, Request::Lookup(_)) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    if let Err(error) = request.validate() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(Response::Problem(error)),
        )
            .into_response();
    }
    if request.key().is_none() {
        crate::host::only_reads();
    }
    // Once dispatched, the turn has its own lifetime. Losing the socket
    // cannot cancel it. A failed task gives no evidence of a refusal.
    let input = request.clone();
    let kind = match request {
        Request::Prompt(_) => "prompt",
        Request::Create(_) => "create",
        Request::Lookup(_) => "lookup",
        Request::Steer(_) => "steer",
        _ if request.key().is_some() => "write",
        _ => "read",
    };
    let task = tasks::spawn(timings::carry(REASON.scope(
        std::cell::Cell::new("backend_error"),
        async move {
            let _slot = slot;
            let fence = if matches!(caller, Caller::Person { .. })
                && (matches!(input, Request::History(_) | Request::Lookup(_)) || retry.is_some())
            {
                backend.retry_fence(&input)
            } else {
                None
            };
            let mark = fence.as_deref().and_then(|f| browser_mark(&headers, f));
            if retry.is_some()
                && (!matches!(input, Request::Prompt(_))
                    || mark.is_none()
                    || headers.get(MARK).and_then(|h| h.to_str().ok()) != mark.as_deref())
            {
                return (
                    StatusCode::PRECONDITION_FAILED.into_response(),
                    "manual_retry",
                );
            }
            let owner = match &caller {
                Caller::Person { subject } if reads(&headers, "versions") => Some(subject.clone()),
                _ => None,
            };
            let recent = (owner.is_some() && reads(&headers, "recent")).then(|| {
                headers
                    .get("matrix-focus")
                    .and_then(|v| v.to_str().ok())
                    .filter(|id| crate::id("session", id).is_ok())
                    .unwrap_or_default()
                    .to_owned()
            });
            // Before the list is read: it has all that was changed until then.
            let began = (matches!(input, Request::ListSessions(_)) && reads(&headers, "began"))
                .then(|| backend.order())
                .flatten();
            let outcome = BROWSER
                .scope(
                    browser.map(|Extension(b)| (b, request.clone())),
                    RETRY.scope(
                        retry.and(fence),
                        RECENT.scope(recent, backend.execute(caller, input)),
                    ),
                )
                .await;
            let absent =
                kind == "lookup" && matches!(&outcome, Err(p) if p.rule == "never accepted");
            let pause_mark = if outcome.is_ok()
                && headers
                    .get(READS)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.split(',').any(|f| f == "pause_mark"))
            {
                backend.hold_mark(&request)
            } else {
                None
            };
            // Any later state holds what this command did.
            let order =
                (kind != "read" && kind != "lookup" && outcome.is_ok() && reads(&headers, "order"))
                    .then(|| backend.order())
                    .flatten();
            let choices = reads(&headers, "choices_once");
            let known = headers.get("matrix-known").cloned();
            // Check before compatibility filtering can erase an edit lease.
            let allowed = packable(&request, &outcome);
            let mut reply = reply(request, headers, outcome);
            let reason = if reply.0 == StatusCode::INTERNAL_SERVER_ERROR {
                REASON.with(std::cell::Cell::get)
            } else {
                "response_encoding"
            };
            let mut response = if let Some(owner) = owner
                && reply.0 == StatusCode::OK
            {
                versioned(&owner, &mut reply.1.0, known.as_ref(), choices)
            } else {
                reply.into_response()
            };
            if (absent || (kind == "read" && response.status().is_success()))
                && let Some(value) = mark.and_then(|v| v.parse().ok())
            {
                response.headers_mut().insert(MARK, value);
            }
            if response.status().is_success()
                && let Some(mark) = pause_mark.and_then(|m| m.parse().ok())
            {
                response.headers_mut().insert("matrix-pause-mark", mark);
            }
            if let Some(order) = order {
                response.headers_mut().insert("matrix-order", order.into());
            }
            if let Some(began) = began.filter(|_| response.status().is_success()) {
                response.headers_mut().insert(BEGAN, began.into());
            }
            if allowed {
                response.extensions_mut().insert(ReadOnly);
            }
            (response, reason)
        },
    )));
    let (response, reason) = match task.await {
        Ok(pair) => pair,
        Err(e) => (
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(Response::Problem(problem(
                    "operation",
                    "outcome unknown, inspect history before acting",
                    "",
                ))),
            )
                .into_response(),
            if e.is_panic() {
                "task_panic"
            } else {
                "task_cancelled"
            },
        ),
    };
    if response.status() == StatusCode::INTERNAL_SERVER_ERROR {
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr().lock(),
            "POST {PATH} status=500 kind={kind} reason={reason}"
        );
    }
    response
}

// Compare only the authorized, bounded wire view. Order advances even when
// nothing changed. Return each row's new observation time on a match.
pub(crate) fn version<T: serde::Serialize>(view: &T) -> Option<String> {
    use sha2::{Digest, Sha256};
    Some(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(view).ok()?)
    ))
}

// Scoped to the already authorized page, after projection and versioning.
// A reference always names an earlier row containing the literal menu.
fn choices_once(view: &Response) -> Option<serde_json::Value> {
    let mut wire = serde_json::to_value(view).ok()?;
    let mut seen = std::collections::HashMap::new();
    for (index, row) in wire
        .get_mut("sessions")?
        .as_array_mut()?
        .iter_mut()
        .enumerate()
    {
        let Some(menu) = row.get("options") else {
            continue;
        };
        let key = serde_json::to_vec(menu).ok()?;
        let first = *seen.entry(key).or_insert(index);
        if first != index {
            row.as_object_mut()?.remove("options");
            row["options_ref"] = first.into();
        }
    }
    Some(wire)
}

fn versioned(
    owner: &str,
    view: &mut Response,
    known: Option<&axum::http::HeaderValue>,
    choices: bool,
) -> axum::response::Response {
    let mut orders = Vec::new();
    let digest = match view {
        Response::Listing(page) => {
            for row in &mut page.sessions {
                orders.push((
                    row.order.take(),
                    std::mem::take(&mut row.changed_ms),
                    row.trash_waited_ms.take(),
                ));
            }
            let digest = version(&(owner, &*page));
            for (row, order) in page.sessions.iter_mut().zip(&orders) {
                (row.order, row.changed_ms, row.trash_waited_ms) = *order;
            }
            digest
        }
        Response::RecordPage(page) => {
            let order = page.summary.order.take();
            let digest = version(&(owner, &*page));
            page.summary.order = order;
            digest
        }
        _ => None,
    };
    let Some(tag) = digest.and_then(|s| s.parse::<axum::http::HeaderValue>().ok()) else {
        return Json(view).into_response();
    };
    // POST uses an explicit empty success, not HTTP cache revalidation.
    let mut answer = if matches!(view, Response::Listing(_))
        && Some(&tag) == known
        && orders.len() <= 100
        && orders.iter().all(|(order, ..)| order.is_some())
        && let Ok(times) = orders
            .iter()
            .map(|(order, changed, wait)| {
                let mut value = format!("{}/{changed}", order.unwrap_or_default());
                if let Some(ms) = wait {
                    value.push('/');
                    value.push_str(&ms.to_string());
                }
                value
            })
            .collect::<Vec<_>>()
            .join(",")
            .parse()
    {
        let mut empty = StatusCode::NO_CONTENT.into_response();
        empty.headers_mut().insert("matrix-orders", times);
        empty
    } else if choices
        && matches!(view, Response::Listing(_))
        && let Some(wire) = choices_once(view)
    {
        Json(wire).into_response()
    } else {
        Json(view).into_response()
    };
    answer.headers_mut().insert("matrix-version", tag);
    answer
}

pub(crate) fn reply(
    request: Request,
    headers: HeaderMap,
    outcome: Result<Response, Problem>,
) -> (StatusCode, Json<Response>) {
    match outcome.map(crate::presentation::bounded) {
        Ok(mut response)
            if response.matches_request(&request) && !matches!(response, Response::Problem(_)) =>
        {
            readable(&mut response, &headers);
            (StatusCode::OK, Json(response))
        }
        Err(error)
            if matches!(
                error.rule.as_str(),
                IN_PROGRESS | "operation closed" | "operation conflict"
            ) =>
        {
            (StatusCode::CONFLICT, Json(Response::Problem(error)))
        }
        // The page repeats this one by itself, with the same operation.
        Err(error)
            if matches!(request, Request::Prompt(_))
                && error.rule == crate::join::shelved::FULL =>
        {
            (
                StatusCode::INSUFFICIENT_STORAGE,
                Json(Response::Problem(error)),
            )
        }
        Err(error) if request.key().is_some() && !error.rule.starts_with("not accepted: ") => {
            // Other backends can return a public Problem directly. Only known
            // rules may refine the fallback. Never print an arbitrary rule.
            REASON.with(|reason| match error.rule.as_str() {
                "channel closed" => reason.set("channel_closed"),
                "unknown session" => reason.set("session_unavailable"),
                "outcome unknown" => reason.set("receipt_lost"),
                _ => {}
            });
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(Response::Problem(problem(
                    "operation",
                    "outcome unknown, look up the same operation ID before acting",
                    "",
                ))),
            )
        }
        Err(error) => (StatusCode::CONFLICT, Json(Response::Problem(error))),
        Ok(_) => {
            REASON.with(|r| r.set("unmatched_reply"));
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(Response::Problem(problem(
                    "response",
                    "outcome unknown, inspect history before acting",
                    "unmatched reply",
                ))),
            )
        }
    }
}

// Project only after bounding and validating the original rows. In queue_only
// a delivered prompt without attachments intentionally loses its required text.
pub(crate) fn readable(response: &mut Response, headers: &HeaderMap) {
    let reads = |field| reads(headers, field);
    // The page shows answers from the conversation. Their copies here are most
    // of a history, and it is read again after each change.
    if reads("brief")
        && let Response::RecordPage(page) = response
    {
        for item in &mut page.items {
            if let crate::generated::Visible::Delivered(done) = &mut item.state {
                done.reply.clear();
                // Only the queue adapter opts in. Delivered text is already
                // in the transcript. Keep IDs, origins and steer evidence.
                if reads("queue_only") && item.origin.is_none() {
                    item.text.clear();
                }
            }
        }
    }
    if !reads("stopping")
        && let Response::Accepted(accepted) = response
    {
        accepted.stopping = None;
    }
    if !reads("pause_mark") {
        match response {
            Response::RecordPage(page) => page.pause_mark = None,
            Response::LookupResult(found) => found.record.pause_mark = None,
            _ => {}
        }
    }
    if !reads("queue_lease") {
        let page = match response {
            Response::RecordPage(page) => Some(page),
            Response::LookupResult(found) => Some(&mut found.record),
            _ => None,
        };
        if let Some(queue) = page.and_then(|p| p.queue.as_mut()) {
            queue.editing = None;
        }
    }
    if !reads("drafts") || !reads("senders") {
        let items = match response {
            Response::RecordPage(page) => page.items.as_mut_slice(),
            Response::LookupResult(found) => found.record.items.as_mut_slice(),
            _ => &mut [],
        };
        for item in items {
            if !reads("drafts") {
                item.moved = None;
            }
            if !reads("senders") {
                item.from_session = None;
                for steer in item.steers.iter_mut().flatten() {
                    steer.from_session = None;
                }
            }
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
        if !reads("call_asks") {
            row.call_asks = None;
        }
        if !reads("sidebar") {
            row.split_place = None;
            row.background = None;
            row.watching = None;
        }
        if !reads("child_states") {
            row.task = None;
            row.passive = None;
            row.broken = None;
            row.updating = None;
        }
        if row.call.is_none() && !reads("planner") {
            row.parent = None;
        }
        if !reads("review_model") {
            row.review_model = None;
            if let Some(call) = &mut row.call {
                call.preset = None;
            }
        }
        if !reads("order") {
            row.order = None;
        }
        if !reads("context_time")
            && let Some(c) = row.context.as_mut()
        {
            c.observed_at_ms = None;
        }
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
        if !reads("call_notes")
            && let Some(call) = &mut row.call
        {
            call.notice_reason = None;
        }
        if !reads("pulls") {
            row.pulls = None;
        }
        if !reads("extensions") {
            row.extensions = None;
        }
        if !reads("installs") {
            row.installs = None;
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
        if !reads("policy_revision") {
            row.policy_revision = None;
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
        if !reads("trash_family") {
            row.trash_root = None;
        }
        if !reads("trash_kept") {
            row.trash_kept = None;
            row.trash_kept_reason = None;
            row.trash_version = None;
            row.trash_content = None;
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

// A saturated write pool must still allow a bounded receipt read.
#[derive(Clone)]
pub(crate) struct ReceiptOnly;

// Keep the cause across the public Problem conversion, scoped to this
// dispatch. Never log a request, identifier, dynamic error or panic payload.
tokio::task_local! {
    static REASON: std::cell::Cell<&'static str>;
}
pub(crate) fn note_failure(error: &anyhow::Error) {
    let _ = REASON.try_with(|reason| reason.set(classify(error)));
}
fn classify(error: &anyhow::Error) -> &'static str {
    if let Some(sql) = error.downcast_ref::<rusqlite::Error>() {
        return match sql.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy) => "database_busy",
            Some(rusqlite::ErrorCode::DatabaseLocked) => "database_locked",
            _ => "database_error",
        };
    }
    if let Some(task) = error.downcast_ref::<tokio::task::JoinError>() {
        return if task.is_panic() {
            "inner_panic"
        } else {
            "inner_cancelled"
        };
    }
    if error.is::<tokio::sync::oneshot::error::RecvError>()
        || error.is::<std::sync::mpsc::RecvError>()
    {
        return "channel_closed";
    }
    match error.to_string().as_str() {
        "Pack timeout" => "pack_timeout",
        "Pack connect timeout" => "pack_connect_timeout",
        "Pack busy" => "pack_busy",
        "Pack queue full" => "pack_queue_full",
        "Pack launcher stopped" => "pack_launcher_stopped",
        "actor queue full" => "actor_queue_full",
        "committed, receipt unavailable" => "committed_receipt_unavailable",
        "journal unavailable" => "journal_unavailable",
        "generation changed" => "journal_generation_changed",
        "plugin unavailable" | "no Pack" => "plugin_unavailable",
        "plugin changed" => "plugin_changed",
        "Pack preparation timeout" => "pack_preparation_timeout",
        "missing session" => "missing_session",
        "missing prompt" => "missing_prompt",
        "prompt already bound" => "prompt_already_bound",
        "paid account unavailable" => "account_unavailable",
        "stale turn" => "stale_turn",
        _ if error.is::<serde_json::Error>() => "invalid_json",
        "review required" => "review_required",
        _ if error.is::<pack_host::Rejected>() => "pack_rejected",
        _ if error.is::<clock::Elapsed>() => "deadline",
        _ if error.is::<std::io::Error>() => "io_error",
        _ => "backend_error",
    }
}

#[cfg(test)]
#[tasks::test]
async fn diagnostic_codes_do_not_include_error_text() {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    drop(tx);
    assert_eq!(
        classify(&anyhow::Error::new(rx.await.unwrap_err()).context("private")),
        "channel_closed"
    );
    let task = tasks::spawn(std::future::pending::<()>());
    task.abort();
    assert_eq!(classify(&task.await.unwrap_err().into()), "inner_cancelled");
    assert_eq!(classify(&anyhow::anyhow!("private")), "backend_error");
}

#[test]
fn quiet_list_changes_in_timestamps_need_no_second_body() {
    let mut view: Response = serde_json::from_value(serde_json::json!({
        "tag":"listing","sessions":[{"session":"n-a","title":"title","created_ms":1,
        "changed_ms":2,"activity":"idle","approvals":0,"questions":0,"queued":0,
        "last":1,"provider":"codex","start":{"tag":"ready"},"order":4}]
    }))
    .unwrap();
    let initial = versioned("reader", &mut view, None, false);
    let known = initial.headers().get("matrix-version");
    let Response::Listing(rows) = &mut view else {
        panic!("listing")
    };
    rows.sessions[0].changed_ms = 99;
    rows.sessions[0].order = Some(7);
    let next = versioned("reader", &mut view, known, true);
    assert_eq!(next.status(), 204);
    assert_eq!(next.headers()["matrix-orders"], "7/99");
    let Response::Listing(rows) = &mut view else {
        panic!("listing")
    };
    rows.sessions[0].title = "new title".into();
    assert_eq!(versioned("reader", &mut view, known, true).status(), 200);
}

#[cfg(test)]
#[tasks::test]
async fn list_choices_once() {
    let mut rows = Vec::new();
    for (i, mode) in ["a", "b", "a", "b"].iter().enumerate() {
        rows.push(
            serde_json::json!({"session":format!("n-{i}"),"title":"title","created_ms":1,
        "changed_ms":2,"activity":"idle","approvals":0,"questions":0,"queued":0,
        "last":1,"provider":"codex","start":{"tag":"ready"},"order":4,
        "options":[{"mode":mode,"description":"x".repeat(2500)}]}),
        );
    }
    let mut view: Response =
        serde_json::from_value(serde_json::json!({"tag":"listing","sessions":rows})).unwrap();
    let old = versioned("reader", &mut view, None, false);
    let new = versioned("reader", &mut view, None, true);
    assert_eq!(
        old.headers()["matrix-version"],
        new.headers()["matrix-version"]
    );
    let old = axum::body::to_bytes(old.into_body(), 20000).await.unwrap();
    let new = axum::body::to_bytes(new.into_body(), 20000).await.unwrap();
    assert!(new.len() + 4900 < old.len());
    let mut wire: serde_json::Value = serde_json::from_slice(&new).unwrap();
    let rows = wire["sessions"].as_array_mut().unwrap();
    for i in 2..4 {
        assert_eq!(
            rows[i].as_object_mut().unwrap().remove("options_ref"),
            Some((i - 2).into())
        );
        rows[i]["options"] = rows[i - 2]["options"].clone();
    }
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&old).unwrap(),
        wire
    );
}
