//! Lack of space refuses new texts, and only where the refusal stays true.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

const FULL: &str = "not accepted: storage is almost full";

fn prompt(op: &str) -> Value {
    json!({"tag":"prompt","session":"n-a","operation":op,"text":"hello"})
}
async fn rule(s: &Joined, body: Value) -> Result<(u16, String)> {
    let (status, reply) = post(s, body).await?;
    let rule = match reply {
        Response::Problem(p) => p.rule,
        other => serde_json::to_value(other)?["tag"].as_str().unwrap().into(),
    };
    Ok((status.as_u16(), rule))
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn sf_a_copy_under_way_is_never_told_not_accepted() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let full = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    // The first copy stops right after it was told that there is room.
    let (inside, entered) = std::sync::mpsc::channel();
    let (resume, waiting) = std::sync::mpsc::channel::<()>();
    let waiting = std::sync::Mutex::new(waiting);
    let (low, held) = (full.clone(), stop.clone());
    let s = fixture_service(db, catalog().await?, "fixture".into()).with_storage(move || {
        let answer = low.load(SeqCst);
        if held.swap(false, SeqCst) {
            inside.send(()).unwrap();
            waiting.lock().unwrap().recv().unwrap();
        }
        answer
    });
    let create = json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture"});
    call(&s, create.clone()).await?;

    stop.store(true, SeqCst);
    // Its own thread, because it stops inside a synchronous call.
    let first = std::thread::spawn({
        let s = s.clone();
        move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(rule(&s, prompt("two")))
        }
    });
    entered.recv_timeout(std::time::Duration::from_secs(20))?;
    full.store(true, SeqCst);
    // Admitted, not stored yet. Neither answer may say that it never will be.
    for body in [
        prompt("two"),
        json!({"tag":"lookup","session":"n-a","operation":"two"}),
    ] {
        assert_eq!(rule(&s, body).await?, (409, "still in progress".into()));
    }
    resume.send(())?;
    assert_eq!(first.join().unwrap()?, (200, "accepted".into()));

    // Receipts of all kinds stay, a changed text and a closed number say so.
    for body in [prompt("two"), create] {
        assert_eq!(rule(&s, body).await?, (200, "accepted".into()));
    }
    let mut changed = prompt("two");
    changed["text"] = json!("other");
    assert_eq!(rule(&s, changed).await?, (409, "operation conflict".into()));
    for (tag, op, status, more) in [
        (
            "create",
            "c",
            409,
            json!({"session":"n-b","provider":"fixture"}),
        ),
        ("prompt", "p", 507, json!({"text":"new"})),
        ("fork", "f", 409, json!({"session":"n-c","source":"n-a"})),
        ("steer", "s", 409, json!({"text":"new","prompt":"two"})),
    ] {
        let mut body = json!({"tag":tag,"operation":op,"session":"n-a"});
        for (name, value) in more.as_object().unwrap() {
            body[name] = value.clone();
        }
        let answer = rule(&s, body).await?;
        assert!(
            answer.0 == status && answer.1.starts_with(FULL),
            "{tag} {answer:?}"
        );
    }
    assert_eq!(history(&s).await?["items"].as_array().unwrap().len(), 1);
    // What takes back or ends work goes on.
    let withdraw = json!({"tag":"withdraw","session":"n-a","operation":"w","prompt":"two"});
    assert_eq!(rule(&s, withdraw).await?, (200, "accepted".into()));
    full.store(false, SeqCst);
    assert_eq!(rule(&s, prompt("p")).await?, (200, "accepted".into()));
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn sf_a_blocked_ledger_is_not_a_refusal() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (path, stamp) = (root.path().join("db"), root.path().join("stamp"));
    let db = Journal::create(&path, &stamp)?;
    Joined::install_events(&db)?;
    drop(db);
    std::fs::write(&stamp, [0; 32])?;
    let db = Journal::open(&path, &stamp)?;
    assert!(db.needs_review());
    let s = fixture_service(db, catalog().await?, "fixture".into()).with_storage(|| true);
    let answer = rule(
        &s,
        json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture"}),
    )
    .await?;
    assert!(!answer.1.contains("storage"), "{answer:?}");
    Ok(())
}
