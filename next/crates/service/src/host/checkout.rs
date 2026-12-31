//! What the checkout of a session holds, for the person of the session only.
//! Every answer comes from the Machine and is kept nowhere.
use super::machine::{Machines, Refusal};
use crate::{
    generated::{Changes, ChangesAsk, DiffAsk, FileAsk, FileDiff, FilePart, Tree, TreeAsk},
    http::Caller,
    join::{Joined, manage::Offers},
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use machine_wire::CheckoutView;
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeSet,
    path::{Component, Path},
    sync::Arc,
};

type Refused = (StatusCode, &'static str);

/// A question of the page, for the Machine which has the checkout.
trait Ask: DeserializeOwned + Send + 'static {
    type Shown: DeserializeOwned + Serialize;
    fn session(&self) -> String;
    fn view(self, root: String) -> CheckoutView;
    fn offered(offers: &Offers) -> &BTreeSet<String>;
    fn valid(&self) -> bool {
        true
    }
    fn extension() -> bool {
        false
    }
    fn siblings(&self) -> bool {
        false
    }
    fn sound(_: &Self::Shown) -> bool {
        true
    }
}

impl Ask for TreeAsk {
    type Shown = Tree;
    fn session(&self) -> String {
        self.session.clone()
    }
    fn view(self, root: String) -> CheckoutView {
        let path = self.path;
        CheckoutView::Tree { root, path }
    }
    fn offered(offers: &Offers) -> &BTreeSet<String> {
        &offers.tree
    }
    fn sound(tree: &Tree) -> bool {
        (tree.entries.iter()).all(|entry| {
            !matches!(entry.name.as_str(), "." | "..")
                && !entry.name.contains(|c: char| c == '/' || c.is_control())
        })
    }
}

impl Ask for FileAsk {
    type Shown = FilePart;
    fn session(&self) -> String {
        self.session.clone()
    }
    fn view(self, root: String) -> CheckoutView {
        CheckoutView::File {
            root,
            path: self.path,
            offset: self.offset.unwrap_or(0),
            revision: self.revision,
        }
    }
    fn offered(offers: &Offers) -> &BTreeSet<String> {
        &offers.tree
    }
}

impl Ask for ChangesAsk {
    type Shown = Changes;
    fn session(&self) -> String {
        self.session.clone()
    }
    fn view(self, root: String) -> CheckoutView {
        let base = self.base;
        CheckoutView::Changes { root, base }
    }
    fn offered(offers: &Offers) -> &BTreeSet<String> {
        &offers.changes
    }
    fn sound(changes: &Changes) -> bool {
        (changes.entries.iter())
            .flat_map(|entry| [Some(&entry.path), entry.old.as_ref()])
            .flatten()
            .all(|name| {
                !name.contains(char::is_control)
                    && (Path::new(name).components())
                        .all(|part| matches!(part, Component::Normal(_)))
            })
    }
}

impl Ask for DiffAsk {
    type Shown = FileDiff;
    fn session(&self) -> String {
        self.session.clone()
    }
    fn view(self, root: String) -> CheckoutView {
        CheckoutView::Diff {
            root,
            path: self.path,
            old: self.old,
            base: self.base,
            context: self.context.min(100),
            whitespace: self.whitespace,
        }
    }
    fn offered(offers: &Offers) -> &BTreeSet<String> {
        &offers.changes
    }
}

impl Ask for crate::generated::ExtensionAsk {
    fn extension() -> bool {
        true
    }
    type Shown = machine_wire::extensions::Response;
    fn session(&self) -> String {
        self.session.clone()
    }
    fn view(self, root: String) -> CheckoutView {
        use machine_wire::extensions::{Identity, Operation, Request};
        let operation = match self.resource {
            None => Operation::Inventory,
            Some(q) => Operation::Read {
                identity: Identity {
                    plugin_id: q.plugin,
                    plugin_version: q.version,
                    generation_digest: q.digest,
                },
                remote: q.remote,
                view: q.view,
                item: q.item,
                filter: q.filter,
                page: q.page as u32,
                review: None,
                discovery: None,
            },
        };
        CheckoutView::Extension(Box::new(Request { root, operation }))
    }
    fn offered(offers: &Offers) -> &BTreeSet<String> {
        &offers.extensions
    }
}

