//! Owner-only promotion of a retained native login. The source remains
//! untouched; only the account vault acquires new authentication authority.
use super::*;
use crate::machine_protocol::PortableCredentialBundle;
use crate::store::provider_accounts::logins::{
    Claim, DispatchRejection, NativeCompletion, Receipt, Request as LoginRequest,
};
use crate::store::provider_accounts::portable::SignInLogin;
use std::sync::atomic::{AtomicBool, Ordering};

const PROVIDER: &str = "antigravity";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub account_id: ProviderAccountId,
    pub machine_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpRequest {
    operation: String,
    machine_id: String,
}

fn key(operation: &str) -> Result<String, &'static str> {
    if !crate::managed_calls::valid_id(operation) || matches!(operation, "." | "..") {
        return Err("invalid_operation");
    }
    Ok(format!(
        "promote-native-{}",
        crate::admin::hex_sha256(operation.as_bytes())
    ))
}

fn result(receipt: &Receipt) -> Value {
    let status = if receipt.vault_generation.is_some() {
        "committed"
    } else if receipt.dispatch_rejection.is_some() {
        "not_started"
    } else {
        "unknown"
    };
    let mut value = json!({
        "status": status,
        "account_id": receipt.input.account_id,
        "machine_id": receipt.input.machine_id,
        "provider_id": receipt.provider_id,
        "vault_generation": receipt.vault_generation,
    });
    if status == "not_started" {
        value["error"] = json!({"code":"native_promotion_not_admitted"});
    }
    value
}

fn replay(receipt: &Receipt, input: &Request) -> Result<Value, &'static str> {
    if !receipt.is_native_promotion()
        || receipt.input.account_id != input.account_id
        || receipt.input.machine_id != input.machine_id
    {
        return Err("operation_reused");
    }
    Ok(result(receipt))
}

pub async fn receipt(
    state: &AppState,
    owner: &str,
    operation: &str,
) -> Result<Value, &'static str> {
    let operation = key(operation)?;
    let stored = state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .provider_login_receipt(owner, &operation)
        .await
        .map_err(|_| "unavailable")?;
    match stored {
        Some(receipt) if receipt.is_native_promotion() => Ok(result(&receipt)),
        Some(_) => Err("operation_reused"),
        None => Ok(json!({"status":"unknown"})),
    }
}

pub async fn http_promote(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account_id): Path<ProviderAccountId>,
    Json(body): Json<HttpRequest>,
) -> Response {
    if let Some(refusal) = auth.account_write_refusal() {
        return refusal;
    }
    if auth.principal.role != crate::admin::AdminRole::Owner {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":{"code":"permission_denied"}})),
        )
            .into_response();
    }
    promotion_response(
        start(
            &state,
            &auth.principal.user_id,
            &body.operation,
            Request {
                account_id,
                machine_id: body.machine_id,
            },
        )
        .await,
    )
}

fn promotion_response(result: Result<Value, &'static str>) -> Response {
    let (status, value) = match result {
        Ok(value) => (StatusCode::OK, value),
        Err(code) => (
            if matches!(code, "unavailable" | "outcome_unknown") {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::CONFLICT
            },
            json!({"error":{"code":code}}),
        ),
    };
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

struct Source {
    operation: String,
    completion: NativeCompletion,
    package: cowboy_provider_sdk::ProviderPackage,
    digest: String,
    connection: crate::machine_control::ConnectionToken,
    public_key: String,
}

async fn source(
    state: &Arc<AppState>,
    owner: &str,
    input: &Request,
) -> Result<Source, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store
        .provider_accounts(owner)
        .await
        .map_err(|_| "unavailable")?;
    registry
        .accounts
        .iter()
        .find(|account| {
            account.id == input.account_id && account.available() && account.provider_id == PROVIDER
        })
        .ok_or("account_unavailable")?;
    super::super::named_only_admitted(state, PROVIDER, &input.account_id).await?;
    if !state
        .supervisor
        .runtime_allowed(PROVIDER, &input.machine_id)
    {
        return Err("machine_not_permitted");
    }
    if !machine_ready(state, &input.machine_id, PROVIDER) {
        return Err("machine_update_required");
    }
    state.machine_control.check_account_admission(
        &input.machine_id,
        PROVIDER,
        &input.account_id,
    )?;
    let connection = state
        .machine_control
        .operation_connection(&input.machine_id)
        .map_err(|_| "machine_unavailable")?;
    let (operation, completion) = store
        .native_login_for_session(owner, &input.account_id, &input.machine_id)
        .await
        .map_err(|_| "unavailable")?
        .ok_or("native_login_required")?;
    let installed = current_machine_plugin(state, &input.machine_id, PROVIDER)
        .await
        .map_err(|_| "release_unavailable")?;
    if !state.usage.idle_renewal(&installed) {
        return Err("release_update_required");
    }
    let package = state
        .provider_catalog
        .package(
            PROVIDER,
            &installed.plugin_version,
            &installed.generation_digest,
        )
        .ok_or("release_unavailable")?;
    let profile = &completion.profile;
    let original = state
        .provider_catalog
        .package(
            PROVIDER,
            &profile.provider_version,
            &profile.generation_digest,
        )
        .ok_or("release_unavailable")?;
    crate::provider_account::lineage::native_method(
        &original.manifest,
        &package.manifest,
        &profile.auth_contract_fingerprint,
        &profile.method,
    )
    .map_err(|error| {
        tracing::warn!(%error,"native credential lineage refused");
        "native_promotion_contract_mismatch"
    })?;
    let public_key = store
        .machine_encryption_public_key(&input.machine_id)
        .await
        .map_err(|_| "unavailable")?
        .ok_or("machine_enrollment_changed")?;
    Ok(Source {
        operation,
        completion,
        package,
        digest: installed.generation_digest,
        connection,
        public_key,
    })
}

