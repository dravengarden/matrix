//! Faults on either side of real journal admission, through the HTTP router.
use super::*;
use service::http::Backend;
use tower::ServiceExt;

struct Fault {
    joined: Joined,
    commit: bool,
    mode: usize,
}
impl Backend for Fault {
    async fn execute(&self, caller: Caller, q: Request) -> Result<Response, Problem> {
        if self.commit {
            self.joined.execute(caller, q).await?;
        }
        match self.mode {
            0 => panic!("scripted task failure"),
            1 => {
                let (tx, rx) = tokio::sync::oneshot::channel::<Response>();
                drop(tx);
                rx.await
                    .map_err(|_| service::problem("operation", "channel closed", "private"))
            }
            _ => Ok(Response::Problem(service::problem(
                "unexpected",
                "unexpected",
                "private",
            ))),
        }
    }
}

async fn setup() -> Result<(tempfile::TempDir, Joined)> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db, catalog().await?, "fixture".into());
    call(&s,json!({"tag":"create","provider":"fixture","session":"n-a","operation":"one","first":"first"})).await?;
    Ok((root, s))
}
fn prompt(op: &str) -> Value {
    json!({"tag":"prompt","session":"n-a","operation":op,"text":"private"})
}
fn lookup(op: &str) -> Value {
    json!({"tag":"lookup","session":"n-a","operation":op})
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn reply_loss_before_and_after_commit() -> Result<()> {
    let (_root, s) = setup().await?;
    let mut tasks = Vec::new();
    for i in 0..12 {
        let operation = format!("op-{i}");
        let commit = i % 2 == 0;
        let app = router(Fault {
            joined: s.clone(),
            commit,
            mode: i % 3,
        })
        .layer(axum::Extension(Caller::Person {
            subject: "reader".into(),
        }));
        let req = axum::http::Request::post(service::PATH)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(prompt(&operation).to_string()))?;
        tasks.push((operation, commit, tokio::spawn(app.oneshot(req))));
    }
    for (op, commit, task) in tasks {
        let r = task.await??;
        let status = r.status();
        let bytes = axum::body::to_bytes(r.into_body(), 8192).await?;
        let v: Value = serde_json::from_slice(&bytes)?;
        assert_eq!(status, 500, "{v}");
        assert!(v["rule"].as_str().unwrap().contains("unknown"));
        assert!(!v.to_string().contains("private"));
        if commit {
            let receipt = call(&s, lookup(&op)).await?;
            assert_eq!(receipt["operation"], op);
            assert_eq!(
                receipt["record"]["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|row| row["prompt"] == op)
                    .count(),
                1
            );
        } else {
            assert!(
                matches!(post(&s,lookup(&op)).await?.1, Response::Problem(p) if p.rule=="never accepted")
            );
        }
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn busy_writer_and_lookups() -> Result<()> {
    let (root, s) = setup().await?;
    let other = rusqlite::Connection::open(root.path().join("db/ledger.sqlite"))?;
    other.execute_batch("BEGIN IMMEDIATE")?;
    let mut readers = Vec::new();
    for _ in 0..16 {
        let service = s.clone();
        readers.push(tokio::spawn(
            async move { call(&service, lookup("one")).await },
        ));
    }
    let (status, reply) = post(&s, prompt("busy")).await?;
    other.execute_batch("ROLLBACK")?;
    assert_eq!(status, 500, "{reply:?}");
    for r in readers {
        assert_eq!(r.await??["operation"], "one");
    }
    assert!(
        matches!(post(&s,lookup("busy")).await?.1, Response::Problem(p) if p.rule=="never accepted")
    );
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn poisoned_journal_does_not_prove_absence() -> Result<()> {
    let root = tempfile::tempdir()?;
    let open = || Journal::open(&root.path().join("db"), &root.path().join("stamp"));
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into());
    call(&s,json!({"tag":"create","provider":"fixture","session":"n-a","operation":"one","first":"first"})).await?;
    let error =
        tokio::spawn(async move { db.write_with::<()>(|_| panic!("scripted lock failure")) })
            .await
            .unwrap_err();
    assert!(error.is_panic());
    let mut writers = Vec::new();
    for i in 0..8 {
        let service = s.clone();
        writers.push(tokio::spawn(async move {
            post(&service, prompt(&format!("blocked-{i}"))).await
        }));
    }
    for r in writers {
        let (status, reply) = r.await??;
        assert_eq!(status, 500, "{reply:?}");
    }
    assert!(
        matches!(post(&s,lookup("one")).await?.1,Response::Problem(p) if p.rule.contains("unavailable"))
    );
    drop(s);
    let restored = fixture_service(open()?, cat, "fixture".into());
    assert_eq!(call(&restored, lookup("one")).await?["operation"], "one");
    for i in 0..8 {
        assert!(
            matches!(post(&restored,lookup(&format!("blocked-{i}"))).await?.1, Response::Problem(p) if p.rule=="never accepted")
        );
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn pi_create_brake_refuses_before_intake() -> Result<()> {
    use service::join::{ProviderKind, StartGate};
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let provider = "matrix-pi-openai";
    let cat = catalog_for(provider).await?;
    let digest = cat.pin(provider)?.digest().to_owned();
    let s = fixture_service(db.clone(), cat, "fixture".into())
        .with_provider_kinds([(digest, ProviderKind::PiOpenAi)])
        .with_login_generation(|| Some(1));
    let create = json!({"tag":"create","provider":provider,"session":"n-a","operation":"one","first":"first"});
    for gate in [StartGate::Brake, StartGate::CrashUntil(123_000)] {
        let blocked = s.clone().with_admission(move |_| gate);
        let (status, answer) = post(&blocked, create.clone()).await?;
        assert_eq!(status, 409, "{answer:?}");
        let Response::Problem(p) = answer else {
            anyhow::bail!("missing refusal");
        };
        assert!(
            p.rule.starts_with("not accepted: ")
                && p.rule.contains("not sent")
                && p.rule.contains("crash brake"),
            "{p:?}"
        );
        let rows: i64 = db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT (SELECT count(*) FROM service_sessions) + (SELECT count(*) FROM service_ops)",
                [],
                |row| row.get(0),
            )?)
        })?;
        assert_eq!(rows, 0);
    }
    let line = crate::paid_line(&db, &s);
    call(&s, create.clone()).await?;
    drop(line);
    // A brake applied after acceptance must never turn its receipt into a refusal.
    let blocked = s.clone().with_admission(|_| StartGate::Brake);
    call(&blocked, create).await?;
    assert_eq!(
        call(&s, lookup("one")).await?["record"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Ok(())
}
