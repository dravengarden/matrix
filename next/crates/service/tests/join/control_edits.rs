// What waits in another session, its drafts, its copies and its next agent,
// under the old names.
use super::*;

fn on(name: &str, session: &str, more: Value) -> Value {
    let mut input = more;
    input["session_id"] = json!(session);
    json!({"name":name,"input":input})
}

const FLAGS: &[&str] = &[
    "queue_control",
    "drafts",
    "draft_order",
    "schedule_draft",
    "agent_sessions",
    "session_replace",
    "delivery_policy",
    "clear_conversation",
    "fork",
    "fork_target",
    "create_context",
    "session_options",
    "hibernate",
    "session_reload",
];

async fn rig(root: &Path) -> Result<Rig> {
    pair(root, |v| {
        for flag in FLAGS {
            v[*flag] = json!(true);
        }
        v["agent_reach"] = json!(["fixture"]);
    })
    .await
}

impl Rig {
    async fn good(&mut self, op: &str, args: Value) -> Result<Value> {
        let said = self.apply(op, args).await?;
        ensure!(said["value"]["status"] == "accepted", "{op} {said}");
        Ok(said)
    }
    async fn bad(&mut self, op: &str, args: Value) -> Result<Value> {
        let said = self.apply(op, args).await?;
        ensure!(said["value"]["status"] != "accepted", "{op} {said}");
        Ok(said)
    }
    async fn draft_rows(&mut self) -> Result<Vec<(String, String)>> {
        let list = api(&self.host, &json!({"tag":"drafts","session":TARGET})).await?;
        Ok(list["items"]
            .as_array()
            .context("no drafts")?
            .iter()
            .map(|d| {
                let text = |key: &str| d[key].as_str().unwrap_or_default().to_owned();
                (text("id"), text("text"))
            })
            .collect())
    }
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_queue_is_edited_ordered_and_cleared() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    let mut waits = Vec::new();
    for text in ["one", "two", "three"] {
        let sent = r.good(text, submit(TARGET, text, json!({}))).await?;
        waits.push(
            sent["value"]["prompt"]
                .as_str()
                .context("no id")?
                .to_owned(),
        );
    }
    let edit = on(
        "queue.edit",
        TARGET,
        json!({"id":waits[0],"text":"first","content":[]}),
    );
    let edited = r.good("edit", edit.clone()).await?;
    r.bad(
        "no-content",
        on("queue.edit", TARGET, json!({"id":waits[0],"text":"x"})),
    )
    .await?;
    r.bad(
        "gone",
        on(
            "queue.edit",
            TARGET,
            json!({"id":"n-x","text":"x","content":[]}),
        ),
    )
    .await?;
    let order = json!({"order":[waits[2],waits[0],waits[1]]});
    r.good("order", on("queue.reorder", TARGET, order)).await?;
    r.bad(
        "half",
        on("queue.reorder", TARGET, json!({"order":[waits[2]]})),
    )
    .await?;
    r.restart("").await?;
    // The answer was lost.
    assert_eq!(r.apply("edit", edit).await?, edited);
    r.finish(TARGET, "EndTurn").await?;
    r.until("the queue did not go on", |r| r.texts(TARGET).len() == 2)
        .await?;
    assert_eq!(r.texts(TARGET), ["keep", "three"]);
    r.finish(TARGET, "EndTurn").await?;
    r.until("the queue did not go on", |r| r.texts(TARGET).len() == 3)
        .await?;
    assert_eq!(r.texts(TARGET)[2], "first");
    let clear = on("queue.clear", TARGET, json!({}));
    let cleared = r.good("clear", clear.clone()).await?;
    r.person(json!({"tag":"prompt","session":TARGET,"operation":"mine","text":"mine"}))
        .await?;
    assert_eq!(r.apply("clear", clear).await?, cleared);
    r.finish(TARGET, "EndTurn").await?;
    r.until("the queue did not go on", |r| r.texts(TARGET).len() == 4)
        .await?;
    assert_eq!(r.texts(TARGET)[3], "mine");
    assert_eq!(r.acts(TARGET)?, ["clear", "reorder", "replace"]);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_waiting_message_goes_before_the_others_or_now() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    let mut waits = Vec::new();
    for text in ["one", "two", "three"] {
        let sent = r.good(text, submit(TARGET, text, json!({}))).await?;
        waits.push(
            sent["value"]["prompt"]
                .as_str()
                .context("no id")?
                .to_owned(),
        );
    }
    r.good("next", on("queue.send", TARGET, json!({"id":waits[1]})))
        .await?;
    r.finish(TARGET, "EndTurn").await?;
    r.until("the queue did not go on", |r| r.texts(TARGET).len() == 2)
        .await?;
    assert_eq!(r.texts(TARGET)[1], "two");
    let own = on("queue.force_send", "n-a", json!({"id":"n-x"}));
    let own = r.bad("own", own).await?;
    assert_eq!(own["value"]["error"], "would_interrupt_caller");
    r.good(
        "now",
        on("queue.force_send", TARGET, json!({"id":waits[2]})),
    )
    .await?;
    r.finish(TARGET, "Cancelled").await?;
    r.until("it was not sent", |r| r.texts(TARGET).len() == 3)
        .await?;
    assert_eq!(r.texts(TARGET)[2], "three");
    let now = r.options(TARGET).await?;
    let revision = now["policy"]["revision"].as_u64().unwrap_or(0);
    let mode = |revision: u64| {
        on(
            "queue.policy_set",
            TARGET,
            json!({"mode":"next_turn","revision":revision}),
        )
    };
    r.good("mode", mode(revision)).await?;
    r.bad("stale", mode(revision)).await?;
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn drafts_are_kept_moved_timed_and_sent() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    for text in ["a", "b", "c", "d"] {
        r.good(text, on("drafts.add", TARGET, json!({"text":text})))
            .await?;
    }
    let rows = r.draft_rows().await?;
    assert_eq!(rows.len(), 4, "{rows:?}");
    let id = |text: &str| rows.iter().find(|r| r.1 == text).map(|r| r.0.clone());
    let (a, b, c, d) = (id("a"), id("b"), id("c"), id("d"));
    r.good(
        "edit",
        on(
            "drafts.edit",
            TARGET,
            json!({"id":a,"text":"A","content":[]}),
        ),
    )
    .await?;
    r.good("drop", on("drafts.remove", TARGET, json!({"id":d})))
        .await?;
    r.bad("again", on("drafts.remove", TARGET, json!({"id":d})))
        .await?;
    r.good(
        "order",
        on("drafts.reorder", TARGET, json!({"order":[c,a,b]})),
    )
    .await?;
    let texts: Vec<_> = r.draft_rows().await?.into_iter().map(|r| r.1).collect();
    assert_eq!(texts, ["c", "A", "b"]);
    r.good(
        "move",
        on("drafts.move", TARGET, json!({"id":b,"to_session":"n-a"})),
    )
    .await?;
    assert_eq!(r.draft_rows().await?.len(), 2);
    let none = on("drafts.move", TARGET, json!({"id":a,"to_session":"n-x"}));
    let none = r.apply("nowhere", none).await?;
    assert_eq!(none["error"]["code"], "not_found", "{none}");
    let later = json!({"id":a,"fire_at_ms":4_000_000_000_000_u64});
    r.good("time", on("drafts.schedule", TARGET, later)).await?;
    r.good("untime", on("drafts.unschedule", TARGET, json!({"id":a})))
        .await?;
    r.bad("empty", on("drafts.add", TARGET, json!({"text":" "})))
        .await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let send = on("drafts.activate", TARGET, json!({"id":c}));
    let sent = r.good("send", send.clone()).await?;
    r.until("the draft was not sent", |r| r.texts(TARGET).len() == 2)
        .await?;
    assert_eq!(r.apply("send", send).await?, sent);
    r.good("add-e", on("drafts.add", TARGET, json!({"text":"e"})))
        .await?;
    r.good("all", on("drafts.activate_all", TARGET, json!({})))
        .await?;
    for n in [3, 4] {
        r.finish(TARGET, "EndTurn").await?;
        r.until("the drafts were not sent", |r| r.texts(TARGET).len() == n)
            .await?;
    }
    assert_eq!(r.texts(TARGET), ["keep", "c", "A", "e"]);
    r.good("add-f", on("drafts.add", TARGET, json!({"text":"f"})))
        .await?;
    r.good("clear", on("drafts.clear", TARGET, json!({})))
        .await?;
    assert_eq!(r.draft_rows().await?, []);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_session_is_cleared_repeated_and_narrowed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    // Until the first prompt is settled it may still be of unknown outcome.
    let mut busy = Value::Null;
    for n in 0..20 {
        let retry = on("sessions.retry", TARGET, json!({}));
        busy = r.bad(&format!("busy{n}"), retry).await?;
        if busy.to_string().contains("still works") {
            break;
        }
        r.pump(250).await?;
    }
    ensure!(busy.to_string().contains("still works"), "{busy}");
    for name in ["sessions.reset", "sessions.retry"] {
        let own = r.bad(name, on(name, "n-a", json!({}))).await?;
        assert_eq!(own["value"]["error"], "would_interrupt_caller", "{own}");
    }
    r.finish(TARGET, "Error").await?;
    r.pump(1000).await?;
    let again = on("sessions.retry", TARGET, json!({}));
    let (id, sent) = r.calm("again", &again).await?;
    r.until("no repeat", |r| r.texts(TARGET).len() == 2).await?;
    assert_eq!(r.texts(TARGET), ["keep", "keep"]);
    assert_eq!(r.apply(&id, again).await?, sent);
    r.says(TARGET, "done").await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    // Until the end of the turn is settled it may still be of unknown outcome.
    let mut none = Value::Null;
    for n in 0..20 {
        let retry = on("sessions.retry", TARGET, json!({}));
        none = r.bad(&format!("none{n}"), retry).await?;
        if none.to_string().contains("no failed prompt") {
            break;
        }
        r.pump(500).await?;
    }
    ensure!(none.to_string().contains("no failed prompt"), "{none}");
    let wide = json!({"body":{"calls":{"max_per_turn":1000}}});
    let wide = r
        .apply("wide", on("tools.session_set", TARGET, wide))
        .await?;
    ensure!(wide["value"]["status"] != "accepted", "{wide}");
    let less = json!({"body":{"calls":{"enabled":false}}});
    r.good("less", on("tools.session_set", TARGET, less))
        .await?;
    let more = on("tools.session_set", TARGET, json!({"body":{}}));
    let more = r.apply("more", more).await?;
    assert_eq!(more["error"]["code"], "tools_widening_denied", "{more}");
    let all =
        json!({"name":"tools.defaults_set","input":{"provider":"codex","body":{"settings":null}}});
    let all = r.apply("all", all).await?;
    assert_eq!(all["error"]["code"], "tools_widening_denied", "{all}");
    let new = on("sessions.reset", TARGET, json!({}));
    let (id, done) = r.calm("new", &new).await?;
    assert_eq!(r.apply(&id, new).await?, done);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_session_is_copied_and_goes_on_with_another_agent() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    let fork = |body: Value| on("sessions.fork", TARGET, json!({"body":body}));
    r.bad("busy", fork(json!({}))).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let both = r
        .bad(
            "both",
            fork(json!({"message_id":"x","latest_completed":true})),
        )
        .await?;
    ensure!(both.to_string().contains("latest_completed"), "{both}");
    let copy = json!({"body":{"provider":"codex"}});
    let copied = r
        .good("copy", on("sessions.duplicate", TARGET, copy.clone()))
        .await?;
    let id = copied["value"]["result"]["session_id"]
        .as_str()
        .context("no id")?
        .to_owned();
    ensure!(r.hist(&id).await?["summary"].is_object());
    assert_eq!(
        r.apply("copy", on("sessions.duplicate", TARGET, copy))
            .await?,
        copied
    );
    let dirty = json!({"body":{"provider":"codex","copy_workspace":true}});
    r.bad("dirty", on("sessions.duplicate", TARGET, dirty))
        .await?;
    let stage = |revision: u64, next: Value| {
        on(
            "sessions.context_set",
            TARGET,
            json!({"body":{"revision":revision,"sources":[],"next_agent":next}}),
        )
    };
    let set = r
        .apply("stage", stage(0, json!({"provider":"codex"})))
        .await?;
    ensure!(set["value"]["status"] == "accepted", "{set}");
    r.bad("stale", stage(7, json!({"provider":"codex"})))
        .await?;
    let send = json!({"body":{"revision":1,"text":"go on"}});
    let sent = r
        .apply("go", on("sessions.context_send", TARGET, send))
        .await?;
    ensure!(sent["value"]["status"] == "accepted", "{sent}");
    let to = sent["value"]["result"]["destination"]
        .as_str()
        .context("no id")?
        .to_owned();
    r.until("it did not start", |r| r.texts(&to).len() == 1)
        .await?;
    r.host.stop().await
}