fn still_admitted(state: &AppState, input: &Request, source: &Source) -> anyhow::Result<()> {
    anyhow::ensure!(
        state.machine_control.is_current(&source.connection)
            && state
                .supervisor
                .runtime_allowed(PROVIDER, &input.machine_id)
            && super::super::controls::admitted(state, &input.account_id),
        "native_promotion_admission_changed"
    );
    state
        .machine_control
        .check_account_admission(&input.machine_id, PROVIDER, &input.account_id)
        .map_err(anyhow::Error::msg)
}

fn vault_empty(vault: &ProviderAuthService) -> anyhow::Result<()> {
    anyhow::ensure!(
        vault.status(PROVIDER).is_none() && vault.active_authentication_request(PROVIDER).is_none(),
        "portable_credentials_already_present"
    );
    Ok(())
}

pub async fn start(
    state: &Arc<AppState>,
    owner: &str,
    operation: &str,
    input: Request,
) -> Result<Value, &'static str> {
    let operation = key(operation)?;
    let store = state.store.as_ref().ok_or("unavailable")?;
    if let Some(old) = store
        .provider_login_receipt(owner, &operation)
        .await
        .map_err(|_| "unavailable")?
    {
        return replay(&old, &input);
    }
    let source = source(state, owner, &input).await?;
    let vault = state
        .provider_auth
        .account(&input.account_id)
        .map_err(|_| "unavailable")?;
    vault_empty(&vault).map_err(|_| "portable_credentials_already_present")?;

    // The actual export is a bounded, read-only operation held under the
    // exact current native binding. No login process is ever started.
    let request = crate::machine_protocol::native_promotion::Request {
        profile: source.completion.profile.clone(),
        provider_version: source.package.manifest.version.clone(),
        generation_digest: source.digest.clone(),
    };
    let pending = store
        .with_native_login_binding(owner, &source.operation, &source.completion, || {
            still_admitted(state, &input, &source)?;
            state
                .machine_control
                .begin_native_login_export(&source.connection, request)
                .map_err(anyhow::Error::msg)
        })
        .await
        .map_err(|_| "native_login_not_admitted")?;
    let bundle = pending
        .await
        .map_err(|_| "native_login_export_unavailable")?;
    if bundle.method_id != "google-account" {
        return Err("authentication_contract_mismatch");
    }
    let (_, bundle) = super::super::login::verify_promotion_bundle(
        &source.package,
        &input.account_id,
        &source.completion.profile.method,
        Some(&source.completion.profile.identity),
        bundle,
    )?;
    commit_export(state, owner, &operation, &input, &source, &vault, bundle).await
}

async fn reject_unstarted(
    store: &Store,
    owner: &str,
    operation: &str,
    claim: &Claim,
) -> Result<Value, &'static str> {
    // There was no vault write attempt. Persist a definite refusal under
    // the original operation (and only its fresh claim), not a lost-effect
    // receipt that can never be replayed.
    let receipt = store
        .reject_provider_login(owner, operation, claim, DispatchRejection::StartRejected)
        .await
        .map_err(|_| "outcome_unknown")?;
    Ok(result(&receipt))
}

