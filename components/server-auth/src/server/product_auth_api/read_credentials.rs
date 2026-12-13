//! Shared credential predicates, with explicit main or request-read admission.
use super::*;

pub async fn product_me_for_user(
    store: Option<&Store>,
    hub: &Hub,
    authentication: &crate::auth_plugins::ProductAuthentication,
    user: &crate::store::ProductUser,
    session: Option<&crate::store::ProductUserSession>,
) -> anyhow::Result<ProductMe> {
    let reads = store.map(Store::primary_control_reads);
    me_with_reads(reads.as_ref(), hub, authentication, user, session).await
}

pub(super) async fn me_with_reads(
    reads: Option<&crate::store::ControlReads<'_>>,
    hub: &Hub,
    authentication: &crate::auth_plugins::ProductAuthentication,
    user: &crate::store::ProductUser,
    session: Option<&crate::store::ProductUserSession>,
) -> anyhow::Result<ProductMe> {
    let Some(reads) = reads else {
        let mut me = product_me(hub, &user.username);
        me.user_id = Some(user.id.clone());
        return Ok(me);
    };
    let policy = reads
        .user_passkey_policy(&user.id)
        .await
        .context("load product session Passkey policy")?
        .unwrap_or(crate::passkey::PasskeyPolicy {
            enabled: false,
            reauth_after_ms: crate::passkey::DEFAULT_PASSKEY_REAUTH_AFTER_MS,
            last_step_up_at_ms: None,
            passkey_count: 0,
        });
    Ok(product_me_for_user_with_policy(
        hub,
        authentication,
        user,
        session,
        &policy,
    ))
}

pub async fn resolve_product_request_principal(
    product_auth_enabled: bool,
    store: Option<&Store>,
    hub: &Hub,
    headers: &HeaderMap,
) -> Option<(ProductPrincipal, Option<crate::store::ProductUserSession>)> {
    resolve_request(product_auth_enabled, store, hub, headers, false)
        .await
        .ok()
        .flatten()
}

pub(super) async fn resolve_request_with_reserved_reads(
    product_auth_enabled: bool,
    store: Option<&Store>,
    hub: &Hub,
    headers: &HeaderMap,
) -> anyhow::Result<Option<(ProductPrincipal, Option<crate::store::ProductUserSession>)>> {
    resolve_request(product_auth_enabled, store, hub, headers, true).await
}

async fn resolve_request(
    product_auth_enabled: bool,
    store: Option<&Store>,
    hub: &Hub,
    headers: &HeaderMap,
    reserve_control: bool,
) -> anyhow::Result<Option<(ProductPrincipal, Option<crate::store::ProductUserSession>)>> {
    if !product_auth_enabled {
        return Ok(Some((crate::product_auth::local_product_principal(), None)));
    }
    let Some(store) = store else { return Ok(None) };
    let reads = if reserve_control {
        store.control_reads()
    } else {
        store.primary_control_reads()
    };
    if let Some(token) = crate::product_auth::bearer_token(headers) {
        return Ok(bearer_with_reads(store, &reads, hub, &token)
            .await?
            .map(|principal| (principal, None)));
    }
    Ok(session_and_user_with_reads(&reads, headers)
        .await?
        .map(|(session, user)| (product_principal(hub, &user), Some(session))))
}

pub async fn product_session_and_user_from_store_cookie(
    store: &Store,
    headers: &HeaderMap,
) -> Option<(crate::store::ProductUserSession, crate::store::ProductUser)> {
    session_and_user_with_reads(&store.primary_control_reads(), headers)
        .await
        .ok()
        .flatten()
}

pub(super) async fn session_and_user_with_reads(
    reads: &crate::store::ControlReads<'_>,
    headers: &HeaderMap,
) -> anyhow::Result<Option<(crate::store::ProductUserSession, crate::store::ProductUser)>> {
    let Some(token) = crate::product_auth::user_cookie_token(headers) else {
        return Ok(None);
    };
    session_for_token(reads, &token).await
}

pub(super) async fn session_for_token(
    reads: &crate::store::ControlReads<'_>,
    token: &str,
) -> anyhow::Result<Option<(crate::store::ProductUserSession, crate::store::ProductUser)>> {
    let Some(session) = reads
        .user_session_by_token_hash(&crate::admin::hex_sha256(token.as_bytes()))
        .await?
    else {
        return Ok(None);
    };
    if session.expires_at_ms <= auth_now_ms() {
        return Ok(None);
    }
    Ok(reads
        .user_by_id(&session.user_id)
        .await?
        .filter(|user| user.disabled_at_ms.is_none())
        .map(|user| (session, user)))
}

pub async fn product_from_bearer(
    store: &Store,
    hub: &Hub,
    token: &str,
) -> Option<ProductPrincipal> {
    bearer_with_reads(store, &store.primary_control_reads(), hub, token)
        .await
        .ok()
        .flatten()
}

pub(super) async fn bearer_with_reads(
    store: &Store,
    reads: &crate::store::ControlReads<'_>,
    hub: &Hub,
    token: &str,
) -> anyhow::Result<Option<ProductPrincipal>> {
    let Some(record) = reads
        .user_api_token_by_hash(&crate::admin::hex_sha256(token.as_bytes()))
        .await?
    else {
        return Ok(None);
    };
    if record.revoked_at_ms.is_some() {
        return Ok(None);
    }
    if record
        .expires_at_ms
        .is_some_and(|expires| expires <= auth_now_ms())
    {
        return Ok(None);
    }
    let Some(user) = reads.user_by_id(&record.user_id).await? else {
        return Ok(None);
    };
    if user.disabled_at_ms.is_some() {
        return Ok(None);
    }
    let store = store.clone();
    let token_id = record.id.clone();
    let now_ms = auth_now_ms();
    tokio::spawn(async move {
        let _ = store
            .touch_user_api_token_last_used(&token_id, now_ms)
            .await;
    });
    Ok(Some(product_principal(hub, &user)))
}

#[tokio::test]
async fn product_auth_closed_control_pool_is_unavailable_not_signed_out() {
    let h = crate::server::product_continuation::test_fixtures::Harness::file_backed().await;
    let headers = h.cookie().await;
    h.store.close_control_reads_for_test().await;
    assert!(matches!(
        resolve_product_api_request_principal(
            h.auth(),
            &Method::GET,
            &"/ws".parse().unwrap(),
            &headers
        )
        .await,
        Err(StatusCode::SERVICE_UNAVAILABLE)
    ));
    assert!(
        session_and_user_with_reads(&h.store.control_reads(), &headers)
            .await
            .is_err()
    );
    assert!(
        try_product_auth_session_message_for(
            Some(&h.store),
            &h.hub,
            &h.authentication,
            "hermetic-read-cookie"
        )
        .await
        .is_err()
    );
}
