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
        v["file_view"] = json!(["fixture"]);
    })
    .await
}

impl Rig {
    async fn good(&mut self, op: &str, args: Value) -> Result<Value> {
        let said = self.apply(op, args).await?;
        ensure!(said["value"]["status"] == "accepted", "{op} {said}");
        Ok(said)
    }
    fn base(&self, session: &str) -> Value {
        json!([self.bases[session], self.bases[&format!("{session} all")]])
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

#[tasks::test]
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

#[tasks::test]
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

#[tasks::test]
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
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    // The second of three cannot be sent. Both answers name the first.
    for text in ["x1", "x2", "x3"] {
        r.good(text, on("drafts.add", TARGET, json!({"text":text})))
            .await?;
    }
    let ids: Vec<_> = r.draft_rows().await?.into_iter().map(|d| d.0).collect();
    r.restart(
        "UPDATE service_drafts SET body=CAST(replace(CAST(body AS TEXT),'x2','') AS BLOB)
         WHERE instr(CAST(body AS TEXT),'x2')>0",
    )
    .await?;
    let part = on("drafts.activate_all", TARGET, json!({}));
    let said = r.good("part", part.clone()).await?;
    assert_eq!(
        said["value"]["result"],
        json!({"activated":[ids[0]],"left":[ids[1],ids[2]]}),
        "{said}"
    );
    ensure!(said["value"]["error"].is_string(), "{said}");
    assert_eq!(r.apply("part", part.clone()).await?, said);
    r.until("the first was not sent", |r| r.texts(TARGET).len() == 5)
        .await?;
    // Now it is the first one, and nothing goes out.
    let said = r.bad("stuck", part.clone()).await?;
    assert_eq!(said["value"]["status"], "rejected", "{said}");
    assert_eq!(
        said["value"]["result"]["left"],
        json!([ids[1], ids[2]]),
        "{said}"
    );
    assert_eq!(r.apply("stuck", part).await?, said);
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    assert_eq!(r.texts(TARGET)[4..], ["x1"]);
    r.good("add-f", on("drafts.add", TARGET, json!({"text":"f"})))
        .await?;
    r.good("clear", on("drafts.clear", TARGET, json!({})))
        .await?;
    assert_eq!(r.draft_rows().await?, []);
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_session_is_cleared_repeated_and_narrowed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    let retry = on("sessions.retry", TARGET, json!({}));
    let busy = r.bad("busy", retry).await?;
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
    let retry = on("sessions.retry", TARGET, json!({}));
    let none = r.bad("none", retry).await?;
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

#[tasks::test]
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
        r.apply("copy", on("sessions.duplicate", TARGET, copy.clone()))
            .await?,
        copied
    );
    // Idle: with its changes. Otherwise as it was committed, or not at all.
    r.until("no worktree", |r| r.bases.contains_key(&id))
        .await?;
    assert_eq!(r.base(&id), json!([TARGET, null]));
    for (op, more, base) in [
        (
            "head",
            json!({"include_uncommitted":false}),
            json!([TARGET, false]),
        ),
        (
            "clean",
            json!({"copy_workspace":false}),
            json!([null, null]),
        ),
    ] {
        let mut body = json!({"provider":"codex"});
        body.as_object_mut()
            .context("no body")?
            .extend(more.as_object().context("no body")?.clone());
        let made = r
            .good(op, on("sessions.duplicate", TARGET, json!({"body":body})))
            .await?;
        let made = made["value"]["result"]["session_id"]
            .as_str()
            .context("no id")?
            .to_owned();
        r.until("no worktree", |r| r.bases.contains_key(&made))
            .await?;
        assert_eq!(r.base(&made), base, "{op}");
    }
    // Work that runs on after the turn still writes files.
    let work =
        json!({"event":"update","update":{"sessionUpdate":"cowboy_background_tasks","count":1}});
    r.ev(TARGET, work).await?;
    r.pump(1000).await?;
    let all = json!({"body":{"provider":"codex","include_uncommitted":true}});
    let all = r.bad("all", on("sessions.duplicate", TARGET, all)).await?;
    ensure!(all.to_string().contains("background work"), "{all}");
    let made = r
        .good("work", on("sessions.duplicate", TARGET, copy))
        .await?;
    let made = made["value"]["result"]["session_id"]
        .as_str()
        .context("no id")?
        .to_owned();
    r.until("no worktree", |r| r.bases.contains_key(&made))
        .await?;
    assert_eq!(r.base(&made), json!([TARGET, false]));
    let over =
        json!({"event":"update","update":{"sessionUpdate":"cowboy_background_tasks","count":0}});
    r.ev(TARGET, over).await?;
    r.pump(1000).await?;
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
    // Saved before it is known that the work goes elsewhere.
    let keep = json!({"body":{"text":"later"}});
    r.good("keep", on("drafts.add", TARGET, keep["body"].clone()))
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
    assert!(r.draft_rows().await?.is_empty(), "the draft stayed");
    r.host.stop().await
}

