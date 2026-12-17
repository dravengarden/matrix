//! Unit, SQLite, and PostgreSQL store tests for the P10-C management plane
//! (`p10_account_grants`, `p10_management_profiles`, `p10_profile_bindings`,
//! authoritative grant verification, dependency pins, and zero-double-count
//! owner budget/admission metrics).

use super::*;
use crate::store::{
    Store,
    admission_ledger::{
        NewP10AdmissionRecord, NewP10Reservation, P10AdmissionCohort, P10AdmissionDecision,
        P10FreezeRequest, P10HardKind, P10ReservationKey, P10ReservationTransition,
    },
};

const SHAREABLE_ACCT: &str = "11111111-1111-4111-8111-111111111111";
const CLAUDE_OWNER_ONLY_ACCT: &str = "22222222-2222-4222-8222-222222222222";
const ANTIGRAVITY_OWNER_ONLY_ACCT: &str = "33333333-3333-4333-8333-333333333333";
const PI_ULTRA_OWNER_ONLY_ACCT: &str = "44444444-4444-4444-8444-444444444444";
const ANTHROPIC_OAUTH_ACCT: &str = "55555555-5555-4555-8555-555555555555";
const DISABLED_ACCT: &str = "66666666-6666-4666-8666-666666666666";

#[allow(clippy::too_many_lines)]
async fn seed_authoritative_accounts(store: &Store, owner: &str) {
    let reg = serde_json::json!({
        "revision": 1,
        "accounts": [
            {"id": SHAREABLE_ACCT, "provider_id": "matrix-pi", "label": "OpenRouter", "enabled": true},
            {"id": CLAUDE_OWNER_ONLY_ACCT, "provider_id": "claude", "label": "Claude", "enabled": true},
            {"id": ANTIGRAVITY_OWNER_ONLY_ACCT, "provider_id": "antigravity", "label": "AGY", "enabled": true},
            {"id": PI_ULTRA_OWNER_ONLY_ACCT, "provider_id": "matrix-pi", "label": "Ultra", "enabled": true},
            {"id": ANTHROPIC_OAUTH_ACCT, "provider_id": "matrix-pi", "label": "Anth", "enabled": true},
            {"id": DISABLED_ACCT, "provider_id": "matrix-pi", "label": "Disabled", "enabled": false}
        ],
        "defaults": {}
    });
    store
        .execute_for_test(&format!(
            "INSERT INTO provider_account_registries VALUES ('{owner}',1,'{reg}')"
        ))
        .await
        .unwrap();

    for (acct, vendor, kind, schema, custody, lifecycle, scope, idn, ent) in [
        (
            SHAREABLE_ACCT,
            "openrouter",
            "api_key",
            "ordinary-api-key-v1",
            "portable",
            "ready",
            "matrix-pi",
            "idn-share-1",
            "ent-shareable-1",
        ),
        (
            CLAUDE_OWNER_ONLY_ACCT,
            "anthropic",
            "api_key",
            "claude-code-auth-v1",
            "portable",
            "ready",
            "claude",
            "idn-claude-1",
            "ent-claude-1",
        ),
        (
            ANTIGRAVITY_OWNER_ONLY_ACCT,
            "google",
            "api_key",
            "antigravity-auth-v1",
            "portable",
            "ready",
            "antigravity",
            "idn-agy-1",
            "ent-agy-1",
        ),
        (
            PI_ULTRA_OWNER_ONLY_ACCT,
            "google",
            "api_key",
            "pi-google-ai-ultra-v1",
            "portable",
            "ready",
            "matrix-pi",
            "idn-ultra-1",
            "ent-ultra-1",
        ),
        (
            ANTHROPIC_OAUTH_ACCT,
            "anthropic",
            "api_key",
            "anthropic-oauth-v1",
            "portable",
            "ready",
            "matrix-pi",
            "idn-anth-1",
            "ent-anth-1",
        ),
        (
            DISABLED_ACCT,
            "openrouter",
            "api_key",
            "ordinary-api-key-v1",
            "portable",
            "ready",
            "matrix-pi",
            "idn-dis-1",
            "ent-dis-1",
        ),
    ] {
        store
            .execute_for_test(&format!(
                "INSERT INTO account_metadata VALUES ('{owner}','{acct}','{vendor}','{kind}','{schema}','{custody}','{lifecycle}',1,'{scope}',NULL,'allow')"
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO identities VALUES ('{owner}','{idn}','{vendor}',NULL,'{vendor}','{acct}',1)"
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO entitlements VALUES ('{owner}','{ent}','{idn}','{vendor}','{kind}','{acct}',1)"
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO provider_accounts VALUES ('{owner}','{acct}','{ent}')"
            ))
            .await
            .unwrap();
    }

    // Seed an owned Agent with revisions 1 and 2 for binding tests.
    store
        .execute_for_test(&format!(
            "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,generation_key) VALUES ('{owner}','agent-1','Agent One',FALSE,2,NULL)"
        ))
        .await
        .unwrap();
    for rev in [1, 2] {
        store
            .execute_for_test(&format!(
                r#"INSERT INTO agent_revisions VALUES ('{owner}','agent-1',{rev},1,'{{"runtime":"codex","backend_id":"codex.openai","account_id":"{SHAREABLE_ACCT}","model":null,"effort":null,"override_policy":{{}},"placement":{{}},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{{}},"concurrency":1,"roles":["review"],"unattended_eligible":true}}')"#
            ))
            .await
            .unwrap();
    }

    // Seed providers, models, and offerings for provider-matched grant validation (#6).
    let digest_or = "a".repeat(64);
    let digest_an = "b".repeat(64);
    for stmt in [
        format!(
            "INSERT INTO providers VALUES ('{owner}','prv-or',1,'openrouter','{digest_or}','{{}}')"
        ),
        format!(
            "INSERT INTO providers VALUES ('{owner}','prv-an',1,'anthropic','{digest_an}','{{}}')"
        ),
        format!("INSERT INTO models VALUES ('{owner}','mdl-1',1,'{{}}')"),
        format!(
            "INSERT INTO offerings VALUES ('{owner}','off-openrouter-1',1,'prv-or',1,'mdl-1',1,'{{}}')"
        ),
        format!(
            "INSERT INTO offerings VALUES ('{owner}','off-anthropic-1',1,'prv-an',1,'mdl-1',1,'{{}}')"
        ),
    ] {
        store.execute_for_test(&stmt).await.unwrap();
    }
}

