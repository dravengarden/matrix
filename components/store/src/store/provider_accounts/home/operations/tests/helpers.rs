use super::super::super::handle::Handle;
use super::super::{
    renewals::Login,
    stops::{Current, Stop},
    *,
};
use super::{ACCOUNT, MACHINE, OWNER, PREPARED, registry_value, request, seed};
use crate::store::{
    ledger_place::choice_tests::{move_out, start},
    provider_accounts::{grants, logins::NativeLoginRenewal, revocation::stops::Evidence},
};

async fn exercise(check: fn(&Tx<'_>) -> Result<()>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    seed(&store).await?;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle
        .write(async { bail!("unexpected Main") }, check)
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_route_requires_the_matching_committed_receipt() -> Result<()> {
    exercise(|tx| {
        let intent: grants::Receipt = serde_json::from_str(PREPARED)?;
        let locator = intent.commitment()?;
        assert!(grant_route(tx, &locator)?.is_none());
        request("g").resolve_grant(tx, &intent, Some(1))?;
        assert_eq!(grant_route(tx, &locator)?, Some((OWNER.into(), "g".into())));
        tx.execute(
            "UPDATE core_account_registry_provider_account_grants SET value=?",
            [PREPARED],
        )?;
        assert!(grant_route(tx, &locator).is_err());
        tx.execute(
            "DELETE FROM core_account_registry_provider_account_grants",
            [],
        )?;
        assert!(grant_route(tx, &locator).is_err());
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_renewal_requires_bound_observations_and_keeps_watermarks() -> Result<()> {
    exercise(check_renewal).await
}

fn check_renewal(tx: &Tx<'_>) -> Result<()> {
    let id = serde_json::from_value(json!(ACCOUNT))?;
    let login = Login {
        owner: OWNER,
        account: &id,
        machine: MACHINE,
    };
    let mut observation = NativeLoginRenewal {
        generation: 1,
        request_id: "request".into(),
        reason: "expired".into(),
        observed_at_ms: 21,
    };
    assert!(login.record(tx, &observation).is_err());
    let mut raw = json!({"request_id":"request","provider_id":"fake",
            "input":{"account_id":ACCOUNT,"machine_id":MACHINE,"provider_version":"v","generation_digest":"g","method":"native"},
            "native_generation":1,"native_completion":{"machine_id":MACHINE,"recipient_fingerprint":"fixture",
            "profile":{"account_id":ACCOUNT,"provider_id":"fake","request_id":"request","generation":1,"method":"native","provider_version":"v","generation_digest":"g","auth_contract_fingerprint":"test","identity":{"authority":"test","subject":"test","tenant":null}}}});
    let put = |v: &Value| {
        tx.execute(
            "UPDATE core_account_registry_provider_login_operations SET value=?",
            [v.to_string()],
        )
    };
    put(&raw)?;
    assert!(!login.record(tx, &observation)?);
    raw["native_binding_revision"] = json!(1);
    raw["dispatch_recipient_fingerprint"] = json!("other");
    put(&raw)?;
    assert!(login.record(tx, &observation).is_err());
    raw["dispatch_recipient_fingerprint"] = json!("fixture");
    put(&raw)?;
    assert!(login.record(tx, &observation)?);
    assert!(!login.record(tx, &observation)?);
    assert!(
        login
            .renewal(tx)?
            .as_ref()
            .is_some_and(|r| r == &observation)
    );
    assert!(login.clear(tx, 2, 25).is_err());
    assert!(!login.clear(tx, 1, 21)?);
    assert!(login.clear(tx, 1, 25)?);
    assert!(login.renewal(tx)?.is_none());
    observation.observed_at_ms = 25;
    assert!(!login.record(tx, &observation)?);
    observation.observed_at_ms = 26;
    raw["cancel_requested"] = json!(true);
    put(&raw)?;
    assert!(!login.record(tx, &observation)?);
    raw["cancel_requested"] = json!(false);
    put(&raw)?;
    assert!(login.record(tx, &observation)?);
    assert!(login.advance(tx, 2, false).is_err());
    tx.execute(
        "UPDATE core_account_registry_provider_native_generations SET generation=2",
        [],
    )?;
    login.advance(tx, 2, false)?;
    let state = login.finalization(tx, 2)?;
    assert!(state.needs_finalization && state.had_superseded_renewal);
    observation.observed_at_ms = 27;
    assert!(!login.record(tx, &observation)?);
    assert!(login.renewal(tx)?.is_none());
    login.advance(tx, 2, true)?;
    login.advance(tx, 1, true)?;
    assert!(!login.finalization(tx, 2)?.needs_finalization);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_stops_are_scoped_monotone_and_require_all_agents() -> Result<()> {
    exercise(check_stops).await
}

fn check_stops(tx: &Tx<'_>) -> Result<()> {
    let stop = Stop {
        owner: OWNER,
        operation: "stop",
        session: "s",
        agent: 1,
    };
    let facts = Current {
        connected: true,
        active: Some((1, ACCOUNT)),
        machine: MACHINE,
        recipient: "fixture",
    };
    let mut observed: Evidence = serde_json::from_value(
        json!({"account_id":ACCOUNT,"session_id":"s","machine_id":MACHINE,"recipient_fingerprint":"fixture"}),
    )?;
    let receipt = json!({"account_id":ACCOUNT,"registry":document(&registry_value(2,false,true))?,
            "revocation":{"sessions":[{"session_id":"s","machine_id":MACHINE,"agent_nos":[1,2]}],"logins":[],"grants":[]}});
    tx.execute(
        "UPDATE core_account_registry_provider_account_operations SET result=?",
        [receipt.to_string()],
    )?;
    assert!(stop.record(tx, &observed, Some(&facts)).is_err());
    save_registry(tx, OWNER, 1, &registry_value(2, false, true))?;
    assert!(stop.record(tx, &observed, None).is_err());
    for bad in [
        Current {
            connected: false,
            ..facts
        },
        Current {
            active: Some((2, ACCOUNT)),
            ..facts
        },
        Current {
            recipient: "changed",
            ..facts
        },
        Current {
            active: None,
            ..facts
        },
    ] {
        assert!(stop.record(tx, &observed, Some(&bad)).is_err());
    }
    let tree = |n| {
        serde_json::from_value(
            json!({"request":{"agent_no":n,"session_id":"s","account_id":ACCOUNT},"launch_id":"11111111-1111-4111-8111-111111111111"}),
        )
    };
    observed.tree_exit = Some(tree(1)?);
    assert!(stop.record(tx, &observed, Some(&facts)).is_err());
    observed.tree_exit = None;
    stop.record(tx, &observed, Some(&facts))?;
    observed.tree_exit = Some(tree(2)?);
    assert!(stop.record(tx, &observed, Some(&facts)).is_err());
    observed.tree_exit = Some(tree(1)?);
    stop.record(tx, &observed, Some(&facts))?;
    observed.tree_exit = None;
    stop.record(tx, &observed, None)?;
    let target = serde_json::from_value(receipt["revocation"]["sessions"][0].clone())?;
    assert!(!stopped(tx, OWNER, "stop", ACCOUNT, &target)?);
    let next = Stop { agent: 2, ..stop };
    assert!(
        next.retired(tx, &observed.account_id, json!({"tree_exited":true}))
            .is_err()
    );
    next.retired(
        tx,
        &observed.account_id,
        json!({"tree_exited":true,"stops_settled":true,"admission_released":true}),
    )?;
    assert!(
        next.record(
            tx,
            &observed,
            Some(&Current {
                active: Some((2, ACCOUNT)),
                ..facts
            })
        )
        .is_err()
    );
    stop.record(tx, &observed, None)?;
    assert!(stopped(tx, OWNER, "stop", ACCOUNT, &target)?);
    let raw: String = tx.query_row(
        "SELECT value FROM core_account_registry_provider_account_stops",
        [],
        |r| r.get(0),
    )?;
    let legacy: Evidence = serde_json::from_str(&raw)?;
    legacy.require_tree_exit()?;
    Ok(())
}
