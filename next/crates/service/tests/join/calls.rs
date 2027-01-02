use super::*;
use anyhow::Context;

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
    json!({"purpose":"task","title":"Check","text":text,"provider":"codex"})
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
        json!({"tag":"create","provider":"codex","session":name,"operation":"parent"}),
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
    let s = fixture_service(db.clone(), catalog_for("codex").await?, "fixture".into());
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
        json!({"provider":"codex","purpose":"task","text":"x","title":"Check","account":"foreign"}),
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
        // "children" is no limit any more: see `Record::save`.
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
    let cat = catalog_for("codex").await?;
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
    let s = fixture_service(db.clone(), catalog_for("codex").await?, "fixture".into());
    if cut == "write" {
        let claim = fixture_claim(&db, &s, &std::env::var("CALL_CHILD")?)?;
        fs::write(path.join("attempt"), &claim.request().attempt.attempt_id)?;
    }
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

fn delivered(db: &Journal, s: &Joined, name: &str) -> Result<String> {
    let r = fixture_claim(db, s, name)?;
    let a = &r.request().attempt;
    s.record_result(
        a,
        &Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    )?;
    Ok(a.attempt_id.clone())
}
fn receive(db: &Journal, child: &str, pos: u64, frame: String) -> Result<()> {
    Joined::receive(
        db,
        &machine_link::Source {
            session: child,
            epoch: "w",
            position: pos,
            raw: &frame.replace("n-a", child),
            event: None,
        },
    )
}
fn state(db: &Journal) -> Result<(String, String)> {
    db.read_with(|tx| {
        Ok(
            tx.query_row("SELECT state,notice FROM agent_calls", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?,
        )
    })
}

async fn pending(root: &Path, cat: Arc<Catalog>) -> Result<(Journal, Joined, String, String)> {
    let db = Journal::create(&root.join("db"), &root.join("witness"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), cat, "fixture".into());
    parent(&s, "n-a").await?;
    delivered(&db, &s, "n-a")?;
    s.step("n-a", 1).await?;
    let row = ask(
        &s,
        "n-a",
        "calls.start",
        task("private request"),
        "call",
        Limits::default(),
    )
    .await?;
    let child = row["child"].as_str().unwrap();
    delivered(&db, &s, child)?;
    s.step(child, 2).await?;
    Ok((
        db,
        s,
        child.to_owned(),
        row["call"].as_str().unwrap().to_owned(),
    ))
}
async fn end_event(db: &Journal, s: &Joined, child: &str) -> Result<()> {
    end_as(db, s, child, "EndTurn").await
}
async fn end_as(db: &Journal, s: &Joined, child: &str, reason: &str) -> Result<()> {
    let id = delivered(db, s, child)?;
    s.step(child, 3).await?;
    receive(db, child, 1, started(0, &id))?;
    s.follow(child, "w", 4).await?;
    receive(
        db,
        child,
        2,
        event(
            1,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":reason}),
        ),
    )
}
/// An agent that says what it does before it answers, as Codex does.
#[tokio::test]
#[ignore = "staged session"]
async fn calls_result_is_only_the_last_message() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (db, s, child, id) = pending(root.path(), catalog_for("codex").await?).await?;
    let prompt = delivered(&db, &s, &child)?;
    s.step(&child, 3).await?;
    receive(&db, &child, 1, started(0, &prompt))?;
    s.follow(&child, "w", 4).await?;
    let answer = format!("{{{}}}", "é".repeat(9000));
    let (first, second) = answer.split_at(3001);
    let says = |id: &str, text: &str| {
        json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","messageId":id,
            "content":{"type":"text","text":text}}})
    };
    let tool = json!({"event":"update","update":{"sessionUpdate":"tool_call","toolCallId":"t",
        "title":"Read","status":"completed"}});
    let end = json!({"event":"turn_ended","turn_id":prompt,"stop_reason":"EndTurn"});
    for (n, body) in [
        says("m-1", "I'll read the file."),
        tool,
        says("m-2", first),
        says("m-2", second),
        // Codex may close with a message of only a line break.
        says("m-3", "\n"),
        end,
    ]
    .into_iter()
    .enumerate()
    {
        receive(&db, &child, n as u64 + 2, event(n as u64 + 1, body))?;
    }
    s.follow(&child, "w", 5).await?;
    let read = |args| ask(&s, "n-a", "calls.result", args, "", Limits::default());
    // The size that the instructions of the worker tell every agent to use.
    let page = read(json!({"call":id,"chars":12000})).await?;
    let next = read(json!({"call":id,"chars":12000,"offset":page["next"]})).await?;
    assert_eq!(next["next"], 0);
    let whole = [&page, &next].map(|p| p["text"].as_str().unwrap()).concat();
    assert_eq!(whole, answer);
    let small = read(json!({"call":id,"chars":2})).await?;
    assert_eq!(
        small,
        json!({"text":"{é","next":2,"state":"finished","earlier":1})
    );
    for chars in [0, 12001] {
        assert!(read(json!({"call":id,"chars":chars})).await.is_err());
    }
    Ok(())
}