fn sample_grant(
    owner: &str,
    grantee: &str,
    account_id: &str,
    entitlement_id: &str,
    schema: &str,
) -> NewP10AccountGrant {
    NewP10AccountGrant {
        owner_user_id: owner.into(),
        grant_id: None,
        grantee_principal: grantee.into(),
        account_id: account_id.into(),
        credential_id: "cred-secret-id-1".into(),
        entitlement_id: entitlement_id.into(),
        credential_schema: schema.into(),
        allowed_tasks: vec!["agentic".into()],
        allowed_agents: vec!["agent-1".into()],
        allowed_offerings: vec!["off-openrouter-1".into()],
        scope: P10AccountGrantScope {
            runtime: Some("pi".into()),
            provider: Some("openrouter".into()),
            credential_realm: Some("ordinary".into()),
            workspace_ids: vec!["ws-alpha".into()],
            allow_agent_initiated: false,
        },
        limits: P10AccountGrantLimits {
            max_usd_micros: Some(1_000_000),
            max_tokens: Some(250_000),
            max_concurrency: Some(2),
            max_requests_per_window: Some(30),
            window_seconds: Some(3600),
        },
        expires_at_ms: 10_000,
        now_ms: 1_000,
    }
}

#[allow(clippy::too_many_lines)]
async fn verify_grants_contract(store: &Store) {
    // 1. Refuse owner-only schemas even when caller spoofs `ordinary-api-key-v1`!
    for (acct, ent) in [
        (CLAUDE_OWNER_ONLY_ACCT, "ent-claude-1"),
        (ANTIGRAVITY_OWNER_ONLY_ACCT, "ent-agy-1"),
        (PI_ULTRA_OWNER_ONLY_ACCT, "ent-ultra-1"),
        (ANTHROPIC_OAUTH_ACCT, "ent-anth-1"),
        (DISABLED_ACCT, "ent-dis-1"),
    ] {
        let spoofed = sample_grant("owner-a", "member-bob", acct, ent, "ordinary-api-key-v1");
        assert!(
            store.p10_issue_account_grant(&spoofed).await.is_err(),
            "spoofed grant for owner-only/disabled account {acct} must fail closed"
        );
    }

    // Refuse entitlement mismatch and foreign owner.
    let bad_ent = sample_grant(
        "owner-a",
        "member-bob",
        SHAREABLE_ACCT,
        "ent-wrong",
        "ordinary-api-key-v1",
    );
    assert!(store.p10_issue_account_grant(&bad_ent).await.is_err());
    let foreign_owner = sample_grant(
        "owner-other",
        "member-bob",
        SHAREABLE_ACCT,
        "ent-shareable-1",
        "ordinary-api-key-v1",
    );
    assert!(store.p10_issue_account_grant(&foreign_owner).await.is_err());

    // R2 #6: Refuse unknown offering or cross-provider offering (Anthropic offering on OpenRouter grant).
    let mut cross_provider = sample_grant(
        "owner-a",
        "member-bob",
        SHAREABLE_ACCT,
        "ent-shareable-1",
        "ordinary-api-key-v1",
    );
    cross_provider.allowed_offerings = vec!["off-anthropic-1".into()];
    assert!(
        store
            .p10_issue_account_grant(&cross_provider)
            .await
            .unwrap_err()
            .to_string()
            .contains("grant_offering_provider_mismatch")
    );
    let mut unknown_offering = sample_grant(
        "owner-a",
        "member-bob",
        SHAREABLE_ACCT,
        "ent-shareable-1",
        "ordinary-api-key-v1",
    );
    unknown_offering.allowed_offerings = vec!["off-does-not-exist".into()];
    assert!(
        store
            .p10_issue_account_grant(&unknown_offering)
            .await
            .unwrap_err()
            .to_string()
            .contains("grant_offering_not_found")
    );

    // Refuse self-grant and invalid expiry.
    let self_grant = sample_grant(
        "owner-a",
        "owner-a",
        SHAREABLE_ACCT,
        "ent-shareable-1",
        "ordinary-api-key-v1",
    );
    assert!(store.p10_issue_account_grant(&self_grant).await.is_err());

    // 2. Issue valid shareable grant; verify grantee isolation and revocation.
    let issued = store
        .p10_issue_account_grant(&sample_grant(
            "owner-a",
            "member-bob",
            SHAREABLE_ACCT,
            "ent-shareable-1",
            "ordinary-api-key-v1",
        ))
        .await
        .unwrap();
    assert_eq!(issued.revision, 1);
    assert_eq!(issued.credential_schema, "ordinary-api-key-v1");
    assert_eq!(issued.scope.provider.as_deref(), Some("openrouter"));
    assert_eq!(issued.scope.credential_realm.as_deref(), Some("ordinary"));

    assert!(
        store
            .p10_get_account_grant("owner-other", &issued.grant_id)
            .await
            .unwrap()
            .is_none()
    );
    let visible = store
        .p10_list_grantee_active_grants("member-bob", 5_000)
        .await
        .unwrap();
    assert_eq!(visible.len(), 1);
    assert!(
        !serde_json::to_string(&visible[0])
            .unwrap()
            .contains("cred-secret-id-1")
    );
    assert!(
        store
            .p10_list_grantee_active_grants("member-bob", 10_000)
            .await
            .unwrap()
            .is_empty()
    );

    let revoked = store
        .p10_revoke_account_grant("owner-a", &issued.grant_id, Some(1), 6_000)
        .await
        .unwrap();
    assert_eq!(revoked.revoked_at_ms, Some(6_000));
    assert_eq!(revoked.revision, 2);
    assert!(
        store
            .p10_list_grantee_active_grants("member-bob", 5_000)
            .await
            .unwrap()
            .is_empty()
    );
}

