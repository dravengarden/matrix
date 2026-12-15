//! Tier 3 owner-scoped Custom Endpoint validation, registration, and origin
//! change credential rotation guard (req-v2p902, req-v2p903, req-v2p904).
use crate::{
    provider_service::ProviderAuthService,
    store::{
        Store,
        supply::{CustomEndpointBind, CustomEndpointRecord, Pin},
    },
    supply::{
        SupplyV1,
        custody::{Binding, Projection, vault_bound_origin},
        descriptor::{CustomEndpointSpec, Verified, custom, custom_from_json},
        destination,
    },
};
use anyhow::{Context, Result, ensure};

pub struct CustomEndpointRegistration<'a> {
    pub owner: &'a str,
    pub account_id: &'a str,
    pub expected_revision: i64,
    pub provider_head: Option<&'a Pin>,
    pub credential_generation: i64,
    pub owner_confirmed_origin_change: bool,
    pub api_token: &'a str,
    pub now_ms: i64,
}

pub struct RegisteredCustomEndpoint {
    pub verified: Verified,
    pub record: CustomEndpointRecord,
    pub provider_pin: Pin,
    pub projection: Projection,
}

/// Validate a Tier 3 Custom Endpoint (via exact `req-v2p904` destination guards,
/// Floor override rejection, and static discovery), bind its vault credential
/// (requiring fresh credential + owner confirmation on origin change), and
/// persist immutable Provider and `custom_endpoints` revisions.
pub async fn register_custom_endpoint(
    db: &Store,
    auth: &ProviderAuthService,
    spec: &CustomEndpointSpec,
    reg: &CustomEndpointRegistration<'_>,
    resolver: &impl destination::Resolver,
) -> Result<RegisteredCustomEndpoint> {
    let verified = custom(spec, resolver)?;
    persist_verified_custom(db, auth, verified, reg).await
}

pub async fn register_custom_endpoint_json(
    db: &Store,
    auth: &ProviderAuthService,
    raw_json: &[u8],
    reg: &CustomEndpointRegistration<'_>,
    resolver: &impl destination::Resolver,
) -> Result<RegisteredCustomEndpoint> {
    let verified = custom_from_json(raw_json, resolver)?;
    persist_verified_custom(db, auth, verified, reg).await
}

async fn persist_verified_custom(
    db: &Store,
    auth: &ProviderAuthService,
    verified: Verified,
    reg: &CustomEndpointRegistration<'_>,
) -> Result<RegisteredCustomEndpoint> {
    ensure!(
        reg.credential_generation > 0 && reg.now_ms > 0,
        "invalid custom endpoint registration"
    );
    let supply_v1 = SupplyV1 {
        runtime: "pi".into(),
        provider_key: verified.key().into(),
        credential_schema: verified.schema().into(),
    };
    supply_v1.floor(Some(&verified))?.admit(None)?;
    let projection = Projection {
        binding: Binding {
            supply_v1,
            backend: verified.backend()?.into(),
            owner: reg.owner.into(),
            account: reg.account_id.into(),
            custody: "portable".into(),
            generation: u64::try_from(reg.credential_generation)?,
        },
        descriptor_digest: verified.digest().into(),
        account_id: None,
    };
    projection.check(&verified)?;
    let next_revision = reg
        .expected_revision
        .checked_add(1)
        .context("revision overflow")?;
    ensure!(
        reg.expected_revision >= 0 && i64::try_from(verified.revision())? == next_revision,
        "custom endpoint revision conflict"
    );
    let (ep_head, prov_head) = db
        .custom_endpoint_state(
            reg.owner,
            verified.key(),
            reg.provider_head.map(|p| p.id.as_str()),
        )
        .await?;
    let is_replay = matches!(
        &ep_head,
        Some((rev, _, cg, dig))
            if *rev == next_revision
                && *cg == reg.credential_generation
                && dig == verified.digest()
    );
    let vault_prior = vault_bound_origin(auth, reg.account_id)?;
    let fresh_account_vault = vault_prior.is_none() && reg.credential_generation == 1;
    if is_replay {
        let want_p_rev = reg.provider_head.map_or(1, |p| p.revision + 1);
        ensure!(
            prov_head.as_ref().is_some_and(|(_, r, k, d)| {
                *r == want_p_rev && k == verified.key() && d == verified.digest()
            }),
            "custom endpoint provider replay mismatch"
        );
    } else {
        let db_origin_changed = match &ep_head {
            None => {
                ensure!(
                    reg.expected_revision == 0,
                    "custom endpoint revision conflict"
                );
                false
            }
            Some((head_rev, prior_origin, prior_cred_gen, _)) => {
                ensure!(
                    *head_rev == reg.expected_revision,
                    "custom endpoint revision conflict"
                );
                let changed = prior_origin != verified.origin();
                let cred_fresh = reg.credential_generation > *prior_cred_gen || fresh_account_vault;
                ensure!(
                    !changed || (reg.owner_confirmed_origin_change && cred_fresh),
                    "origin change requires fresh credential and explicit owner confirmation"
                );
                changed
            }
        };
        match reg.provider_head {
            None => ensure!(
                reg.expected_revision == 0 && prov_head.is_none(),
                "stale provider head"
            ),
            Some(p) => ensure!(
                reg.expected_revision > 0
                    && p.revision > 0
                    && prov_head
                        .as_ref()
                        .is_some_and(|(_, r, k, _)| *r == p.revision && k == verified.key()),
                "stale provider head"
            ),
        }
        let vault_origin_changed =
            vault_prior.is_some_and(|(_, vault_origin)| vault_origin != verified.origin());
        ensure!(
            !(db_origin_changed || vault_origin_changed) || reg.owner_confirmed_origin_change,
            "origin change requires explicit owner confirmation"
        );
    }
    projection.sync_custom_vault(
        auth,
        &verified,
        reg.api_token,
        reg.owner_confirmed_origin_change,
    )?;
    let (record, provider_pin) = db
        .bind_custom_endpoint(
            reg.owner,
            &CustomEndpointBind {
                expected_revision: reg.expected_revision,
                provider_head: reg.provider_head,
                verified: &verified,
                credential_generation: reg.credential_generation,
                owner_confirmed_origin_change: reg.owner_confirmed_origin_change,
                fresh_account_vault,
                now_ms: reg.now_ms,
            },
        )
        .await?;
    Ok(RegisteredCustomEndpoint {
        verified,
        record,
        provider_pin,
        projection,
    })
}
