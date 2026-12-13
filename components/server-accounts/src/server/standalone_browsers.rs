//! Standalone Machine browsers (chg-9c8gx3): owner-created general-purpose
//! browsers that belong to no Provider account, browser share or legacy
//! card, on the unchanged Machine browser runtime. Routes live under
//! `/api/browsers`; instances are named by `brw-` id and the Machine key is
//! never shown. Every mutation and the viewer need a human caller.
//! See `specs/domains/standalone-browsers.md`.

use super::*;
use crate::machine_protocol::machine_browser::{Command, Viewport};
use crate::server::provider_accounts::browser::destination;
use crate::store::standalone_browsers::{self as records, Mutated, NewBrowser, Update};
use lifecycle::{StandaloneInstanceRef, logged};
use serde_json::{Value, json};

pub mod lifecycle;
pub mod viewer;

pub use lifecycle::start;

/// Owner-visible label bound, as for Sessions-tree folders.
const LABEL_MAX_CHARS: usize = 80;

/// Only a person drives a standalone browser: a static API bearer, an
/// automation credential or an automation device never does.
pub fn human(auth: &AuthenticatedProductRequest) -> Result<(), &'static str> {
    if auth.is_person() {
        Ok(())
    } else {
        Err("human_required")
    }
}

pub fn error_status(code: &str) -> StatusCode {
    match code {
        "unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        "browser_not_found" => StatusCode::NOT_FOUND,
        "human_required" => StatusCode::FORBIDDEN,
        "invalid_argument"
        | "invalid_viewport"
        | "invalid_label"
        | "invalid_start_url"
        | "browser_instance_mismatch" => StatusCode::BAD_REQUEST,
        "browser_delete_pending" | "browser_reset_pending" => StatusCode::ACCEPTED,
        _ => StatusCode::CONFLICT,
    }
}

fn respond(result: Result<Value, &'static str>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(code) => (error_status(code), Json(json!({"error":{"code":code}}))).into_response(),
    }
}

/// Collapse whitespace and bound the label; `None` when empty or too long.
fn normalize_label(label: &str) -> Option<String> {
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = label.chars().count();
    (count > 0 && count <= LABEL_MAX_CHARS && !label.chars().any(char::is_control)).then_some(label)
}

fn request_hash(value: &Value) -> String {
    crate::admin::hex_sha256(value.to_string().as_bytes())
}

fn operation_valid(operation: &str) -> bool {
    !operation.is_empty()
        && operation.len() <= 128
        && operation.chars().all(|c| c.is_ascii_graphic())
}

/// A mutation result as the route answers it.
fn mutated(result: Mutated) -> Response {
    match result {
        Mutated::Done(value) => Json(client_row(&value)).into_response(),
        Mutated::Refused(code) => respond(Err(code)),
        Mutated::Conflict(row) => (
            StatusCode::CONFLICT,
            Json(json!({"error":{"code":"revision_conflict"},"browser": client_row(&records::row_value(&row))})),
        )
            .into_response(),
    }
}

/// The fields of a stored row a client sees.
fn client_row(value: &Value) -> Value {
    json!({
        "browser_id": value["browser_id"],
        "revision": value["revision"],
        "label": value["label"],
        "machine_id": value["machine_id"],
        "folder_id": value["folder_id"],
        "position": value["position"],
        "start_url": value["start_url"],
        "start_navigated": !value["start_navigation_ms"].is_null(),
        "deleting": !value["deleting_ms"].is_null(),
        "pending_reset": !value["pending_reset_request_id"].is_null(),
        "profile_revision": value["profile_revision"],
        "created_ms": value["created_ms"],
    })
}

pub async fn http_index(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
) -> Response {
    respond(index_value(&state, &auth.principal.user_id).await)
}