async fn commit_export(
    state: &Arc<AppState>,
    owner: &str,
    operation: &str,
    input: &Request,
    source: &Source,
    vault: &Arc<ProviderAuthService>,
    bundle: PortableCredentialBundle,
) -> Result<Value, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let controls = super::super::controls::observation_guard(state, PROVIDER).await;
    // Serialize same-operation contenders after the read-only export. A
    // committed or definitely refused receipt replays even if admission or
    // the installed release has since changed.
    if let Some(old) = store
        .provider_login_receipt(owner, operation)
        .await
        .map_err(|_| "unavailable")?
    {
        return replay(&old, input);
    }
    super::super::named_only_admitted(state, PROVIDER, &input.account_id).await?;
    vault_empty(vault).map_err(|_| "portable_credentials_already_present")?;

    // Claim only after the read-only probe completed. A lost credential
    // commit reply never grants a second writer the same operation ID.
    let login_input = LoginRequest {
        account_id: input.account_id.clone(),
        machine_id: input.machine_id.clone(),
        provider_version: source.package.manifest.version.clone(),
        generation_digest: source.digest.clone(),
        method: "google-account".into(),
    };
    let claim = match store
        .claim_native_promotion(owner, operation, &login_input)
        .await
    {
        Ok(claim) => claim,
        Err(_) => match store.provider_login_receipt(owner, operation).await {
            Ok(Some(old)) => return replay(&old, input),
            Ok(None) => return Err("native_promotion_not_admitted"),
            Err(_) => return Err("unavailable"),
        },
    };
    if !claim.fresh {
        return replay(&claim.receipt, input);
    }
    // The probe may have taken seconds; unrelated owner registry edits
    // during it do not invalidate this operation's new admission.
    let registry = match store.provider_accounts(owner).await {
        Ok(registry) => registry,
        Err(_) => return reject_unstarted(store, owner, operation, &claim).await,
    };
    let dispatch = crate::store::provider_accounts::logins::DispatchScope {
        registry_revision: registry.revision,
        recipient_fingerprint: crate::admin::hex_sha256(source.public_key.as_bytes()),
    };
    if store
        .with_provider_login_dispatch(owner, operation, &claim, &dispatch, || {
            still_admitted(state, input, source)
        })
        .await
        .is_err()
    {
        return reject_unstarted(store, owner, operation, &claim).await;
    }
    let attempted = AtomicBool::new(false);
    let statuses = store
        .commit_native_promotion(
            owner,
            &input.account_id,
            (
                SignInLogin {
                    request_id: &claim.receipt.request_id,
                    machine_id: &input.machine_id,
                },
                &source.completion,
            ),
            || {
                still_admitted(state, input, source)?;
                vault_empty(vault)
            },
            |floor| {
                still_admitted(state, input, source)?;
                vault_empty(vault)?;
                attempted.store(true, Ordering::Release);
                let statuses = vault.commit_account(
                    std::slice::from_ref(&source.package),
                    &bundle,
                    PROVIDER,
                    floor,
                )?;
                let generation = vault
                    .status(PROVIDER)
                    .context("credential_rejected")?
                    .auth_generation;
                Ok((statuses, generation))
            },
        )
        .await;
    let statuses = match statuses {
        Ok(statuses) => statuses,
        Err(_) if !attempted.load(Ordering::Acquire) => {
            return reject_unstarted(store, owner, operation, &claim).await;
        }
        Err(_) => return Err("outcome_unknown"),
    };
    // Delivery is independently reconciled, so no control-writer lock is
    // held during network delivery.
    drop(controls);
    super::super::metadata::refresh(state, owner, &input.account_id, PROVIDER).await;
    let _ = distribute_and_mark_scope(state, vault, &input.account_id, statuses).await;
    let committed = store
        .provider_login_receipt(owner, operation)
        .await
        .map_err(|_| "outcome_unknown")?
        .ok_or("outcome_unknown")?;
    Ok(result(&committed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotion_request_and_receipt_have_no_credential_or_foreign_owner_surface() {
        let account = uuid::Uuid::new_v4().to_string();
        let input = json!({"account_id":account,"machine_id":"ovh"});
        let request: Request = serde_json::from_value(input.clone()).unwrap();
        for field in [
            "owner_user_id",
            "provider_id",
            "secret",
            "bundle",
            "home",
            "method",
        ] {
            let mut extra = input.clone();
            extra[field] = json!("not permitted");
            assert!(serde_json::from_value::<Request>(extra).is_err());
        }
        let receipt: Receipt = serde_json::from_value(json!({
            "request_id":"provider-native-promotion-fixture",
            "provider_id":"antigravity",
            "vault_generation":9,
            "input":{"account_id":account,"machine_id":"ovh","provider_version":"1",
                "generation_digest":"digest","method":"google-account"},
        }))
        .unwrap();
        assert_eq!(
            replay(&receipt, &request).unwrap(),
            json!({
                "status":"committed","account_id":account,"machine_id":"ovh","provider_id":"antigravity","vault_generation":9,
            })
        );
        let mut refused = receipt.clone();
        refused.vault_generation = None;
        refused.dispatch_rejection = Some(DispatchRejection::StartRejected);
        assert_eq!(replay(&refused, &request).unwrap()["status"], "not_started");
        assert_eq!(
            replay(&refused, &request).unwrap()["error"]["code"],
            "native_promotion_not_admitted"
        );
        let mut different = request;
        different.machine_id = "hawk".into();
        assert_eq!(replay(&receipt, &different), Err("operation_reused"));
    }
}
