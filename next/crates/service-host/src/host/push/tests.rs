use super::*;
use anyhow::Result;
use axum::{body::Body, http::Request};
use ledger::Journal;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::PermissionsExt};
use tower::ServiceExt;

struct Fixture {
    auth: signin::SignIn,
    db: Journal,
    push: Push,
    persons: std::path::PathBuf,
    grant: std::path::PathBuf,
}
/// One person of the owner, signed in with the cookie `synthetic`.
fn fixture(dir: &std::path::Path) -> Result<Fixture> {
    let key = dir.join("private");
    let client = dir.join("client");
    fs::write(
        &client,
        include_bytes!("../../../../signin/testdata/client.json"),
    )?;
    fs::write(&key, [9; 32])?;
    for f in [&key, &client] {
        fs::set_permissions(f, fs::Permissions::from_mode(0o600))?;
    }
    let issuer = "https://issuer.test/oauth2/v4";
    let auth = signin::SignIn::open(serde_json::from_value(json!({
        "issuer":issuer,"client_id":"AQEBAQEBAQEBAQEBAQEBAQ","owner":"person",
        "account_epoch":5,"key_generation":3,"capability_generation":2,
        "public_origin":"https://service.test","client_secret_file":client,"session_seconds":600,"state_dir":dir.join("auth")
    }))?)?;
    let persons = dir.join("auth/persons");
    let grant = persons.join(format!("{:x}", Sha256::digest(b"synthetic")));
    fs::write(
        &grant,
        json!({"issuer":issuer,"subject":"person","expires":super::super::now()/1000+300})
            .to_string(),
    )?;
    let db = Journal::create(&dir.join("ledger"), &dir.join("witness"))?;
    let push = Push::open(
        db.clone(),
        &serde_json::from_value(
            json!({"private_key_file":key,"subject":"mailto:test@example.invalid","origins":["https://push.invalid"]}),
        )?,
        "person",
    )?;
    Ok(Fixture {
        auth,
        db,
        push,
        persons,
        grant,
    })
}
fn subscription(push: &Push, op: &str) -> serde_json::Value {
    json!({"tag":"subscribe","operation":op,"endpoint":"https://push.invalid/device","keys":{"p256dh":push.key().public_key,"auth":"AAAAAAAAAAAAAAAAAAAAAA"}})
}