/// Links alone go with the next message, whoever of the two sends it, and
/// only once.
#[tasks::test]
#[ignore = "staged service"]
async fn links_alone_go_with_one_message() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let set = |revision: u64, sources: Value| {
        on(
            "sessions.context_set",
            TARGET,
            json!({"body":{"revision":revision,"sources":sources}}),
        )
    };
    let itself = r.bad("self", set(0, json!([TARGET]))).await?;
    ensure!(itself.to_string().contains("fresh agent"), "{itself}");
    r.good("link", set(0, json!(["n-a"]))).await?;
    let send = |text: &str| {
        on(
            "sessions.context_send",
            TARGET,
            json!({"body":{"revision":1,"text":text}}),
        )
    };
    let sent = r.good("one", send("first")).await?;
    assert_eq!(sent["value"]["result"]["destination"], TARGET);
    r.until("it was not sent", |r| r.texts(TARGET).len() == 2)
        .await?;
    let text = r.texts(TARGET)[1].to_owned();
    ensure!(
        text.starts_with("Linked session excerpts") && text.ends_with("first"),
        "{text}"
    );
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    // Nothing waits any more, and no agent is staged.
    r.bad("two", send("second")).await?;
    r.good("three", submit(TARGET, "third", json!({}))).await?;
    r.until("it was not sent", |r| r.texts(TARGET).len() == 3)
        .await?;
    assert_eq!(r.texts(TARGET)[2], "third");
    r.host.stop().await
}

/// The queue holds the message, or the drafts do, or the new agent got it.
#[tasks::test]
#[ignore = "staged service"]
async fn a_waiting_message_begins_the_new_agent_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    r.good("hold", on("sessions.pause", TARGET, json!({"paused":true})))
        .await?;
    let waits = r.good("waits", submit(TARGET, "go on", json!({}))).await?;
    let waits = waits["value"]["prompt"].clone();
    let next = json!({"body":{"revision":0,"sources":[],"next_agent":{"provider":"codex"}}});
    r.good("stage", on("sessions.context_set", TARGET, next))
        .await?;
    let send = |text: Value| {
        on(
            "sessions.context_send",
            TARGET,
            json!({"body":{"revision":1,"text":text,"consume_queued_id":waits}}),
        )
    };
    let other = r.bad("other", send(json!("something else"))).await?;
    ensure!(other.to_string().contains("changed before"), "{other}");
    ensure!(r.draft_rows().await?.is_empty());
    let sent = r.good("go", send(Value::Null)).await?;
    let to = sent["value"]["result"]["destination"]
        .as_str()
        .context("no id")?
        .to_owned();
    r.until("it did not start", |r| r.texts(&to).len() == 1)
        .await?;
    ensure!(r.texts(&to)[0].ends_with("go on"));
    assert_eq!(r.apply("go", send(Value::Null)).await?, sent);
    assert!(r.draft_rows().await?.is_empty(), "it is a draft as well");
    assert_eq!(r.texts(TARGET).len(), 1);
    r.host.stop().await
}

