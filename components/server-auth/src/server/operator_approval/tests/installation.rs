use super::*;

#[cfg(unix)]
#[tokio::test]
async fn host_installation_uses_the_same_budget_and_cannot_revive_after_revocation() {
    use std::io::Write as _;
    let h = Harness::new().await;
    let root = tempfile::tempdir().unwrap();
    let directory = crate::local_operator::directory(root.path()).unwrap();
    let policy = directory.join("grant.json");
    let mut file = crate::local_operator::private_file(&policy, true).unwrap();
    file.write_all(
        &serde_json::to_vec(&serde_json::json!({"schema":1,"generation":"a".repeat(64)})).unwrap(),
    )
    .unwrap();
    let live = Arc::new(AtomicBool::new(true));
    let grant =
        crate::local_operator::Grant::capture(&directory, crate::local_operator::uid(), live)
            .unwrap();
    let approval = OperatorApproval::capture_host("service-test", Arc::new(grant)).unwrap();
    assert!(
        approval
            .current_product_operator(h.context())
            .await
            .is_none(),
        "host delegation cannot impersonate a Product login"
    );
    let desired = desired();
    let authority = approval
        .bind_installation(
            "machine-test",
            &desired,
            "host-install-fixture".into(),
            crate::machine_protocol::plugin_install::InstallTarget::Vacant {},
        )
        .unwrap();
    assert!(
        authority
            .check(h.context(), "service-test", "machine-test", &desired)
            .await
    );
    assert!(authority.intent().expires_at_ms <= auth_now_ms() + 300_000);
    std::fs::remove_file(&policy).unwrap();
    assert!(
        !authority
            .check(h.context(), "service-test", "machine-test", &desired)
            .await
    );
    let mut replacement = crate::local_operator::private_file(&policy, true).unwrap();
    replacement
        .write_all(
            &serde_json::to_vec(&serde_json::json!({"schema":1,"generation":"a".repeat(64)}))
                .unwrap(),
        )
        .unwrap();
    assert!(
        !authority
            .check(h.context(), "service-test", "machine-test", &desired)
            .await
    );
    assert!(!authority.matches_live_step(&authority.intent().machine_step().unwrap()));
}

#[tokio::test]
async fn installation_wire_deadline_keeps_time_spent_before_binding() {
    let h = Harness::new().await;
    let (headers, verified) = h.cookie().await;
    let mut approval =
        OperatorApproval::capture(h.context(), "service-test", Some(&verified), &headers).unwrap();
    let original_wall = auth_now_ms() - 240_000;
    approval.received = TimeSample::for_test(
        std::time::Instant::now() - Duration::from_secs(240),
        original_wall,
    );
    let authority = approval
        .bind_installation(
            "machine-test",
            &desired(),
            "original-deadline-fixture-0001".into(),
            crate::machine_protocol::plugin_install::InstallTarget::Vacant {},
        )
        .unwrap();
    assert_eq!(authority.intent().expires_at_ms, original_wall + 300_000);
    assert!(authority.within_budget());
    assert!(authority.intent().expires_at_ms <= auth_now_ms() + 60_000);
}

pub(super) fn desired() -> crate::machine_protocol::DesiredPlugin {
    // This fixture tests confirmation binding, not package/signature admission.
    // It deliberately needs no Machine-host module in the Controller test slice.
    serde_json::from_value(serde_json::json!({
        "release": {
            "release_schema": 1, "plugin_id": "victoria", "plugin_version": "1.1.0",
            "plugin_kind": "telemetry_backend", "package_digest": "sha256:fixture-package",
            "artifact_digest": format!("sha256:{}", "a".repeat(64)), "artifact_url": "https://example.invalid/plugin",
            "publisher": "fixture", "contract_fingerprint": format!("sha256:{}", "b".repeat(64)),
            "component_release": "2.9.0", "host_bundle_digest": null, "signature": "fixture",
            "supported_platforms": [], "runtime_artifacts": []
        },
        "package_base64": "e30=", "publisher_public_key": "fixture", "host_bundle_base64": null
    })).unwrap()
}

#[tokio::test]
async fn installation_dispatch_cannot_substitute_a_step_or_revive_a_revoked_binding() {
    use crate::machine_protocol::plugin_install::InstallTarget;
    for change in ["target", "plan", "deadline", "operation"] {
        let h = Harness::new().await;
        let (headers, verified) = h.cookie().await;
        let authority =
            OperatorApproval::capture(h.context(), "service-test", Some(&verified), &headers)
                .unwrap()
                .bind_installation(
                    "machine-test",
                    &desired(),
                    "dispatch-install-fixture-0001".into(),
                    InstallTarget::Vacant {},
                )
                .unwrap();
        let original = authority.intent().machine_step().unwrap();
        assert!(authority.matches_live_step(&original));
        let mut changed = original.clone();
        match change {
            "target" => {
                changed.expected = InstallTarget::Removed {
                    revision: format!("installation-{}", "e".repeat(64))
                        .try_into()
                        .unwrap(),
                }
            }
            "plan" => changed.plan_digest = format!("sha256:{}", "e".repeat(64)),
            "deadline" => changed.expires_at_ms += 1,
            _ => changed.operation_id.push('x'),
        }
        assert!(!authority.matches_live_step(&changed), "{change}");
        assert!(
            !authority.matches_live_step(&original),
            "cannot revive {change}"
        );
    }
}

