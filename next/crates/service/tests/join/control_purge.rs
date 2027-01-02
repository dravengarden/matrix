// Permanent deletion by a session: only from the Trash, never beyond its reach,
// and never itself.
use super::*;

async fn rig(root: &Path, all: bool) -> Result<Rig> {
    pair(root, |v| {
        for flag in [
            "agent_sessions",
            "trash",
            "trash_children",
            "delete_permanently",
            "folders",
            "folder_trash",
            "fork",
            "fork_target",
            "create_context",
            "session_replace",
            "session_options",
            "session_reload",
            "hibernate",
            "queue_control",
        ] {
            v[flag] = json!(true);
        }
        v["agent_reach"] = if all { json!(["fixture"]) } else { json!([]) };
    })
    .await
}

fn of(name: &str, input: Value) -> Value {
    json!({"name":format!("sessions.{name}"),"input":input})
}
fn these(name: &str, sessions: &[&str]) -> Value {
    of(name, json!({"session_ids":sessions}))
}
fn status(said: &Value) -> &str {
    let value = &said["value"];
    said["error"]["code"]
        .as_str()
        .or(value["error"].as_str())
        .or(value["status"].as_str())
        .unwrap_or("none")
}

impl Rig {
    async fn there(&mut self, session: &str) -> Result<bool> {
        let ask = json!({"tag":"list"});
        let list = api(&self.host, &ask).await?.to_string();
        Ok(list.contains(&format!("\"{session}\"")))
    }
    /// The same order while a worker still ends and its account still hears.
    async fn while_it_answers(&mut self, op: &str, args: Value) -> Result<Value> {
        let g = self.grants["n-a"].clone();
        let mut ask = invoke("control.apply", args);
        ask["operation"] = json!(op);
        self.n += 1;
        let id = format!("long-{}", self.n);
        let frame = json!({"type":"event","event":{"event":"managed_call","request_id":id,"grant":g,"action":ask}});
        self.ws
            .send(Message::Text(frame.to_string().into()))
            .await?;
        let begun = std::time::Instant::now();
        for _ in 0..120 {
            if let Err(error) = self.pump(250).await {
                anyhow::bail!("{op} after {:?}: {error}", begun.elapsed());
            }
            if let Some(answer) = self.replies.remove(&id) {
                return Ok(answer);
            }
        }
        anyhow::bail!("no answer to {op}")
    }
}

#[tokio::test]
#[ignore = "staged service"]
async fn what_lies_in_the_trash_is_deleted_for_good() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), false).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    for (op, args, why) in [
        ("own", these("purge", &["n-a"]), "would_interrupt_caller"),
        (
            "self",
            of("delete", json!({"session_id":"n-a"})),
            "would_interrupt_caller",
        ),
        ("none", these("purge", &["n-none"]), "not_found"),
        ("nothing", these("purge", &[]), "machine_scope_denied"),
        (
            "folder",
            of("purge", json!({"session_ids":[TARGET],"folder_ids":["f"]})),
            "machine_scope_denied",
        ),
    ] {
        let said = r.apply(op, args).await?;
        assert_eq!(status(&said), why, "{op} {said}");
    }
    let live = r
        .while_it_answers("live", these("purge", &[TARGET]))
        .await?;
    assert_eq!(live["value"]["status"], "rejected", "{live}");
    assert_eq!(
        live["value"]["message"], "Only items in Trash can be deleted permanently",
        "{live}"
    );
    ensure!(r.there(TARGET).await?);
    let moved = r.apply("trash", these("trash", &[TARGET])).await?;
    assert_eq!(status(&moved), "accepted", "{moved}");
    let mut gone = Value::Null;
    for n in 0..4 {
        let op = format!("purge{n}");
        gone = r.while_it_answers(&op, these("purge", &[TARGET])).await?;
        if status(&gone) == "accepted" {
            // The same operation answers the same again.
            let again = r.apply(&op, these("purge", &[TARGET])).await?;
            assert_eq!(again, gone);
            break;
        }
    }
    assert_eq!(status(&gone), "accepted", "{gone}");
    ensure!(!r.there(TARGET).await? && r.there("n-a").await?);
    let after = r.apply("after", these("purge", &[TARGET])).await?;
    assert_eq!(status(&after), "not_found", "{after}");
    // The service dies and starts again; the session stays gone.
    r.host.child.kill().await?;
    r.host = Process::start_with(&r.cfg, Path::new(BIN)).await?;
    ensure!(!r.there(TARGET).await?);
    r.host.stop().await
}