impl Ask for crate::generated::PullAsk {
    fn extension() -> bool {
        true
    }
    type Shown = machine_wire::extensions::Response;
    fn session(&self) -> String {
        self.session.clone()
    }
    fn valid(&self) -> bool {
        let q = &self.resource;
        q.filter.is_none()
            && match (&self.discovery, &self.review) {
                (Some(d), None) => {
                    q.item.is_none()
                        && q.page <= 50
                        && (q.page == 1 || d.account.is_some())
                        && matches!(d.state.as_str(), "open" | "closed" | "merged" | "all")
                        && match d.relation.as_str() {
                            "branches" => d.current && d.state == "open",
                            "author" | "review" | "assigned" | "all" => true,
                            _ => false,
                        }
                }
                (None, Some(r)) => {
                    q.item
                        .as_ref()
                        .is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit()))
                        && q.page <= 150
                        && (q.page == 1 || (r.repository_id.is_some() && r.revision.is_some()))
                }
                _ => false,
            }
    }
    fn view(self, root: String) -> CheckoutView {
        use machine_wire::extensions::{Identity, Operation, PullDiscovery, Request, ReviewRead};
        let q = self.resource;
        let operation = Operation::Read {
            identity: Identity {
                plugin_id: q.plugin,
                plugin_version: q.version,
                generation_digest: q.digest,
            },
            remote: q.remote,
            view: q.view,
            item: q.item,
            filter: None,
            page: q.page as u32,
            review: self.review.map(|r| {
                Box::new(ReviewRead {
                    repository_id: r.repository_id,
                    revision: r.revision,
                    repository: r.repository,
                })
            }),
            discovery: self.discovery.map(|d| {
                Box::new(PullDiscovery {
                    relation: d.relation,
                    state: d.state,
                    current_repository: d.current,
                    account: d.account,
                })
            }),
        };
        CheckoutView::Extension(Box::new(Request { root, operation }))
    }
    fn offered(offers: &Offers) -> &BTreeSet<String> {
        &offers.pulls
    }
    fn sound(reply: &Self::Shown) -> bool {
        use machine_wire::extensions::Response;
        matches!(
            reply,
            Response::Pulls { .. } | Response::Review { .. } | Response::Unavailable { .. }
        )
    }
}

impl Ask for crate::generated::FileBlobAsk {
    type Shown = crate::generated::FileBlob;
    fn session(&self) -> String {
        self.session.clone()
    }
    fn view(self, root: String) -> CheckoutView {
        CheckoutView::FileBlob {
            root,
            path: self.path,
        }
    }
    fn offered(offers: &Offers) -> &BTreeSet<String> {
        &offers.selection
    }
}

impl Ask for crate::generated::LogAsk {
    type Shown = crate::generated::LogPage;
    fn siblings(&self) -> bool {
        self.after.is_none()
    }
    fn session(&self) -> String {
        self.session.clone()
    }
    fn view(self, root: String) -> CheckoutView {
        CheckoutView::Log {
            root,
            after: self.after,
            worktrees: Vec::new(),
        }
    }
    fn offered(offers: &Offers) -> &BTreeSet<String> {
        &offers.repository
    }
}

impl Ask for crate::generated::CommitAsk {
    type Shown = crate::generated::CommitInfo;
    fn session(&self) -> String {
        self.session.clone()
    }
    fn view(self, root: String) -> CheckoutView {
        CheckoutView::Commit {
            root,
            oid: self.oid,
        }
    }
    fn offered(offers: &Offers) -> &BTreeSet<String> {
        &offers.repository
    }
}

impl Ask for crate::generated::PatchAsk {
    type Shown = crate::generated::FileDiff;
    fn session(&self) -> String {
        self.session.clone()
    }
    fn view(self, root: String) -> CheckoutView {
        CheckoutView::Patch {
            root,
            oid: self.oid,
            path: self.path,
        }
    }
    fn offered(offers: &Offers) -> &BTreeSet<String> {
        &offers.repository
    }
}

