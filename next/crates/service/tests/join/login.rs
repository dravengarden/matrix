use super::*;

async fn exited() -> Result<(Lab, Machine)> {
    exited_for("fixture", service::join::ProviderKind::Codex).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn pi_openai_first_prompt_uses_the_original_person() -> Result<()> {
    let (_, peer) = exited_for("matrix-pi-openai", service::join::ProviderKind::PiOpenAi).await?;
    assert_eq!(peer.commands().len(), 2);
    Ok(())
}

async fn exited_for(provider: &str, kind: service::join::ProviderKind) -> Result<(Lab, Machine)> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let cat = catalog_for(provider).await?;
    let digest = cat.pin(provider)?.digest().to_owned();
    let service = fixture_service(db.clone(), cat.clone(), "fixture".into())
        .with_provider_kinds([(digest, kind)])
        .with_login_generation(|| Some(1));
    let lab = Lab {
        root,
        db,
        cat,
        service,
        store: Store::default(),
    };
    let link = lab.line();
    link.enroll(enrollment()).unwrap();
    let mut first = session(SESSION, None);
    first.launch.provider = provider.into();
    lab.store.route(&first.launch);
    first.launch.provider_auth_generation = Some(1);
    link.bind(first.clone()).unwrap();
    let peer = lab.peer();
    let c = open(&link, &peer, "one", vec![]);
    call(&lab.service,json!({"tag":"create","provider":provider,"session":SESSION,"operation":"one","first":"first"})).await?;
    unknown(lab.service.reserve(SESSION)?.unwrap().send(&link).await?);
    first.worker = Some("w".into());
    link.bind(first.clone()).unwrap();
    let mut w = worker(0);
    w["launch"] = json!(first.launch);
    peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 3)
        .unwrap();
    peer.deliver(
        &link,
        c,
        &event(0, json!({"event":"ready","agent_session_id":"thread"})),
        4,
    )
    .unwrap();
    lab.service.recover(5).await?;
    let prompt = lab.service.reserve(SESSION)?.unwrap();
    let id = prompt.request().attempt.attempt_id.clone();
    if kind == service::join::ProviderKind::PiOpenAi {
        assert_eq!(prompt.by(), account_authority::By::Person);
        // A person on the session alone cannot authorize an unbound write.
        let bind = |attempt: Option<&str>| {
            lab.db.write_with(|tx| {
                assert_eq!(
                    tx.execute(
                        "UPDATE service_ops SET attempt=? WHERE session=? AND id='command:one'",
                        (attempt, SESSION),
                    )?,
                    1
                );
                Ok(())
            })
        };
        bind(None)?;
        assert!(lab.service.reserve(SESSION)?.is_none());
        bind(Some(&id))?;
    }
    unknown(prompt.send(&link).await?);
    for (n, raw) in [
        started(1, &id),
        ended(2, &id),
        event(3, json!({"event":"status","state":"exited"})),
    ]
    .iter()
    .enumerate()
    {
        peer.deliver(&link, c, raw, 6 + i64::try_from(n)?).unwrap();
    }
    lab.service.recover(10).await?;
    drop(link);
    Ok((lab.reopen(), peer))
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn login_change_keeps_history_and_refuses_continuation() -> Result<()> {
    let (lab, peer) = exited().await?;
    let svc = lab.service.with_login_generation(|| Some(2));
    let resume = json!({"tag":"resume","session":SESSION,"operation":"resume"});
    let next = json!({"tag":"prompt","session":SESSION,"operation":"two","text":"next"});
    for command in [resume, next] {
        let (status, response) = post(&svc, command).await?;
        assert_eq!(status, 409, "{response:?}");
        assert!(matches!(response,Response::Problem(p) if p.rule.contains("new session")));
    }
    let h = history(&svc).await?;
    assert_eq!(h["items"][0]["text"], "first");
    let reason = h["summary"]["issue"]["reason"].as_str().unwrap();
    assert!(reason.contains("readable") && reason.contains("new session"));
    assert!(svc.reserve(SESSION)?.is_none());
    assert_eq!(peer.commands().len(), 2);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn login_pin_survives_new_launch_and_reopen() -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    let (mut lab, peer) = exited().await?;
    let login = Arc::new(AtomicU64::new(1));
    let current = login.clone();
    lab.service = lab
        .service
        .with_login_generation(move || Some(current.load(Ordering::SeqCst)));
    call(
        &lab.service,
        json!({"tag":"resume","session":SESSION,"operation":"resume"}),
    )
    .await?;
    assert!(lab.service.reserve(SESSION)?.is_some());
    let link = lab.line();
    let mut fresh = next_epoch();
    fresh.launch.provider_generation_digest = "updated".into();
    fresh.launch.provider_version = "2".into();
    fresh.launch.provider_auth_generation = Some(2);
    assert!(link.bind(fresh.clone()).is_err());
    fresh.launch.provider_auth_generation = None;
    assert!(link.bind(fresh.clone()).is_err());
    fresh.launch.provider_auth_generation = Some(1);
    link.bind(fresh).unwrap();
    open(&link, &peer, "again", vec![]);
    let preview = lab.service.reserve(SESSION)?.unwrap();
    login.store(2, Ordering::SeqCst);
    assert!(lab.service.reserve(SESSION)?.is_none());
    let outcome = preview.send(&link).await?;
    assert!(
        matches!(&outcome,Outcome::NotWritten(n) if n.proof=="waiting-admission"),
        "{outcome:?}"
    );
    assert_eq!(peer.commands().len(), 2);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn shared_google_keeps_the_thread_home_until_sign_out() -> Result<()> {
    for shared in [true, false] {
        let (mut lab, _) = exited().await?;
        let digest = lab.cat.pin("fixture")?.digest().to_owned();
        lab.service = lab
            .service
            .with_provider_kinds([(digest, service::join::ProviderKind::Antigravity)]);
        lab.service = lab
            .service
            .with_vault(shared)?
            .with_first_login(|| Some(1))
            .with_login_generation(|| Some(2));
        let mut journal = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
        let old = journal.view(SESSION).unwrap().unwrap();
        let mut changed = old.binding.clone();
        changed.epoch += 1;
        changed.worker = None;
        changed.launch.agent_session_id = Some("thread".into());
        changed.launch.provider_auth_generation = Some(2);
        let mut bind = |s| journal.bind(&machine_link::View::new(s).unwrap(), Some(&old), None);
        if !shared {
            bind(changed).unwrap();
            continue;
        }
        assert!(
            bind(changed.clone()).is_err(),
            "thread opened in another home"
        );
        changed.launch.provider_auth_generation = Some(1);
        bind(changed).unwrap();
        let svc = lab.service.with_first_login(|| Some(2));
        let (status, answer) = post(
            &svc,
            json!({"tag":"resume","session":SESSION,"operation":"after-wipe"}),
        )
        .await?;
        assert_eq!(status, 409);
        assert!(matches!(answer,Response::Problem(p) if p.rule.contains("new session")));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn older_native_google_resumes_in_the_same_home() -> Result<()> {
    for shared in [false, true] {
        let (mut lab, _) = exited().await?;
        let digest = lab.cat.pin("fixture")?.digest().to_owned();
        lab.db.write_with(|tx| {
            tx.execute_batch(include_str!(
                "../../../service-core/src/host/login/schema.sql"
            ))?;
            for number in [1, 2] {
                tx.execute(
                    "INSERT INTO native_logins VALUES('fixture',?,?,'{}','owner',0,'completed',?)",
                    (format!("native-{number}"), number, "a".repeat(64)),
                )?;
            }
            Ok(())
        })?;
        lab.service = lab
            .service
            .with_provider_kinds([(digest, service::join::ProviderKind::Antigravity)])
            .with_vault(shared)?
            .with_first_login(|| Some(2))
            .with_login_generation(|| Some(2));
        let (status, answer) = post(
            &lab.service,
            json!({"tag":"resume","session":SESSION,"operation":"resume"}),
        )
        .await?;
        assert_eq!(status, 200, "shared={shared}: {answer:?}");
        let journal = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
        let old = journal.view(SESSION).unwrap().unwrap();
        assert_eq!(old.binding.launch.provider_auth_generation, Some(1));
        let mut changed = old.binding.clone();
        changed.epoch += 1;
        changed.worker = None;
        let link = lab.line();
        let peer = lab.peer();
        open(&link, &peer, "again", vec![]);
        peer.allow_google();
        if shared {
            changed.launch.provider_auth_generation = Some(3);
            assert!(link.bind(changed.clone()).is_err());
        }
        changed.launch.provider_auth_generation = Some(2);
        link.bind(changed).unwrap();
        let view = journal.view(SESSION).unwrap().unwrap();
        assert_eq!(view.binding.launch.provider_auth_generation, Some(2));
        assert_eq!(
            view.binding.launch.agent_session_id.as_deref(),
            Some("thread")
        );
        assert_eq!(
            view.binding.launch.provider_account_id,
            old.binding.launch.provider_account_id
        );
    }
    Ok(())
}

/// Codex has a home for each native sign-in. The shared one ends none of them.
#[tokio::test]
#[ignore = "staged Pack"]
async fn older_native_codex_resumes_in_its_own_home_until_sign_out() -> Result<()> {
    // Whether the account is shared, what first goes on, and if it resumes.
    for (shared, first, goes_on) in [(false, 2, false), (true, 2, true), (true, 5, false)] {
        let (mut lab, _) = exited().await?;
        lab.db.write_with(|tx| {
            tx.execute_batch(include_str!(
                "../../../service-core/src/host/login/schema.sql"
            ))?;
            for number in [1, 2] {
                tx.execute(
                    "INSERT INTO native_logins VALUES('fixture',?,?,'{}','owner',0,'completed',?)",
                    (format!("native-{number}"), number, "a".repeat(64)),
                )?;
            }
            Ok(())
        })?;
        lab.service = lab
            .service
            .with_vault(shared)?
            .with_first_login(move || Some(first))
            .with_login_generation(|| Some(6));
        let (status, answer) = post(
            &lab.service,
            json!({"tag":"resume","session":SESSION,"operation":"resume"}),
        )
        .await?;
        assert_eq!(status == 200, goes_on, "{shared} {first}: {answer:?}");
        if !goes_on {
            assert!(matches!(answer,Response::Problem(p) if p.rule.contains("new session")));
            continue;
        }
        let link = lab.line();
        let mut next = next_epoch();
        for (number, fits) in [(2, false), (6, false), (1, true)] {
            next.launch.provider_auth_generation = Some(number);
            assert_eq!(link.bind(next.clone()).is_ok(), fits, "{number}");
        }
    }
    Ok(())
}