async fn index_value(state: &AppState, owner: &str) -> Result<Value, &'static str> {
    let mut rows = crate::server::provider_accounts::browser::index::rows(state, owner).await?;
    let store = state.store.as_ref().ok_or("unavailable")?;
    for row in store
        .standalone_browsers(owner)
        .await
        .map_err(logged("unavailable"))?
    {
        rows.push(json!({"origin":"general","id":row.browser_id,"label":row.label,
            "machines":[{"machine_id":row.machine_id,"guarded":destination::guarded(state,&row.machine_id)}],
            "state":lifecycle::cached_state(state,owner,&row)["state"],"pinned":false,
            "pinned_machine":null,"accounts":[],"folder_id":row.folder_id,"deleting":row.deleting()}));
    }
    Ok(json!({"browsers":rows}))
}

pub async fn http_list(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
) -> Response {
    respond(list_value(&state, &auth.principal.user_id).await)
}

/// The owner's standalone browsers with their cached state, the gate, the
/// limit and the Machines a new one may be created on (HTTP and MCP).
pub async fn list_value(state: &AppState, owner: &str) -> Result<Value, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let rows = store
        .standalone_browsers(owner)
        .await
        .map_err(logged("unavailable"))?;
    let browsers: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut value = client_row(&records::row_value(row));
            value["state"] = lifecycle::cached_state(state, owner, row);
            value
        })
        .collect();
    let machines: Vec<Value> = lifecycle::capable_machines(state)
        .into_iter()
        .map(|machine_id| json!({ "machine_id": machine_id, "guarded": destination::guarded(state,&machine_id) }))
        .collect();
    Ok(json!({
        "gate": if lifecycle::gate_open(state) { "enabled" } else { "not_enabled" },
        "limit": records::MAX_BROWSERS,
        "default_machine": destination::default_machine(state),
        "capable_machines": machines,
        "browsers": browsers,
    }))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBody {
    operation_id: String,
    label: Option<String>,
    #[serde(default)]
    machine_id: String,
    start_url: Option<String>,
    folder_id: Option<String>,
    position: Option<i64>,
}

pub async fn http_create(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Json(body): Json<CreateBody>,
) -> Response {
    if let Err(code) = human(&auth) {
        return respond(Err(code));
    }
    respond_mutation(create(&state, &auth.principal.user_id, body).await)
}

fn respond_mutation(result: Result<Mutated, &'static str>) -> Response {
    match result {
        Ok(result) => mutated(result),
        Err(code) => respond(Err(code)),
    }
}