pub(super) fn routes(service: Joined, machines: Arc<Machines>) -> Router {
    Router::new()
        .route(
            "/v1/repository/file-blob",
            route::<crate::generated::FileBlobAsk>(&service, &machines),
        )
        .route(
            "/v1/pulls",
            route::<crate::generated::PullAsk>(&service, &machines),
        )
        .route(
            "/v1/extensions",
            route::<crate::generated::ExtensionAsk>(&service, &machines),
        )
        .route(
            "/v1/repository/log",
            route::<crate::generated::LogAsk>(&service, &machines),
        )
        .route(
            "/v1/repository/commit",
            route::<crate::generated::CommitAsk>(&service, &machines),
        )
        .route(
            "/v1/repository/patch",
            route::<crate::generated::PatchAsk>(&service, &machines),
        )
        .route("/v1/tree", route::<TreeAsk>(&service, &machines))
        .route("/v1/file", route::<FileAsk>(&service, &machines))
        .route("/v1/changes", route::<ChangesAsk>(&service, &machines))
        .route("/v1/diff", route::<DiffAsk>(&service, &machines))
}

fn route<A: Ask>(service: &Joined, machines: &Arc<Machines>) -> axum::routing::MethodRouter {
    let (service, machines) = (service.clone(), machines.clone());
    post(
        move |caller: Option<Extension<Caller>>, body: Bytes| async move {
            // Always JSON for the page, never a document of this origin.
            let headers = [
                (header::CACHE_CONTROL, "no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ];
            match show::<A>(service, machines, caller, &body).await {
                Ok(shown) => (headers, Json(shown)).into_response(),
                Err((status, reason)) => refused(status, reason),
            }
        },
    )
}

fn refused(status: StatusCode, reason: &str) -> Response {
    (status, Json(serde_json::json!({"reason":reason}))).into_response()
}

async fn show<A: Ask>(
    service: Joined,
    machines: Arc<Machines>,
    caller: Option<Extension<Caller>>,
    body: &[u8],
) -> Result<A::Shown, Refused> {
    let forbidden = (StatusCode::FORBIDDEN, "person of this session required");
    let failed = (StatusCode::BAD_GATEWAY, "The Machine cannot show this now");
    let Some(Extension(caller @ Caller::Person { .. })) = caller else {
        return Err(forbidden);
    };
    let ask: A = serde_json::from_slice(body)
        .map_err(|_| (StatusCode::UNPROCESSABLE_ENTITY, "invalid question"))?;
    if !ask.valid() {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, "invalid question"));
    }
    let session = ask.session();
    let name = session.clone();
    let siblings = ask.siblings();
    let prepared = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let Some(place) = service.place(caller.clone(), &name, A::offered)? else {
            return Ok(None);
        };
        if A::extension() && service.automation_session(&name)? {
            return Ok(None);
        }
        let paths = if siblings {
            service.worktrees(&caller, &name, &place)?
        } else {
            Vec::new()
        };
        Ok(Some((place, paths)))
    })
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or(forbidden)?
    .ok_or((StatusCode::CONFLICT, "Not available for this session"))?;
    let (place, paths) = prepared;
    let mut view = ask.view(place.root);
    if let CheckoutView::Log { worktrees, .. } = &mut view {
        worktrees.clone_from(&paths);
    }
    let mut answer = machines
        .view(place.machine, session, view)
        .await
        .map_err(|refusal| match refusal {
            Refusal::Away => (StatusCode::SERVICE_UNAVAILABLE, "The Machine is away"),
            Refusal::Full => (StatusCode::TOO_MANY_REQUESTS, "Too many questions at once"),
            Refusal::Slow => (StatusCode::GATEWAY_TIMEOUT, "The Machine did not answer"),
            Refusal::Unavailable => failed,
            Refusal::Said((status, reason)) => {
                (StatusCode::from_u16(status).unwrap_or(failed.0), reason)
            }
        })?;
    if let Some(rows) = answer
        .get_mut("worktrees")
        .and_then(serde_json::Value::as_array_mut)
    {
        rows.retain(|row| {
            row["path"]
                .as_str()
                .is_some_and(|p| paths.iter().any(|a| a == p))
        });
    }
    serde_json::from_value(answer)
        .ok()
        .filter(A::sound)
        .ok_or(failed)
}