// The words of the installed worker and those of the protocol below it.
#[tokio::test]
#[ignore = "staged session"]
async fn calls_continue_after_every_known_end() -> Result<()> {
    for (reason, want) in [
        ("EndTurn", "finished"),
        ("end_turn", "finished"),
        ("Cancelled", "stopped"),
        ("cancelled", "stopped"),
        ("Refusal", "failed"),
        ("MaxTokens", "unclear"),
    ] {
        let root = tempfile::tempdir()?;
        let (db, s, child, id) = pending(root.path(), catalog_for("codex").await?).await?;
        end_as(&db, &s, &child, reason).await?;
        s.follow(&child, "w", 5).await?;
        assert_eq!(state(&db)?.0, want, "{reason}");
        s.recover(6).await?;
        let page = history(&s).await?;
        let text = page["items"][0]["text"].as_str().unwrap();
        assert!(text.contains(&format!("ended: {want}")), "{text}");
        let next = ask(
            &s,
            "n-a",
            "calls.continue",
            json!({"call":id,"text":"go on"}),
            "again",
            Limits::default(),
        )
        .await;
        if want == "unclear" {
            assert!(next.is_err());
            continue;
        }
        let next = next?;
        assert_eq!(next["child"], child);
        s.step(&child, 7).await?;
        let sent = s.reserve(&child)?.context("nothing to send")?;
        assert!(matches!(
            &sent.request().action,
            machine_link::Action::Prompt(_)
        ));
    }
    Ok(())
}
#[tokio::test]
#[ignore = "staged session"]
async fn calls_notice_replay() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cat = catalog_for("codex").await?;
    let (db, s, child, id) = pending(root.path(), cat.clone()).await?;
    end_event(&db, &s, &child).await?;
    s.follow(&child, "w", 5).await?;
    assert_eq!(state(&db)?, ("finished".into(), "owed".into()));
    drop(s);
    drop(db);
    let db = Journal::open(&root.path().join("db"), &root.path().join("witness"))?;
    let s = fixture_service(db.clone(), cat, "fixture".into());
    let held = s
        .clone()
        .with_admission(|_| service::join::StartGate::AccountHold);
    held.recover(6).await?;
    drop(held);
    assert_eq!(state(&db)?.1, "owed");
    for n in 7..10 {
        s.recover(n).await?;
    }
    assert_eq!(state(&db)?.1, "queued");
    let page = history(&s).await?;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let item = &page["items"][0];
    assert_eq!(item["origin"]["call"], id);
    assert_eq!(item["origin"]["child"], child);
    assert_eq!(item["prompt"], format!("notice:{id}"));
    assert!(!item["text"].as_str().unwrap().contains("private request"));
    assert_eq!(
        s.reserve("n-a")?.unwrap().by(),
        account_authority::By::Unasked
    );
    drop(fixture_claim(&db, &s, "n-a")?);
    drop(s);
    drop(db);
    let db = Journal::open(&root.path().join("db"), &root.path().join("witness"))?;
    let s = fixture_service(db.clone(), catalog_for("codex").await?, "fixture".into());
    s.recover(10).await?;
    assert!(s.reserve("n-a")?.is_none());
    assert_eq!(history(&s).await?["items"][0]["state"]["tag"], "unknown");
    Ok(())
}
#[tokio::test]
#[ignore = "staged session"]
async fn calls_interrupted_write() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cat = catalog_for("codex").await?;
    let (db, s, child, call_id) = pending(root.path(), cat.clone()).await?;
    drop(s);
    drop(db);
    use std::os::unix::process::ExitStatusExt;
    let status = std::process::Command::new(std::env::current_exe()?)
        .args(["--ignored", "calls_cut_process"])
        .env("CALL_TEST_PATH", root.path())
        .env("CALL_CHILD", &child)
        .env("CALL_CUT", "write")
        .status()?;
    assert_eq!(status.signal(), Some(9));
    let id = fs::read_to_string(root.path().join("attempt"))?;
    let db = Journal::open(&root.path().join("db"), &root.path().join("witness"))?;
    let s = fixture_service(db.clone(), cat, "fixture".into());
    s.recover(10).await?;
    s.recover(11).await?;
    assert_eq!(state(&db)?, ("open".into(), "none".into()));
    s.recover(60009).await?;
    assert_eq!(state(&db)?.1, "none");
    s.recover(60010).await?;
    assert_eq!(state(&db)?, ("unclear".into(), "queued".into()));
    assert!(s.reserve(&child)?.is_none());
    receive(&db, &child, 1, started(0, &id))?;
    s.follow(&child, "w", 60011).await?;
    receive(
        &db,
        &child,
        2,
        event(
            1,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    )?;
    s.recover(60012).await?;
    let row = ask(
        &s,
        "n-a",
        "calls.get",
        json!({"call":call_id}),
        "read",
        Limits::default(),
    )
    .await?;
    assert_eq!(row["state"], "finished");
    let gui = call(&s, json!({"tag":"history","session":child})).await?;
    assert_eq!(gui["summary"]["call"]["state"], "finished");
    assert_eq!(state(&db)?, ("finished".into(), "queued".into()));
    assert_eq!(history(&s).await?["items"].as_array().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
#[ignore = "run via test-call-kills.py with the staged session"]
async fn calls_kill_fixture() -> Result<()> {
    let Ok(mode) = std::env::var("CALL_KILL_MODE") else {
        return Ok(());
    };
    let root = std::path::PathBuf::from(std::env::var("CALL_KILL_ROOT")?);
    let cat = catalog_for("codex").await?;
    if mode == "prepare" {
        let (db, s, child, _) = pending(&root, cat).await?;
        end_event(&db, &s, &child).await?;
        return Ok(());
    }
    let db = Journal::open(&root.join("db"), &root.join("witness"))?;
    assert!(!db.needs_review());
    let s = fixture_service(db.clone(), cat, "fixture".into());
    if mode == "cut" {
        fs::write(root.join("ready"), "")?;
        s.recover(9).await?;
        std::thread::sleep(std::time::Duration::from_secs(5));
        anyhow::bail!("missed kill")
    }
    let (before, notice) = state(&db)?;
    let count = history(&s).await?["items"].as_array().unwrap().len();
    assert!(matches!(
        (before.as_str(), notice.as_str(), count),
        ("open", "none", 0) | ("finished", "owed", 0) | ("finished", "queued", 1)
    ));
    println!("observed {notice}");
    s.recover(10).await?;
    s.recover(11).await?;
    assert_eq!(state(&db)?, ("finished".into(), "queued".into()));
    assert_eq!(history(&s).await?["items"].as_array().unwrap().len(), 1);
    Ok(())
}

/// A finished call of a Codex caller, whose worker sleeps or still runs.
async fn ended_call(db: &Journal, cat: &Arc<Catalog>, idle: bool) -> Result<Joined> {
    Joined::install_events(db)?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into())
        .with_idle_plugins([cat.pin("codex")?.digest().to_owned()]);
    call(
        &s,
        json!({"tag":"create","provider":"codex","session":"n-a","operation":"parent"}),
    )
    .await?;
    delivered(db, &s, "n-a")?;
    s.step("n-a", 1).await?;
    receive(
        db,
        "n-a",
        1,
        event(0, json!({"event":"status","state":"running"})),
    )?;
    s.follow("n-a", "w", 2).await?;
    let mut args = task("private");
    args["provider"] = json!("codex");
    let row = ask(&s, "n-a", "calls.start", args, "a", Limits::default()).await?;
    if idle {
        let raw = event(
            1,
            json!({"event":"status","state":"exited","detail":"idle"}),
        );
        let source = machine_link::Source {
            session: "n-a",
            epoch: "w",
            position: 2,
            raw: &raw,
            event: None,
        };
        Joined::receive_idle_exit(db, &source, 1)?;
        s.recover(3).await?;
    }
    let child = row["child"].as_str().unwrap();
    delivered(db, &s, child)?;
    s.step(child, 4).await?;
    end_event(db, &s, child).await?;
    s.follow(child, "w", 5).await?;
    Ok(s)
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_idle_and_ended_parent() -> Result<()> {
    let cat = catalog_for("codex").await?;
    for (idle, person_first) in [(false, false), (true, false), (true, true)] {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
        Joined::install_events(&db)?;
        let s = fixture_service(db.clone(), cat.clone(), "fixture".into())
            .with_idle_plugins([cat.pin("codex")?.digest().to_owned()]);
        call(
            &s,
            json!({"tag":"create","provider":"codex","session":"n-a","operation":"parent"}),
        )
        .await?;
        delivered(&db, &s, "n-a")?;
        s.step("n-a", 1).await?;
        receive(
            &db,
            "n-a",
            1,
            event(0, json!({"event":"status","state":"running"})),
        )?;
        s.follow("n-a", "w", 2).await?;
        let mut args = task("private");
        args["provider"] = json!("codex");
        let row = ask(&s, "n-a", "calls.start", args, "a", Limits::default()).await?;
        let raw = event(
            1,
            json!({"event":"status","state":"exited","detail":"idle"}),
        );
        let source = machine_link::Source {
            session: "n-a",
            epoch: "w",
            position: 2,
            raw: &raw,
            event: None,
        };
        if idle {
            Joined::receive_idle_exit(&db, &source, 1)?;
        } else {
            Joined::receive(&db, &source)?;
        }
        s.recover(3).await?;
        let person = json!({"tag":"prompt","session":"n-a","operation":"person","text":"go on"});
        if person_first {
            call(&s, person).await?;
            let start = s.reserve("n-a")?.unwrap();
            assert!(matches!(
                start.request().action,
                machine_link::Action::Start
            ));
            assert_eq!(start.by(), account_authority::By::Person);
            continue;
        }
        let child = row["child"].as_str().unwrap();
        delivered(&db, &s, child)?;
        s.step(child, 4).await?;
        end_event(&db, &s, child).await?;
        s.recover(5).await?;
        if idle {
            assert_eq!(state(&db)?.1, "queued");
            let notice = s.reserve("n-a")?.unwrap();
            assert!(matches!(
                notice.request().action,
                machine_link::Action::Start
            ));
            assert_eq!(notice.by(), account_authority::By::Unasked);
            // A later prompt must not let this notice spend a reserved start.
            call(&s, person).await?;
            let pending = s.reserve("n-a")?.unwrap();
            assert_eq!(
                pending.request().attempt.attempt_id,
                notice.request().attempt.attempt_id
            );
            assert_eq!(pending.by(), account_authority::By::Unasked);
            assert!(pending.request() == notice.request());
            assert!(db.item("session:n-a", "command:person")?.is_some());
        } else {
            assert_eq!(state(&db)?.1, "owed");
            assert!(s.reserve("n-a")?.is_none());
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_never_start_or_wake_a_claude_parent() -> Result<()> {
    use service::join::ProviderKind;
    let cat = catalog_for("codex").await?;
    let digest = cat.pin("codex")?.digest().to_owned();
    // A sleeping caller and one whose worker still runs.
    for idle in [true, false] {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
        let s = ended_call(&db, &cat, idle).await?;
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let full = |s: &Joined| {
            let asked = asked.clone();
            s.clone()
                .with_notice_gate(|_| false)
                .with_notice_places(move |parent| {
                    asked.lock().unwrap().push(parent.to_owned());
                    Ok(vec!["n-other".into()])
                })
        };
        let claude = |s: Joined| s.with_provider_kinds([(digest.clone(), ProviderKind::Claude)]);
        for places in [claude(full(&s)), claude(s.clone())] {
            places.recover(5).await?;
            places.recover(6).await?;
            assert_eq!(state(&db)?, ("finished".into(), "owed".into()));
            assert!(places.reserve("n-a")?.is_none());
        }
        assert!(
            asked.lock().unwrap().is_empty(),
            "a Claude session asked for a place"
        );
        // The same caller of another provider does ask, and is told.
        full(&s).recover(7).await?;
        assert_eq!(asked.lock().unwrap().len(), usize::from(idle));
        assert_eq!(state(&db)?.1, "owed");
        s.recover(8).await?;
        assert_eq!(state(&db)?.1, "queued");
    }
    Ok(())
}

/// A start and a prompt for a notice that surely did not happen.
#[tokio::test]
#[ignore = "staged session"]
async fn calls_never_try_a_claude_parent_again() -> Result<()> {
    use machine_link::Ledger as _;
    use service::join::ProviderKind;
    let cat = catalog_for("codex").await?;
    let digest = cat.pin("codex")?.digest().to_owned();
    let refused = Outcome::NotWritten(a::NotWritten {
        tag: a::NotWrittenTag::NotWritten,
        proof: "refused".into(),
    });
    for (start, kind) in [
        (true, ProviderKind::Claude),
        (true, ProviderKind::Codex),
        (false, ProviderKind::Claude),
        (false, ProviderKind::Codex),
    ] {
        let claude = matches!(kind, ProviderKind::Claude);
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
        let s = ended_call(&db, &cat, start).await?;
        s.recover(6).await?;
        assert_eq!(state(&db)?.1, "queued");
        let sent = fixture_claim(&db, &s, "n-a")?;
        let request = sent.request();
        let s = s.with_provider_kinds([(digest.clone(), kind)]);
        let mut link = account::adapter(db.clone(), s.clone(), Store::default());
        db.write_with(|tx| {
            tx.execute(
                "INSERT INTO link_targets(id,worker,action) VALUES(?,?,?)",
                (
                    &request.attempt.attempt_id,
                    (!start).then_some("w"),
                    serde_json::to_vec(&request.action)?,
                ),
            )?;
            Ok(())
        })?;
        link.settle(&request.attempt, &refused, "refused", None)
            .unwrap();
        s.step("n-a", 7).await?;
        s.recover(7).await?;
        let waits = if start || claude { "queued" } else { "owed" };
        assert_eq!(state(&db)?.1, waits, "start {start}");
        assert!(s.reserve("n-a")?.is_none());
        // Notice spacing reads the service clock independently of the sweep time.
        let mut s = s;
        for now in [6_000, 700_000] {
            s = s.with_clock(move || now);
            s.recover(now).await?;
        }
        assert_eq!(state(&db)?.1, "queued");
        let again = s.reserve("n-a")?.map(|r| r.by());
        // Only a real host starts again, see notice_wakes. It needs the record.
        let expected = (!claude && !start).then_some(account_authority::By::Unasked);
        assert_eq!(again, expected, "start {start}");
        let tries: u32 = db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT count(*) FROM service_retired JOIN agent_call_wait ON attempt=effect",
                [],
                |r| r.get(0),
            )?)
        })?;
        assert_eq!(tries, u32::from(!claude), "start {start}");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_stopped_parent_waits_for_person() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (db, s, child, _) = pending(root.path(), catalog_for("codex").await?).await?;
    call(
        &s,
        json!({"tag":"prompt","session":"n-a","operation":"work","text":"task"}),
    )
    .await?;
    let id = delivered(&db, &s, "n-a")?;
    s.step("n-a", 3).await?;
    receive(&db, "n-a", 1, started(0, &id))?;
    s.follow("n-a", "w", 4).await?;
    call(
        &s,
        json!({"tag":"stop","session":"n-a","operation":"cancel","prompt":"work"}),
    )
    .await?;
    delivered(&db, &s, "n-a")?;
    s.step("n-a", 5).await?;
    receive(
        &db,
        "n-a",
        2,
        event(
            1,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"Cancelled"}),
        ),
    )?;
    s.follow("n-a", "w", 6).await?;
    end_event(&db, &s, &child).await?;
    s.recover(7).await?;
    assert_eq!(state(&db)?.1, "owed");
    assert!(s.reserve("n-a")?.is_none());
    call(
        &s,
        json!({"tag":"resume","session":"n-a","operation":"resume"}),
    )
    .await?;
    s.recover(8).await?;
    assert_eq!(state(&db)?.1, "queued");
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_manual_hold_owes_only_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (db, s, child, _) = pending(root.path(), catalog_for("codex").await?).await?;
    let held = s
        .clone()
        .with_admission(|_| service::join::StartGate::AccountHold);
    held.recover(4).await?;
    assert_eq!(state(&db)?, ("needs_person".into(), "owed".into()));
    end_event(&db, &s, &child).await?;
    s.recover(6).await?;
    assert_eq!(state(&db)?, ("finished".into(), "queued".into()));
    assert_eq!(history(&s).await?["items"].as_array().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_notice_loop_stops_at_budget() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (db, s, child, _) = pending(root.path(), catalog_for("codex").await?).await?;
    end_event(&db, &s, &child).await?;
    s.recover(6).await?;
    assert_eq!(
        s.reserve("n-a")?.unwrap().by(),
        account_authority::By::Unasked
    );
    end_event(&db, &s, "n-a").await?;
    s.recover(7).await?;
    let limits = Limits {
        hourly: 1,
        ..Limits::default()
    };
    assert!(
        ask(&s, "n-a", "calls.start", task("another"), "loop", limits)
            .await
            .is_err()
    );
    assert_eq!(
        db.read_with(
            |tx| Ok(tx.query_row("SELECT count(*) FROM agent_calls", [], |r| r
                .get::<_, i64>(0))?)
        )?,
        1
    );
    Ok(())
}

/// The service has to be stopped, which here means no open Journal.
pub(super) fn rollback(path: &std::path::Path) -> std::io::Result<std::process::Output> {
    std::process::Command::new(env!("CARGO_BIN_EXE_service"))
        .arg("--check-call-rollback")
        .arg(path)
        .output()
}

/// The refusal for a running service, taken from a copy of its files.
pub(super) fn refusal(path: &std::path::Path) -> Result<Option<String>> {
    let root = tempfile::tempdir()?;
    for file in std::fs::read_dir(path)? {
        let file = file?;
        if file.file_type()?.is_file() {
            std::fs::copy(file.path(), root.path().join(file.file_name()))?;
        }
    }
    let output = rollback(root.path())?;
    Ok((!output.status.success()).then(|| String::from_utf8_lossy(&output.stderr).into()))
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_exit_proof_and_return_guard() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (db, s, child, _) = pending(root.path(), catalog_for("codex").await?).await?;
    let open = refusal(&root.path().join("db"))?.unwrap_or_default();
    assert!(
        open.contains(&format!("child calls end before rollback for {child}")),
        "{open}"
    );
    let claim = fixture_claim(&db, &s, &child)?;
    let epoch = claim.request().attempt.epoch;
    drop(claim);
    drop(s);
    drop(db);
    let path = root.path().join("db");
    let db = Journal::open(&path, &root.path().join("witness"))?;
    let s = fixture_service(db.clone(), catalog_for("codex").await?, "fixture".into());
    db.write_with(|tx| {
        tx.execute("INSERT INTO service_exits VALUES(?,?)", (&child, epoch + 1))?;
        Ok(())
    })?;
    s.recover(11).await?;
    assert_eq!(state(&db)?.1, "none");
    db.write_with(|tx| {
        tx.execute("INSERT INTO service_exits VALUES(?,?)", (&child, epoch))?;
        Ok(())
    })?;
    s.recover(12).await?;
    assert_eq!(state(&db)?, ("unclear".into(), "queued".into()));
    drop(s);
    drop(db);
    let refusal = rollback(&path)?;
    assert!(!refusal.status.success() && String::from_utf8_lossy(&refusal.stderr).contains("n-a"));
    let db = Journal::open(&path, &root.path().join("witness"))?;
    let s = fixture_service(db.clone(), catalog_for("codex").await?, "fixture".into());
    delivered(&db, &s, "n-a")?;
    s.step("n-a", 13).await?;
    drop(s);
    drop(db);
    assert!(rollback(&path)?.status.success());
    Ok(())
}

/// An older reader cannot follow a session of Matrix Pi, whoever pays for it.
#[tokio::test]
#[ignore = "staged session"]
async fn matrix_pi_sessions_allow_no_rollback() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog_for("codex").await?, "fixture".into());
    parent(&s, "n-a").await?;
    for (provider, named) in [
        ("codex-deepseek", false),
        ("matrix-pi-openai", true),
        ("matrix-pi-deepseek", true),
    ] {
        db.write_with(|tx| {
            tx.execute(
                "UPDATE service_sessions SET registration=CAST(json_set(CAST(registration AS TEXT),'$.provider',?) AS BLOB)
                 WHERE session='n-a'",
                [provider],
            )?;
            Ok(())
        })?;
        let text = refusal(&root.path().join("db"))?.unwrap_or_default();
        assert_eq!(
            text.contains("no rollback for n-a"),
            named,
            "{provider}: {text}"
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_limit_changes_after_intake() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (db, s, child, id) = pending(root.path(), catalog_for("codex").await?).await?;
    end_event(&db, &s, &child).await?;
    s.recover(6).await?;
    assert_eq!(state(&db)?.1, "queued");
    let stale = s.reserve("n-a")?.unwrap();
    call(
        &s,
        json!({"tag":"prompt","session":"n-a","operation":"person","text":"person"}),
    )
    .await?;
    let limited = s.clone().with_notice_gate(|_| false);
    limited.recover(7).await?;
    limited.recover(8).await?;
    assert_eq!(state(&db)?.1, "owed");
    assert!(matches!(
        db.attempt(&stale.request().attempt.attempt_id)?.unwrap().2,
        Some(Outcome::NotWritten(_))
    ));
    assert_eq!(
        limited.reserve("n-a")?.unwrap().by(),
        account_authority::By::Person
    );
    end_event(&db, &limited, "n-a").await?;
    limited.recover(9).await?;
    assert_eq!(state(&db)?.1, "owed");
    s.recover(10).await?;
    assert_eq!(
        s.reserve("n-a")?.unwrap().by(),
        account_authority::By::Unasked
    );
    let page = history(&s).await?;
    assert_eq!(
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["origin"]["call"] == id)
            .count(),
        1
    );
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_withdraw_owed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (db, s, child, id) = pending(root.path(), catalog_for("codex").await?).await?;
    end_event(&db, &s, &child).await?;
    s.follow(&child, "w", 6).await?;
    let withdraw = json!({"tag":"withdraw","session":"n-a","operation":"drop","prompt":format!("notice:{id}")});
    call(&s, withdraw.clone()).await?;
    call(&s, withdraw).await?;
    s.recover(8).await?;
    assert_eq!(state(&db)?.1, "dropped");
    assert!(s.reserve("n-a")?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_never_widen_the_access_mode() -> Result<()> {
    const FULL: &str = "agent-full-access";
    let root = tempfile::tempdir()?;
    let (db, s, child, call_id) = pending(root.path(), catalog_for("codex").await?).await?;
    let set = |session: &str, mode: &str| {
        db.write_with(|tx| {
            tx.execute(
                "INSERT INTO service_modes(session,name,desired,revision) VALUES(?,'mode',?,1)
                 ON CONFLICT(session,name) DO UPDATE SET desired=excluded.desired,revision=revision+1",
                (session, json!(mode).to_string()),
            )?;
            Ok(())
        })
    };
    let mode = |session: &str| -> Result<Option<Value>> {
        use rusqlite::OptionalExtension;
        let text: Option<String> = db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT desired FROM service_modes WHERE session=?",
                    [session],
                    |r| r.get(0),
                )
                .optional()?)
        })?;
        Ok(text.map(|t| serde_json::from_str(&t)).transpose()?)
    };
    let all = Limits::default();
    // Nobody chose a mode, so the worker default applies to both.
    assert_eq!(mode(&child)?, None);
    // A person widened the child in between. Its caller still has less.
    end_event(&db, &s, &child).await?;
    s.recover(6).await?;
    set(&child, FULL)?;
    set("n-a", "workspace-write")?;
    let again = json!({"call":call_id,"text":"go on"});
    ask(&s, "n-a", "calls.continue", again, "again", all).await?;
    assert_eq!(mode(&child)?, Some(json!("workspace-write")));
    // The notice of the child to its caller must not narrow the caller.
    assert_eq!(mode("n-a")?, Some(json!("workspace-write")));
    // A running turn of the caller keeps its narrower mode until it ends,
    // even when a person already chose a wider one for the next turn.
    let report = |value: &str| {
        event(
            0,
            json!({"event":"config_options","options":[{"id":"mode","currentValue":value}]}),
        )
    };
    receive(&db, "n-a", 1, report("read-only"))?;
    s.follow("n-a", "w", 7).await?;
    set("n-a", FULL)?;
    let row = ask(&s, "n-a", "calls.start", task("second"), "second", all).await?;
    let other = row["child"].as_str().unwrap();
    assert_eq!(mode(other)?, Some(json!("read-only")));
    let rows = ask(&s, "n-a", "calls.start", task("second"), "second", all).await?;
    assert_eq!(rows["child"], other);
    // An unknown mode is not a permission.
    receive(&db, "n-a", 2, {
        event(
            1,
            json!({"event":"config_options","options":[{"id":"mode","currentValue":"permission-profile:own"}]}),
        )
    })?;
    s.follow("n-a", "w", 8).await?;
    assert!(
        ask(&s, "n-a", "calls.start", task("third"), "third", all)
            .await
            .is_err()
    );
    let refused = refusal(&root.path().join("db"))?.unwrap_or_default();
    assert!(
        refused.contains("runs with Full access, choose it or keep this version for")
            && refused.contains(other)
            && !refused.contains("n-a,"),
        "{refused}"
    );
    // The commands of a session cannot name a mode at all.
    let own = Caller::AgentSession {
        session: "n-a".into(),
    };
    for body in [
        json!({"tag":"set_option","session":"n-a","operation":"wide","option":"mode","value":FULL}),
        json!({"tag":"set_option","session":other,"operation":"wide","option":"mode","value":FULL}),
        json!({"tag":"create","provider":"codex","session":"n-c","operation":"wide","mode":FULL}),
        json!({"tag":"rename","session":"n-a","operation":"wide","title":"Mine"}),
        json!({"tag":"rename","session":other,"operation":"wide","title":"Mine"}),
    ] {
        use service::http::Backend;
        assert!(
            s.execute(own.clone(), serde_json::from_value(body)?)
                .await
                .is_err()
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_snapshot_change() -> Result<()> {
    use service::join::StartGate;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog_for("codex").await?, "fixture".into());
    parent(&s, "n-a").await?;
    let all = Limits::default();
    let first = ask(&s, "n-a", "calls.start", task("a"), "one", all).await?;
    let args = json!({"call":first["call"]});
    for (op, action, next, expected, attempts) in [
        // The third look tells why the child has not started.
        ("read", "calls.get", StartGate::Open, None, 3),
        (
            "write",
            "calls.cancel",
            StartGate::AccountHold,
            Some("account unavailable"),
            2,
        ),
        (
            "hold",
            "calls.get",
            StartGate::AccountHold,
            Some("account unavailable"),
            2,
        ),
        (
            "churn",
            "calls.get",
            StartGate::Open,
            Some("caller changed"),
            3,
        ),
    ] {
        let checks = Arc::new(AtomicUsize::new(0));
        let count = checks.clone();
        let writer = db.clone();
        let peer = s.clone();
        let source = s.clone().with_admission(move |_| {
            // Reopen the same account between snapshot and admission, with no
            // change to the parent, its child or the call number.
            if count.fetch_add(1, Ordering::SeqCst) == 0 || op == "churn" {
                drop(account::adapter(
                    writer.clone(),
                    peer.clone(),
                    Store::default(),
                ));
                StartGate::Open
            } else {
                next
            }
        });
        let got = ask(&source, "n-a", action, args.clone(), op, all).await;
        if let Some(reason) = expected {
            assert_eq!(got.unwrap_err().to_string(), reason);
        } else {
            assert_eq!(got?["call"], first["call"]);
        }
        assert_eq!(checks.load(Ordering::SeqCst), attempts);
    }
    Ok(())
}

/// An account that moves between the look at it and the claim, as often as the test says.
struct Moving {
    db: Journal,
    s: Joined,
    moving: Joined,
    moves: Arc<std::sync::atomic::AtomicUsize>,
    _root: tempfile::TempDir,
}

impl Moving {
    async fn new() -> Result<Self> {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
        Joined::install_events(&db)?;
        let s = fixture_service(db.clone(), catalog_for("codex").await?, "fixture".into());
        parent(&s, "n-a").await?;
        let moves = Arc::new(AtomicUsize::new(0));
        let (left, writer, peer) = (moves.clone(), db.clone(), s.clone());
        let moving = s.clone().with_admission(move |_| {
            if left
                .try_update(SeqCst, SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                drop(account::adapter(
                    writer.clone(),
                    peer.clone(),
                    Store::default(),
                ));
            }
            service::join::StartGate::Open
        });
        Ok(Self {
            db,
            s,
            moving,
            moves,
            _root: root,
        })
    }
    fn moves(&self, n: usize) {
        self.moves.store(n, std::sync::atomic::Ordering::SeqCst);
    }
    fn calls(&self) -> Result<u64> {
        self.db
            .read_with(|tx| Ok(tx.query_row("SELECT count(*) FROM agent_calls", [], |r| r.get(0))?))
    }
    async fn go(&self, action: &str, args: Value, op: &str) -> Result<Value> {
        ask(&self.moving, "n-a", action, args, op, Limits::default()).await
    }
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_start_while_the_account_moves() -> Result<()> {
    use service::join::calls::Moved;
    let m = Moving::new().await?;
    // One move refuses the call and stores nothing. Then the same ID starts it.
    m.moves(1);
    let refused = m.go("calls.start", task("a"), "once").await;
    assert!(refused.unwrap_err().is::<Moved>());
    assert_eq!(m.calls()?, 0);
    let first = m.go("calls.start", task("a"), "once").await?;
    // What was accepted is never called "nothing was started".
    m.moves(1000);
    let again = m.go("calls.start", task("a"), "once").await?;
    assert_eq!(again["call"], first["call"]);
    assert_eq!(m.calls()?, 1);
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_cancel_accepted_before_the_account_moved() -> Result<()> {
    let m = Moving::new().await?;
    let call = m.go("calls.start", task("a"), "one").await?["call"].clone();
    let args = json!({"call":call});
    m.go("calls.cancel", args.clone(), "halt").await?;
    m.moves(1000);
    let again = m.go("calls.cancel", args, "halt").await?;
    assert_eq!(again["call"], call);
    Ok(())
}

/// A stop of the caller is the end of what its turn asked for. The worker has
/// the stop already or not; nothing that waits inside the service starts later.
#[tokio::test]
#[ignore = "staged session"]
async fn no_calls_start_after_an_accepted_stop_of_the_caller() -> Result<()> {
    for handed in [false, true] {
        let m = Moving::new().await?;
        let (s, db) = (&m.s, &m.db);
        delivered(db, s, "n-a")?;
        s.step("n-a", 1).await?;
        let work = json!({"tag":"prompt","session":"n-a","operation":"work","text":"task"});
        call(s, work).await?;
        let id = delivered(db, s, "n-a")?;
        s.step("n-a", 3).await?;
        receive(db, "n-a", 1, started(0, &id))?;
        s.follow("n-a", "w", 4).await?;
        m.moves(usize::MAX);
        let stop = async {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            let halt = json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"work"});
            call(s, halt).await?;
            if handed {
                delivered(db, s, "n-a")?;
                s.step("n-a", 5).await?;
            }
            let before = m.calls()?;
            m.moves(0);
            Ok::<_, anyhow::Error>(before)
        };
        let (answer, before) = tokio::join!(m.go("calls.start", task("a"), "one"), stop);
        assert_eq!(before?, 0);
        assert_eq!(m.calls()?, 0, "started after the stop: {answer:?}");
        assert!(answer.is_err());
    }
    Ok(())
}

/// A call whose start has not left, under a gate and a line that the test moves.
struct Waiting {
    db: Journal,
    s: Joined,
    gate: Arc<std::sync::Mutex<service::join::StartGate>>,
    line: Arc<std::sync::atomic::AtomicBool>,
    call: Value,
    _root: tempfile::TempDir,
}
impl Waiting {
    /// Created at 0, in a service that has looked at its calls since then.
    async fn new(online: bool) -> Result<Self> {
        use service::join::StartGate;
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("witness"))?;
        Joined::install_events(&db)?;
        let gate = Arc::new(std::sync::Mutex::new(StartGate::Open));
        let line = Arc::new(std::sync::atomic::AtomicBool::new(online));
        let (g, l) = (gate.clone(), line.clone());
        let s = fixture_service(db.clone(), catalog_for("codex").await?, "fixture".into())
            .with_admission(move |s| {
                // The caller runs. Only its child waits.
                if s == "n-a" {
                    StartGate::Open
                } else {
                    *g.lock().unwrap()
                }
            })
            .with_line(move || l.load(std::sync::atomic::Ordering::SeqCst));
        parent(&s, "n-a").await?;
        s.recover(0).await?;
        let call = ask(
            &s,
            "n-a",
            "calls.start",
            task("wait"),
            "one",
            Limits::default(),
        )
        .await?;
        Ok(Self {
            db,
            s,
            gate,
            line,
            call,
            _root: root,
        })
    }
    fn gate(&self, gate: service::join::StartGate) {
        *self.gate.lock().unwrap() = gate;
    }
    /// The state of the call after a look at this time.
    async fn at(&self, now: u64) -> Result<Value> {
        self.s.recover(now).await?;
        ask(
            &self.s,
            "n-a",
            "calls.get",
            json!({"call":self.call["call"]}),
            "read",
            Limits::default(),
        )
        .await
    }
    async fn failed(&self, now: u64, code: &str) -> Result<()> {
        let row = self.at(now).await?;
        assert_eq!(
            (&row["state"], &row["error"]),
            (&json!("failed"), &json!(code))
        );
        let text: String = self.db.read_with(|tx| {
            Ok(tx.query_row("SELECT notice_text FROM agent_calls", [], |r| r.get(0))?)
        })?;
        assert!(text.contains(&format!("failed, error {code}: ")), "{text}");
        assert!(
            self.s
                .reserve(self.call["child"].as_str().unwrap())?
                .is_none()
        );
        Ok(())
    }
}
const MINUTE: u64 = 60_000;

