// Exercise the host guard and the detached HTTP command task. Stand in for
// the Pack for the sign-out probes. Handoff uses the staged Pack and MachineJournal.
use super::*;
use crate::{host, http};
use axum::{Router, body::Body, http::Request as HttpRequest};
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
use tower::ServiceExt;

const ORIGIN: &str = "https://service.test";
const ISSUER: &str = "https://issuer.test/oauth2/v4";

struct IntakeProbe(Joined);
impl http::Backend for IntakeProbe {
    async fn execute(&self, caller: Caller, request: Request) -> Result<Response, Problem> {
        assert!(matches!(caller, Caller::Person { .. }));
        let browser = http::action(&request).unwrap();
        let Request::Prompt(p) = request else {
            panic!("expected prompt")
        };
        self.0
            .mark_person_send(&p.session, command(&p.operation), browser);
        Ok(Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
            stopping: None,
            session: p.session,
            operation: p.operation,
            start: None,
        }))
    }
}

struct Pending {
    _dir: tempfile::TempDir,
    grant: PathBuf,
    db: Journal,
    service: Joined,
    app: Router,
}

impl Pending {
    async fn new() -> Result<Self> {
        let fixture = Self::build(None).await?;
        fixture.probe().await
    }
    async fn build(real: Option<Arc<Catalog>>) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let client = root.join("client");
        fs::write(
            &client,
            include_bytes!("../../../../signin/testdata/client.json"),
        )?;
        fs::set_permissions(&client, fs::Permissions::from_mode(0o600))?;
        let auth = signin::SignIn::open(serde_json::from_value(json!({
            "issuer": ISSUER, "client_id":"AQEBAQEBAQEBAQEBAQEBAQ","owner":"person",
            "account_epoch":5,"key_generation":3,"capability_generation":2,
            "public_origin":ORIGIN,"client_secret_file":client,"session_seconds":600,"state_dir":root.join("auth")
        }))?)?;
        let grant = root
            .join("auth/persons")
            .join(format!("{:x}", Sha256::digest(b"synthetic")));
        let db = Journal::create(&root.join("db"), &root.join("stamp"))?;
        Joined::install_events(&db)?;
        let (service, routes) = if let Some(cat) = real {
            let digest = cat.pin("fixture").unwrap().digest().to_owned();
            let s = Joined::new(db.clone(), cat, "fixture".into())
                .with_provider_kinds([(digest, ProviderKind::Claude)])
                .with_admission(|_| StartGate::Open)
                .with_clock(|| 0)
                .with_projects(
                    &[project::Project {
                        name: "demo".into(),
                        machine: "node".into(),
                        source_path: "/demo".into(),
                    }],
                    "node",
                )
                .with_offers(manage::Offers {
                    fork: true,
                    fork_target: true,
                    session_replace: true,
                    create_context: true,
                    // Every other setting that lets the service act later.
                    queue_lease: true,
                    queue_control: true,
                    drafts: true,
                    schedule_draft: true,
                    session_reload: true,
                    hibernate: true,
                    ..Default::default()
                });
            let routes = http::router(s.clone()).merge(s.handoff_routes(true));
            (s, routes)
        } else {
            let s = Joined::new(db.clone(), Arc::default(), "fixture".into());
            (s.clone(), http::router(IntakeProbe(s)))
        };
        let person = service.clone();
        let app = host::protect(auth, routes, move || person.person_left());
        let fixture = Self {
            _dir: dir,
            grant,
            db,
            service,
            app,
        };
        fixture.write_grant(300)?;
        Ok(fixture)
    }
    async fn probe(self) -> Result<Self> {
        let fixture = self;
        let req = Self::post(crate::PATH)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"tag":"prompt","session":"n-a","operation":"one","text":"wait"}).to_string(),
            ))?;
        assert!(
            fixture
                .app
                .clone()
                .oneshot(req)
                .await?
                .status()
                .is_success()
        );
        assert!(fixture.fresh());
        Ok(fixture)
    }

    fn write_grant(&self, seconds: u64) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        fs::write(
            &self.grant,
            json!({"issuer":ISSUER,"subject":"person","expires":now+seconds}).to_string(),
        )?;
        Ok(())
    }

    fn post(path: &str) -> axum::http::request::Builder {
        HttpRequest::post(path)
            .header("cookie", "__Host-session=synthetic")
            .header("origin", ORIGIN)
    }

    fn fresh(&self) -> bool {
        self.service.fresh("n-a", "command:one")
    }
    fn gone(&self) -> bool {
        self.service.runtime.lock().unwrap().person.is_empty()
    }
}