async fn create(state: &AppState, owner: &str, body: CreateBody) -> Result<Mutated, &'static str> {
    lifecycle::gate(state)?;
    if !operation_valid(&body.operation_id) {
        return Err("invalid_argument");
    }
    let store = state.store.as_ref().ok_or("unavailable")?;
    let hash = request_hash(&json!({
        "label": body.label, "machine_id": body.machine_id, "start_url": body.start_url,
        "folder_id": body.folder_id, "position": body.position,
    }));
    let existing = store
        .standalone_browsers(owner)
        .await
        .map_err(logged("unavailable"))?;
    let label = match body.label.as_deref() {
        Some(label) => normalize_label(label).ok_or("invalid_label")?,
        None => format!("Browser {}", existing.len() + 1),
    };
    if let Some(url) = &body.start_url
        && !lifecycle::start_url_valid(url)
    {
        return Err("invalid_start_url");
    }
    if body
        .folder_id
        .as_ref()
        .is_some_and(|folder| folder.is_empty() || folder.len() > 128)
    {
        return Err("invalid_argument");
    }
    let machine_id = if body.machine_id.is_empty() {
        destination::default_machine(state).ok_or("browser_machine_unavailable")?
    } else {
        body.machine_id
    };
    lifecycle::eligible(state, &machine_id)?;
    let browser_id = crate::model::short_id::mint_s("brw");
    let key = lifecycle::key_of(owner, &browser_id);
    lifecycle::key_conflict(state, owner, &key).await?;
    let now = now_ms();
    let new = NewBrowser {
        instance_id: crate::server::provider_accounts::browser::instance_id(
            owner,
            &key,
            &machine_id,
        ),
        browser_id,
        label,
        machine_id,
        start_url: body.start_url,
        folder_id: body.folder_id,
        position: body.position.unwrap_or(now),
    };
    store
        .create_standalone_browser(owner, (&body.operation_id, &hash), &new, now)
        .await
        .map_err(logged("unavailable"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateBody {
    operation_id: String,
    expected_revision: u64,
    label: Option<String>,
    /// `""` moves the browser to the top level.
    folder_id: Option<String>,
    position: Option<i64>,
}

pub async fn http_update(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(browser_id): Path<String>,
    Json(body): Json<UpdateBody>,
) -> Response {
    if let Err(code) = human(&auth) {
        return respond(Err(code));
    }
    let owner = auth.principal.user_id.clone();
    let result = async {
        lifecycle::owned(&state, &owner, &browser_id).await?;
        if !operation_valid(&body.operation_id) {
            return Err("invalid_argument");
        }
        let label = match body.label.as_deref() {
            Some(label) => Some(normalize_label(label).ok_or("invalid_label")?),
            None => None,
        };
        let hash = request_hash(&json!({
            "browser_id": browser_id, "expected_revision": body.expected_revision,
            "label": body.label, "folder_id": body.folder_id, "position": body.position,
        }));
        let update = Update {
            label,
            folder_id: body
                .folder_id
                .map(|folder| (!folder.is_empty()).then_some(folder)),
            position: body.position,
        };
        let store = state.store.as_ref().ok_or("unavailable")?;
        store
            .update_standalone_browser(
                &owner,
                (&body.operation_id, &hash),
                (&browser_id, body.expected_revision),
                &update,
                now_ms(),
            )
            .await
            .map_err(logged("unavailable"))
    }
    .await;
    respond_mutation(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteBody {
    operation_id: String,
    expected_revision: u64,
}

/// Raise the deletion fence, end every viewer, and try the revocation now;
/// the answer says whether the browser is gone or still `deleting` (the
/// reconciler finishes it once the Machine confirms).
pub async fn http_delete(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(browser_id): Path<String>,
    Json(body): Json<DeleteBody>,
) -> Response {
    if let Err(code) = human(&auth) {
        return respond(Err(code));
    }
    let owner = auth.principal.user_id.clone();
    let fenced = async {
        lifecycle::owned(&state, &owner, &browser_id).await?;
        if !operation_valid(&body.operation_id) {
            return Err("invalid_argument");
        }
        let hash = request_hash(&json!({
            "delete": browser_id, "expected_revision": body.expected_revision,
        }));
        let store = state.store.as_ref().ok_or("unavailable")?;
        store
            .begin_standalone_browser_delete(
                &owner,
                (&body.operation_id, &hash),
                (&browser_id, body.expected_revision),
                now_ms(),
            )
            .await
            .map_err(logged("unavailable"))
    }
    .await;
    let row = match fenced {
        Ok(Mutated::Done(value)) => value,
        Ok(other) => return mutated(other),
        Err("browser_not_found") => return Json(json!({"deleted": true})).into_response(),
        Err(code) => return respond(Err(code)),
    };
    state
        .browsers
        .cancel_account_viewers(lifecycle::key_of(&owner, &browser_id).as_str());
    match lifecycle::drive_delete(&state, &owner, &browser_id).await {
        Ok(true) => Json(json!({"deleted": true})).into_response(),
        _ => (
            StatusCode::ACCEPTED,
            Json(json!({"deleted": false, "browser": client_row(&row)})),
        )
            .into_response(),
    }
}

pub async fn http_state(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(browser_id): Path<String>,
) -> Response {
    let owner = &auth.principal.user_id;
    let result = async {
        let row = lifecycle::owned(&state, owner, &browser_id).await?;
        let mut value = client_row(&records::row_value(&row));
        value["state"] = lifecycle::current_state(&state, owner, &row).await;
        value["gate"] = json!(if lifecycle::gate_open(&state) {
            "enabled"
        } else {
            "not_enabled"
        });
        value["machine_available"] = json!(lifecycle::eligible(&state, &row.machine_id).is_ok());
        Ok(value)
    }
    .await;
    respond(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenBody {
    width: u32,
    height: u32,
    scale: u8,
}

pub async fn http_open(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(browser_id): Path<String>,
    Json(body): Json<OpenBody>,
) -> Response {
    if let Err(code) = human(&auth) {
        return respond(Err(code));
    }
    let viewport = Viewport {
        width: body.width,
        height: body.height,
        scale: body.scale,
    };
    respond(lifecycle::open(&state, &auth.principal.user_id, &browser_id, viewport).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceBody {
    machine_id: String,
    instance: StandaloneInstanceRef,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavigateBody {
    machine_id: String,
    instance: StandaloneInstanceRef,
    url: String,
    attachment_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResizeBody {
    machine_id: String,
    instance: StandaloneInstanceRef,
    attachment_id: String,
    width: u32,
    height: u32,
}

pub async fn http_navigate(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(browser_id): Path<String>,
    Json(body): Json<NavigateBody>,
) -> Response {
    if let Err(code) = human(&auth) {
        return respond(Err(code));
    }
    if !lifecycle::start_url_valid(&body.url) {
        return respond(Err("invalid_argument"));
    }
    let (url, attachment_id) = (body.url, body.attachment_id);
    respond(
        lifecycle::instance_command(
            &state,
            &auth.principal.user_id,
            (&browser_id, true),
            (&body.machine_id, &body.instance),
            move |instance| Command::Navigate {
                instance,
                url,
                attachment_id,
            },
            crate::server::provider_accounts::browser::COMMAND_TIMEOUT,
        )
        .await,
    )
}

pub async fn http_resize(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(browser_id): Path<String>,
    Json(body): Json<ResizeBody>,
) -> Response {
    if let Err(code) = human(&auth) {
        return respond(Err(code));
    }
    let (attachment_id, width, height) = (body.attachment_id, body.width, body.height);
    respond(
        lifecycle::instance_command(
            &state,
            &auth.principal.user_id,
            (&browser_id, true),
            (&body.machine_id, &body.instance),
            move |instance| Command::Resize {
                instance,
                attachment_id,
                width,
                height,
            },
            crate::server::provider_accounts::browser::COMMAND_TIMEOUT,
        )
        .await,
    )
}

pub async fn http_snapshot(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(browser_id): Path<String>,
    Json(body): Json<InstanceBody>,
) -> Response {
    if let Err(code) = human(&auth) {
        return respond(Err(code));
    }
    respond(
        lifecycle::instance_command(
            &state,
            &auth.principal.user_id,
            (&browser_id, true),
            (&body.machine_id, &body.instance),
            |instance| Command::Snapshot { instance },
            crate::server::provider_accounts::browser::HIBERNATE_TIMEOUT,
        )
        .await,
    )
}

pub async fn http_hibernate(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(browser_id): Path<String>,
    Json(body): Json<InstanceBody>,
) -> Response {
    if let Err(code) = human(&auth) {
        return respond(Err(code));
    }
    respond(
        lifecycle::instance_command(
            &state,
            &auth.principal.user_id,
            (&browser_id, false),
            (&body.machine_id, &body.instance),
            |instance| Command::Hibernate { instance },
            crate::server::provider_accounts::browser::HIBERNATE_TIMEOUT,
        )
        .await,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetBody {
    expected_profile_revision: u64,
}

pub async fn http_reset(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(browser_id): Path<String>,
    Json(body): Json<ResetBody>,
) -> Response {
    if let Err(code) = human(&auth) {
        return respond(Err(code));
    }
    respond(
        lifecycle::reset(
            &state,
            &auth.principal.user_id,
            &browser_id,
            body.expected_profile_revision,
        )
        .await,
    )
}

#[cfg(test)]
pub(crate) mod lifecycle_tests;
#[cfg(test)]
mod tests;

#[tokio::test]
async fn browser_index_projects_all_origins_without_keys_and_leaves_list_unchanged() {
    use crate::server::provider_accounts::browser::navigate_tests::{
        add_account, network_tests::change, restricted_state,
    };
    use crate::store::provider_accounts::{
        Change,
        browser_shares::{Member, share_key},
    };
    const OWNER: &str = "owner";
    let dir = tempfile::tempdir().unwrap();
    let (state, store) = restricted_state(dir.path(), &["claude-code=alpha".into()]).await;
    let own = add_account(&store, "one", "codex", "Fox").await;
    let linked = add_account(&store, "two", "claude-code", "Finch").await;
    let id = change(
        &store,
        "group",
        Change::CreateBrowserShare {
            label: "Heron".into(),
        },
    )
    .await
    .unwrap();
    change(
        &store,
        "join",
        Change::SetBrowserShare {
            member: Member::account(linked.clone()),
            share_id: Some(id.clone()),
        },
    )
    .await;
    let key = share_key(OWNER, &id);
    store
        .upsert_browser_placement(
            OWNER,
            &crate::store::provider_accounts::browser_placements::Placement {
                account_id: key.clone(),
                machine_id: "alpha".into(),
                instance_id: "private-share-instance".into(),
                profile_revision: 1,
                last_open_ms: 1,
            },
        )
        .await
        .unwrap();
    let general = "brw-abc123";
    let new = NewBrowser {
        browser_id: general.into(),
        machine_id: "beta".into(),
        instance_id: "private-instance".into(),
        label: "Docs".into(),
        start_url: None,
        folder_id: None,
        position: 1,
    };
    store
        .create_standalone_browser(OWNER, ("create", "hash"), &new, 1)
        .await
        .unwrap();
    let index = index_value(&state, OWNER).await.unwrap();
    let rows = &index["browsers"];
    assert_eq!(rows.as_array().unwrap().len(), 3);
    assert_eq!(rows[0]["origin"], "account");
    assert_eq!(rows[0]["id"], own.as_str());
    assert_eq!(rows[1]["origin"], "shared");
    assert_eq!(rows[1]["id"], id);
    assert_eq!(rows[1]["accounts"][0]["label"], "Finch");
    assert_eq!(rows[1]["machines"][0]["machine_id"], "alpha");
    assert!(!index.to_string().contains("private-share-instance"));
    assert_eq!(rows[1]["pinned"], true);
    assert_eq!(rows[1]["pinned_machine"], "alpha");
    assert_eq!(rows[2]["origin"], "general");
    assert_eq!(rows[2]["id"], general);
    assert_eq!(rows[2]["machines"][0]["guarded"], true);
    for key in [share_key(OWNER, &id), lifecycle::key_of(OWNER, general)] {
        assert!(!index.to_string().contains(key.as_str()));
    }
    assert!(!index.to_string().contains("private-instance"));
    assert_eq!(
        index_value(&state, "other").await.unwrap()["browsers"],
        json!([])
    );
    change(
        &store,
        "leave",
        Change::SetBrowserShare {
            member: Member::account(linked),
            share_id: None,
        },
    )
    .await;
    let after = index_value(&state, OWNER).await.unwrap();
    let group = after["browsers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["origin"] == "shared")
        .unwrap();
    assert_eq!(group["accounts"], json!([]));
    assert_eq!(group["pinned_machine"], "alpha");
    let list = list_value(&state, OWNER).await.unwrap();
    assert_eq!(list["limit"], 8);
    assert_eq!(list["browsers"].as_array().unwrap().len(), 1);
    assert_eq!(list["browsers"][0]["browser_id"], general);
    assert!(list["browsers"][0].get("origin").is_none());
}