#[tokio::test]
async fn staging_resolution_binds_the_exact_uncertain_snapshot_target_and_fresh_operator() {
    use crate::machine_protocol::plugin_install::{
        InstallOutcome, InstallPhase as MachinePhase, InstallReceipt, InstallTarget,
        InstallUncertainty,
    };
    use crate::plugin_operation::installation::{
        InstallOperation, InstallPhase, InstallProblem, machine_fixture,
    };

    for change in ["none", "operation", "target", "role"] {
        let h = Harness::new().await;
        let (headers, verified) = h.cookie().await;
        let intent = machine_fixture("staging-authority");
        let step = intent.machine_step().unwrap();
        let operation = InstallOperation {
            intent: intent.clone(),
            phase: InstallPhase::NeedsAttention,
            problem: Some(InstallProblem::UnknownMachineOutcome),
            attention_from: Some(InstallPhase::Installing),
            created_at_ms: 1,
            updated_at_ms: 2,
            machine_receipt: Some(InstallReceipt {
                request_digest: step.request_digest().unwrap(),
                step,
                outcome: InstallOutcome::Unknown {
                    phase: MachinePhase::Staging,
                    reason: InstallUncertainty::EffectFailure,
                },
            }),
        };
        let authority =
            OperatorApproval::capture(h.context(), "service-test", Some(&verified), &headers)
                .unwrap()
                .bind_installation_reconciliation(&operation)
                .unwrap();
        let mut changed = operation.clone();
        let target = match change {
            "operation" => {
                changed.updated_at_ms += 1;
                InstallTarget::Vacant {}
            }
            "target" => InstallTarget::Removed {
                revision: format!("installation-{}", "e".repeat(64))
                    .try_into()
                    .unwrap(),
            },
            "role" => {
                h.role(AdminRole::Viewer);
                InstallTarget::Vacant {}
            }
            _ => InstallTarget::Vacant {},
        };
        let result = authority
            .authorize_staging_resolution(h.context(), "service-test", &changed, target)
            .await;
        assert_eq!(result.is_ok(), change == "none", "{change}");
        if let Ok(permit) = result {
            assert!(
                permit
                    .intent()
                    .matches(&operation, &InstallTarget::Vacant {})
                    .unwrap()
            );
        }
    }
}

#[tokio::test]
async fn installation_binds_complete_release_target_original_credential_and_budget() {
    for change in [
        "none",
        "service",
        "machine",
        "version",
        "digest",
        "package",
        "host",
        "publisher",
        "signature",
        "url",
        "logout",
        "role",
        "role_aba",
        "disabled",
        "queued",
    ] {
        let h = Harness::new().await;
        let desired = desired();
        let (headers, verified) = h.cookie().await;
        let mut approval =
            OperatorApproval::capture(h.context(), "service-test", Some(&verified), &headers)
                .unwrap();
        if change == "queued" {
            approval.received = TimeSample::for_test(
                std::time::Instant::now() - Duration::from_secs(301),
                auth_now_ms(),
            );
        }
        let authority = approval
            .bind_installation(
                "machine-test",
                &desired,
                "installation-authority-fixture".into(),
                crate::machine_protocol::plugin_install::InstallTarget::Vacant {},
            )
            .unwrap();
        assert_eq!(
            authority.intent().request_id,
            "plugin-install-installation-authority-fixture"
        );
        assert_eq!(
            authority.intent().envelope_digest,
            format!(
                "sha256:{}",
                hex_sha256(&serde_json::to_vec(&desired).unwrap())
            )
        );
        let mut changed = desired.clone();
        match change {
            "version" => changed.release.plugin_version = "9.0.0".into(),
            "digest" => changed.release.artifact_digest.push('f'),
            "package" => changed.package_base64.push('a'),
            "host" => changed.host_bundle_base64 = Some("e30=".into()),
            "publisher" => changed.publisher_public_key.push('a'),
            "signature" => changed.release.signature.push('a'),
            "url" => changed.release.artifact_url.push_str("/other"),
            "logout" => {
                h.store
                    .revoke_user_session_for_user(
                        &h.user.id,
                        "session-approval",
                        "logout",
                        auth_now_ms(),
                    )
                    .await
                    .unwrap();
            }
            "role" => h.role(AdminRole::Viewer),
            "role_aba" => {
                h.role(AdminRole::Viewer);
                h.role(AdminRole::Operator);
            }
            "disabled" => {
                h.store
                    .set_user_disabled_at(&h.user.id, Some(auth_now_ms()))
                    .await
                    .unwrap();
            }
            _ => {}
        }
        assert_eq!(
            authority
                .check(
                    h.context(),
                    if change == "service" {
                        "foreign-service"
                    } else {
                        "service-test"
                    },
                    if change == "machine" {
                        "foreign-machine"
                    } else {
                        "machine-test"
                    },
                    &changed
                )
                .await,
            change == "none",
            "{change}"
        );
        h.role(AdminRole::Operator);
        h.store
            .set_user_disabled_at(&h.user.id, None)
            .await
            .unwrap();
        assert_eq!(
            authority
                .check(h.context(), "service-test", "machine-test", &desired)
                .await,
            change == "none",
            "repair cannot revive {change}"
        );
    }
}