#[tokio::test]
async fn browser_sign_out_clears_pending_send() -> Result<()> {
    let p = Pending::new().await?;
    let response = p
        .app
        .clone()
        .oneshot(Pending::post(signin::SIGN_OUT).body(Body::empty())?)
        .await?;
    assert_eq!(response.status(), 204);
    assert!(p.gone());
    Ok(())
}

#[tokio::test]
async fn browser_sign_out_all_clears_before_current_grant_is_removed() -> Result<()> {
    let p = Pending::new().await?;
    // SignIn calls this after revoking other browsers and before removing
    // the current grant. Its own tests exercise the recent approval check.
    assert!(host::end_browsers(&p.service, &p.db));
    assert!(p.grant.exists());
    assert!(p.gone());
    Ok(())
}

#[tokio::test]
async fn browser_revocation_blocks_between_polls() -> Result<()> {
    let p = Pending::new().await?;
    fs::remove_file(&p.grant)?;
    assert!(!p.fresh());
    assert!(p.gone());
    p.write_grant(300)?;
    assert!(!p.fresh());
    Ok(())
}

#[tokio::test]
async fn browser_expiry_without_an_open_stream_ends_the_send() -> Result<()> {
    let p = Pending::new().await?;
    p.write_grant(0)?;
    tokio::time::timeout(Duration::from_secs(4), async {
        while !p.gone() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert!(!p.fresh());
    Ok(())
}

#[tokio::test]
async fn claude_safety_tests_no_background_authority_or_substitution() -> Result<()> {
    let p = Pending::new().await?;
    let mut service = p.service;
    let reg = Registration {
        delegation: None,
        scope: None,
        owner: Principal::Person("person".into()),
        provider: "claude-code".into(),
        digest: "fake".into(),
        creation: "one".into(),
        idle_restart: true,
    };
    Arc::make_mut(&mut service.provider_kinds).insert(reg.digest.clone(), ProviderKind::Claude);
    assert!(service.only_person(&reg));
    assert!(!idle::permits_idle(&reg.provider));
    assert!(!service.host_idle(&reg));
    assert_eq!(service.held_epoch("n-a", &reg)?, None);
    assert!(timers::permitted(&service, &reg).is_err());
    let request: Request = serde_json::from_value(
        json!({"tag":"prompt","session":"n-a","operation":"one","text":"wait"}),
    )?;
    let resume: Request =
        serde_json::from_value(json!({"tag":"resume","session":"n-a","operation":"two"}))?;
    let altered: Request = serde_json::from_value(
        json!({"tag":"prompt","session":"n-a","operation":"one","text":"other"}),
    )?;
    let browser = crate::http::Browser(Arc::new(|| true));
    service.person_left();
    for r in [&resume, &request] {
        assert!(service.person_sent("n-a", &reg, r, "command:one").is_err());
    }
    http::BROWSER
        .scope(Some((browser, resume.clone())), async {
            assert!(
                service
                    .person_sent("n-a", &reg, &request, "command:one")
                    .is_err()
            );
            service
                .person_sent("n-a", &reg, &resume, "command:two")
                .unwrap();
            assert!(!service.fresh("n-a", "command:one"));
            assert!(service.fresh("n-a", "command:two"));
        })
        .await;
    http::BROWSER
        .scope(
            Some((crate::http::Browser(Arc::new(|| true)), request)),
            async {
                assert!(
                    service
                        .person_sent("n-a", &reg, &altered, "command:one")
                        .is_err()
                );
            },
        )
        .await;
    let policy: Value = serde_json::from_str(include_str!(
        "../../../../../host/accounts/claude-code.json"
    ))?;
    for key in [
        "/alone/session/full",
        "/alone/account/full",
        "/alone/unasked_in_row",
        "/alone/restarts",
        "/aside/per_hour",
    ] {
        assert_eq!(policy.pointer(key), Some(&json!(0)), "{key}");
    }
    Ok(())
}

#[cfg(feature = "claude-open")]
#[path = "../../../../service/tests/join/catalog.rs"]
mod staged;
#[cfg(feature = "claude-open")]
mod fake_account {
    use crate as service;
    include!("../../../../service/tests/join/account.rs");
}

#[cfg(feature = "claude-open")]
#[tokio::test]
#[ignore = "staged Pack"]
async fn claude_safety_tests_handoff_carries_its_grant() -> Result<()> {
    for handoff in [true, false] {
        let p = Pending::build(Some(staged::catalog_for("fixture").await?)).await?;
        let post = |path: &str, body: Value| {
            let req = Pending::post(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            let app = p.app.clone();
            async move {
                let reply = app.oneshot(req).await.unwrap();
                let status = reply.status();
                let body = axum::body::to_bytes(reply.into_body(), crate::MAX_RESPONSE)
                    .await
                    .unwrap();
                assert!(status.is_success(), "{status} {body:?}");
                serde_json::from_slice::<Value>(&body).unwrap()
            }
        };
        post(crate::PATH,json!({"tag":"create","operation":"create","session":"n-a","provider":"fixture","project":"demo"})).await;
        // An earlier Create must not authorize either destination.
        p.service.person_left();
        // Model the source worker already ended before the signed-in copy.
        p.db.write_with(|tx| {
            tx.execute("UPDATE service_runs SET exited=1 WHERE session='n-a'", [])?;
            Ok(())
        })?;
        let target =
            json!({"provider":"fixture","account":"fixture","linked":true,"project":"demo"});
        let dest = if handoff {
            post("/v1/handoff",json!({"action":"stage","session":"n-a","revision":0,"sources":["n-a"],"target":target,"machine":"node"})).await;
            let answer=post("/v1/handoff",json!({"action":"send","session":"n-a","revision":1,"operation":"take","text":"carry"})).await;
            answer["destination"].as_str().unwrap().to_owned()
        } else {
            post(crate::PATH,json!({"tag":"fork","source":"n-a","session":"n-copy","operation":"take","target":target})).await;
            "n-copy".to_owned()
        };
        project::finish(
            &p.db,
            &dest,
            "node",
            "/demo",
            &dest,
            None,
            Ok(("/work".into(), true)),
        )?;
        let candidate = p.service.reserve(&dest)?.expect("Claude start");
        assert!(candidate.request.action == Action::Start);
        use machine_link::{Gate, Ledger, Session, View};
        let mut adapter = fake_account::adapter(
            p.db.clone(),
            p.service.clone(),
            machine_fake::Store::default(),
        );
        assert!(fake_account::state(&p.db)?.holds.is_empty());
        let view = View::new(Session {
            account: "fixture".into(),
            epoch: 1,
            worker: None,
            launch: machine_wire::StartSession {
                session_id: dest.clone(),
                provider: "fixture".into(),
                provider_version: "1".into(),
                provider_generation_digest: "digest".into(),
                generation: "build".into(),
                cwd: "/work".into(),
                ..Default::default()
            },
        })
        .unwrap();
        adapter.bind(&view, None, None).unwrap();
        let guard = adapter.claim(candidate.request(), &view).unwrap();
        assert!(guard.valid());
        fs::remove_file(&p.grant)?;
        assert!(!guard.valid());
    }
    Ok(())
}

#[tokio::test]
async fn claude_safety_tests_preferences_and_background_pass_leave_a_notice_owed() -> Result<()> {
    let p = Pending::new().await?;
    let s = &p.service;
    s.person_left();
    Joined::install_events(&p.db)?;
    p.db.write_with(|tx|{
        for (id,provider) in [("n-a","claude-code"),("n-b","codex")] {
            let reg=json!({"owner":{"Person":"person"},"provider":provider,"digest":"fake","creation":"one"});
            tx.execute("INSERT INTO service_sessions VALUES(?,?)",(id,serde_json::to_vec(&reg)?))?;
        }
        tx.execute("INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms,state,ended_ms,notice_text,notice)
          VALUES('c','n-a','op','d','task','fixture','n-b','q','t',1,'finished',2,'done','owed')",[])?;
        for phase in ["running","writing","uncertain"] {
            let err=s.check_rest(tx,"n-a",&json!({"phase":phase})).unwrap_err();
            assert!(err.to_string().starts_with("not accepted:"),"{err}");
        }
        Ok(())
    })?;
    let app = s
        .delivery_policy_routes(true)
        .layer(axum::Extension(Caller::Person {
            subject: "person".into(),
        }));
    let req = HttpRequest::post("/v1/delivery-policy")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"session":"n-a","policy":{"mode":"next_turn","revision":0}}).to_string(),
        ))?;
    assert!(app.oneshot(req).await?.status().is_success());
    s.call_notices(3).await?;
    s.fire_due(0).await?;
    s.wake_queues().await?;
    s.reload_ready().await?;
    assert!(p.gone());
    assert!(p.db.unclaimed(0, 10)?.is_empty());
    assert!(p.db.read_with(|tx| {
        Ok(tx
            .prepare("SELECT 1 FROM agent_calls WHERE notice='owed'")?
            .exists([])?)
    })?);
    Ok(())
}

