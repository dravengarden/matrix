//! SDK admission reuses the exact native installer, its checkpoints and journals.
use super::*;
mod v4;
use crate::machine_protocol::plugin_install::{InstallTargetObservation, InstallTargetQuery};
use crate::plugin_operation::{Actor, installation::InstallPhase};
use ::cardea_authorization::{
    Application, Cardea, DeviceCredential, Eligibility, Error, ExecutionContext,
    Journal as JournalContract, Recovery, Requester, Transport as TransportContract, adapter,
};
use axum::http::header::CONTENT_TYPE;
use cardea_legacy::authorization::{self as wire, Catalog, Command, Plan, Receipt, Status};
use tokio::runtime::Handle;

pub use matrix_server_auth::server::cardea_grant::{
    ACTION, AuthResult, Grant, Input, decode_input, revision, unavailable, version,
};
fn transport_error(error: anyhow::Error) -> Error {
    error
        .downcast_ref::<Error>()
        .copied()
        .unwrap_or(Error::Unavailable)
}
fn clock() -> AuthResult<u64> {
    u64::try_from(auth_now_ms() / 1000).map_err(|_| Error::Expired)
}
fn enabled() -> bool {
    std::env::var("MATRIX_CARDEA_OPERATIONS_ENABLED")
        .or_else(|_| std::env::var("COWBOY_CARDEA_OPERATIONS_ENABLED"))
        .is_ok_and(|v| v == "true")
}
async fn operator(state: &AppState, subject: &str) -> AuthResult<crate::store::ProductUser> {
    if !state.product_auth_enabled {
        return Err(Error::PermissionDenied);
    }
    let provider = state
        .product_authentication
        .provider("cardea")
        .ok_or(Error::AuthenticationRequired)?;
    if !provider.cardea_subject_matches(subject) {
        return Err(Error::PermissionDenied);
    }
    let user = state
        .store
        .as_ref()
        .ok_or(Error::Unavailable)?
        .user_by_username(provider.account())
        .await
        .map_err(unavailable)?
        .ok_or(Error::PermissionDenied)?;
    if user.disabled_at_ms.is_some()
        || !product_principal(&state.hub, &user)
            .role
            .at_least(crate::admin::AdminRole::Operator)
    {
        return Err(Error::PermissionDenied);
    }
    Ok(user)
}
async fn requester_operator(
    state: &AppState,
    r: &Requester,
) -> AuthResult<crate::store::ProductUser> {
    let user = operator(state, r.subject_id()).await?;
    let device = state
        .product_authentication
        .provider("cardea")
        .ok_or(Error::AuthenticationRequired)?
        .cardea_product_device_id(r.grant_id())
        .map_err(unavailable)?;
    if !state
        .store
        .as_ref()
        .ok_or(Error::Unavailable)?
        .cardea_device_allowed(&user.id, &device)
        .await
        .map_err(unavailable)?
    {
        return Err(Error::PermissionDenied);
    }
    Ok(user)
}

