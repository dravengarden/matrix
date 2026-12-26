use super::{
    Arc, AtomicBool, EventAdmission, Ordering, PortableCall, Shared, StartSession, WorkerSnapshot,
    current_launch, is_retryable_native_store_error, survivor, with_portable,
};

/// A Service-held lineage advances on every key change and the Machine
/// re-projects the newest key into older generation homes, so an older
/// session generation stays admitted like the default account's.
fn vault_admits(
    status: &crate::provider_service::ProviderAuthenticationStatus,
    generation: u64,
) -> bool {
    generation > 0
        && status.recipient_key.is_none()
        && status.authentication_state == crate::provider_service::ServiceAuthenticationState::Ready
        && status.auth_generation >= generation
}

/// The account vault holds a Ready key for this session at its generation or
/// newer; returns the vault and the key's credential scope.
pub(super) fn portable_vault(
    shared: &Shared,
    meta: &crate::model::SessionMeta,
) -> Option<(Arc<crate::provider_service::ProviderAuthService>, String)> {
    let (provider, account) = (&meta.provider, &meta.provider_account_id);
    vault(shared, provider, account, meta.provider_auth_generation?)
}

/// [`portable_vault`] by what a session has.
pub(in crate::remote_runtime) fn vault(
    shared: &Shared,
    provider: &str,
    account: &crate::provider_account::ProviderAccountId,
    generation: u64,
) -> Option<(Arc<crate::provider_service::ProviderAuthService>, String)> {
    let scope = shared.provider_auth.as_ref()?.existing_account(account)?;
    let status = scope.status(provider)?;
    vault_admits(&status, generation).then_some((scope, status.authentication_scope))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn admit_portable_snapshot(
    shared: &Shared,
    store: &crate::store::Store,
    (owner, machine): (&str, &str),
    meta: &crate::model::SessionMeta,
    survivor: Option<&WorkerSnapshot>,
    launch: &StartSession,
    call: PortableCall,
    project: impl FnOnce() + Send,
) -> EventAdmission {
    let disconnected = AtomicBool::new(false);
    match with_portable(shared, store, owner, meta, call, || async {
        let fenced = shared.projection_fence.lock();
        if *fenced || shared.shutdown.load(Ordering::Acquire) {
            disconnected.store(true, Ordering::Release);
            anyhow::bail!("runtime_disconnected");
        }
        if let Some(worker) = survivor {
            survivor::reconcile(shared, meta, worker, launch, None)?;
        }
        anyhow::ensure!(
            current_launch(shared, meta, machine, launch),
            "portable_session_binding_changed"
        );
        project();
        Ok(())
    })
    .await
    {
        Ok(()) => EventAdmission::Admitted,
        Err(_) if disconnected.load(Ordering::Acquire) => EventAdmission::Disconnected,
        Err(error) if is_retryable_native_store_error(&error) => EventAdmission::Retryable {
            transient_store: true,
        },
        Err(_) => EventAdmission::DefinitiveDiscard,
    }
}