/// A side question is a message of its own. Both routes ask `side_lane` before
/// they look at a worker. Allowing it for Claude needs a decision and a review.
#[tokio::test]
async fn claude_safety_tests_side_questions_stay_closed() -> Result<()> {
    let p = Pending::new().await?;
    let mut s = p.service;
    let kinds = Arc::make_mut(&mut s.provider_kinds);
    kinds.insert("claude".into(), ProviderKind::Claude);
    kinds.insert("codex".into(), ProviderKind::Codex);
    p.db.write_with(|tx| {
        for (id, provider, digest) in [
            ("n-claude", "claude-code", "claude"),
            // Neither a changed name nor a changed kind opens it.
            ("n-renamed", "codex", "claude"),
            ("n-mistaken", "claude-code", "codex"),
            ("n-unknown", "claude-code", "other"),
            ("n-codex", "codex", "codex"),
        ] {
            let reg = json!({"owner":{"Person":"person"},"provider":provider,
                "digest":digest,"creation":"one"});
            tx.execute(
                "INSERT INTO service_sessions VALUES(?,?)",
                (id, serde_json::to_vec(&reg)?),
            )?;
        }
        Ok(())
    })?;
    for closed in ["n-claude", "n-renamed", "n-mistaken", "n-unknown"] {
        assert!(s.side_lane(closed).is_err(), "{closed}");
    }
    assert!(s.side_lane("n-codex").is_ok());
    Ok(())
}

