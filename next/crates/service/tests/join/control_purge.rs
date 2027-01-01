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