#[tokio::test]
async fn cardea_v4_install_requires_consumption_current_membership_and_exact_target() -> Result<()>
{
    use crate::machine_protocol::plugin_install::InstallTarget;
    use crate::server::cardea_grant::{Input, v4::Review};
    let mut h = Harness::new().await;
    let provider = crate::server::cardea_grant::v4::cardea_v4_provider(h._root.path());
    h.authentication = crate::auth_plugins::ProductAuthentication::test_default(Some(provider));
    let (headers, verified) = h.cookie_for(Some(crate::oidc::cardea_v4::ISSUER)).await;
    let hash = &verified.cookie_session.as_ref().unwrap().token_hash;
    assert!(h.store.user_session_by_token_hash(hash).await?.is_none());
    h.store
        .select_cardea_profile(Some((crate::oidc::cardea_v4::ISSUER, "owner")));
    assert!(h.store.user_session_by_token_hash(hash).await?.is_some());
    let desired = desired();
    let id = "AAAAAAAAAAAAAAAAAAAAAA";
    let machine = "machine-test";
    let service = "service-test";
    let target = InstallTarget::Vacant {};
    let input = Input {
        machine: machine.into(),
        plugin: desired.release.plugin_id.clone(),
        version: desired.release.plugin_version.clone(),
        digest: desired.release.artifact_digest.clone(),
        target: Some(target.clone()),
        envelope_digest: Some(format!(
            "sha256:{}",
            hex_sha256(&serde_json::to_vec(&desired)?)
        )),
    };
    let login = OperatorApproval::capture(h.context(), service, Some(&verified), &headers).unwrap();
    assert!(
        login
            .bind_installation(machine, &desired, id.into(), target.clone())
            .is_err()
    );
    let freeze = Arc::new(crate::machine_convergence::ConvergenceFreeze::new(
        h._root.path(),
    ));
    let review = || {
        Review::capture(
            h.context(),
            service,
            id,
            &h.user,
            &verified,
            &headers,
            freeze.clone(),
        )
        .unwrap()
    };
    let mut changed = input.clone();
    changed.envelope_digest = Some("changed".into());
    assert!(
        review()
            .admitted_fixture(&input)
            .await?
            .start(changed)
            .await
            .is_err()
    );
    let grant = review()
        .admitted_fixture(&input)
        .await?
        .start(input.clone())
        .await?;
    assert!(
        review()
            .admitted_fixture(&input)
            .await?
            .start(input)
            .await
            .is_err()
    );
    assert!(!grant.matches("other", &desired, id, &target));
    let approval = OperatorApproval::capture_cardea(service, grant);
    let bound = approval.bind_installation(machine, &desired, id.into(), target)?;
    assert!(bound.check(h.context(), service, machine, &desired).await);
    assert!(bound.matches_live_step(&bound.intent().machine_step()?));
    h.role(AdminRole::Viewer);
    assert!(!bound.check(h.context(), service, machine, &desired).await);
    h.role(AdminRole::Operator);
    assert!(!bound.matches_live_step(&bound.intent().machine_step()?));
    Ok(())
}

#[tokio::test]
async fn cardea_sessions_require_the_selected_issuer_and_subject() -> Result<()> {
    use crate::oidc::cardea_v4::{ISSUER, V1_ISSUER};
    for (issuer, other) in [(ISSUER, V1_ISSUER), (V1_ISSUER, ISSUER)] {
        let mut h = Harness::new().await;
        let (_, verified) = h.cookie_for(Some(issuer)).await;
        let hash = &verified.cookie_session.as_ref().unwrap().token_hash;
        for (selected, subject, valid) in [
            (issuer, "owner", true),
            (other, "owner", false),
            (issuer, "someone", false),
        ] {
            h.store.select_cardea_profile(Some((selected, subject)));
            assert_eq!(
                h.store.user_session_by_token_hash(hash).await?.is_some(),
                valid
            );
        }
    }
    Ok(())
}