#[derive(Clone)]
struct Io {
    state: Arc<AppState>,
    runtime: Handle,
}
impl Io {
    fn store(&self) -> AuthResult<&Store> {
        self.state.store.as_ref().ok_or(Error::Unavailable)
    }
    fn provider(&self) -> AuthResult<&crate::oidc::OidcProvider> {
        self.state
            .product_authentication
            .provider("cardea")
            .map(Arc::as_ref)
            .ok_or(Error::AuthenticationRequired)
    }
    fn completed(&self, p: &Plan, claim: &str) -> AuthResult<Option<Receipt>> {
        let Some(op) = self
            .runtime
            .block_on(self.store()?.plugin_install_operation(&p.operation_id))
            .map_err(unavailable)?
        else {
            return Ok(None);
        };
        let input = decode_input(p)?;
        let user = self
            .runtime
            .block_on(operator(&self.state, &p.subject_id))?;
        let intent = &op.intent;
        if intent.service_id != self.state.service_id
            || intent.actor != (Actor::Product { user_id: user.id })
            || intent.machine_id != input.machine
            || intent.plugin_id != input.plugin
            || intent.plugin_version != input.version
            || intent.generation_digest != input.digest
            || intent.machine_target != input.target
            || input.envelope_digest.as_deref() != Some(intent.envelope_digest.as_str())
        {
            return Err(Error::Conflict);
        }
        if !matches!(
            op.phase,
            InstallPhase::Completed | InstallPhase::AuthenticationPending
        ) {
            return Ok(None);
        }
        let summary = if op.phase == InstallPhase::AuthenticationPending {
            "Plugin installed; authentication reconciliation remains pending"
        } else {
            "Plugin installation completed"
        };
        Ok(Some(Receipt {
            operation_id: p.operation_id.clone(),
            plan_digest: p.digest(),
            claim_id: claim.into(),
            outcome: Status::Succeeded,
            finished_at: u64::try_from(op.updated_at_ms / 1000)
                .map_err(|_| Error::InvalidContract)?,
            summary: summary.into(),
        }))
    }
}
struct Transport {
    io: Io,
    issuer: String,
    client: String,
}
impl TransportContract for Transport {
    fn issuer(&self) -> &str {
        &self.issuer
    }
    fn application_id(&self) -> &str {
        &self.client
    }
    fn command(&mut self, command: &Command) -> AuthResult<serde_json::Value> {
        self.io
            .runtime
            .block_on(self.io.provider()?.cardea_authorization_post(
                false,
                &serde_json::to_value(command).map_err(|_| Error::InvalidContract)?,
            ))
            .map_err(transport_error)
    }
    fn exchange_identity(&mut self, c: &DeviceCredential) -> AuthResult<serde_json::Value> {
        self.io
            .runtime
            .block_on(self.io.provider()?.cardea_authorization_post(
                true,
                &serde_json::json!({"access_token":c.access_token,"assertion":c.assertion}),
            ))
            .map_err(transport_error)
    }
}
impl Application for Io {
    fn evaluate(&self, p: &Plan, r: &Requester, _: u64) -> AuthResult<Eligibility> {
        let user = self.runtime.block_on(requester_operator(&self.state, r))?;
        if p.action != ACTION
            || self.state.convergence_freeze.is_frozen()
            || p.resources.len() != 1
            || p.resources[0].scope != version(&serde_json::json!(self.state.service_id))
        {
            return Ok(Eligibility::Denied);
        }
        Ok(Eligibility::Eligible {
            policy_revision: revision(&self.state.hub, &user, self.provider()?)?,
        })
    }
    fn approver_eligible(&self, _: &Plan, subject: &str, _: u64) -> AuthResult<bool> {
        Ok(self
            .runtime
            .block_on(operator(&self.state, subject))
            .is_ok())
    }
    fn commit(&mut self, ctx: &ExecutionContext, _: u64) -> AuthResult<String> {
        let user = self
            .runtime
            .block_on(requester_operator(&self.state, ctx.requester()))?;
        let grant = Grant::capture(
            ProductRequestAuth::from(self.state.as_ref()),
            self.state.convergence_freeze.clone(),
            ctx,
            &user,
        )?;
        let input = decode_input(ctx.plan())?;
        if super::service_managed_refusal(&self.state.plugins, &input.machine).is_some() {
            return Err(Error::PermissionDenied);
        }
        let approval =
            operator_approval::OperatorApproval::capture_cardea(&self.state.service_id, grant);
        // Existing installer owns target observation, signed release checks,
        // session leases, Machine CAS, dispatch and durable recovery evidence.
        let _response = self.runtime.block_on(plugin_install::confirmed_install(
            Arc::clone(&self.state.plugins),
            input.machine,
            input.plugin,
            PluginInstallRequest {
                operation_id: ctx.plan().operation_id.clone(),
                version: input.version,
                digest: input.digest,
            },
            approval,
        ));
        self.completed(ctx.plan(), &ctx.admission().claim_id)?
            .map(|r| r.summary)
            .ok_or(Error::OutcomeUnknown)
    }
}
async fn observe(state: &AppState, mut selected: Input) -> AuthResult<Input> {
    if selected.target.is_some()
        || selected.envelope_digest.is_some()
        || super::service_managed_refusal(&state.plugins, &selected.machine).is_some()
    {
        return Err(Error::InvalidContract);
    }
    let release = state
        .plugin_catalog
        .resolve_verified_exact(&selected.plugin, &selected.version, &selected.digest)
        .map_err(|_| Error::InvalidContract)?;
    if plugin_install_compatibility(&state.plugins, &selected.machine, release.desired())
        .await
        .map_err(unavailable)?
        .is_some()
    {
        return Err(Error::InvalidContract);
    }
    if release.desired().release.plugin_kind == cowboy_plugin_sdk::PluginKind::AgentProvider
        && agent_plugin_install_compatibility(&state.plugins, &selected.machine, release.desired())
            .await
            .map_err(unavailable)?
            .is_some()
    {
        return Err(Error::InvalidContract);
    }
    let connection = state
        .machine_control
        .operation_connection(&selected.machine)
        .map_err(unavailable)?;
    let query = InstallTargetQuery {
        schema: 1,
        service_id: state.service_id.clone(),
        machine_id: selected.machine.clone(),
        plugin_id: selected.plugin.clone(),
    };
    let observation = state
        .machine_control
        .plugin_installation_target(&connection, &query)
        .await
        .map_err(unavailable)?;
    let InstallTargetObservation::Observed {
        admission_enabled: true,
        target,
        ..
    } = observation
    else {
        return Err(Error::PermissionDenied);
    };
    selected.target = Some(target);
    selected.envelope_digest = Some(format!(
        "sha256:{}",
        crate::admin::hex_sha256(
            &serde_json::to_vec(release.desired()).map_err(|_| Error::InvalidContract)?
        )
    ));
    Ok(selected)
}
#[allow(clippy::too_many_arguments)]
fn build_install_plan(
    service_id: &str,
    r: &Requester,
    action: &str,
    catalog: &Catalog,
    policy: String,
    selected: Input,
    id: String,
    at: u64,
) -> AuthResult<Plan> {
    Ok(Plan {
        schema: wire::OPERATION_SCHEMA.into(),
        operation_id: id,
        application_id: r.application_id().into(),
        action: action.into(),
        catalog_digest: catalog.digest(),
        policy_revision: policy,
        subject_id: r.subject_id().into(),
        grant_id: r.grant_id().into(),
        binding_key: r.binding_key().into(),
        resources: vec![wire::Resource {
            kind: "machine-plugin".into(),
            id: version(&serde_json::json!([selected.machine, selected.plugin])),
            scope: version(&serde_json::json!(service_id)),
            expected_revision: version(
                &serde_json::to_value(&selected.target).map_err(|_| Error::InvalidContract)?,
            ),
        }],
        review: cardea_legacy::ApprovalDisplay {
            title: "Install Cowboy Plugin".into(),
            summary: format!(
                "Install {} {} on {}; preserve sessions bound to existing generations.",
                selected.plugin, selected.version, selected.machine
            ),
            facts: vec![
                cardea_legacy::DisplayFact {
                    label: "Artifact digest".into(),
                    value: selected.digest.clone(),
                },
                cardea_legacy::DisplayFact {
                    label: "Provider authentication".into(),
                    value: "Agent Providers synchronize current Service authentication on the selected Machine.".into(),
                },
            ],
        },
        requester_note: None,
        input: {
            let mut value = serde_json::to_value(selected).map_err(|_| Error::InvalidContract)?;
            value.sort_all_objects();
            value
        },
        created_at: at,
        review_until: at + 540,
        execute_until: at + 600,
    })
}

