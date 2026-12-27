use super::same_revision_tests::{lifecycle, named_registry, snapshot};
use super::{REGISTRIES, Result, Settle, Tables, parse};
use crate::store::ledger_place::choice_tests::start;
use crate::store::provider_accounts::{Change, Registry};

#[test]
fn registry_one_sided_owner_no_service_default() -> Result<()> {
    for enabled in [true, false] {
        let mut registry = named_registry();
        let id = registry.accounts[0].id.clone();
        registry.accounts[0].enabled = enabled;
        registry.accounts[0].portable_credentials = true;
        let present = snapshot(&registry)?;
        let mut absent = present.clone();
        absent.get_mut(REGISTRIES).unwrap().clear();
        for (main, home) in [(&present, &absent), (&absent, &present)] {
            for (chosen, other) in [(main, home), (home, main)] {
                let joined = Tables::join(chosen.clone(), Some(other), &())?;
                let mut closed: Registry = serde_json::from_value(parse(&joined[REGISTRIES][0])?)?;
                assert_eq!(
                    closed.resolve_in_scope("codex", &[], None),
                    Err("account_unavailable")
                );
                assert_eq!(
                    closed.resolve("codex", Some(&id)),
                    Err("account_unavailable")
                );
                assert!(closed.accounts[0].portable_credentials);
                assert!(closed.revision > registry.revision);
                assert_eq!(Tables::join(joined.clone(), Some(other), &())?, joined);
                let shown = Tables::loses(&joined, &[main, home]);
                assert!(
                    shown
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v["owner"] == "owner"
                            && v["reason"].as_str().is_some_and(|s| s.contains("default")))
                );
                closed
                    .apply(&Change::SetDefault {
                        provider_id: "codex".into(),
                        id: crate::provider_account::ProviderAccountId::default(),
                    })
                    .unwrap();
                assert!(closed.resolve("codex", None).unwrap().is_default());
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn registry_absent_on_ordinary_main_still_resolves_service() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, _ledger) = start::<Tables>(dir.path()).await;
    assert!(
        store
            .provider_accounts("absent")
            .await?
            .resolve("codex", None)
            .unwrap()
            .is_default()
    );
    Ok(())
}

#[test]
fn registry_newer_enabled_older_revoked() -> Result<()> {
    for state in ["revoking", "revoked"] {
        let mut registry = named_registry();
        registry.accounts[0].portable_credentials = true;
        let mut old = snapshot(&registry)?;
        lifecycle(&mut old, &registry, state);
        registry.accounts[0].portable_credentials = false;
        registry.revision += 1;
        let mut new = snapshot(&registry)?;
        lifecycle(&mut new, &registry, "ready");
        for (chosen, other) in [(&new, &old), (&old, &new)] {
            let joined = Tables::join(chosen.clone(), Some(other), &())?;
            let closed: Registry = serde_json::from_value(parse(&joined[REGISTRIES][0])?)?;
            let account = &closed.accounts[0];
            assert!(account.revoking && !account.enabled && account.portable_credentials);
            assert_eq!(joined["account_metadata"][0][6], state);
            assert!(closed.revision > registry.revision);
            assert_eq!(Tables::join(joined.clone(), Some(other), &())?, joined);
        }
    }
    Ok(())
}

#[test]
fn registry_older_disabled_default_cannot_fall_back() -> Result<()> {
    let mut registry = named_registry();
    let id = registry.accounts[0].id.clone();
    registry.defaults.insert("codex".into(), id.clone());
    registry.accounts[0].enabled = false;
    let old = snapshot(&registry)?;
    registry.defaults.clear();
    registry.accounts.clear();
    registry.revision += 1;
    let new = snapshot(&registry)?;
    for (chosen, other) in [(&old, &new), (&new, &old)] {
        let joined = Tables::join(chosen.clone(), Some(other), &())?;
        let closed: Registry = serde_json::from_value(parse(&joined[REGISTRIES][0])?)?;
        assert_eq!(closed.resolve("codex", None), Err("account_unavailable"));
        assert_eq!(closed.defaults["codex"], id);
    }
    Ok(())
}

#[test]
fn registry_cleared_home_preserves_the_prior_choice_but_empty_home_closes() -> Result<()> {
    let present = snapshot(&named_registry())?;
    let mut empty = present.clone();
    empty.get_mut(REGISTRIES).unwrap().clear();
    let joined = Tables::join(present.clone(), Some(&empty), &())?;
    let closed: Registry = serde_json::from_value(parse(&joined[REGISTRIES][0])?)?;
    assert_eq!(closed.resolve("codex", None), Err("account_unavailable"));
    assert_eq!(Tables::join(joined.clone(), None, &())?, joined);
    assert_eq!(Tables::join(present.clone(), None, &())?, present);
    assert!(Tables::join(snapshot(&Registry::default())?, Some(&empty), &()).is_err());
    Ok(())
}