/// The page reads the newest wish from the session and never an older one. A
/// repeat of the same operation is no new wish.
#[tasks::test]
#[ignore = "staged service"]
async fn a_file_is_shown_to_the_person_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    let show = |path: &str, line: Value| {
        on(
            "sessions.review_open",
            TARGET,
            json!({"path":path,"line":line}),
        )
    };
    r.bad("up", show("../secret", json!(1))).await?;
    r.bad("zero", show("src/a.rs", json!(0))).await?;
    ensure!(r.hist(TARGET).await?["summary"]["shown"].is_null());
    let first = r.good("a", show("src/a.rs", json!(4))).await?;
    clock::sleep(Duration::from_secs(1)).await;
    r.good(
        "b",
        on("sessions.review_open", TARGET, json!({"path":"b.md"})),
    )
    .await?;
    let seen = r.hist(TARGET).await?["summary"]["shown"].clone();
    assert_eq!(
        (&seen["path"], &seen["line"]),
        (&json!("b.md"), &Value::Null)
    );
    assert_eq!(r.apply("a", show("src/a.rs", json!(4))).await?, first);
    assert_eq!(r.hist(TARGET).await?["summary"]["shown"], seen);
    r.host.stop().await
}

/// The worker has a message and has not said yet that its turn began. That is
/// not a doubt for a person, however the other session acts.
#[tasks::test]
#[ignore = "staged service"]
async fn a_message_on_its_way_is_no_doubt_for_a_person() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    r.lag = u64::MAX;
    r.good("one", submit(TARGET, "one", json!({}))).await?;
    r.until("it was not sent", |r| r.texts(TARGET).len() == 2)
        .await?;
    let retry = on("sessions.retry", TARGET, json!({}));
    let said = r.bad("retry", retry.clone()).await?;
    ensure!(said.to_string().contains("still works"), "{said}");
    ensure!(!said.to_string().contains("A person"), "{said}");
    let wait = r.good("two", submit(TARGET, "two", json!({}))).await?;
    let now = on(
        "queue.force_send",
        TARGET,
        json!({"id":wait["value"]["prompt"]}),
    );
    for (op, ask) in [("retry2", retry), ("now", now.clone())] {
        let said = r.bad(op, ask).await?;
        ensure!(said.to_string().contains("still works"), "{op} {said}");
        ensure!(!said.to_string().contains("A person"), "{op} {said}");
    }
    // As soon as the turn is there, the same is done.
    let id = r.prompts.last().context("no prompt")?.2.clone();
    r.ev(
        TARGET,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    r.good("later", now).await?;
    r.host.stop().await
}

/// Only what the agent got last is sent again, and only if it has no answer.
#[tasks::test]
#[ignore = "staged service"]
async fn a_message_that_the_agent_never_got_is_not_repeated() -> Result<()> {
    for way in ["clear", "remove", "withdraw", "edit", "draft"] {
        for answered in [true, false] {
            let root = tempfile::tempdir()?;
            let mut r = rig(root.path()).await?;
            r.person(
                json!({"tag":"prompt","session":TARGET,"operation":"mine","text":"never mind"}),
            )
            .await?;
            let one = json!({"id":"mine"});
            match way {
                "clear" => {
                    r.person(
                        json!({"tag":"clear","session":TARGET,"operation":"c","expected":["mine"]}),
                    )
                    .await?;
                }
                "withdraw" => {
                    r.person(
                        json!({"tag":"withdraw","session":TARGET,"operation":"w","prompt":"mine"}),
                    )
                    .await?;
                }
                "remove" => {
                    r.good("rm", on("queue.remove", TARGET, one)).await?;
                }
                "draft" => {
                    r.good("rm", on("queue.to_draft", TARGET, one)).await?;
                }
                _ => {
                    let text = json!({"id":"mine","text":"changed","content":[]});
                    r.good("ed", on("queue.edit", TARGET, text)).await?;
                    r.good("rm", on("queue.remove", TARGET, one)).await?;
                }
            }
            if answered {
                r.says(TARGET, "a full answer").await?;
                r.finish(TARGET, "EndTurn").await?;
            } else {
                r.finish(TARGET, "Error").await?;
            }
            r.pump(1500).await?;
            let retry = on("sessions.retry", TARGET, json!({}));
            let said = r.apply("again", retry).await?;
            r.pump(1000).await?;
            if answered {
                ensure!(
                    said.to_string().contains("no failed prompt"),
                    "{way} {said}"
                );
                assert_eq!(r.texts(TARGET), ["keep"], "{way}");
            } else {
                assert_eq!(said["value"]["status"], "accepted", "{way} {said}");
                assert_eq!(r.texts(TARGET), ["keep", "keep"], "{way}");
            }
            r.host.stop().await?;
        }
    }
    Ok(())
}