/// A batch goes together, a folder with what lies in it, and a session that
/// works stays.
#[tokio::test]
#[ignore = "staged service"]
async fn a_folder_and_a_batch_go_whole() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), true).await?;
    let works = of("delete", json!({"session_id":TARGET}));
    let works = r.while_it_answers("works", works).await?;
    assert_eq!(works["value"]["status"], "rejected", "{works}");
    ensure!(r.there(TARGET).await?);
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let person = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    for (n, change) in [
        json!({"tag":"create","id":"f-one","name":"One"}),
        json!({"tag":"create","id":"f-two","name":"Two","parent":"f-one"}),
        json!({"tag":"file","sessions":[TARGET],"folder":"f-two"}),
    ]
    .into_iter()
    .enumerate()
    {
        let body = json!({"operation":format!("folder-{n}"),"change":change}).to_string();
        let (code, text) = r.host.request("/v1/folders", Some(&body), &person).await?;
        ensure!(code == 200, "{code} {text}");
    }
    let folder = |name: &str| of(name, json!({"folder_ids":["f-one"]}));
    let early = r.while_it_answers("early", folder("purge")).await?;
    assert_eq!(early["value"]["status"], "rejected", "{early}");
    let moved = r.apply("trash", folder("trash")).await?;
    assert_eq!(status(&moved), "accepted", "{moved}");
    let mut gone = Value::Null;
    for n in 0..4 {
        gone = r
            .while_it_answers(&format!("purge{n}"), folder("purge"))
            .await?;
        if status(&gone) == "accepted" {
            break;
        }
    }
    assert_eq!(status(&gone), "accepted", "{gone}");
    ensure!(!r.there(TARGET).await?);
    let (_, folders) = r.host.request("/v1/folders", None, &person).await?;
    ensure!(
        !folders.contains("f-one") && !folders.contains("f-two"),
        "{folders}"
    );
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_session_is_deleted_past_the_trash() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), false).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let gone = of("delete", json!({"session_id":TARGET}));
    let gone = r.while_it_answers("gone", gone).await?;
    assert_eq!(status(&gone), "accepted", "{gone}");
    if gone["value"]["result"]["in_trash"] == true {
        let rest = r
            .while_it_answers("rest", these("purge", &[TARGET]))
            .await?;
        assert_eq!(status(&rest), "accepted", "{gone} {rest}");
    }
    ensure!(!r.there(TARGET).await?);
    r.host.stop().await
}

/// The link gives up after eight seconds, so the reason has to be there before.
const HEARD: Duration = Duration::from_millis(7500);

impl Rig {
    async fn in_time(&mut self, op: &str, args: Value) -> Result<Value> {
        let begun = std::time::Instant::now();
        let said = self.while_it_answers(op, args).await?;
        ensure!(begun.elapsed() < HEARD, "{op} {:?} {said}", begun.elapsed());
        ensure!(said["state"] == "ok", "{op} {said}");
        Ok(said)
    }
    fn count(&self, sql: &str) -> Result<u64> {
        let path = self.cfg.parent().context("no root")?;
        let db = rusqlite::Connection::open(path.join("ledger/ledger.sqlite"))?;
        Ok(db.query_row(sql, [], |r| r.get(0))?)
    }
    async fn at_rest(&mut self) -> Result<()> {
        self.finish(TARGET, "EndTurn").await?;
        self.pump(1200).await
    }
    async fn changed(&mut self, sql: &str) -> Result<()> {
        self.host.child.kill().await?;
        self.ledger(sql)?;
        self.host = Process::start_with(&self.cfg, Path::new(BIN)).await?;
        self.join(&["n-a"]).await
    }
}

const BIN_ROWS: &str = "SELECT count(*) FROM service_trash";