// Hold the only blocking thread so the request can be dropped exactly
// between admission and the write, without sleeps or a proof bypass.
#[test]
fn rv_end_everywhere() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let Fixture {
        auth,
        db,
        push,
        persons,
        grant,
    } = fixture(dir)?;
    let subscribe = |op: &str| subscription(&push, op);
    let devices = || {
        db.read_with(|tx| {
            Ok(tx.query_row("SELECT count(*) FROM push_devices", [], |r| {
                r.get::<_, u64>(0)
            })?)
        })
    };
    let request = Request::post("/v1/push")
        .header("host", "service.test")
        .header("origin", "https://service.test")
        .header("cookie", "__Host-session=synthetic")
        .body(Body::from(subscribe("delayed").to_string()))?;
    // A revoker cannot enter during the write, even after identification.
    with_registration(&auth, request.headers(), || {
        assert!(matches!(
            fs::File::open(&persons).unwrap().try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        push.edit(serde_json::from_value(subscribe("initial")).unwrap())
            .unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(devices()?, 1);
    let retry = |token: &str| {
        Request::post("/v1/push")
            .header("host", "service.test")
            .header("origin", "https://service.test")
            .header("cookie", format!("ordinary=x; __Host-session={token}"))
            .body(Body::from(subscribe("other-operation").to_string()))
            .unwrap()
    };
    let duplicate = retry("synthetic");
    let other = retry("another");
    fs::copy(
        &grant,
        persons.join(format!("{:x}", Sha256::digest(b"another"))),
    )?;
    let app = routes(push, false, auth).layer(Extension(Caller::Person {
        subject: "person".into(),
    }));
    tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()?
        .block_on(async {
            let (release, hold) = std::sync::mpsc::channel::<()>();
            let busy = tokio::task::spawn_blocking(move || hold.recv());
            {
                let mut request = Box::pin(app.clone().oneshot(request));
                assert!(futures_util::poll!(&mut request).is_pending());
            }
            // A disconnected request still owns its browser slot. Another
            // browser of the same person can proceed without waiting for it.
            let mut duplicate = Box::pin(app.clone().oneshot(duplicate));
            let std::task::Poll::Ready(reply) = futures_util::poll!(&mut duplicate) else {
                panic!("second write queued for the same browser");
            };
            assert_eq!(reply?.status(), StatusCode::TOO_MANY_REQUESTS);
            let mut separate = Box::pin(app.oneshot(other));
            assert!(futures_util::poll!(&mut separate).is_pending());
            {
                let exclusive = fs::File::open(&persons)?;
                exclusive.try_lock()?;
                fs::remove_file(grant)?;
                fs::remove_file(persons.join(format!("{:x}", Sha256::digest(b"another"))))?;
                assert!(service_core::access::clear_push(&db));
                assert_eq!(devices()?, 0);
            }
            release.send(())?;
            busy.await??;
            assert_eq!(separate.await?.status(), StatusCode::FORBIDDEN);
            tokio::task::spawn_blocking(|| ()).await?;
            assert_eq!(devices()?, 0);
            Ok(())
        })
}

#[tokio::test]
async fn a_sign_out_forgets_the_device_it_names() -> Result<()> {
    let root = tempfile::tempdir()?;
    let Fixture {
        auth,
        db,
        push,
        grant,
        ..
    } = fixture(root.path())?;
    push.edit(serde_json::from_value(subscription(&push, "on"))?)?;
    let devices = || {
        db.read_with(|tx| {
            Ok(tx.query_row("SELECT count(*) FROM push_devices", [], |r| {
                r.get::<_, u64>(0)
            })?)
        })
    };
    let app = forget_on_sign_out(push.clone(), auth.clone(), auth.routes());
    let leave = |token: &str, origin: &str, body: String| {
        Request::post(signin::SIGN_OUT)
            .header("host", "service.test")
            .header("origin", origin)
            .header("cookie", format!("__Host-session={token}"))
            .body(Body::from(body))
            .unwrap()
    };
    let here = "https://service.test";
    let named = json!({"tag":"remove","operation":"out","endpoint":"https://push.invalid/device"})
        .to_string();
    // Neither a stranger, another page nor another change removes it.
    let other = subscription(&push, "again").to_string();
    for (token, origin, body) in [
        ("stranger", here, named.clone()),
        ("synthetic", "https://other.test", named.clone()),
    ] {
        let _ = app.clone().oneshot(leave(token, origin, body)).await?;
        assert_eq!(devices()?, 1);
        assert!(grant.exists());
    }
    let sign_in = fs::read(&grant)?;
    for body in [String::new(), "{".into(), other] {
        let reply = app.clone().oneshot(leave("synthetic", here, body)).await?;
        assert_eq!(reply.status(), StatusCode::NO_CONTENT);
        assert_eq!(devices()?, 1);
        assert!(!grant.exists());
        fs::write(&grant, &sign_in)?;
    }
    let reply = app.oneshot(leave("synthetic", here, named)).await?;
    assert_eq!(reply.status(), StatusCode::NO_CONTENT);
    assert_eq!(devices()?, 0);
    assert!(!grant.exists());
    Ok(())
}

#[test]
fn push_scope_survives_protocol_changes_only_for_the_same_installation_owner_and_service()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let Fixture { db, .. } = fixture(dir)?;
    let cfg = serde_json::from_value(json!({
        "private_key_file":dir.join("private"),"subject":"mailto:test@example.invalid",
        "origins":["https://push.invalid"]
    }))?;
    let mut settings = json!({
        "issuer":"https://cardea.stormbird.xyz/oauth2/v4","client_id":"client","owner":"person",
        "account_epoch":5,"key_generation":3,"capability_generation":2,
        "public_origin":"https://service.test","client_secret_file":dir.join("client"),
        "session_seconds":600,"state_dir":dir.join("auth"),
        "v1_profile":{"issuer":"https://cardea.stormbird.xyz/oidc/v1","principal_id":"client",
            "kid":"key","subject":"person","callback_uri":"https://service.test/auth/callback"},
        "v1_seed_file":dir.join("seed")
    });
    let v4: signin::Config = serde_json::from_value(settings.clone())?;
    settings["protocol"] = json!("v1");
    let v1: signin::Config = serde_json::from_value(settings)?;
    let original = r#"["https://cardea.stormbird.xyz/oauth2/v4","person","service"]"#;
    assert_eq!(scope(&v4, "service")?, original);
    let open =
        |auth: &signin::Config, service: &str| Push::open(db.clone(), &cfg, &scope(auth, service)?);
    let subscribe = |push: Push, op| -> Result<()> {
        push.edit(serde_json::from_value(subscription(&push, op))?)?;
        Ok(())
    };
    let endpoint = "https://push.invalid/device";
    subscribe(Push::open(db.clone(), &cfg, original)?, "original")?;
    open(&v1, "service")?.choices(endpoint)?;
    open(&v4, "service")?.choices(endpoint)?;
    let mut other = v4.clone();
    other.owner = "other".into();
    assert!(open(&other, "service")?.choices(endpoint).is_err());
    subscribe(open(&v4, "service")?, "second")?;
    other = v4.clone();
    other.issuer = "https://other.test/oauth2/v4".into();
    assert!(open(&other, "service")?.choices(endpoint).is_err());
    subscribe(open(&v4, "service")?, "third")?;
    assert!(open(&v4, "other")?.choices(endpoint).is_err());
    Ok(())
}

#[tokio::test]
async fn only_the_person_looking_at_their_own_session_can_defer_push() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let Fixture { db, push, .. } = fixture(dir.path())?;
    crate::join::Joined::install_events(&db)?;
    db.write_with(|tx| {
        let reg = json!({"owner":{"Person":"reader"},"provider":"fixture","digest":"digest","creation":"one"});
        tx.execute("INSERT INTO service_sessions VALUES('n-a',?)",[serde_json::to_vec(&reg)?])?;
        Ok(())
    })?;
    let service = crate::join::Joined::new(db, std::sync::Arc::default(), "fixture".into());
    let app = presence(push, service, "reader".into());
    let person = Caller::Person {
        subject: "reader".into(),
    };
    for (who, session, status) in [
        (person.clone(), "n-a", 204),
        (person, "n-absent", 400),
        (
            Caller::Person {
                subject: "other".into(),
            },
            "n-a",
            403,
        ),
        (
            Caller::AgentSession {
                session: "n-a".into(),
            },
            "n-a",
            403,
        ),
    ] {
        let r = Request::post("/v1/push/presence")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"device_id":"phone","session_id":session}).to_string(),
            ))?;
        assert_eq!(
            app.clone().layer(Extension(who)).oneshot(r).await?.status(),
            status
        );
    }
    Ok(())
}
