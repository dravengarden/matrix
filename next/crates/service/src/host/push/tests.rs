use super::*;
use anyhow::Result;
use axum::{body::Body, http::Request};
use ledger::Journal;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::PermissionsExt};
use tower::ServiceExt;

// Hold the only blocking thread so the request can be dropped exactly
// between admission and the write, without sleeps or a proof bypass.
#[test]
fn rv_end_everywhere() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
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
    let subscribe = |op: &str| json!({"tag":"subscribe","operation":op,"endpoint":"https://push.invalid/device","keys":{"p256dh":push.key().public_key,"auth":"AAAAAAAAAAAAAAAAAAAAAA"}});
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
                assert!(super::super::clear_push(&db));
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
