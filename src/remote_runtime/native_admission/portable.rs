use super::{
    Arc, AtomicBool, EventAdmission, Ordering, PortableCall, Shared, StartSession, WorkerSnapshot,
    is_retryable_native_store_error, matches, survivor, with_portable,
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
    let scope = shared
        .provider_auth
        .as_ref()?
        .existing_account(&meta.provider_account_id)?;
    let status = scope.status(&meta.provider)?;
    meta.provider_auth_generation
        .is_some_and(|generation| vault_admits(&status, generation))
        .then_some((scope, status.authentication_scope))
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
            shared.hub.session_info(&meta.id).is_some_and(|info| {
                !info.meta.closing
                    && info.meta.owner_user_id == meta.owner_user_id
                    && info.meta.machine_id == machine
                    && matches(&info.meta, launch)
            }),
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