#[tokio::test]
#[ignore = "staged service"]
async fn a_waiting_prompt_keeps_its_session_where_it_is() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), false).await?;
    r.at_rest().await?;
    r.person(json!({"tag":"pause","session":TARGET,"operation":"p","paused":true}))
        .await?;
    r.person(json!({"tag":"prompt","session":TARGET,"operation":"own","text":"precious"}))
        .await?;
    r.pump(500).await?;
    let said = r
        .in_time("del", of("delete", json!({"session_id":TARGET})))
        .await?;
    assert_eq!(said["value"]["status"], "rejected", "{said}");
    ensure!(said.to_string().contains("queue.clear"), "{said}");
    assert_eq!(r.count(BIN_ROWS)?, 0);
    // Already in the Trash, it hears the reason in time too.
    let moved = r.apply("trash", these("trash", &[TARGET])).await?;
    assert_eq!(status(&moved), "accepted", "{moved}");
    for (op, args) in [
        ("purge", these("purge", &[TARGET])),
        ("again", of("delete", json!({"session_id":TARGET}))),
    ] {
        let said = r.in_time(op, args).await?;
        assert_eq!(said["value"]["status"], "rejected", "{said}");
        ensure!(said.to_string().contains("prompts are waiting"), "{said}");
    }
    let back = r.apply("back", these("restore", &[TARGET])).await?;
    assert_eq!(status(&back), "accepted", "{back}");
    r.person(json!({"tag":"pause","session":TARGET,"operation":"q","paused":false}))
        .await?;
    r.until("the prompt is gone", |r| {
        r.texts(TARGET).contains(&"precious")
    })
    .await?;
    // The way out that the answer names is open to the agent.
    r.at_rest().await?;
    r.person(json!({"tag":"pause","session":TARGET,"operation":"r","paused":true}))
        .await?;
    r.person(json!({"tag":"prompt","session":TARGET,"operation":"two","text":"two"}))
        .await?;
    r.pump(500).await?;
    let gone = json!({"name":"queue.clear","input":{"session_id":TARGET}});
    let gone = r.apply("clear", gone).await?;
    assert_eq!(status(&gone), "accepted", "{gone}");
    let gone = r
        .in_time("gone", of("delete", json!({"session_id":TARGET})))
        .await?;
    assert_eq!(status(&gone), "accepted", "{gone}");
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_slow_worker_is_told_in_time_and_a_restored_session_is_not_in_the_trash() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), false).await?;
    r.at_rest().await?;
    r.holds = true;
    let said = r
        .in_time("slow", of("delete", json!({"session_id":TARGET})))
        .await?;
    assert_eq!(said["value"]["status"], "accepted", "{said}");
    assert_eq!(said["value"]["result"]["in_trash"], true, "{said}");
    r.person(json!({"tag":"restore_shown","session":TARGET,"operation":"back"}))
        .await?;
    r.asleep(TARGET.into()).await?;
    r.pump(1000).await?;
    assert_eq!(r.count(BIN_ROWS)?, 0);

    // A person takes it back while the deletion still waits for the worker.
    r.person(create("n-c")).await?;
    r.until("no start", |r| !r.texts("n-c").is_empty()).await?;
    r.finish("n-c", "EndTurn").await?;
    r.pump(1200).await?;
    let grant = r.grants["n-a"].clone();
    let mut ask = invoke("control.apply", of("delete", json!({"session_id":"n-c"})));
    ask["operation"] = json!("taken");
    let frame = json!({"type":"event","event":{"event":"managed_call","request_id":"taken","grant":grant,"action":ask}});
    r.ws.send(Message::Text(frame.to_string().into())).await?;
    for _ in 0..30 {
        r.pump(100).await?;
        if r.count(BIN_ROWS)? == 1 {
            break;
        }
    }
    r.person(json!({"tag":"restore_shown","session":"n-c","operation":"mine"}))
        .await?;
    for _ in 0..80 {
        r.pump(100).await?;
        if r.replies.contains_key("taken") {
            break;
        }
    }
    let said = r.replies.remove("taken").context("no answer")?;
    assert_eq!(said["value"]["status"], "rejected", "{said}");
    ensure!(said.to_string().contains("was restored"), "{said}");
    ensure!(r.there("n-c").await?);
    assert_eq!(r.count(BIN_ROWS)?, 0);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_batch_that_reaches_outside_names_that_reason() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), false).await?;
    r.at_rest().await?;
    r.person(create("n-c")).await?;
    r.until("no start", |r| !r.texts("n-c").is_empty()).await?;
    r.finish("n-c", "EndTurn").await?;
    r.pump(1000).await?;
    for session in [TARGET, "n-c"] {
        r.person(json!({"tag":"trash","session":session,"operation":format!("bin-{session}")}))
            .await?;
    }
    r.pump(1500).await?;
    r.changed(
        "UPDATE service_projects SET machine='elsewhere' WHERE session='n-c';
         INSERT OR REPLACE INTO service_trash_children SELECT 'n-c',
         (SELECT version FROM service_trash_moves WHERE session='n-c'),
         (SELECT version FROM service_trash_moves WHERE session='n-b');",
    )
    .await?;
    for (op, args) in [
        ("purge", these("purge", &[TARGET])),
        ("delete", of("delete", json!({"session_id":TARGET}))),
    ] {
        let said = r.in_time(op, args).await?;
        assert_eq!(status(&said), "machine_scope_denied", "{op} {said}");
    }
    let many: Vec<_> = (0..1001).map(|n| format!("n-{n}")).collect();
    let many = r
        .apply("many", of("purge", json!({"session_ids":many})))
        .await?;
    assert_eq!(status(&many), "invalid_argument", "{many}");
    assert_eq!(r.count(BIN_ROWS)?, 2);
    r.host.stop().await
}