/// After End nobody knows what became of the message, and after a reset it is
/// not part of the conversation.
#[tasks::test]
#[ignore = "staged service"]
async fn an_ended_or_forgotten_message_is_not_repeated() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    r.finish(TARGET, "Error").await?;
    r.pump(1000).await?;
    let one = "(SELECT attempt FROM service_ops WHERE session='n-b' AND attempt IS NOT NULL)";
    r.restart(&format!(
        "DELETE FROM service_end WHERE attempt IN {one};
         UPDATE link_targets SET reviewed=1 WHERE id IN {one};
         UPDATE attempts SET outcome=CAST(json_object('tag','unknown') AS BLOB) WHERE attempt_id IN {one}"
    ))
    .await?;
    let retry = on("sessions.retry", TARGET, json!({}));
    let said = r.bad("ended", retry.clone()).await?;
    ensure!(said.to_string().contains("no failed prompt"), "{said}");
    r.host.stop().await?;

    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    r.finish(TARGET, "Error").await?;
    r.pump(1000).await?;
    r.good("new", on("sessions.reset", TARGET, json!({})))
        .await?;
    r.pump(1000).await?;
    let said = r.bad("reset", retry).await?;
    ensure!(said.to_string().contains("no failed prompt"), "{said}");
    assert_eq!(r.texts(TARGET), ["keep"]);
    r.host.stop().await
}

/// A long conversation costs no more than a short one, and the index goes on
/// where it stopped.
#[tasks::test]
#[ignore = "staged service"]
async fn a_long_conversation_is_read_from_its_end() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path()).await?;
    for n in 0..60 {
        let ids: Vec<_> = (0..10).map(|m| format!("h{n}-{m}")).collect();
        for id in &ids {
            r.person(
                json!({"tag":"prompt","session":TARGET,"operation":id,"text":format!("text {id}")}),
            )
            .await?;
        }
        r.person(
            json!({"tag":"clear","session":TARGET,"operation":format!("c{n}"),"expected":ids}),
        )
        .await?;
    }
    r.finish(TARGET, "Error").await?;
    r.pump(1500).await?;
    let ask = async |r: &mut Rig, name: &str, input: Value| -> Result<Value> {
        let args = json!({"name":name,"input":input,"selection":{"limit":200,"chars":4000,"describe":false}});
        Ok(r.ask("n-a", "", "control.read", args).await?["value"]["page"]["data"].clone())
    };
    let (mut before, mut all) = (Value::Null, Vec::new());
    loop {
        let mut query = json!({"limit":100});
        if !before.is_null() {
            query["before"] = before;
        }
        let part = ask(
            &mut r,
            "sessions.questions",
            json!({"session_id":TARGET,"query":query}),
        )
        .await?;
        let pages = part["pages"].as_array().context("no pages")?;
        ensure!(pages.len() <= 100);
        all.extend(pages.iter().cloned());
        before = part["next"].clone();
        if before.is_null() {
            break;
        }
    }
    assert_eq!(all.len(), 601);
    assert_eq!(all[0]["text"], "text h59-9");
    assert_eq!(all[600]["text"], "keep");
    for at in [0, 300, 600] {
        let one = json!({"session_id":TARGET,"page":all[at]["page"]});
        let one = ask(&mut r, "sessions.question", one).await?;
        assert_eq!(one["text"], all[at]["text"]);
    }
    r.good("again", on("sessions.retry", TARGET, json!({})))
        .await?;
    r.until("no repeat", |r| r.texts(TARGET).len() == 2).await?;
    assert_eq!(r.texts(TARGET), ["keep", "keep"]);
    r.host.stop().await
}
