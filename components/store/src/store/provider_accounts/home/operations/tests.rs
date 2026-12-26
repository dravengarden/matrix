use super::super::{Domain, Rows, Settle, Store, handle::Handle};
use super::*;
use crate::store::Keep;
use crate::store::ledger_place::choice_tests::{back_up, move_out, put_back, start};
use capacity::Binding;

const ACCOUNT: &str = "11111111-2222-3333-4444-555555555555";
const OWNER: &str = "fake-owner";
const MACHINE: &str = "fake-machine";
const SLOT: &str = "browser-retire:test:machine";
const LOGIN: &str = r#"{ "request_id":"request","provider_id":"fake","input":{"account_id":"11111111-2222-3333-4444-555555555555","machine_id":"fake-machine","provider_version":"1","generation_digest":"generation","method":"test"},"native_generation":1,"cancel_requested":false,"native_binding_revision":17 }"#;
const UNKNOWN: &str = r#"{ "account_id":"11111111-2222-3333-4444-555555555555","registry":{"revision":1,"accounts":[],"defaults":{}},"revocation":{"logins":[],"grants":[],"sessions":[{"session_id":"s","machine_id":null,"agent_nos":[2147483647]}]},"revocation_completed":false }"#;
const FOUND: &str = r#"{ "account_id":"11111111-2222-3333-4444-555555555555","registry":{"revision":1,"accounts":[],"defaults":{}},"revocation":{"logins":[],"grants":[],"sessions":[{"session_id":"s","machine_id":"m","agent_nos":[2]}]},"revocation_completed":false,"local_wipes":{"g":{"state":"cancelled_discarded"}} }"#;
const PREPARED: &str = r#"{"operation_id":"g","account_id":"11111111-2222-3333-4444-555555555555","provider_id":"fake","machine_id":"fake-machine","recipient_fingerprint":"recipient","candidate_fingerprint":"candidate","identity_fingerprint":"identity","expected_generation":0,"registry_revision":1,"phase":{"state":"prepared"}}"#;

fn binding() -> Binding<'static> {
    Binding {
        owner: OWNER,
        account: ACCOUNT,
        revision: 1,
        hold_allows: Some(true),
    }
}
fn request(id: &str) -> Request<'_> {
    Request {
        owner: OWNER,
        id,
        hash: "hash",
    }
}
fn registry_value(n: i64, enabled: bool, revoking: bool) -> String {
    json!({"revision":n,"defaults":{},"accounts":[{"id":ACCOUNT,"enabled":enabled,"revoking":revoking,"label":"sample","provider_id":"fake","identity_fingerprint":"identity"}]}).to_string()
}

async fn seed(store: &Store) -> Result<()> {
    for sql in [
        format!(
            "INSERT INTO provider_account_registries VALUES('{OWNER}',1,'{}')",
            registry_value(1, true, false)
        ),
        format!(
            "INSERT INTO provider_account_operations VALUES('{OWNER}','stop','hash','{UNKNOWN}')"
        ),
        format!("INSERT INTO provider_account_grants VALUES('{OWNER}','g','hash','{PREPARED}')"),
        format!(
            "INSERT INTO provider_login_operations VALUES('{OWNER}','login','hash','request','{LOGIN}')"
        ),
        format!(
            "INSERT INTO provider_native_generations VALUES('{OWNER}','{ACCOUNT}','{MACHINE}',1)"
        ),
        format!(
            "INSERT INTO provider_native_login_renewals VALUES('{OWNER}','{ACCOUNT}','{MACHINE}',1,'request','failed',20,1,0,0,0)"
        ),
    ] {
        store.execute_for_test(&sql).await?;
    }
    Ok(())
}

