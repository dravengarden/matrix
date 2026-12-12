//! The standalone browser's viewer stream (`GET /api/browsers/{id}/stream`):
//! the account viewer's relay, leases, resize and continuing authorization
//! (`provider_accounts::browser::viewer`) with a standalone subject. Only a
//! human caller may attach; deleting the browser cancels the viewer
//! directly.

use super::super::*;
use super::lifecycle;
use crate::machine_control::ConnectionToken;
use crate::machine_protocol::machine_browser::{InstanceRef, StateEvent, Viewport};
use crate::provider_account::ProviderAccountId;
use crate::server::provider_accounts::browser::viewer::{
    ViewerRegistration, ViewerSubject, attach_core, offers_protocol, serve_upgrade,
};
use serde_json::json;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamQuery {
    #[serde(default)]
    takeover: bool,
    machine_id: String,
    instance_id: String,
    incarnation: u64,
    width: u32,
    height: u32,
    scale: u8,
}

struct StandaloneSubject {
    browser_id: String,
    key: ProviderAccountId,
}

impl ViewerSubject for StandaloneSubject {
    fn key(&self) -> &ProviderAccountId {
        &self.key
    }

    fn present(&self, event: &StateEvent) -> serde_json::Value {
        lifecycle::present(&self.browser_id, event)
    }

    fn still_admitted<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        owner: &'a str,
        connection: &'a ConnectionToken,
    ) -> futures::future::BoxFuture<'a, Result<(), &'static str>> {
        Box::pin(admitted(state, owner, &self.browser_id, connection))
    }

    fn gate(&self, state: &AppState) -> Result<(), &'static str> {
        lifecycle::gate(state)
    }
}

/// The browser is still the owner's, live, behind an open gate, on an
/// eligible current connection.
async fn admitted(
    state: &AppState,
    owner: &str,
    browser_id: &str,
    connection: &ConnectionToken,
) -> Result<(), &'static str> {
    lifecycle::launchable(state, owner, browser_id).await?;
    super::destination::running(state, connection, &lifecycle::key_of(owner, browser_id))?;
    if lifecycle::eligible_on(state, connection) {
        Ok(())
    } else {
        Err("browser_machine_unavailable")
    }
}

fn refuse(code: &'static str) -> Response {
    (
        super::error_status(code),
        Json(json!({"error":{"code":code}})),
    )
        .into_response()
}

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(browser_id): Path<String>,
    Query(query): Query<StreamQuery>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Err(code) = super::human(&auth) {
        return refuse(code);
    }
    let principal = match crate::server::authorize_ws_upgrade(
        &headers,
        peer,
        &state.public_origins,
        Some(auth.principal.clone()),
    ) {
        Ok(principal) => principal,
        Err(status) => return status.into_response(),
    };
    if !offers_protocol(&headers) {
        return StatusCode::UPGRADE_REQUIRED.into_response();
    }
    let viewport = Viewport {
        width: query.width,
        height: query.height,
        scale: query.scale,
    };
    if viewport.validate().is_err() {
        return refuse("invalid_viewport");
    }
    let owner = principal.user_id.clone();
    let row = match lifecycle::launchable(&state, &owner, &browser_id).await {
        Ok(row) => row,
        Err(code) => return refuse(code),
    };
    if row.machine_id != query.machine_id {
        return refuse("browser_not_placed");
    }
    let key = lifecycle::key_of(&owner, &browser_id);
    let shown = InstanceRef {
        account_id: key.clone(),
        instance_id: query.instance_id,
        incarnation: query.incarnation,
    };
    let registration = ViewerRegistration {
        key: &key,
        owner: &owner,
        member: &browser_id,
        identity: "standalone".to_owned(),
    };
    let attached = {
        let (state, owner, browser_id) = (&state, owner.as_str(), browser_id.as_str());
        attach_core(
            state,
            registration,
            (&row.machine_id, &shown),
            (viewport, query.takeover),
            move |connection| {
                Box::pin(async move { admitted(state, owner, browser_id, &connection).await })
            },
        )
        .await
    };
    let attached = match attached {
        Ok(attached) => attached,
        Err(code) => return refuse(code),
    };
    let initial = lifecycle::present(&browser_id, &attached.event);
    let subject = StandaloneSubject { browser_id, key };
    serve_upgrade(
        ws,
        state,
        (Box::new(subject), initial),
        attached,
        (principal, &headers, auth.device_identity),
    )
}
