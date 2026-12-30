use super::*;
use axum::{Router, body::Body};
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;
use tower::ServiceExt;

const ORIGIN: &str = "https://service.test";

fn grant(lab: &Lab) -> std::path::PathBuf {
    lab.root
        .path()
        .join("auth/persons")
        .join(format!("{:x}", Sha256::digest(b"fake")))
}
pub(super) async fn signed(lab: &Lab, body: Value) -> Result<Result<Response, Problem>> {
    browser_command(lab.root.path(), lab.s.clone(), body).await
}
/// The service behind its own sign-in, with one browser that is signed in.
pub(super) fn signed_in(root: &std::path::Path, s: &Joined) -> Result<Router> {
    let client = root.join("client");
    fs::write(
        &client,
        include_bytes!("../../../signin/testdata/client.json"),
    )?;
    fs::set_permissions(&client, fs::Permissions::from_mode(0o600))?;
    let issuer = "https://issuer.test/oauth2/v4";
    let auth = signin::SignIn::open(serde_json::from_value(json!({
        "issuer":issuer,"owner":"reader","client_id":"AQEBAQEBAQEBAQEBAQEBAQ","account_epoch":5,
        "key_generation":3,"capability_generation":2,"client_secret_file":client,
        "public_origin":ORIGIN,"session_seconds":600,"state_dir":root.join("auth")
    }))?)?;
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs()
        + 600;
    fs::write(
        root.join("auth/persons")
            .join(format!("{:x}", Sha256::digest(b"fake"))),
        json!({"issuer":issuer,"subject":"reader","expires":expires}).to_string(),
    )?;
    let left = s.clone();
    Ok(service::host::protect(
        auth,
        Router::new().nest("/accounts/fixture", router(s.clone())),
        move || left.person_left(),
    ))
}
pub(crate) async fn browser_command(
    root: &std::path::Path,
    s: Joined,
    body: Value,
) -> Result<Result<Response, Problem>> {
    let app = signed_in(root, &s)?;
    let req = axum::http::Request::post("/accounts/fixture/v1/commands")
        .header("content-type", "application/json")
        .header("origin", ORIGIN)
        .header("cookie", "__Host-session=fake")
        .body(Body::from(body.to_string()))?;
    let response = app.oneshot(req).await?;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), service::MAX_RESPONSE).await?;
    Ok(
        match serde_json::from_slice(&bytes).unwrap_or_else(|_| panic!("unexpected {status}")) {
            Response::Problem(p) => Err(p),
            other => Ok(other),
        },
    )
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn scoped_create_needs_its_browser() -> Result<()> {
    let l = Lab::new().await?;
    l.person(create()).await.unwrap();
    fs::remove_file(grant(&l))?;
    l.work(300).await;
    assert!(l.sent().is_empty(), "{:?}", l.sent());
    assert_eq!(l.issue().await?["state"], "held");
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn dead_resume_cannot_leave_a_wish() -> Result<()> {
    let l = Lab::new().await?;
    let id = l.running().await?;
    l.finish(2, &id).await;
    l.peer
        .deliver(
            &l.link,
            l.line,
            &event(
                3,
                json!({"event":"status","state":"crashed","detail":"crash"}),
            ),
            7,
        )
        .unwrap();
    l.work(200).await;
    let answer = l
        .person(json!({"tag":"resume","session":SESSION,"operation":"later"}))
        .await;
    let wishes: i64 = l.db.read_with(|tx| {
        Ok(tx.query_row("SELECT count(*) FROM service_again", [], |r| r.get(0))?)
    })?;
    assert_eq!(wishes, 0, "dead Resume must wait for proven exit");
    assert!(answer.is_err());
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn exit_before_claim_never_builds_a_lease_queue() -> Result<()> {
    let l = Lab::new().await?;
    let id = l.running().await?;
    l.finish(2, &id).await;
    l.person(prompt("two")).await.unwrap();
    l.s.person_left();
    l.peer
        .deliver(
            &l.link,
            l.line,
            &event(3, json!({"event":"status","state":"exited"})),
            7,
        )
        .unwrap();
    l.work(800).await;
    let h = history(&l.s).await?;
    assert_eq!(h["summary"]["queued"], 0, "{h}");
    assert!(h.to_string().contains("two"));
    assert_eq!(l.sent().len(), 2);
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn stored_person_never_authorizes_dispatch() -> Result<()> {
    let l = Lab::new().await?;
    l.person(create()).await.unwrap();
    l.s.person_left();
    let request = retry("stored", "unsent:command:one");
    let _ =
        l.s.execute(
            Caller::Person {
                subject: "reader".into(),
            },
            serde_json::from_value(request)?,
        )
        .await;
    l.work(300).await;
    assert!(l.sent().is_empty(), "{:?}", l.sent());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn revocation_after_claim_stops_first_byte() -> Result<()> {
    use machine_link::{Gate, Ledger};
    let l = Lab::new().await?;
    l.person(create()).await.unwrap();
    l.link.bind(session(SESSION, None)).unwrap();
    let mut adapter = account::adapter(l.db.clone(), l.s.clone(), Store::default());
    let view = adapter.view(SESSION).unwrap().unwrap();
    let candidate = l.s.reserve(SESSION)?.unwrap();
    let guard = adapter.claim(candidate.request(), &view).unwrap();
    assert!(guard.valid());
    fs::remove_file(grant(&l))?;
    assert!(!guard.valid());
    assert!(l.s.unproven_work()?);
    assert!(l.sent().is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn stored_resume_and_expired_lease_are_not_a_click() -> Result<()> {
    let l = Lab::new().await?;
    let id = l.running().await?;
    l.finish(2, &id).await;
    l.peer
        .deliver(
            &l.link,
            l.line,
            &event(3, json!({"event":"status","state":"exited"})),
            7,
        )
        .unwrap();
    l.work(200).await;
    l.db.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_again VALUES(?,1,'old',?)",
            (SESSION, serde_json::to_vec(&json!({"Person":"reader"}))?),
        )?;
        tx.execute(
            "INSERT INTO queue_leases VALUES(?,'one','t','o','reader',0)",
            [SESSION],
        )?;
        tx.execute("INSERT INTO queue_edit_wakes VALUES(?,'reader')", [SESSION])?;
        Ok(())
    })?;
    l.s.person_left();
    l.work(600).await;
    let outstanding: i64 = l.db.read_with(|tx| {
        Ok(tx.query_row(
            "SELECT (SELECT count(*) FROM service_again)+(SELECT count(*) FROM queue_leases)",
            [],
            |r| r.get(0),
        )?)
    })?;
    assert_eq!(outstanding, 0);
    assert_eq!(l.sent().len(), 2);
    let resume = json!({"tag":"resume","session":SESSION,"operation":"background"});
    assert!(
        l.s.execute(
            Caller::Person {
                subject: "reader".into()
            },
            serde_json::from_value(resume)?
        )
        .await
        .is_err()
    );
    l.work(300).await;
    assert_eq!(l.sent().len(), 2);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn end_needs_a_clean_turn_and_exit_proof() -> Result<()> {
    let l = Lab::new().await?;
    let id = l.running().await?;
    let target = history(&l.s).await?["summary"]["worker"]["attempt_id"].clone();
    assert!(target.is_string());
    let end =
        |op: &str| json!({"tag":"end_worker","session":SESSION,"operation":op,"attempt_id":target});
    l.person(end("during")).await.unwrap();
    l.work(200).await;
    assert_eq!(l.sent()[2..], ["cancel_turn"]);
    assert!(l.s.unproven_work()?);
    l.finish(2, &id).await;
    l.work(300).await;
    assert_eq!(l.sent()[2..], ["cancel_turn", "hibernate_session"]);
    assert!(l.s.unproven_work()?);
    let mut second = create();
    second["session"] = json!("n-b");
    assert!(l.person(second).await.is_err());
    l.work(300).await;
    assert_eq!(l.sent().len(), 4);
    Ok(())
}

pub(super) fn workspace_close(l: &Lab) -> Result<()> {
    let _service = l.s.clone().with_execution(split_target())?;
    use service::execution::{Reason, State};
    for (state, blocked) in [
        (State::Closing, true),
        (State::Held(Reason::UnconfirmedClose), true),
        (State::Closed, false),
    ] {
        l.db.write_with(|tx|{
        tx.execute("INSERT OR REPLACE INTO execution_sessions(session,service,intent,state) VALUES(?,'fixture',X'00',?)",(SESSION,serde_json::to_vec(&state)?))?;
        Ok(())
     })?;
        assert_eq!(l.s.unproven_work()?, blocked);
    }
    Ok(())
}