#[allow(clippy::too_many_lines)]
async fn verify_profiles_and_bindings_contract(store: &Store) {
    // 1. Create base environment-profile rev 1.
    let env_v1 = r#"{"runtime":{"classes":["host_confined"],"drivers":["systemd"],"isolated":true,"mounts":["repo"],"network":{"allow":["api.openrouter.ai"],"deny":[],"require":[]},"mediated_egress":true},"execution":{"classes":["host_confined"],"drivers":["systemd"],"isolated":true,"mounts":["repo"],"network":{"allow":["api.openrouter.ai"],"deny":[],"require":[]},"mediated_egress":true}}"#;
    let env_digest_1 = compute_profile_payload_digest(env_v1, &[]).unwrap();
    let P10ProfileWriteOutcome::Applied(env_rec) = store
        .p10_put_management_profile(
            &PutP10ManagementProfile {
                owner_user_id: "owner-a".into(),
                kind: P10ProfileKind::EnvironmentProfile,
                slug: "confined".into(),
                expected_revision: 0,
                payload_json: env_v1.into(),
                dependencies: vec![],
                payload_digest: env_digest_1,
                archived: false,
                actor_id: "person:owner-a".into(),
                operation_id: "op-env-1".into(),
                agent_session: None,
                portolan_base: None,
                portolan_digest: None,
                privileged: false,
                now_ms: 1_000,
            },
            None,
        )
        .await
        .unwrap()
    else {
        panic!("expected Applied");
    };
    assert_eq!(env_rec.revision, 1);

    // 2. Create placement-profile depending on environment-profiles/confined rev 1.
    let dep = P10ProfileDependency {
        kind: P10ProfileKind::EnvironmentProfile,
        slug: "confined".into(),
        revision: 1,
    };
    let place_v1 = r#"{"runtime":{"required":["hawk"],"preferred":[],"resources":{"cpu_millis":2000,"memory_mib":1024,"slots":2}},"execution":{"required":["hawk"],"preferred":[],"resources":{"cpu_millis":2000,"memory_mib":1024,"slots":2}},"descendants":{"runtime":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}},"execution":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}}}}"#;
    let place_digest_1 =
        compute_profile_payload_digest(place_v1, std::slice::from_ref(&dep)).unwrap();
    // Portolan projection preserves dependencies for lossless checkout round-trip.
    let proj = portolan_profile_projection(
        P10ProfileKind::PlacementProfile,
        "hawk-site",
        place_v1,
        std::slice::from_ref(&dep),
        false,
    )
    .unwrap();
    assert!(proj.contains(r#""dependencies":["environment-profiles/confined"]"#));

    let P10ProfileWriteOutcome::Applied(place_rec) = store
        .p10_put_management_profile(
            &PutP10ManagementProfile {
                owner_user_id: "owner-a".into(),
                kind: P10ProfileKind::PlacementProfile,
                slug: "hawk-site".into(),
                expected_revision: 0,
                payload_json: place_v1.into(),
                dependencies: vec![dep.clone()],
                payload_digest: place_digest_1.clone(),
                archived: false,
                actor_id: "person:owner-a".into(),
                operation_id: "op-place-1".into(),
                agent_session: None,
                portolan_base: None,
                portolan_digest: None,
                privileged: false,
                now_ms: 1_001,
            },
            None,
        )
        .await
        .unwrap()
    else {
        panic!("expected Applied");
    };
    assert_eq!(place_rec.dependencies, vec![dep.clone()]);

    // 3. Archiving `confined` while `hawk-site` depends on it is refused (`profile_in_use`).
    assert!(
        store
            .p10_put_management_profile(
                &PutP10ManagementProfile {
                    owner_user_id: "owner-a".into(),
                    kind: P10ProfileKind::EnvironmentProfile,
                    slug: "confined".into(),
                    expected_revision: 1,
                    payload_json: env_v1.into(),
                    dependencies: vec![],
                    payload_digest: env_rec.payload_digest.clone(),
                    archived: true,
                    actor_id: "person:owner-a".into(),
                    operation_id: "op-env-archive-fail".into(),
                    agent_session: None,
                    portolan_base: None,
                    portolan_digest: None,
                    privileged: false,
                    now_ms: 1_002,
                },
                None,
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("profile_in_use")
    );

    // 4. Advance `confined` to rev 2 -> writing a profile pinned to stale dep rev 1 fails with `dependency_drift`.
    let env_v2 = r#"{"runtime":{"classes":["host_confined"],"drivers":["systemd"],"isolated":true,"mounts":[],"network":{"allow":["api.openrouter.ai"],"deny":[],"require":[]},"mediated_egress":true},"execution":{"classes":["host_confined"],"drivers":["systemd"],"isolated":true,"mounts":[],"network":{"allow":["api.openrouter.ai"],"deny":[],"require":[]},"mediated_egress":true}}"#;
    let env_digest_2 = compute_profile_payload_digest(env_v2, &[]).unwrap();
    store
        .p10_put_management_profile(
            &PutP10ManagementProfile {
                owner_user_id: "owner-a".into(),
                kind: P10ProfileKind::EnvironmentProfile,
                slug: "confined".into(),
                expected_revision: 1,
                payload_json: env_v2.into(),
                dependencies: vec![],
                payload_digest: env_digest_2,
                archived: false,
                actor_id: "person:owner-a".into(),
                operation_id: "op-env-2".into(),
                agent_session: None,
                portolan_base: None,
                portolan_digest: None,
                privileged: false,
                now_ms: 1_003,
            },
            None,
        )
        .await
        .unwrap();
    assert!(
        store
            .p10_put_management_profile(
                &PutP10ManagementProfile {
                    owner_user_id: "owner-a".into(),
                    kind: P10ProfileKind::PlacementProfile,
                    slug: "hawk-site".into(),
                    expected_revision: 1,
                    payload_json: place_v1.into(),
                    dependencies: vec![dep],
                    payload_digest: place_digest_1.clone(),
                    archived: false,
                    actor_id: "person:owner-a".into(),
                    operation_id: "op-place-stale-dep".into(),
                    agent_session: None,
                    portolan_base: None,
                    portolan_digest: None,
                    privileged: false,
                    now_ms: 1_004,
                },
                None,
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("dependency_drift")
    );

    // 5. Binding rejects nonexistent future target revision (99), succeeds on real agent-1 rev 1.
    assert!(
        store
            .p10_bind_profile_revision(
                &NewP10ProfileBinding {
                    owner_user_id: "owner-a".into(),
                    target_kind: P10BindingTargetKind::Agent,
                    target_id: "agent-1".into(),
                    target_revision: 99,
                    profile_kind: P10ProfileKind::PlacementProfile,
                    profile_slug: "hawk-site".into(),
                    profile_revision: 1,
                    payload_digest: place_digest_1.clone(),
                    operation_id: "op-bind-future".into(),
                    agent_session: None,
                    privileged: false,
                    portolan_base: None,
                    portolan_digest: None,
                    expected_prior_digest: None,
                    now_ms: 1_005,
                },
                None,
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("target_revision_not_found")
    );
    // R2 #8: Non-privileged bind with NO prior binding fails closed even when `agent_session` is None!
    assert!(
        store
            .p10_bind_profile_revision(
                &NewP10ProfileBinding {
                    owner_user_id: "owner-a".into(),
                    target_kind: P10BindingTargetKind::Agent,
                    target_id: "agent-1".into(),
                    target_revision: 1,
                    profile_kind: P10ProfileKind::PlacementProfile,
                    profile_slug: "hawk-site".into(),
                    profile_revision: 1,
                    payload_digest: place_digest_1.clone(),
                    operation_id: "op-bind-no-prior".into(),
                    agent_session: None,
                    privileged: false,
                    portolan_base: None,
                    portolan_digest: None,
                    expected_prior_digest: None,
                    now_ms: 1_006,
                },
                None,
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("binding_prior_drift")
    );
    // Seed initial rev-1 binding, then verify non-privileged rev-2 bind with drifted prior fails
    // while matching `expected_prior_digest` succeeds!
    store
        .execute_for_test(&format!(
            "INSERT INTO p10_profile_bindings \
             (owner_user_id,target_kind,target_id,target_revision,\
              profile_kind,profile_slug,profile_revision,payload_digest,created_at_ms) \
             VALUES ('owner-a','agent','agent-1',1,'placement_profile','hawk-site',1,'{place_digest_1}',1006)"
        ))
        .await
        .unwrap();
    assert!(
        store
            .p10_bind_profile_revision(
                &NewP10ProfileBinding {
                    owner_user_id: "owner-a".into(),
                    target_kind: P10BindingTargetKind::Agent,
                    target_id: "agent-1".into(),
                    target_revision: 2,
                    profile_kind: P10ProfileKind::PlacementProfile,
                    profile_slug: "hawk-site".into(),
                    profile_revision: 1,
                    payload_digest: place_digest_1.clone(),
                    operation_id: "op-bind-drifted-prior".into(),
                    agent_session: None,
                    privileged: false,
                    portolan_base: None,
                    portolan_digest: None,
                    expected_prior_digest: Some("f".repeat(64)),
                    now_ms: 1_006,
                },
                None,
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("binding_prior_drift")
    );
    let binding = store
        .p10_bind_profile_revision(
            &NewP10ProfileBinding {
                owner_user_id: "owner-a".into(),
                target_kind: P10BindingTargetKind::Agent,
                target_id: "agent-1".into(),
                target_revision: 2,
                profile_kind: P10ProfileKind::PlacementProfile,
                profile_slug: "hawk-site".into(),
                profile_revision: 1,
                payload_digest: place_digest_1.clone(),
                operation_id: "op-bind-real-2".into(),
                agent_session: None,
                privileged: false,
                portolan_base: None,
                portolan_digest: None,
                expected_prior_digest: Some(place_digest_1.clone()),
                now_ms: 1_006,
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(binding.target_revision, 2);

    // R2 #2: Archiving an unreferenced profile's head revision prevents binding its older unarchived rev 1!
    let unref_payload = r#"{"runtime":{"required":["hawk"],"preferred":[],"resources":{"cpu_millis":1000,"memory_mib":512,"slots":1}},"execution":{"required":["hawk"],"preferred":[],"resources":{"cpu_millis":1000,"memory_mib":512,"slots":1}},"descendants":{"runtime":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}},"execution":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}}}}"#;
    let unref_digest = compute_profile_payload_digest(unref_payload, &[]).unwrap();
    store
        .p10_put_management_profile(
            &PutP10ManagementProfile {
                owner_user_id: "owner-a".into(),
                kind: P10ProfileKind::PlacementProfile,
                slug: "soon-archived".into(),
                expected_revision: 0,
                payload_json: unref_payload.into(),
                dependencies: vec![],
                payload_digest: unref_digest.clone(),
                archived: false,
                actor_id: "person:owner-a".into(),
                operation_id: "op-soon-arch-1".into(),
                agent_session: None,
                portolan_base: None,
                portolan_digest: None,
                privileged: false,
                now_ms: 1_006,
            },
            None,
        )
        .await
        .unwrap();
    store
        .p10_put_management_profile(
            &PutP10ManagementProfile {
                owner_user_id: "owner-a".into(),
                kind: P10ProfileKind::PlacementProfile,
                slug: "soon-archived".into(),
                expected_revision: 1,
                payload_json: unref_payload.into(),
                dependencies: vec![],
                payload_digest: unref_digest.clone(),
                archived: true,
                actor_id: "person:owner-a".into(),
                operation_id: "op-soon-arch-2".into(),
                agent_session: None,
                portolan_base: None,
                portolan_digest: None,
                privileged: false,
                now_ms: 1_006,
            },
            None,
        )
        .await
        .unwrap();
    assert!(
        store
            .p10_bind_profile_revision(
                &NewP10ProfileBinding {
                    owner_user_id: "owner-a".into(),
                    target_kind: P10BindingTargetKind::Agent,
                    target_id: "agent-1".into(),
                    target_revision: 2,
                    profile_kind: P10ProfileKind::PlacementProfile,
                    profile_slug: "soon-archived".into(),
                    profile_revision: 1,
                    payload_digest: unref_digest,
                    operation_id: "op-bind-archived-old".into(),
                    agent_session: None,
                    privileged: false,
                    portolan_base: None,
                    portolan_digest: None,
                    expected_prior_digest: Some(place_digest_1.clone()),
                    now_ms: 1_006,
                },
                None,
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("profile_archived")
    );

    // Archiving `hawk-site` while bound to `agent-1` fails with `profile_in_use`.
    assert!(
        store
            .p10_put_management_profile(
                &PutP10ManagementProfile {
                    owner_user_id: "owner-a".into(),
                    kind: P10ProfileKind::PlacementProfile,
                    slug: "hawk-site".into(),
                    expected_revision: 1,
                    payload_json: place_v1.into(),
                    dependencies: place_rec.dependencies,
                    payload_digest: place_digest_1,
                    archived: true,
                    actor_id: "person:owner-a".into(),
                    operation_id: "op-place-archive-bound".into(),
                    agent_session: None,
                    portolan_base: None,
                    portolan_digest: None,
                    privileged: false,
                    now_ms: 1_007,
                },
                None,
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("profile_in_use")
    );
}

#[allow(clippy::too_many_lines)]
async fn verify_multi_pool_multi_window_metrics(store: &Store) {
    // 2026-12-15T12:00:00Z in epoch ms.
    let day2_ms = chrono::DateTime::parse_from_rfc3339("2026-12-15T12:00:00Z")
        .unwrap()
        .timestamp_millis();

    // Seed a historical past window on `pool-daily` (limit 50_000, spent 5_000 -> remaining 45_000).
    let past_key = P10ReservationKey {
        owner_user_id: "owner-a".into(),
        operation_id: "op-past".into(),
        effect_id: "eff-past".into(),
        pool: "pool-daily".into(),
        window_id: "2026-12-14".into(),
        kind: P10HardKind::UsdMicros,
    };
    store
        .p10_hold_bound(
            &["global"],
            &["launch"],
            &NewP10Reservation {
                owner_user_id: "owner-a".into(),
                operation_id: "op-past".into(),
                effect_id: "eff-past".into(),
                pool: "pool-daily".into(),
                window_id: "2026-12-14".into(),
                kind: P10HardKind::UsdMicros,
                intent_digest: "0".repeat(64),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                limit_amount: 50_000,
                bound_amount: Some(5_000),
                admission_id: None,
                now_ms: 500,
            },
        )
        .await
        .unwrap();
    store
        .p10_transition_reservation(&past_key, &P10ReservationTransition::MarkDispatched, 501)
        .await
        .unwrap();
    store
        .p10_transition_reservation(
            &past_key,
            &P10ReservationTransition::SettleFinal {
                charged_amount: 5_000,
                receipt_ref: "rcpt-past".into(),
            },
            502,
        )
        .await
        .unwrap();

    // Seed ONE logical effect `(op-s1, eff-s1)` spanning TWO overlapping constraint pools
    // in the current UTC windows: `pool-daily` (`2026-12-15`, limit 100_000) and
    // `pool-monthly` (`2026-12`, limit 300_000).
    store
        .p10_hold_bounds(
            "owner-a",
            &["global"],
            &["launch"],
            &[
                NewP10Reservation {
                    owner_user_id: "owner-a".into(),
                    operation_id: "op-s1".into(),
                    effect_id: "eff-s1".into(),
                    pool: "pool-daily".into(),
                    window_id: "2026-12-15".into(),
                    kind: P10HardKind::UsdMicros,
                    intent_digest: "1".repeat(64),
                    policy_revision: 1,
                    pricing_revision: 1,
                    lease_epoch: 1,
                    limit_amount: 100_000,
                    bound_amount: Some(20_000),
                    admission_id: None,
                    now_ms: 1_000,
                },
                NewP10Reservation {
                    owner_user_id: "owner-a".into(),
                    operation_id: "op-s1".into(),
                    effect_id: "eff-s1".into(),
                    pool: "pool-monthly".into(),
                    window_id: "2026-12".into(),
                    kind: P10HardKind::UsdMicros,
                    intent_digest: "1".repeat(64),
                    policy_revision: 1,
                    pricing_revision: 1,
                    lease_epoch: 1,
                    limit_amount: 300_000,
                    bound_amount: Some(20_000),
                    admission_id: None,
                    now_ms: 1_000,
                },
            ],
        )
        .await
        .unwrap();
    for (pool, win) in [("pool-daily", "2026-12-15"), ("pool-monthly", "2026-12")] {
        let key = P10ReservationKey {
            owner_user_id: "owner-a".into(),
            operation_id: "op-s1".into(),
            effect_id: "eff-s1".into(),
            pool: pool.into(),
            window_id: win.into(),
            kind: P10HardKind::UsdMicros,
        };
        store
            .p10_transition_reservation(&key, &P10ReservationTransition::MarkDispatched, 1_001)
            .await
            .unwrap();
        store
            .p10_transition_reservation(
                &key,
                &P10ReservationTransition::SettleFinal {
                    charged_amount: 12_000,
                    receipt_ref: "rcpt-s1".into(),
                },
                1_002,
            )
            .await
            .unwrap();
    }

    // Seed one reserved effect spanning both pools (15_000) and one unknown effect on pool-daily (25_000).
    store
        .p10_hold_bounds(
            "owner-a",
            &["global"],
            &["launch"],
            &[
                NewP10Reservation {
                    owner_user_id: "owner-a".into(),
                    operation_id: "op-r1".into(),
                    effect_id: "eff-r1".into(),
                    pool: "pool-daily".into(),
                    window_id: "2026-12-15".into(),
                    kind: P10HardKind::UsdMicros,
                    intent_digest: "2".repeat(64),
                    policy_revision: 1,
                    pricing_revision: 1,
                    lease_epoch: 1,
                    limit_amount: 100_000,
                    bound_amount: Some(15_000),
                    admission_id: None,
                    now_ms: 1_005,
                },
                NewP10Reservation {
                    owner_user_id: "owner-a".into(),
                    operation_id: "op-r1".into(),
                    effect_id: "eff-r1".into(),
                    pool: "pool-monthly".into(),
                    window_id: "2026-12".into(),
                    kind: P10HardKind::UsdMicros,
                    intent_digest: "2".repeat(64),
                    policy_revision: 1,
                    pricing_revision: 1,
                    lease_epoch: 1,
                    limit_amount: 300_000,
                    bound_amount: Some(15_000),
                    admission_id: None,
                    now_ms: 1_005,
                },
            ],
        )
        .await
        .unwrap();
    let unk_key = P10ReservationKey {
        owner_user_id: "owner-a".into(),
        operation_id: "op-u1".into(),
        effect_id: "eff-u1".into(),
        pool: "pool-daily".into(),
        window_id: "2026-12-15".into(),
        kind: P10HardKind::UsdMicros,
    };
    store
        .p10_hold_bound(
            &["global"],
            &["launch"],
            &NewP10Reservation {
                owner_user_id: "owner-a".into(),
                operation_id: "op-u1".into(),
                effect_id: "eff-u1".into(),
                pool: "pool-daily".into(),
                window_id: "2026-12-15".into(),
                kind: P10HardKind::UsdMicros,
                intent_digest: "3".repeat(64),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                limit_amount: 100_000,
                bound_amount: Some(25_000),
                admission_id: None,
                now_ms: 1_006,
            },
        )
        .await
        .unwrap();
    store
        .p10_transition_reservation(&unk_key, &P10ReservationTransition::MarkDispatched, 1_007)
        .await
        .unwrap();
    store
        .p10_transition_reservation(&unk_key, &P10ReservationTransition::MarkUnknown, 1_008)
        .await
        .unwrap();

    store
        .p10_append_admission(&NewP10AdmissionRecord {
            owner_user_id: "owner-a".into(),
            admission_id: "adm-deny-1".into(),
            session_id: "sess-1".into(),
            incarnation: 0,
            effect_id: "eff-deny-1".into(),
            operation_id: "op-deny-1".into(),
            intent_digest: "d".repeat(64),
            policy_revision: 1,
            pricing_revision: 1,
            freeze_scopes: vec!["global".into()],
            freeze_capabilities: vec!["launch".into()],
            legacy_binding_digest: "c".repeat(64),
            cohort: P10AdmissionCohort::PreP7,
            required_policy_schema: None,
            policy_digest: None,
            derived_maximum_json: "{}".into(),
            runtime_enrollment: "ovh".into(),
            execution_enrollment: "hawk".into(),
            supply_generation: "gen-1".into(),
            floor_digest: "b".repeat(64),
            lease_epoch: 1,
            decision: P10AdmissionDecision::Denied,
            refusal_code: Some("budget".into()),
            now_ms: 1_010,
            verify_legacy_session: false,
        })
        .await
        .unwrap();
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "launch".into(),
            reason: "default-off-cutover".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: 1_020,
        })
        .await
        .unwrap();

    let metrics = store
        .p10_owner_admission_metrics_at("owner-a", day2_ms)
        .await
        .unwrap();
    // Distinct settled = 5_000 (past) + 12_000 (s1, counted ONCE across 2 pools) = 17_000!
    assert_eq!(metrics.total_settled_usd_micros, 17_000);
    // Distinct reserved = 15_000 (r1, counted ONCE across 2 pools)!
    assert_eq!(metrics.total_reserved_usd_micros, 15_000);
    // Distinct unknown = 25_000!
    assert_eq!(metrics.total_unknown_usd_micros, 25_000);
    // Current UTC windows at 2026-12-15:
    //   pool-daily 2026-12-15: 100_000 - (12_000 + 15_000 + 25_000) = 48_000
    //   pool-monthly 2026-12: 300_000 - (12_000 + 15_000) = 273_000
    //   past pool-daily 2026-12-14 (remaining 45_000) is NOT current -> excluded!
    // Tightest current remaining = Some(min(48_000, 273_000)) = Some(48_000)!
    assert_eq!(metrics.tightest_remaining_usd_micros, Some(48_000));
    assert_eq!(metrics.total_remaining_usd_micros, Some(48_000));
    let past_pool = metrics
        .pools
        .iter()
        .find(|p| p.window_id == "2026-12-14")
        .unwrap();
    assert!(!past_pool.is_current_window);
    assert_eq!(metrics.denied_count, 1);
    assert_eq!(metrics.active_freezes, 1);
    assert_eq!(
        metrics.active_freeze_scopes,
        vec![("global".into(), "launch".into())]
    );
    assert!(!metrics.live_cutover_enabled);

    // Other owner sees zero of owner-a's spend/admissions and unknown headroom (`None`).
    let other_metrics = store
        .p10_owner_admission_metrics_at("owner-other", day2_ms)
        .await
        .unwrap();
    assert!(other_metrics.pools.is_empty());
    assert_eq!(other_metrics.total_settled_usd_micros, 0);
    assert_eq!(other_metrics.tightest_remaining_usd_micros, None);
}

#[allow(clippy::too_many_lines)]
async fn verify_r2_ceilings_and_window_rollover(store: &Store) {
    // R2 #1: `host_revision` MUST stay invariant across volatile `updated_at` / `last_seen` / `inventory` heartbeats!
    store
        .execute_for_test(
            "INSERT INTO machines(id, display_name, connection_mode, platform, architecture, status, public_key, connection_epoch) \
             VALUES ('hawk-r2', 'Hawk R2', 'outbound_wss', 'linux', 'x86_64', 'online', 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKey', 'ep-1')",
        )
        .await
        .unwrap();
    let before = store.p10_authoritative_ceilings("owner-a").await.unwrap();
    // Invoke real `machine_seen` heartbeat mutating `updated_at` / `last_seen` / `inventory`.
    assert!(
        store
            .machine_seen(
                "hawk-r2",
                "ep-1",
                Some(&serde_json::json!({"heartbeat": 1}))
            )
            .await
            .unwrap()
    );
    let after_hb = store.p10_authoritative_ceilings("owner-a").await.unwrap();
    assert_eq!(
        before.host_revision, after_hb.host_revision,
        "host_revision must NOT drift on machine_seen heartbeats"
    );
    // Enrolling a second machine DOES advance host_revision deterministically.
    store
        .execute_for_test(
            "INSERT INTO machines(id, display_name, connection_mode, platform, architecture, status, public_key, connection_epoch) \
             VALUES ('ovh-r2', 'OVH R2', 'outbound_wss', 'linux', 'x86_64', 'online', 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOvhKey', 'ep-2')",
        )
        .await
        .unwrap();
    let after_enroll = store.p10_authoritative_ceilings("owner-a").await.unwrap();
    assert_ne!(before.host_revision, after_enroll.host_revision);

    // R2 #7a: Malformed `p10_ceilings` preference fails closed (`ceiling_unavailable`),
    // never silently falling back to platform max!
    store
        .execute_for_test(
            "INSERT INTO user_preferences(owner_user_id, scope, value) \
             VALUES ('owner-bad-pref', 'p10_ceilings', '{not valid json')",
        )
        .await
        .unwrap();
    assert!(
        store
            .p10_authoritative_ceilings("owner-bad-pref")
            .await
            .unwrap_err()
            .to_string()
            .contains("ceiling_unavailable")
    );
    store
        .execute_for_test(
            r#"UPDATE user_preferences SET value='{"revision":1,"values":{"max_depth":"not-a-number"}}' WHERE owner_user_id='owner-bad-pref' AND scope='p10_ceilings'"#,
        )
        .await
        .unwrap();
    assert!(
        store
            .p10_authoritative_ceilings("owner-bad-pref")
            .await
            .unwrap_err()
            .to_string()
            .contains("ceiling_unavailable")
    );

    // R2 #7b: Owners with >512 Offerings (600 Offerings) are NOT truncated at 512!
    let digest = "c".repeat(64);
    store
        .execute_for_test(&format!(
            "INSERT INTO providers VALUES ('owner-many','prv-many',1,'openrouter','{digest}','{{}}')"
        ))
        .await
        .unwrap();
    store
        .execute_for_test("INSERT INTO models VALUES ('owner-many','mdl-many',1,'{}')")
        .await
        .unwrap();
    for idx in 1..=600 {
        store
            .execute_for_test(&format!(
                "INSERT INTO offerings VALUES ('owner-many','off-{idx:04}',1,'prv-many',1,'mdl-many',1,'{{}}')"
            ))
            .await
            .unwrap();
    }
    let many_ceilings = store
        .p10_authoritative_ceilings("owner-many")
        .await
        .unwrap();
    assert_eq!(many_ceilings.owner_offerings.len(), 600);
    assert!(many_ceilings.owner_offerings.contains("off-0600"));

    // R2 #5: Day 1 exhausted (`2026-12-14`), clock advances to Day 2 (`2026-12-15`) with ZERO Day-2 rows:
    // Day 1 MUST NOT be marked current or exhausted after rollover, and headroom without configured
    // Day-2 limit MUST be `None` (unknown), NOT `0`!
    let day1_ms = chrono::DateTime::parse_from_rfc3339("2026-12-14T12:00:00Z")
        .unwrap()
        .timestamp_millis();
    let day2_ms = chrono::DateTime::parse_from_rfc3339("2026-12-15T00:05:00Z")
        .unwrap()
        .timestamp_millis();
    let d1_key = P10ReservationKey {
        owner_user_id: "owner-rollover".into(),
        operation_id: "op-d1".into(),
        effect_id: "eff-d1".into(),
        pool: "global".into(),
        window_id: "2026-12-14".into(),
        kind: P10HardKind::UsdMicros,
    };
    store
        .p10_hold_bound(
            &["global"],
            &["launch"],
            &NewP10Reservation {
                owner_user_id: "owner-rollover".into(),
                operation_id: "op-d1".into(),
                effect_id: "eff-d1".into(),
                pool: "global".into(),
                window_id: "2026-12-14".into(),
                kind: P10HardKind::UsdMicros,
                intent_digest: "9".repeat(64),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                limit_amount: 10_000,
                bound_amount: Some(10_000),
                admission_id: None,
                now_ms: day1_ms,
            },
        )
        .await
        .unwrap();
    store
        .p10_transition_reservation(
            &d1_key,
            &P10ReservationTransition::MarkDispatched,
            day1_ms + 1,
        )
        .await
        .unwrap();
    store
        .p10_transition_reservation(
            &d1_key,
            &P10ReservationTransition::SettleFinal {
                charged_amount: 10_000,
                receipt_ref: "rcpt-d1".into(),
            },
            day1_ms + 2,
        )
        .await
        .unwrap();

    // At Day 1, window is current and exhausted (`Some(0)`).
    let at_day1 = store
        .p10_owner_admission_metrics_at("owner-rollover", day1_ms + 10)
        .await
        .unwrap();
    assert_eq!(at_day1.tightest_remaining_usd_micros, Some(0));
    assert!(
        at_day1
            .pools
            .iter()
            .any(|p| p.window_id == "2026-12-14" && p.is_current_window)
    );

    // At Day 2 with ZERO Day-2 rows and no configured window -> Day 1 is NOT current, headroom is `None`!
    let at_day2_unconfigured = store
        .p10_owner_admission_metrics_at("owner-rollover", day2_ms)
        .await
        .unwrap();
    assert_eq!(at_day2_unconfigured.tightest_remaining_usd_micros, None);
    assert!(
        at_day2_unconfigured
            .pools
            .iter()
            .all(|p| !p.is_current_window),
        "expired Day 1 ledger window must never be marked current after rollover"
    );

    // With authoritative `p10_budgets` `utc_day` configured, Day 2 appears with full headroom (`Some(10_000)`)!
    store
        .execute_for_test(
            r#"INSERT INTO user_preferences(owner_user_id, scope, value) VALUES ('owner-rollover', 'p10_budgets', '{"windows":[{"pool":"global","kind":"usd_micros","cadence":"utc_day","limit_amount":10000}]}')"#,
        )
        .await
        .unwrap();
    let at_day2_configured = store
        .p10_owner_admission_metrics_at("owner-rollover", day2_ms)
        .await
        .unwrap();
    assert_eq!(
        at_day2_configured.tightest_remaining_usd_micros,
        Some(10_000)
    );
    assert!(
        at_day2_configured
            .pools
            .iter()
            .any(|p| p.window_id == "2026-12-15"
                && p.is_current_window
                && p.remaining_amount == 10_000)
    );
    assert!(
        at_day2_configured
            .pools
            .iter()
            .any(|p| p.window_id == "2026-12-14" && !p.is_current_window)
    );
}

async fn run_p10_management_contract(url: Option<String>) {
    let dir = tempfile::tempdir().unwrap();
    let url = url.unwrap_or_else(|| {
        format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("p10-mgmt.db").display()
        )
    });
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    seed_authoritative_accounts(&store, "owner-a").await;
    verify_grants_contract(&store).await;
    verify_profiles_and_bindings_contract(&store).await;
    verify_r2_ceilings_and_window_rollover(&store).await;
    verify_multi_pool_multi_window_metrics(&store).await;
}

#[tokio::test]
async fn sqlite_p10_management_contract() {
    run_p10_management_contract(None).await;
}

#[tokio::test]
#[ignore = "requires the isolated PostgreSQL fixture"]
async fn postgres_p10_management_contract() {
    let url = std::env::var("MATRIX_TEST_POSTGRES_URL")
        .or_else(|_| {
            std::env::vars()
                .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
                .map(|(_, val)| val)
                .ok_or(std::env::VarError::NotPresent)
        })
        .expect("isolated PostgreSQL URL required");
    run_p10_management_contract(Some(url)).await;
}

fn environment_write(
    slug: &str,
    expected_revision: i64,
    fields: &serde_json::Value,
    archived: bool,
) -> PutP10ManagementProfile {
    let payload_json = fields.to_string();
    PutP10ManagementProfile {
        owner_user_id: "owner-a".into(),
        kind: P10ProfileKind::ProjectEnvironment,
        slug: slug.into(),
        expected_revision,
        payload_digest: compute_profile_payload_digest(&payload_json, &[]).unwrap(),
        payload_json,
        dependencies: vec![],
        archived,
        actor_id: "person:owner-a".into(),
        operation_id: format!("env-{slug}-{expected_revision}-{archived}"),
        agent_session: None,
        portolan_base: None,
        portolan_digest: None,
        privileged: false,
        now_ms: 1_000 + expected_revision,
    }
}

async fn environment_error(store: &Store, write: &PutP10ManagementProfile) -> String {
    store
        .p10_put_management_profile(write, None)
        .await
        .unwrap_err()
        .to_string()
}

/// One project has one document, whatever its slug.
async fn verify_one_document_per_project(store: &Store, fields: &serde_json::Value) {
    // A second document for the same project is refused until the first goes.
    let second = environment_write("other", 0, fields, false);
    assert!(
        environment_error(store, &second)
            .await
            .contains("project_already_configured")
    );
    assert_eq!(
        store
            .p10_environment_write_refusal("owner-a", "other", fields)
            .await
            .unwrap(),
        Some(EnvironmentWriteRefusal::AlreadyConfigured {
            slug: "matrix".into()
        })
    );
    store
        .p10_put_management_profile(&environment_write("matrix", 1, fields, true), None)
        .await
        .unwrap();
    assert!(
        store
            .p10_project_environment("owner-a", "matrix")
            .await
            .unwrap()
            .is_none()
    );
    store
        .p10_put_management_profile(&second, None)
        .await
        .unwrap();
}

#[tokio::test]
async fn new_kind_waits_for_a_compatible_rollback_release() {
    let root = tempfile::tempdir().unwrap();
    let floor = root.path().join("floor.json");
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let fields = serde_json::json!({"project": "matrix", "resources": {"memory_mib": 8192}});
    let write = environment_write("matrix", 0, &fields, false);

    // No floor is known, none is recorded yet, or it names another schema.
    assert!(
        environment_error(&store, &write)
            .await
            .contains("rollback_release_unverified")
    );
    store.use_project_environment_floor(floor.clone());
    for text in [
        None,
        Some("{}"),
        Some(r#"{"schema":1,"readerSchema":0}"#),
        Some(r#"{"schema":2,"readerSchema":1}"#),
    ] {
        if let Some(text) = text {
            std::fs::write(&floor, text).unwrap();
        }
        assert!(
            environment_error(&store, &write)
                .await
                .contains("rollback_release_unverified")
        );
        assert_eq!(
            store
                .p10_environment_write_refusal("owner-a", "matrix", &fields)
                .await
                .unwrap(),
            Some(EnvironmentWriteRefusal::RollbackReleaseUnverified)
        );
    }
    // Other kinds never wait, and reading works throughout.
    assert!(
        store
            .p10_project_environment("owner-a", "matrix")
            .await
            .unwrap()
            .is_none()
    );

    std::fs::write(
        &floor,
        r#"{"schema":1,"readerSchema":1,"release":"/nix/store/x"}"#,
    )
    .unwrap();
    store
        .p10_put_management_profile(&write, None)
        .await
        .unwrap();
    let stored = store
        .p10_project_environment("owner-a", "matrix")
        .await
        .unwrap()
        .unwrap();
    assert_eq!((stored.slug.as_str(), stored.revision), ("matrix", 1));
    assert_eq!(stored.selection.limits().memory_mib, 8192);
    assert!(
        store
            .p10_project_environment("owner-b", "matrix")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .p10_project_environment("owner-a", "Matrix")
            .await
            .unwrap()
            .is_none()
    );

    verify_one_document_per_project(&store, &fields).await;

    // The first reader refuses these names, also when they hold nothing.
    for (name, value) in [
        ("access", serde_json::json!([])),
        ("write", serde_json::json!([])),
        ("profile", serde_json::json!("host-admin")),
    ] {
        let mut newer = fields.clone();
        newer[name] = value;
        let refused = environment_error(&store, &environment_write("newer", 0, &newer, true)).await;
        assert!(refused.contains("rollback_release_unverified"), "{refused}");
    }

    // The gate also closes again.
    std::fs::remove_file(&floor).unwrap();
    let third = environment_write("other", 1, &fields, false);
    assert!(
        environment_error(&store, &third)
            .await
            .contains("rollback_release_unverified")
    );
}

#[test]
fn a_refused_environment_names_its_field() {
    for (fields, field) in [
        (serde_json::json!([]), "fields"),
        (serde_json::json!({}), "project"),
        (serde_json::json!({"project": 1}), "project"),
        (
            serde_json::json!({"project": "m", "profile": "root"}),
            "profile",
        ),
        (serde_json::json!({"project": "m", "write": ["x"]}), "write"),
        (
            serde_json::json!({"project": "m", "template": "x"}),
            "template",
        ),
        (
            serde_json::json!({"project": "m", "resources": 1}),
            "resources",
        ),
        (
            serde_json::json!({"project": "m", "resources": [8192, 100, 1024]}),
            "resources",
        ),
        (
            serde_json::json!({"project": "m", "resources": {"memory": 1}}),
            "resources.memory",
        ),
        (
            serde_json::json!({"project": "m", "resources": {"tasks_max": 1}}),
            "resources.tasks_max",
        ),
        (
            serde_json::json!({"project": "m", "env": {"RUST_LOG": 1}}),
            "env.RUST_LOG",
        ),
        (
            serde_json::json!({"project": "m", "env": {"HOME": "/x"}}),
            "env.HOME",
        ),
    ] {
        assert_eq!(
            read_selection(&fields).unwrap_err().field,
            field,
            "{fields}"
        );
    }
}
