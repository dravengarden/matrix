use super::*;

#[test]
fn calls_record_round_trip() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("db");
    let witness = tmp.path().join("witness");
    let db = Journal::create(&path, &witness)?;
    Joined::install_events(&db)?;
    db.read_with(|tx| {
        tx.prepare("SELECT call,caller,operation,input_digest,purpose,account,child,prompt,state,ended_ms,notice_text,notice FROM agent_calls")?;
        Ok(())
    })?;
    drop(db);
    let db = Journal::open(&path, &witness)?;
    Joined::install_events(&db)?;
    assert!(!db.needs_review());
    Ok(())
}

#[test]
#[ignore = "previous reader on the test ledger"]
fn calls_previous_reader() -> Result<()> {
    if std::env::var_os("CALL_TEST_PATH").is_none() {
        return Ok(());
    }
    let root = std::path::PathBuf::from(std::env::var("CALL_TEST_PATH")?);
    let db = Journal::open(&root.join("db"), &root.join("witness"))?;
    Joined::install_events(&db)?;
    assert!(!db.needs_review());
    assert!(db.item("session:n-a", "command:parent")?.is_some());
    Ok(())
}

use service::join::calls::{Limits, invoke};

fn task(text: &str) -> Value {
    json!({"purpose":"task","title":"Check","text":text,"provider":"fixture"})
}
async fn ask(
    s: &Joined,
    parent: &str,
    action: &str,
    args: Value,
    op: &str,
    limits: Limits,
) -> Result<Value> {
    invoke(
        s,
        Caller::AgentSession {
            session: parent.into(),
        },
        action,
        args,
        Some(op.into()),
        limits,
    )
    .await
}
async fn parent(s: &Joined, name: &str) -> Result<()> {
    call(
        s,
        json!({"tag":"create","provider":"fixture","session":name,"operation":"parent"}),
    )
    .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_admission() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    parent(&s, "n-a").await?;
    parent(&s, "n-b").await?;
    let all = Limits::default();
    let start = |op, text, l| ask(&s, "n-a", "calls.start", task(text), op, l);
    let first = start("one", "a", all).await?;
    assert_eq!(first, start("one", "a", all).await?);
    assert!(start("one", "b", all).await.is_err());
    assert!(start("two", "a", all).await.is_err());
    let child = first["child"].as_str().unwrap();
    assert!(
        ask(&s, child, "calls.start", task("nested"), "one", all)
            .await
            .is_err()
    );
    for args in [
        json!({"provider":"claude","purpose":"task","text":"x","title":"Check"}),
        json!({"provider":"fixture","purpose":"task","text":"x","title":"Check","account":"foreign"}),
    ] {
        assert!(
            ask(&s, "n-a", "calls.start", args, "two", all)
                .await
                .is_err()
        );
    }
    for gate in [
        service::join::StartGate::AccountHold,
        service::join::StartGate::LoginPending,
    ] {
        let held = s.clone().with_admission(move |_| gate);
        assert!(
            ask(&held, "n-a", "calls.start", task("b"), "two", all)
                .await
                .is_err()
        );
    }
    let get = json!({"call":first["call"]});
    for action in [
        "calls.get",
        "calls.cancel",
        "calls.result",
        "calls.continue",
    ] {
        assert!(
            ask(&s, "n-b", action, get.clone(), "two", all)
                .await
                .is_err()
        );
    }
    let next = json!({"call":first["call"],"text":"b"});
    assert!(
        ask(&s, "n-a", "calls.continue", next.clone(), "two", all)
            .await
            .is_err()
    );
    for limit in [
        Limits { open: 1, ..all },
        Limits { children: 1, ..all },
        Limits { hourly: 1, ..all },
        Limits {
            total_hourly: 1,
            ..all
        },
    ] {
        assert!(start("two", "b", limit).await.is_err());
    }
    assert!(
        ask(
            &s,
            "n-b",
            "calls.start",
            task("c"),
            "one",
            Limits {
                total_hourly: 1,
                ..all
            }
        )
        .await
        .is_err()
    );
    db.write_with(|tx|{
        assert_eq!(tx.query_row("SELECT count(*) FROM service_sessions",[],|r|r.get::<_,u32>(0))?,3);
        assert_eq!(tx.execute("UPDATE agent_calls SET state='finished',ended_ms=1,notice='queued',notice_text='done'",[])?,1);
        Ok(())
    })?;
    let another = ask(
        &s,
        "n-a",
        "calls.continue",
        next,
        "two",
        Limits { children: 1, ..all },
    )
    .await?;
    assert_eq!(another["child"], child);
    assert_ne!(another["call"], first["call"]);
    let page = ask(&s, "n-a", "calls.list", json!({}), "list", all).await?;
    assert_eq!(page["calls"].as_array().unwrap().len(), 2);
    let later = s.clone().with_clock(|| 3_600_000);
    ask(
        &later,
        "n-a",
        "calls.start",
        task("d"),
        "three",
        Limits {
            hourly: 1,
            total_hourly: 1,
            ..all
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_lost_answer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("db");
    let witness = root.path().join("witness");
    let cat = catalog().await?;
    {
        let db = Journal::create(&path, &witness)?;
        Joined::install_events(&db)?;
        let s = fixture_service(db, cat.clone(), "fixture".into());
        parent(&s, "n-a").await?;
    }
    for (cut, exists) in [("before", false), ("after", true)] {
        use std::os::unix::process::ExitStatusExt;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--ignored", "calls_cut_process"])
            .env("CALL_TEST_PATH", root.path())
            .env("CALL_CUT", cut)
            .status()?;
        assert_eq!(status.signal(), Some(9));
        let db = Journal::open(&path, &witness)?;
        let s = fixture_service(db.clone(), cat.clone(), "fixture".into());
        let receipt = ask(
            &s,
            "n-a",
            "receipts.get",
            json!({"domain":"calls","operation":"a"}),
            "get",
            Limits::default(),
        )
        .await?;
        assert_eq!(!receipt.is_null(), exists);
        if exists {
            let again = ask(
                &s,
                "n-a",
                "calls.start",
                task("only"),
                "a",
                Limits::default(),
            )
            .await?;
            assert_eq!(receipt, again);
            let child = again["child"].as_str().unwrap();
            db.read_with(|tx|{
                assert_eq!(tx.query_row("SELECT count(*) FROM agent_calls a JOIN service_ops o ON a.child=o.session AND o.id='command:'||a.prompt WHERE child=?",[child],|r|r.get::<_,usize>(0))?,1);
                Ok(())
            })?;
        }
    }
    if let Ok(binary) = std::env::var("CALL_OLD") {
        assert!(
            std::process::Command::new(binary)
                .args(["--ignored", "calls_previous_reader"])
                .env("CALL_TEST_PATH", root.path())
                .status()?
                .success()
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "subprocess"]
async fn calls_cut_process() -> Result<()> {
    let Ok(cut) = std::env::var("CALL_CUT") else {
        return Ok(());
    };
    let path = std::path::PathBuf::from(std::env::var("CALL_TEST_PATH")?);
    let db = Journal::open(&path.join("db"), &path.join("witness"))?;
    let s = fixture_service(db, catalog().await?, "fixture".into());
    if cut == "after" {
        ask(
            &s,
            "n-a",
            "calls.start",
            task("only"),
            "a",
            Limits::default(),
        )
        .await?;
    }
    std::process::Command::new("kill")
        .args(["-KILL", &std::process::id().to_string()])
        .status()?;
    unreachable!()
}
