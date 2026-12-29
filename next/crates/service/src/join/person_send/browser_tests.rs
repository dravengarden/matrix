// Exercise the host guard and the detached HTTP command task. Stand in for
// the Pack at intake, then use the same pending send and writer check.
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
        let Request::Prompt(p) = request else {
            panic!("expected prompt")
        };
        self.0
            .mark_person_send(&p.session, Some(command(&p.operation)));
        Ok(Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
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
        let service = Joined::new(db.clone(), Arc::default(), "fixture".into());
        let person = service.clone();
        let app = host::protect(
            auth,
            http::router(IntakeProbe(service.clone())),
            move || person.person_left(),
        );
        let fixture = Self {
            _dir: dir,
            grant,
            db,
            service,
            app,
        };
        fixture.write_grant(300)?;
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