fn progress(tx: &Tx<'_>) -> Result<()> {
    let mut target = crate::store::provider_accounts::revocation::SessionTarget {
        session_id: "s".into(),
        machine_id: None,
        agent_nos: vec![i32::MAX.cast_unsigned()],
    };
    assert!(!stopped(tx, OWNER, "stop", ACCOUNT, &target)?);
    replace(tx, OWNER, "stop", UNKNOWN, FOUND)?;
    target.agent_nos = vec![2];
    target.machine_id = Some("m".into());
    let pending = json!({"account_id":ACCOUNT,"session_id":"s","machine_id":"m","recipient_fingerprint":"recipient"});
    tx.execute(
        "INSERT INTO core_account_registry_provider_account_agent_stops VALUES(?,'stop','s',2,?)",
        params![
            OWNER,
            json!({"kind":"current","evidence":pending}).to_string()
        ],
    )?;
    tx.execute(
        "INSERT INTO core_account_registry_provider_account_stops VALUES(?,'stop','s',?)",
        params![OWNER, pending.to_string()],
    )?;
    assert!(!stopped(tx, OWNER, "stop", ACCOUNT, &target)?);
    let mut login = document(LOGIN)?;
    login["cancel_requested"] = true.into();
    login["dispatch_rejection"] = "authentication_start_rejected".into();
    tx.execute(
        "UPDATE core_account_registry_provider_login_operations
        SET value=?
        WHERE owner_user_id=? AND operation_id='login'",
        [login.to_string(), OWNER.into()],
    )?;
    let grant = request("g").resolve_grant(tx, &serde_json::from_str(PREPARED)?, Some(1))?;
    assert_eq!(document(&grant)?["phase"]["state"], "committed");
    tx.execute(
        "UPDATE core_account_registry_provider_native_login_renewals
        SET active=0,cleared_at_ms=30,finalized_generation=1
        WHERE owner_user_id=?",
        [OWNER],
    )?;
    save_registry(tx, OWNER, 1, &registry_value(2, false, true))?;
    assert!(
        !Binding {
            revision: 2,
            ..binding()
        }
        .current(tx)?
    );
    Ok(())
}

fn verify(rows: &Rows) -> Result<()> {
    let login = document(rows["provider_login_operations"][0][4].as_str().unwrap())?;
    assert_eq!(login["cancel_requested"], true);
    assert_eq!(login["dispatch_rejection"], "authentication_start_rejected");
    assert_eq!(login["native_binding_revision"], 17);
    let grant = document(rows["provider_account_grants"][0][3].as_str().unwrap())?;
    assert_eq!(grant["phase"]["state"], "committed");
    assert_eq!(rows["provider_grant_routes"].len(), 1);
    assert_eq!(rows["provider_account_operations"][0][3], FOUND);
    assert_eq!(rows["provider_account_agent_stops"].len(), 1);
    assert_eq!(rows["provider_account_stops"].len(), 1);
    assert_eq!(
        rows["provider_native_login_renewals"][0][7..],
        json!([0, 30, 0, 1]).as_array().unwrap()[..]
    );
    let reg = document(rows["provider_account_registries"][0][2].as_str().unwrap())?;
    assert_eq!(reg["accounts"][0]["enabled"], false);
    assert_eq!(reg["accounts"][0]["revoking"], true);
    Ok(())
}

async fn restore(keep: Keep) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (store, ledger) = start::<Tables>(root).await;
    seed(&store).await?;
    let old = root.join("old.sqlite");
    back_up(&store, &old).await;
    move_out::<Tables>(root, &store, &ledger).await;
    Handle::acquire(&store)
        .await?
        .write(async { bail!("unexpected Main") }, progress)
        .await?;
    drop((store, ledger));
    put_back(&old, &root.join("main.sqlite"));
    let (store, ledger) = start::<Tables>(root).await;
    assert!(Handle::acquire(&store).await.is_err());
    let shown = store.account_registry_doubt().await?.unwrap();
    for side in ["main", "home"] {
        assert_eq!(shown[side]["refused"], Value::Null);
    }
    store
        .settle_account_registry(keep, shown["accept"].as_str().unwrap())
        .await?;
    drop((store, ledger));
    let (store, ledger) = start::<Tables>(root).await;
    let handle = Handle::acquire(&store).await?;
    let rows = handle.read(Tables::read_main(&store), Tables::read).await?;
    verify(&rows)?;
    drop(handle);
    if keep == Keep::Home {
        store.return_domain::<Tables>(&ledger).await?;
    }
    verify(&Tables::read_main(&store).await?)
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_operations_survive_both_choices_over_older_main() -> Result<()> {
    for keep in [Keep::Main, Keep::Home] {
        Box::pin(restore(keep)).await?;
    }
    Ok(())
}