/// The copied session is a new start. It needs the press that made it, and a
/// repeat of that press is only its receipt.
#[cfg(feature = "claude-open")]
#[tokio::test]
#[ignore = "staged Pack"]
async fn claude_safety_tests_handoff_ends_with_the_sign_out() -> Result<()> {
    let p = Pending::build(Some(staged::catalog_for("fixture").await?)).await?;
    let post = |path: &str, body: Value| {
        let req = Pending::post(path)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let app = p.app.clone();
        async move {
            let reply = app.oneshot(req).await.unwrap();
            let status = reply.status();
            let body = axum::body::to_bytes(reply.into_body(), crate::MAX_RESPONSE)
                .await
                .unwrap();
            assert!(status.is_success(), "{status} {body:?}");
            serde_json::from_slice::<Value>(&body).unwrap()
        }
    };
    post(crate::PATH, json!({"tag":"create","operation":"create","session":"n-a","provider":"fixture","project":"demo"})).await;
    p.db.write_with(|tx| {
        tx.execute("UPDATE service_runs SET exited=1", [])?;
        Ok(())
    })?;
    p.service.person_left();
    let target = json!({"provider":"fixture","account":"fixture","linked":true,"project":"demo"});
    post("/v1/handoff", json!({"action":"stage","session":"n-a","revision":0,"sources":["n-a"],"target":target,"machine":"node"})).await;
    let send =
        json!({"action":"send","session":"n-a","revision":1,"operation":"take","text":"carry"});
    let first = post("/v1/handoff", send.clone()).await;
    let dest = first["destination"].as_str().unwrap();
    project::finish(
        &p.db,
        dest,
        "node",
        "/demo",
        dest,
        None,
        Ok(("/work".into(), true)),
    )?;
    assert!(
        p.service.reserve(dest)?.is_some(),
        "the press itself starts it"
    );
    p.service.person_left();
    assert!(p.service.reserve(dest)?.is_none());
    p.service.expire_edits().await?;
    p.service.wake_queues().await?;
    p.service.fire_due(0).await?;
    p.service.start_again().await?;
    p.service.reload_ready().await?;
    let again = post("/v1/handoff", send).await;
    assert_eq!(again["destination"], first["destination"]);
    assert!(
        p.service.reserve(dest)?.is_none(),
        "a receipt is no new press"
    );
    Ok(())
}