struct Plans(Io);
impl adapter::Plans for Plans {
    fn load(&self, id: &str) -> AuthResult<Plan> {
        self.0
            .runtime
            .block_on(self.0.store()?.cardea_operation(id))
            .map_err(unavailable)?
            .ok_or(Error::Conflict)?
            .plan()
            .map_err(unavailable)
    }
    fn prepare(
        &mut self,
        r: &Requester,
        action: &str,
        input: serde_json::Value,
        key: &str,
        catalog: &Catalog,
        at: u64,
    ) -> AuthResult<Plan> {
        let io = &self.0;
        let user = self.0.runtime.block_on(requester_operator(&io.state, r))?;
        let policy = revision(&io.state.hub, &user, io.provider()?)?;
        if action != ACTION
            || !io.state.public_origins.contains(&catalog.adapter_origin)
            || io.state.convergence_freeze.is_frozen()
        {
            return Err(Error::PermissionDenied);
        }
        let binding = wire::mutation_digest(
            &serde_json::json!({"application":r.application_id(),"subject":r.subject_id(),"grant":r.grant_id(),"key":r.binding_key(),"action":action,"input":input,"catalog":catalog.digest()}),
        );
        if let Some(old) = io
            .runtime
            .block_on(io.store()?.cardea_request(key))
            .map_err(unavailable)?
        {
            if old.request_digest != binding {
                return Err(Error::Conflict);
            }
            return old.plan().map_err(unavailable);
        }
        let selected: Input = serde_json::from_value(input).map_err(|_| Error::InvalidContract)?;
        let selected = io.runtime.block_on(observe(&io.state, selected))?;
        use rand::RngCore as _;
        let mut random = [0_u8; 32];
        rand::rngs::OsRng
            .try_fill_bytes(&mut random)
            .map_err(unavailable)?;
        let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
        let p = build_install_plan(
            &io.state.service_id,
            r,
            action,
            catalog,
            policy,
            selected,
            id,
            at,
        )?;
        if !p.validate(catalog, clock()?) {
            return Err(Error::InvalidContract);
        }
        // A concurrent same-key insert may win. Read and compare the winner;
        // the losing transaction rolls back its capacity reservation.
        let saved = io
            .runtime
            .block_on(io.store()?.prepare_cardea_operation(key, &binding, &p));
        let old = io
            .runtime
            .block_on(io.store()?.cardea_request(key))
            .map_err(unavailable)?
            .ok_or_else(|| saved.err().map(unavailable).unwrap_or(Error::Unavailable))?;
        if old.request_digest != binding {
            return Err(Error::Conflict);
        }
        old.plan().map_err(unavailable)
    }
}
struct Journal(Io);
impl JournalContract for Journal {
    fn prepare_claim(&mut self, p: &Plan, key: &str) -> AuthResult<Recovery> {
        let saved = self
            .0
            .runtime
            .block_on(self.0.store()?.claim_cardea_operation(&p.operation_id, key))
            .map_err(|_| Error::Conflict)?;
        if saved.plan().map_err(unavailable)? != *p {
            return Err(Error::Conflict);
        }
        if let Some(document) = saved.receipt {
            return Ok(Recovery::Completed(
                wire::decode(document.as_bytes()).map_err(|_| Error::InvalidContract)?,
            ));
        }
        if saved.state == "prepared" {
            return Ok(Recovery::Ready);
        }
        if let Some(receipt) = self.0.completed(p, key)? {
            self.0
                .runtime
                .block_on(self.0.store()?.record_cardea_operation(&receipt))
                .map_err(unavailable)?;
            return Ok(Recovery::Completed(receipt));
        }
        Ok(Recovery::Uncertain)
    }
    fn start_effect(&mut self, p: &Plan, a: &wire::Admission, _: u64) -> AuthResult<bool> {
        self.0
            .runtime
            .block_on(
                self.0
                    .store()?
                    .start_cardea_operation(&p.operation_id, &a.claim_id),
            )
            .map_err(unavailable)
    }
    fn record(&mut self, r: &Receipt) -> AuthResult<()> {
        // Preserve a pending installation for later receipt reconciliation.
        // Unknown is never a completed journal or authority to dispatch again.
        if r.outcome == Status::OutcomeUnknown {
            return Err(Error::OutcomeUnknown);
        }
        self.0
            .runtime
            .block_on(self.0.store()?.record_cardea_operation(r))
            .map_err(unavailable)
    }
}
pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/cardea/v4/install",
            post(v4::handle).layer(DefaultBodyLimit::max(32_768)),
        )
        .route("/cardea/v1/capabilities", get(capabilities))
        .route(
            "/cardea/v1/{operation}",
            post(handle).layer(DefaultBodyLimit::max(wire::MAX_DOCUMENT_BYTES)),
        )
        .layer(middleware::from_fn(no_store))
}
async fn no_store(request: axum::extract::Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}
#[derive(Default)]
struct Window {
    minute: u64,
    count: u32,
}
impl Window {
    fn admit(&mut self, at: u64) -> bool {
        let minute = at / 60;
        if minute < self.minute {
            return false;
        }
        if minute > self.minute {
            self.minute = minute;
            self.count = 0;
        }
        if self.count >= 120 {
            return false;
        }
        self.count += 1;
        true
    }
}
async fn capabilities(State(state): State<Arc<AppState>>) -> Response {
    if !enabled()
        || !state.product_auth_enabled
        || state
            .product_authentication
            .provider("cardea")
            .is_some_and(|p| p.v4().is_some())
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(provider) = state.product_authentication.provider("cardea") else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match provider.cardea_device_configuration() {Ok(config)=>Json(serde_json::json!({"schema":"dravengarden.cowboy.cardea-capabilities/v1","application_id":config["client_id"],"protocols":["authorization/v1"],"actions":[ACTION]})).into_response(),Err(_)=>StatusCode::SERVICE_UNAVAILABLE.into_response()}
}
async fn handle(
    State(state): State<Arc<AppState>>,
    Path(operation): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !enabled()
        || !state.product_auth_enabled
        || state
            .product_authentication
            .provider("cardea")
            .is_some_and(|p| p.v4().is_some())
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !matches!(
        operation.as_str(),
        "prepare" | "request" | "execute" | "receipt"
    ) || headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|v| v.split(';').next() != Some("application/json"))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    static REQUESTS: std::sync::OnceLock<parking_lot::Mutex<Window>> = std::sync::OnceLock::new();
    if !clock().is_ok_and(|at| {
        REQUESTS
            .get_or_init(|| parking_lot::Mutex::new(Window::default()))
            .lock()
            .admit(at)
    }) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    // Do not queue unbounded blocking tasks. A disconnected HTTP requester does
    // not cancel the durable installer; its original ID remains observable.
    static SLOTS: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    let Ok(slot) = SLOTS
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(8)))
        .clone()
        .try_acquire_owned()
    else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let Some(provider) = state.product_authentication.provider("cardea") else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let config = match provider.cardea_device_configuration() {
        Ok(config) => config,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let io = Io {
        state,
        runtime: Handle::current(),
    };
    let path = format!("/cardea/v1/{operation}");
    let result = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let transport = Transport {
            io: io.clone(),
            issuer: config["issuer"]
                .as_str()
                .ok_or(Error::InvalidContract)?
                .into(),
            client: config["client_id"]
                .as_str()
                .ok_or(Error::InvalidContract)?
                .into(),
        };
        let mut adapter = adapter::Adapter {
            cardea: Cardea::new(transport),
            app: io.clone(),
            plans: Plans(io.clone()),
            journal: Journal(io),
        };
        adapter.handle(&path, &body, &clock)
    })
    .await;
    let response = match result {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => {
            let status = match error {
                Error::AuthenticationRequired => StatusCode::UNAUTHORIZED,
                Error::PermissionDenied => StatusCode::FORBIDDEN,
                Error::ApprovalRequired => StatusCode::PRECONDITION_REQUIRED,
                Error::Conflict | Error::Expired => StatusCode::CONFLICT,
                Error::InvalidContract => StatusCode::BAD_REQUEST,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            };
            (status,Json(serde_json::json!({"error":if matches!(error,Error::OutcomeUnknown) {"outcome_unknown"}else{"authorization_rejected"}}))).into_response()
        }
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"error":"outcome_unknown"})),
        )
            .into_response(),
    };
    let mut response = response;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
mod tests;
