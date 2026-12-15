//! Tier 3 owner-scoped Custom Endpoint validation, registration, and origin
//! change credential rotation guard (req-v2p902, req-v2p903, req-v2p904).
use crate::{
    provider_service::ProviderAuthService,
    store::{
        Store,
        supply::{Card, CustomEndpointRecord, Pin},
    },
    supply::{
        SupplyV1,
        custody::{Binding, Projection},
        descriptor::{CustomEndpointSpec, Verified, custom, custom_from_json},
        destination,
    },
};
use anyhow::{Result, ensure};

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
    let origin_changed = if reg.expected_revision > 0 {
        let prior = db
            .load_custom_endpoint(reg.owner, verified.key(), reg.expected_revision)
            .await?;
        prior.origin != verified.origin()
    } else {
        false
    };
    let record = db
        .bind_custom_endpoint(
            reg.owner,
            reg.expected_revision,
            &verified,
            reg.credential_generation,
            reg.owner_confirmed_origin_change,
            reg.now_ms,
        )
        .await?;
    if origin_changed {
        projection.rotate_origin(
            auth,
            &verified,
            reg.api_token,
            reg.owner_confirmed_origin_change,
        )?;
    } else {
        projection.enroll(auth, &verified, reg.api_token)?;
    }
    let provider_pin = db
        .append_supply(
            reg.owner,
            reg.provider_head,
            &Card::Provider {
                provider_key: verified.key().into(),
                descriptor_digest: verified.digest().into(),
                label: verified.label().into(),
                endpoint: verified.origin().into(),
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