fn check(tx: &Tx<'_>) -> Result<()> {
    let mut current = binding();
    assert!(current.current(tx)?);
    for hold in [None, Some(false)] {
        current.hold_allows = hold;
        assert!(!current.current(tx)?);
    }
    assert!(
        !Binding {
            owner: "other",
            ..binding()
        }
        .current(tx)?
    );
    assert!(
        !Binding {
            revision: 0,
            ..binding()
        }
        .current(tx)?
    );
    assert!(registry(tx, "other")?.is_none());
    assert!(operation(tx, "other", "stop")?.is_none());
    insert(tx, OWNER, SLOT, "one", "raw")?;
    assert!(insert(tx, OWNER, SLOT, "two", "other").is_err());
    assert!(replace(tx, OWNER, SLOT, "different", "new").is_err());
    assert!(confirm_retirement(tx, OWNER, "stop", "hash").is_err());
    assert!(confirm_retirement(tx, OWNER, SLOT, "two").is_err());
    confirm_retirement(tx, OWNER, SLOT, "one")?;
    assert!(operation(tx, OWNER, SLOT)?.is_none());
    let old = request("login").reserve_native(tx, &binding(), MACHINE, "unused", "unused")?;
    assert_eq!(old, (LOGIN.into(), false));
    assert!(
        Request {
            hash: "other",
            ..request("login")
        }
        .reserve_native(tx, &binding(), MACHINE, "unused", LOGIN)
        .is_err()
    );
    let raw = LOGIN
        .replace("request\"", "next\"")
        .replace("native_binding_revision", "future");
    let (saved, fresh) = request("new").reserve_native(tx, &binding(), MACHINE, "next", &raw)?;
    assert!(fresh);
    assert_eq!(document(&saved)?["native_generation"], 2);
    assert_eq!(document(&saved)?["future"], 17);
    assert_eq!(
        request("new").reserve_native(tx, &binding(), MACHINE, "next", &raw)?,
        (saved, false)
    );
    assert_eq!(capacity::generation(tx, OWNER, ACCOUNT, MACHINE)?, 2);
    let cancelled = request("g").resolve_grant(tx, &serde_json::from_str(PREPARED)?, None)?;
    assert_eq!(document(&cancelled)?["phase"]["state"], "cancelled");
    assert_eq!(
        request("g").resolve_grant(tx, &serde_json::from_str(PREPARED)?, Some(1))?,
        cancelled
    );
    assert!(Tables::read(tx)?["provider_grant_routes"].is_empty());
    for (revision, enabled, revoking) in [(2, false, false), (3, true, true)] {
        let raw = registry_value(revision, enabled, revoking);
        save_registry(tx, OWNER, revision - 1, &raw)?;
        assert!(save_registry(tx, OWNER, revision - 1, &raw).is_err());
        assert!(
            !Binding {
                revision,
                ..binding()
            }
            .current(tx)?
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_operations_replay_capacity_and_rollback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    seed(&store).await?;
    let before = Tables::read_main(&store).await?;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    let failed: Result<()> = handle
        .write(async { bail!("unexpected Main") }, |tx| {
            check(tx)?;
            bail!("injected rollback")
        })
        .await;
    assert!(format!("{:#}", failed.unwrap_err()).contains("injected rollback"));
    assert_eq!(
        before,
        handle
            .read(async { bail!("unexpected Main") }, Tables::read)
            .await?
    );
    handle
        .write(async { bail!("unexpected Main") }, check)
        .await?;
    Ok(())
}

#[test]
fn registry_operations_preserve_progress_and_reject_conflicts() -> Result<()> {
    for (table, old, new) in [
        ("provider_account_operations", UNKNOWN, FOUND),
        (
            "provider_account_stops",
            r#"{"session_id":"s"}"#,
            r#"{ "session_id":"s", "tree_exit":{"proof":1} }"#,
        ),
        (
            "provider_account_agent_stops",
            r#"{"kind":"current","evidence":{}}"#,
            r#"{"kind":"current","evidence":{"tree_exit":{"proof":1}}}"#,
        ),
        (
            "provider_login_operations",
            r#"{"cancel_requested":false}"#,
            r#"{"cancel_requested":true,"native_completion":{"proof":2}}"#,
        ),
        (
            "provider_account_grants",
            r#"{"phase":{"state":"prepared"}}"#,
            r#"{"phase":{"state":"cancelled"}}"#,
        ),
    ] {
        assert_eq!(merge_text(table, old, new)?, new);
        assert_eq!(merge_text(table, new, old)?, new);
    }
    let left = r#"{"local_wipes":{"a":1},"revocation_completed":false}"#;
    let right = r#"{"remote_wipes":{"b":2},"revocation_completed":true}"#;
    let both = document(&merge_text("provider_account_operations", left, right)?)?;
    assert_eq!(
        both,
        json!({"local_wipes":{"a":1},"remote_wipes":{"b":2},"revocation_completed":true})
    );
    assert!(
        merge_text(
            "provider_account_grants",
            r#"{"phase":{"state":"committed"}}"#,
            r#"{"phase":{"state":"cancelled"}}"#
        )
        .is_err()
    );
    let mut main: Rows = super::super::TABLES
        .iter()
        .map(|t| (t.name.into(), Vec::new()))
        .collect();
    main.insert(
        "provider_account_operations".into(),
        vec![vec![
            json!(OWNER),
            json!("id"),
            json!("first"),
            json!(UNKNOWN),
        ]],
    );
    let mut other = main.clone();
    other.get_mut("provider_account_operations").unwrap()[0][2] = json!("second");
    assert!(Tables::join(main, Some(&other), &()).is_err());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_operations_hold_blocks_children_but_allows_repair() -> Result<()> {
    for hold_allows in [None, Some(false)] {
        let dir = tempfile::tempdir()?;
        let (store, ledger) = start::<Tables>(dir.path()).await;
        seed(&store).await?;
        move_out::<Tables>(dir.path(), &store, &ledger).await;
        let handle = Handle::acquire(&store).await?;
        handle
            .write(async { bail!("unexpected Main") }, move |tx| {
                let held = Binding {
                    hold_allows,
                    ..binding()
                };
                assert!(!held.current(tx)?);
                let login = LOGIN.replace("request\"", "repair\"");
                let (saved, fresh) =
                    request("repair").reserve_native(tx, &held, MACHINE, "repair", &login)?;
                assert!(fresh);
                assert_eq!(document(&saved)?["native_generation"], 2);
                let intent = serde_json::from_str(PREPARED)?;
                let grant = request("g").resolve_grant(tx, &intent, Some(1))?;
                assert_eq!(document(&grant)?["phase"]["state"], "committed");
                assert!(!held.current(tx)?);
                Ok(())
            })
            .await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_operations_refuse_wrong_generation_and_changed_grant_intent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    seed(&store).await?;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            let mut intent = serde_json::from_str(PREPARED)?;
            let grant = request("g");
            assert_eq!(
                grant
                    .resolve_grant(tx, &intent, Some(2))
                    .unwrap_err()
                    .to_string(),
                "grant_receipt_mismatch"
            );
            intent.candidate_fingerprint = "different".into();
            assert_eq!(
                grant
                    .resolve_grant(tx, &intent, Some(1))
                    .unwrap_err()
                    .to_string(),
                "grant_receipt_mismatch"
            );
            assert_eq!(grant.grant(tx)?.as_deref(), Some(PREPARED));
            assert!(Tables::read(tx)?["provider_grant_routes"].is_empty());
            let original = serde_json::from_str(PREPARED)?;
            let committed = grant.resolve_grant(tx, &original, Some(1))?;
            assert!(grant.resolve_grant(tx, &intent, None).is_err());
            assert_eq!(grant.resolve_grant(tx, &original, None)?, committed);
            Ok(())
        })
        .await
}

#[test]
fn registry_operations_keep_rebound_login_and_cleared_renewal() -> Result<()> {
    let earlier = r#"{"dispatch_registry_revision":4,"cancel_requested":true}"#;
    let later = r#"{"dispatch_registry_revision":5,"cancel_requested":false}"#;
    for (first, second) in [(earlier, later), (later, earlier)] {
        let raw = merge_text("provider_login_operations", first, second)?;
        let login = document(&raw)?;
        assert_eq!(login["dispatch_registry_revision"], 5);
        assert_eq!(login["cancel_requested"], true);
    }
    let observation = json!([OWNER, ACCOUNT, MACHINE, 1, "id", "failed", 20, 1, 0, 0, 0]);
    let mut cleared = observation.clone();
    cleared[6] = 10.into();
    cleared[7] = 0.into();
    cleared[8] = 20.into();
    for (first, second) in [(&observation, &cleared), (&cleared, &observation)] {
        let mut merged = first.as_array().unwrap().clone();
        renewal(&mut merged, second.as_array().unwrap())?;
        assert_eq!(merged[7], 0);
        assert_eq!(merged[8], 20);
    }
    Ok(())
}

#[test]
fn registry_operations_keep_latest_retirement_and_show_superseded_claim() -> Result<()> {
    let snapshot = |id: &str, rev: u64| {
        let mut rows: Rows = super::super::TABLES
            .iter()
            .map(|t| (t.name.into(), Vec::new()))
            .collect();
        let result = json!({"retirement":{"operation_id":id,"before_revision":rev}});
        rows.get_mut("provider_account_operations")
            .unwrap()
            .push(vec![
                json!(OWNER),
                json!(SLOT),
                json!(id),
                json!(result.to_string()),
            ]);
        rows
    };
    let old = snapshot("old", 3);
    let new = snapshot("new", 4);
    let mut confirmed = old.clone();
    confirmed
        .get_mut("provider_account_operations")
        .unwrap()
        .clear();
    for (first, second, side) in [(&old, &new, 0), (&new, &old, 1)] {
        let joined = Tables::join(first.clone(), Some(second), &())?;
        assert_eq!(joined, new);
        assert_eq!(
            Tables::loses(&joined, &[first, second]),
            json!([{"side":side,"table":"provider_account_operations","row":0}])
        );
    }
    assert_eq!(Tables::join(confirmed, Some(&old), &())?, old);
    assert!(Tables::join(old, Some(&snapshot("different", 3)), &()).is_err());
    Ok(())
}

#[test]
fn registry_checks_secondary_journal_keys_before_either_choice() -> Result<()> {
    for (table, first, second, distinct) in [
        (
            "provider_login_operations",
            json!([OWNER, "one", "hash", "request", LOGIN]),
            json!([OWNER, "two", "other", "request", LOGIN]),
            json!([OWNER, "two", "other", "next", LOGIN]),
        ),
        (
            "provider_grant_routes",
            json!(["first", OWNER, "one"]),
            json!(["second", OWNER, "one"]),
            json!(["second", OWNER, "two"]),
        ),
    ] {
        let snapshot = |row: Value| {
            let mut rows: Rows = super::super::TABLES
                .iter()
                .map(|t| (t.name.into(), Vec::new()))
                .collect();
            rows.insert(table.into(), vec![row.as_array().unwrap().clone()]);
            rows
        };
        let a = snapshot(first);
        let b = snapshot(second);
        for (own, other) in [(&a, &b), (&b, &a)] {
            let error = Tables::join(own.clone(), Some(other), &()).unwrap_err();
            assert!(error.to_string().contains("conflicting operation keys"));
        }
        assert_eq!(
            Tables::join(a, Some(&snapshot(distinct)), &())?[table].len(),
            2
        );
    }
    Ok(())
}
