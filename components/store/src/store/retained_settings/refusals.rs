use super::*;

// Simulate an older Main or an independently edited Home. Only the synthetic
// fixture changes the mark, before handing the pair to the recovery code.
async fn change(p: &Pair, main: bool, record: &Value) -> Result<()> {
    if main {
        let mark = p.store.moved_mark::<Tables>().await?.unwrap();
        p.store.set_moved_mark::<Tables>(None).await?;
        p.store.put_setting(ACCOUNT, record).await?;
        p.store.set_moved_mark::<Tables>(Some(&mark)).await?;
    } else {
        let raw = record.to_string();
        p.ledger
            .core::<Tables, _>(WriteClass::Control, move |tx| {
                ensure!(
                    tx.execute(
                        "UPDATE core_retained_settings SET value=? WHERE key=?",
                        params![raw, ACCOUNT]
                    )? == 1,
                    "fixture unavailable"
                );
                Ok(())
            })
            .await?;
    }
    Ok(())
}

fn refused() -> [Value; 3] {
    let mut malformed = logout(2, "m", "signed_out");
    malformed["targets"][0]["generation"] = Value::Null;
    [
        logout(1, "m", "pending"),
        logout(2, "m", "unconfirmed"),
        malformed,
    ]
}

#[tokio::test]
async fn registry_logout_either_side_blocks_both_choices() -> Result<()> {
    for main in [false, true] {
        for record in refused() {
            let dir = tempfile::tempdir()?;
            let p = Pair::open(dir.path()).await;
            seed(&p.store).await?;
            let backup = dir.path().join("earlier.sqlite");
            if main {
                p.store.put_setting(ACCOUNT, &record).await?;
            }
            back_up(&p.store, &backup).await;
            if main {
                p.store
                    .put_setting(ACCOUNT, &logout(3, "m", "signed_out"))
                    .await?;
            }
            p.store.moved.write_retained();
            p.there().await?;
            if !main {
                change(&p, false, &record).await?;
            }
            drop(p);
            put_back(&backup, &dir.path().join("main.sqlite"));
            let p = Pair::open(dir.path()).await;
            assert!(p.locate().await.is_err());
            let shown = doubt(&p.store).await?.unwrap();
            check_redaction(&shown.to_string());
            for (side, name) in [(Keep::Main, "main"), (Keep::Home, "home")] {
                assert!(shown[name]["refused"].is_string());
                let error = settle(&p.store, side, shown["accept"].as_str().unwrap())
                    .await
                    .unwrap_err();
                assert!(matches!(
                    error.to_string().as_str(),
                    "logout unresolved" | "logout evidence unavailable"
                ));
                assert!(doubt(&p.store).await?.unwrap().eq(&shown));
            }
            assert!(!p.home.join("before-choices").exists());
        }
    }
    Ok(())
}

#[tokio::test]
async fn registry_logout_either_side_blocks_return_without_replacing_rows() -> Result<()> {
    for main in [false, true] {
        for record in refused() {
            let dir = tempfile::tempdir()?;
            let p = Pair::open(dir.path()).await;
            seed(&p.store).await?;
            p.store.moved.write_retained();
            p.there().await?;
            change(&p, main, &record).await?;
            let before = Tables::read_main(&p.store).await?;
            let there = snapshot(&p.store).await?;
            let error = return_main(&p.store).await.unwrap_err();
            assert!(matches!(
                error.to_string().as_str(),
                "logout unresolved" | "logout evidence unavailable"
            ));
            assert!(Tables::read_main(&p.store).await?.eq(&before));
            assert!(snapshot(&p.store).await?.eq(&there));
            assert_eq!(p.locate().await?, DomainPlace::Home);
            assert!(!p.home.join("before-choices").exists());
        }
    }
    Ok(())
}

#[tokio::test]
async fn registry_logout_unresolved_blocks_import() -> Result<()> {
    for record in refused() {
        let dir = tempfile::tempdir()?;
        let p = Pair::open(dir.path()).await;
        seed(&p.store).await?;
        p.store.put_setting(ACCOUNT, &record).await?;
        p.store.moved.write_retained();
        assert!(p.there().await.is_err());
        assert_eq!(p.locate().await?, DomainPlace::Main);
    }
    Ok(())
}

#[test]
fn registry_logout_rejects_ambiguous_evidence_and_incomplete_handback() {
    let row = |text| vec![(ACCOUNT.to_owned(), text, 1, 1)];
    let done = logout(2, "m", "signed_out");
    let main = row(done.to_string());
    let older = row(logout(1, "m", "signed_out").to_string());
    assert!(logout::check_return(&vec![], &main).is_err());
    assert!(logout::check_return(&older, &main).is_err());
    assert!(logout::check_return(&main, &older).is_ok());
    let duplicate = done.to_string().replace(
        r#""state":"signed_out""#,
        r#""state":"pending","state":"signed_out""#,
    );
    assert!(logout::check(&main, Some(&row(duplicate))).is_err());
    let mut changed = done.clone();
    changed["targets"][0]["dispatched"] = json!(true);
    assert!(joined(&done, &changed).is_err());
    assert!(joined(&changed, &done).is_err());
}