/// As in the old Matrix, a deletion takes the sessions of its calls along. An
/// open call does not keep the session out of the Trash, and the answer says
/// what clears it.
#[tokio::test]
#[ignore = "staged service"]
async fn a_deleted_session_takes_its_finished_calls_along() -> Result<()> {
    for (state, rest) in [
        ("finished", "3,'done','dropped'"),
        ("open", "NULL,NULL,'none'"),
    ] {
        let root = tempfile::tempdir()?;
        let mut r = rig(root.path(), false).await?;
        r.at_rest().await?;
        r.person(create("n-c")).await?;
        r.until("no start", |r| !r.texts("n-c").is_empty()).await?;
        r.finish("n-c", "EndTurn").await?;
        r.pump(1000).await?;
        for session in [TARGET, "n-c"] {
            r.person(
                json!({"tag":"hibernate","session":session,"operation":format!("h-{session}")}),
            )
            .await?;
        }
        r.pump(1500).await?;
        r.changed(&format!(
            "INSERT INTO agent_calls VALUES('k','n-b','n-c','d',NULL,NULL,'task','scope','n-c','n-b','t',1,'{state}',{rest})"
        ))
        .await?;
        let said = r
            .in_time("delete", of("delete", json!({"session_id":TARGET})))
            .await?;
        assert_eq!(status(&said), "accepted", "{state} {said}");
        if state == "finished" {
            if said["value"]["result"]["in_trash"] == true {
                let rest = r.in_time("rest", these("purge", &[TARGET])).await?;
                assert_eq!(status(&rest), "accepted", "{said} {rest}");
            }
            ensure!(!r.there(TARGET).await? && !r.there("n-c").await?);
        } else {
            assert_eq!(said["value"]["result"]["in_trash"], true, "{said}");
            let kept = r.in_time("kept", these("purge", &[TARGET])).await?;
            assert_eq!(kept["value"]["status"], "rejected", "{kept}");
            ensure!(kept.to_string().contains("move that one first"), "{kept}");
            ensure!(kept.to_string().contains("sessions."), "{kept}");
            let child = of("delete", json!({"session_id":"n-c"}));
            let child = r.in_time("child", child).await?;
            assert_eq!(status(&child), "accepted", "{child}");
            let kept = r.in_time("both", these("purge", &[TARGET, "n-c"])).await?;
            assert_eq!(kept["value"]["status"], "rejected", "{kept}");
            ensure!(kept.to_string().contains("call between"), "{kept}");
            assert_eq!(r.count(BIN_ROWS)?, 2);
        }
        r.host.stop().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_folder_with_a_draft_says_that_the_draft_keeps_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), true).await?;
    r.at_rest().await?;
    let person = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let body =
        json!({"operation":"f","change":{"tag":"create","id":"f-one","name":"One"}}).to_string();
    let (code, text) = r.host.request("/v1/folders", Some(&body), &person).await?;
    ensure!(code == 200, "{code} {text}");
    let doc = json!({"id":"d","kind":"document","title":"t","parent_id":"f-one","body":"b","revision":3,
        "body_revision":1,"metadata_revision":1,"updated_at_ms":5,"deleted":false});
    r.changed(&format!(
        "INSERT INTO library_documents SELECT json_extract(CAST(registration AS TEXT),'$.owner.Person'),
         'd',CAST('{doc}' AS BLOB),CAST('{doc}' AS BLOB) FROM service_sessions WHERE session='{TARGET}'"
    ))
    .await?;
    let folder = |name: &str| of(name, json!({"folder_ids":["f-one"]}));
    let moved = r.apply("trash", folder("trash")).await?;
    assert_eq!(status(&moved), "accepted", "{moved}");
    let said = r.in_time("purge", folder("purge")).await?;
    assert_eq!(said["value"]["status"], "rejected", "{said}");
    ensure!(said.to_string().contains("still holds drafts"), "{said}");
    assert_eq!(r.count("SELECT count(*) FROM library_documents")?, 1);
    r.host.stop().await
}