/// As `launch_time` of the old system: a wait with its own end does not count.
#[tokio::test]
#[ignore = "staged session"]
async fn calls_launch_limit_counts_from_the_end_of_a_hold_or_brake() -> Result<()> {
    use service::join::StartGate;
    for (gate, timed) in [
        (StartGate::CrashUntil(40 * MINUTE), false),
        (StartGate::Brake, false),
        (StartGate::AccountHold, true),
    ] {
        let w = Waiting::new(true).await?;
        if timed {
            // An account without a hold that needs a person.
            drop(account::adapter(
                w.db.clone(),
                w.s.clone(),
                Store::default(),
            ));
        }
        w.gate(gate);
        assert_eq!(w.at(9 * MINUTE).await?["state"], "open");
        assert_eq!(w.at(40 * MINUTE).await?["state"], "open");
        // What it waits for now does count, but only from here.
        w.gate(StartGate::LoginPending);
        assert_eq!(w.at(40 * MINUTE + 1000).await?["state"], "open");
        assert_eq!(w.at(50 * MINUTE).await?["state"], "open");
        w.failed(50 * MINUTE + 2000, "launch_timeout").await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged session"]
async fn calls_fail_at_once_after_a_lost_sign_in() -> Result<()> {
    use service::join::StartGate;
    let w = Waiting::new(true).await?;
    // Between a sign-in and its confirmation it only waits.
    w.gate(StartGate::LoginPending);
    assert_eq!(w.at(1000).await?["state"], "open");
    w.gate(StartGate::LoginLost);
    w.failed(2000, "authentication_required").await
}

/// A Machine that is away when the call is made fails it at once. One that
/// leaves later has ten minutes, over every restart.
#[tokio::test]
#[ignore = "staged session"]
async fn calls_wait_ten_minutes_for_a_machine_that_left() -> Result<()> {
    use std::sync::atomic::Ordering;
    let w = Waiting::new(false).await?;
    w.failed(1000, "machine_unavailable").await?;

    let w = Waiting::new(true).await?;
    w.line.store(false, Ordering::SeqCst);
    let row = w.at(9 * MINUTE).await?;
    assert_eq!(row["reason"], "Machine disconnected", "{row}");
    w.failed(10 * MINUTE + 1000, "launch_timeout").await?;

    // A call from before this service, of which nothing is stored: nobody knows
    // that it waited for a place, so its ten minutes begin anew once.
    let w = Waiting::new(true).await?;
    let line = w.line.clone();
    line.store(false, Ordering::SeqCst);
    let s = fixture_service(w.db.clone(), catalog_for("codex").await?, "fixture".into())
        .with_line(move || line.load(Ordering::SeqCst));
    let w = Waiting { s, ..w };
    assert_eq!(w.at(30 * MINUTE).await?["state"], "open");
    w.line.store(true, Ordering::SeqCst);
    assert_eq!(w.at(30 * MINUTE + 5000).await?["state"], "open");
    w.failed(40 * MINUTE + 2000, "launch_timeout").await
}
