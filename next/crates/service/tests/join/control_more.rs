// The rest of the old control catalogue that sessions used: what waits, a
// pause, a new worker, the Trash, the title and the choices for a new session.
use super::*;

fn on(name: &str, session: &str, more: Value) -> Value {
    let mut input = more;
    input["session_id"] = json!(session);
    json!({"name":name,"input":input})
}

impl Rig {
    async fn help(&mut self, topic: &str) -> Result<Value> {
        let code = format!("return await cowboy.api.help({});", json!(topic));
        let g = self.grants["n-a"].clone();
        let ask = json!({"kind":"agent_read","language":"js","code":code});
        self.raw(g, ask).await
    }
    async fn lookup(&mut self, name: &str, input: Value) -> Result<Value> {
        let args = json!({"name":name,"input":input,"selection":{"describe":false}});
        self.ask("n-a", "", "control.read", args).await
    }
    /// It is accepted at once, also around the start and the end of a turn,
    /// when the worker has a message and its outcome is not settled yet.
    pub(super) async fn calm(&mut self, op: &str, ask: &Value) -> Result<(String, Value)> {
        let said = self.apply(op, ask.clone()).await?;
        ensure!(said["value"]["status"] == "accepted", "{op}: {said}");
        Ok((op.to_owned(), said))
    }
    async fn drafts(&mut self, session: &str) -> Result<usize> {
        let list = api(&self.host, &json!({"tag":"drafts","session":session})).await?;
        list["items"].as_array().map(Vec::len).context("no drafts")
    }
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_waiting_message_is_taken_back_or_kept_as_a_draft() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in ["queue_control", "drafts", "agent_sessions"] {
            v[flag] = json!(true);
        }
    })
    .await?;
    let mut waits = Vec::new();
    for text in ["one", "two", "three"] {
        let sent = r.apply(text, submit(TARGET, text, json!({}))).await?;
        waits.push(sent["value"]["prompt"].clone());
    }
    let drop = on("queue.remove", TARGET, json!({"id":waits[0]}));
    let gone = r.apply("drop", drop.clone()).await?;
    assert_eq!(gone["value"]["status"], "accepted", "{gone}");
    let none = on("queue.remove", TARGET, json!({"id":"n-none"}));
    let none = r.apply("none", none).await?;
    assert_eq!(none["value"]["status"], "rejected", "{none}");
    let wrong = on("queue.remove", TARGET, json!({"id":waits[1],"text":"x"}));
    let wrong = r.apply("wrong", wrong).await?;
    assert_eq!(wrong["value"]["status"], "rejected", "{wrong}");
    let keep = on("queue.to_draft", TARGET, json!({"id":waits[1]}));
    let kept = r.apply("keep", keep.clone()).await?;
    assert_eq!(kept["value"]["status"], "accepted", "{kept}");
    r.restart("").await?;
    // The answers were lost.
    assert_eq!(r.apply("drop", drop).await?, gone);
    assert_eq!(r.apply("keep", keep).await?, kept);
    r.finish(TARGET, "EndTurn").await?;
    r.until("the queue did not go on", |r| r.texts(TARGET).len() == 2)
        .await?;
    ensure!(r.texts(TARGET) == ["keep", "three"], "{:?}", r.prompts);
    ensure!(r.drafts(TARGET).await? == 1);
    let acts = r.acts(TARGET)?;
    ensure!(acts == ["withdraw", "withdraw"], "{acts:?}");
    // The history names who did it.
    let mine = json!({"tag":"prompt","session":TARGET,"operation":"mine","text":"mine"});
    r.person(mine).await?;
    r.person(json!({"tag":"withdraw","session":TARGET,"operation":"back","prompt":"mine"}))
        .await?;
    let items = r.hist(TARGET).await?["items"].clone();
    let why = |id: &Value| {
        let mut items = items.as_array().into_iter().flatten();
        items
            .find(|i| i["prompt"] == *id)
            .map(|i| i["state"]["reason"].clone())
    };
    assert_eq!(
        why(&waits[0]),
        Some(json!("Removed from the queue by an agent."))
    );
    assert_eq!(why(&waits[1]), Some(json!("Moved to drafts by an agent.")));
    let mine = why(&json!("mine"));
    assert_eq!(mine, Some(json!("Removed from the queue by a person.")));
    // The receipt of a message, by the session that it went to.
    let read = json!({"session_id":TARGET,"operation":"three"});
    let read = r.lookup("queue.delivery_receipt", read).await?;
    assert_eq!(read["value"]["page"]["data"]["prompt"], waits[2], "{read}");
    let other = json!({"session_id":"n-a","operation":"three"});
    let other = r.lookup("queue.delivery_receipt", other).await?;
    assert_eq!(other["error"]["code"], "not_found", "{other}");
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_session_pauses_a_queue_and_lets_it_go_on() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in ["queue_control", "agent_sessions"] {
            v[flag] = json!(true);
        }
    })
    .await?;
    let hold = on("sessions.pause", TARGET, json!({"paused":true}));
    let held = r.apply("hold", hold.clone()).await?;
    assert_eq!(held["value"]["status"], "accepted", "{held}");
    ensure!(r.options(TARGET).await?["paused"] == true);
    let twice = r.apply("twice", hold.clone()).await?;
    assert_eq!(twice["value"]["status"], "accepted", "{twice}");
    r.apply("later", submit(TARGET, "later", json!({}))).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let bad = on("sessions.pause", TARGET, json!({"paused":"yes"}));
    let bad = r.apply("bad", bad).await?;
    assert_eq!(bad["value"]["status"], "rejected", "{bad}");
    r.pump(1000).await?;
    ensure!(r.texts(TARGET) == ["keep"], "{:?}", r.prompts);
    let on_again = on("sessions.pause", TARGET, json!({"paused":false}));
    r.calm("go", &on_again).await?;
    r.until("the queue did not go on", |r| r.texts(TARGET).len() == 2)
        .await?;
    // Nothing is held any more, and the running turn is left alone.
    r.calm("none", &on_again).await?;
    // A pause of the running turn is lifted before the turn ends.
    for (op, paused) in [("hold2", true), ("go2", false)] {
        let change = on("sessions.pause", TARGET, json!({"paused":paused}));
        r.calm(op, &change).await?;
        ensure!(r.options(TARGET).await?["paused"] == paused);
    }
    r.restart("").await?;
    // The answer was lost. The queue went on since then.
    assert_eq!(r.apply("hold", hold).await?, held);
    ensure!(r.options(TARGET).await?["paused"] == false);
    let acts = r.acts(TARGET)?;
    ensure!(acts == ["pause", "pause", "pause", "resume"], "{acts:?}");
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_session_gets_a_new_worker_a_title_and_its_model() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in [
            "agent_sessions",
            "hibernate",
            "session_reload",
            "rename",
            "session_options",
        ] {
            v[flag] = json!(true);
        }
    })
    .await?;
    let help = r
        .ask(
            "n-a",
            "",
            "control.describe",
            json!({"name":"sessions.reload"}),
        )
        .await?
        .to_string();
    ensure!(
        help.contains("While a newer provider release is installed"),
        "{help}"
    );
    let fresh = on("sessions.reload", TARGET, json!({}));
    let busy = r.apply("busy", fresh.clone()).await?;
    assert_eq!(busy["value"]["http_status"], 409, "{busy}");
    let own = r
        .apply("own", on("sessions.reload", "n-a", json!({})))
        .await?;
    assert_eq!(own["value"]["error"], "would_interrupt_caller", "{own}");
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let sent = r.apply("fresh", fresh.clone()).await?;
    assert_eq!(sent["value"]["http_status"], 202, "{sent}");
    r.until("no new worker", |r| r.starts.len() == 3).await?;
    r.pump(1000).await?;
    assert_eq!(r.apply("fresh", fresh).await?, sent);
    r.pump(1000).await?;
    ensure!(r.starts.len() == 3 && r.slept == [TARGET]);

    let name = on("sessions.rename", TARGET, json!({"title":"A new title"}));
    let named = r.apply("name", name.clone()).await?;
    assert_eq!(named["value"]["status"], "accepted", "{named}");
    ensure!(r.hist(TARGET).await?["summary"]["title"] == "A new title");
    r.person(json!({"tag":"rename","session":TARGET,"operation":"mine","title":"Mine"}))
        .await?;
    assert_eq!(r.apply("name", name).await?, named);
    ensure!(r.hist(TARGET).await?["summary"]["title"] == "Mine");
    let empty = on("sessions.rename", TARGET, json!({"title":" "}));
    let empty = r.apply("empty", empty).await?;
    assert_eq!(empty["value"]["status"], "rejected", "{empty}");
    let broken = on("sessions.rename", TARGET, json!({"title":"two\nlines"}));
    let broken = r.apply("broken", broken).await?;
    let said = broken["value"]["error"].as_str().unwrap_or_default();
    ensure!(
        said.starts_with("invalid_argument") && said.contains("line break"),
        "{broken}"
    );

    let effort = |value: &str| {
        let more = json!({"config_id":"reasoning_effort","value":value});
        on("sessions.configure", TARGET, more)
    };
    let set = r.apply("set", effort("high")).await?;
    assert_eq!(set["value"]["status"], "accepted", "{set}");
    // What costs more than high is for a person, as for a new session.
    let most = r.apply("most", effort("max")).await?;
    assert_eq!(
        most["error"]["code"], "astra_max_approval_required",
        "{most}"
    );
    // The size of the context in the name of the model changes nothing.
    let wide = json!({"config_id":"model","value":"gpt-6.3-astra[1m]"});
    let wide = r
        .apply("wide", on("sessions.configure", TARGET, wide))
        .await?;
    assert_eq!(wide["value"]["status"], "accepted", "{wide}");
    let most = r.apply("most-wide", effort("xhigh")).await?;
    assert_eq!(
        most["error"]["code"], "astra_max_approval_required",
        "{most}"
    );
    let old = json!({"config_id":"model","value":"gpt-6.2-codex"});
    let old = r
        .apply("old", on("sessions.configure", TARGET, old))
        .await?;
    assert_eq!(old["error"]["code"], "model_retired", "{old}");
    let mode = json!({"config_id":"mode","value":"full-access"});
    let mode = r
        .apply("mode", on("sessions.configure", TARGET, mode))
        .await?;
    assert_eq!(mode["value"]["status"], "rejected", "{mode}");
    // Back: both at once what the worker still has, and only once.
    let options = json!([{"id":"model","currentValue":"gpt-6.3-astra"},
        {"id":"reasoning_effort","currentValue":"medium"}]);
    r.ev(TARGET, json!({"event":"config_options","options":options}))
        .await?;
    r.pump(300).await?;
    let back = on("sessions.config_revert_restore", TARGET, json!({}));
    let set = r.apply("back", back.clone()).await?;
    assert_eq!(set["value"]["status"], "accepted", "{set}");
    let now = &r.hist(TARGET).await?["summary"]["options"];
    for option in now.as_array().context("options")? {
        ensure!(option["currentValue"] == option["nextValue"], "{now}");
    }
    assert_eq!(r.apply("back", back.clone()).await?, set);
    let none = r.apply("none-back", back).await?;
    assert_eq!(none["value"]["status"], "rejected", "{none}");
    let acts = r.acts(TARGET)?;
    let set = ["set_option"; 4];
    ensure!(
        acts == [&["hibernate", "rename", "resume"][..], &set].concat(),
        "{acts:?}"
    );
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn settings_do_not_go_back_while_a_message_is_prepared() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in ["agent_sessions", "session_options", "queue_control"] {
            v[flag] = json!(true);
        }
    })
    .await?;
    let options = |model: &str, effort: &str| {
        json!({"event":"config_options","options":[
        {"id":"model","currentValue":model},{"id":"reasoning_effort","currentValue":effort}]})
    };
    r.ev(TARGET, options("gpt-6.3-astra", "medium")).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(800).await?;
    for (id, value) in [("model", "gpt-6.3-luna"), ("reasoning_effort", "high")] {
        let set = json!({"config_id":id,"value":value});
        let set = r.apply(id, on("sessions.configure", TARGET, set)).await?;
        assert_eq!(set["value"]["status"], "accepted", "{set}");
    }
    r.apply("msg", submit(TARGET, "hello", json!({}))).await?;
    r.until("no option sent", |r| {
        r.other.iter().any(|o| o.contains("set_config_option"))
    })
    .await?;
    // The model went to the worker, the effort did not.
    let back = on("sessions.config_revert_restore", TARGET, json!({}));
    let back = r.apply("back", back).await?;
    assert_eq!(back["value"]["status"], "rejected", "{back}");
    let now = &r.hist(TARGET).await?["summary"]["options"];
    let next: Vec<_> = now.as_array().context("options")?.iter().collect();
    ensure!(
        next[0]["nextValue"] == "gpt-6.3-luna" && next[1]["nextValue"] == "high",
        "{now}"
    );
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn what_went_to_the_trash_comes_back_asleep() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in [
            "agent_sessions",
            "trash",
            "trash_children",
            "folders",
            "folder_trash",
        ] {
            v[flag] = json!(true);
        }
        v["agent_reach"] = json!(["fixture"]);
    })
    .await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let away = json!({"name":"sessions.trash","input":{"session_ids":[TARGET]}});
    r.apply("away", away.clone()).await?;
    r.until("the worker did not end", |r| r.slept == [TARGET])
        .await?;
    let back = json!({"name":"sessions.restore","input":{"session_ids":[TARGET]}});
    let none = json!({"name":"sessions.restore","input":{"session_ids":[TARGET,"n-x"]}});
    let none = r.apply("none", none).await?;
    assert_eq!(none["error"]["code"], "not_found", "{none}");
    ensure!(r.hist(TARGET).await?["summary"]["trashed_ms"].is_u64());
    let sent = r.apply("back", back.clone()).await?;
    assert_eq!(sent["value"]["status"], "accepted", "{sent}");
    ensure!(r.hist(TARGET).await?["summary"]["trashed_ms"].is_null());
    r.person(json!({"tag":"trash","session":TARGET,"operation":"mine"}))
        .await?;
    // The answer was lost. What a person moved since then stays there.
    assert_eq!(r.apply("back", back).await?, sent);
    ensure!(r.hist(TARGET).await?["summary"]["trashed_ms"].is_u64());
    r.person(json!({"tag":"restore_shown","session":TARGET,"operation":"out"}))
        .await?;
    for (operation, change) in [
        ("make", json!({"tag":"create","id":"f-a","name":"One"})),
        (
            "file",
            json!({"tag":"file","sessions":[TARGET],"folder":"f-a"}),
        ),
    ] {
        sessions::arrange(&r.host, operation, change).await?;
    }
    let folder =
        |name: &str| json!({"name":format!("sessions.{name}"),"input":{"folder_ids":["f-a"]}});
    r.apply("folder", folder("trash")).await?;
    ensure!(r.hist(TARGET).await?["summary"]["trashed_ms"].is_u64());
    let sent = r.apply("folder-back", folder("restore")).await?;
    assert_eq!(sent["value"]["status"], "accepted", "{sent}");
    ensure!(r.hist(TARGET).await?["summary"]["trashed_ms"].is_null());
    r.pump(1000).await?;
    ensure!(r.starts.len() == 2, "something was started");
    r.host.stop().await
}

/// The choices for a new session, with the names of the old Matrix.
#[tasks::test]
#[ignore = "staged service"]
async fn the_choices_for_a_new_session_are_read() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        v["agent_profiles"] = json!(true);
        v["settings_agents"] = json!(true);
        v["agent_sessions"] = json!(true);
    })
    .await?;
    let all = r.lookup("projects.workspaces", json!({})).await?;
    let all = all["value"]["page"]["data"].as_array().context("no list")?;
    ensure!(!all.is_empty());
    for row in all {
        for key in ["value", "label", "help", "machine"] {
            ensure!(row[key].is_string(), "{key} {row}");
        }
    }
    let machine = all[0]["machine"].clone();
    let list = r
        .lookup("projects.list", json!({"machine":machine}))
        .await?;
    let data = &list["value"]["page"]["data"];
    assert_eq!(data["managed"], true, "{list}");
    assert_eq!(data["projects"][0]["id"], all[0]["label"], "{list}");
    assert_eq!(data["projects"][0]["canonical_path"], all[0]["value"]);
    for (n, (asked, why)) in [
        (
            json!({"machine":machine,"body":{"action":"list"}}),
            "accepted",
        ),
        (
            json!({"machine":machine,"body":{"action":"remove"}}),
            "rejected",
        ),
        (json!({"machine":machine,"body":{"action":"x"}}), "rejected"),
    ]
    .into_iter()
    .enumerate()
    {
        let asked = json!({"name":"projects.request","input":asked});
        let said = r.apply(&format!("projects{n}"), asked).await?;
        assert_eq!(said["value"]["status"], why, "{said}");
        if why == "accepted" {
            assert_eq!(said["value"]["result"], *data, "{said}");
        }
    }
    let none = r.lookup("projects.list", json!({"machine":"none"})).await?;
    assert_eq!(none["error"]["code"], "not_found", "{none}");
    let wrong = r
        .lookup("projects.workspaces", json!({"machine":"x"}))
        .await?;
    assert_eq!(wrong["error"]["code"], "invalid_argument", "{wrong}");
    let agents = r.lookup("agents.list", json!({})).await?;
    ensure!(
        agents["value"]["page"]["data"]["agents"].is_array(),
        "{agents}"
    );
    let places = r.lookup("sessions.placements", json!({})).await?;
    assert_eq!(places["value"]["page"]["data"]["enabled"], false);
    // What the old one had and this one has not says so.
    let gone = json!({"name":"plugins.install","input":{}});
    let gone = r.apply("gone", gone).await?;
    assert_eq!(gone["error"]["code"], "capability_disabled", "{gone}");
    let typo = r
        .apply("typo", json!({"name":"nothing.at_all","input":{}}))
        .await?;
    assert_eq!(typo["error"]["code"], "unknown_operation", "{typo}");
    r.host.stop().await
}

/// Every name in the index, the help and the catalogue leads to something
/// that answers. What is not there says so, and never an empty result.
#[tasks::test]
#[ignore = "staged service"]
async fn the_help_offers_only_what_answers() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in OFFERED {
            v[*flag] = json!(true);
        }
        v["agent_programs"] = json!(["fixture"]);
        v["file_view"] = json!(["fixture"]);
    })
    .await?;
    let index = r.help("index").await?["value"].clone();
    let names =
        |key: &str| -> Result<Vec<String>> { Ok(serde_json::from_value(index[key].clone())?) };
    let (reads, actions, topics) = (names("read")?, names("actions")?, names("help")?);
    ensure!(reads.len() > 40 && actions.len() > 10, "{index}");
    for topic in topics.iter().chain(&reads).chain(&actions) {
        let help = r.help(topic).await?;
        ensure!(help["state"] == "ok", "{topic} {help}");
    }
    for (n, name) in reads.iter().chain(&actions).enumerate() {
        // These two are programs of their own, see programs.rs.
        if matches!(name.as_str(), "api.help" | "skills.load" | "cards.query") {
            continue;
        }
        let op = if reads.contains(name) {
            String::new()
        } else {
            format!("sweep{n}")
        };
        let answer = r.ask("n-a", &op, name, json!({})).await?;
        let code = answer["error"]["code"].as_str().unwrap_or("ok");
        ensure!(
            !matches!(code, "capability_disabled" | "unknown_operation"),
            "{name} {answer}"
        );
    }
    let domains = r.ask("n-a", "", "control.list", json!({})).await?;
    let domains = domains["value"]["domains"].as_object().cloned();
    for domain in domains.context("no domains")?.keys() {
        let list = r
            .ask("n-a", "", "control.list", json!({"domain":domain}))
            .await?;
        for row in list["value"]["operations"].as_array().context("no list")? {
            let describe = r
                .ask("n-a", "", "control.describe", json!({"name":row["name"]}))
                .await?;
            ensure!(describe["value"]["available"] == true, "{describe}");
        }
    }
    for gone in ["swarm.add", "code.search", "superagent.propose"] {
        let answer = r.ask("n-a", "gone", gone, json!({})).await?;
        assert_eq!(answer["error"]["code"], "capability_disabled", "{answer}");
    }
    r.host.stop().await
}

const OFFERED: &[&str] = &[
    "clear_conversation",
    "create_context",
    "delivery_policy",
    "draft_order",
    "fork",
    "fork_target",
    "schedule_draft",
    "session_replace",
    "access_modes",
    "agent_create",
    "agent_layout",
    "agent_messages",
    "agent_profiles",
    "agent_resources",
    "agent_sessions",
    "agent_widgets",
    "draft_library",
    "drafts",
    "folder_defaults",
    "folders",
    "hibernate",
    "message_pins",
    "queue_control",
    "rename",
    "session_options",
    "session_reload",
    "settings_about",
    "settings_agents",
    "settings_automations",
    "settings_integration",
    "settings_upgrades",
    "settings_observability",
    "settings_maintenance",
    "settings_evals",
    "settings_capacity",
    "settings_layout",
    "settings_machines",
    "settings_quota",
    "settings_usage",
    "transcript_search",
    "trash",
];

/// The old Matrix and this one know nothing of each other. An ID of the old
/// one is a session that does not exist, for reads, writes and receipts.
#[tasks::test]
#[ignore = "staged service"]
async fn an_id_of_the_old_matrix_leads_nowhere() -> Result<()> {
    const OLD: &str = "sess-hp1abcd4";
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in [
            "queue_control",
            "drafts",
            "agent_sessions",
            "clear_conversation",
        ] {
            v[flag] = json!(true);
        }
    })
    .await?;
    for (n, write) in [
        submit(OLD, "hello", json!({"notify":true})),
        on("sessions.pause", OLD, json!({"paused":true})),
        on("sessions.interrupt", OLD, json!({})),
        on("sessions.reload", OLD, json!({})),
        on("sessions.delete", OLD, json!({})),
        on("sessions.rename", OLD, json!({"title":"x"})),
        on("queue.remove", OLD, json!({"id":"n-x"})),
        on("drafts.create", OLD, json!({"text":"x"})),
    ]
    .into_iter()
    .enumerate()
    {
        let name = write["name"].clone();
        let said = r.apply(&format!("old{n}"), write).await?;
        ensure!(
            said["error"].is_object() || said["value"]["status"] == "rejected",
            "{name}: {said}"
        );
    }
    for name in ["queue.options", "queue.list", "drafts.list", "sessions.get"] {
        let said = r.lookup(name, json!({"session_id":OLD})).await?;
        ensure!(said["error"].is_object(), "{name}: {said}");
    }
    let path = r.cfg.parent().context("no root")?;
    let db = rusqlite::Connection::open(path.join("ledger/ledger.sqlite"))?;
    for table in [
        "service_sessions",
        "service_ops",
        "service_drafts",
        "link_views",
    ] {
        let sql = format!("SELECT count(*) FROM {table} WHERE session=?");
        let rows: u64 = db.query_row(&sql, [OLD], |row| row.get(0))?;
        ensure!(rows == 0, "{table} names it");
    }
    r.host.stop().await
}

/// A queue that a session held and let go on again goes on in the release
/// before, and one that it holds stays held there.
#[tasks::test]
#[ignore = "staged service"]
async fn a_held_queue_survives_a_return_to_the_release_before() -> Result<()> {
    let before = std::env::var_os("RETURN_SERVICE").map(PathBuf::from);
    let binary = before.as_deref().unwrap_or(Path::new(BIN));
    for resumed in [true, false] {
        let root = tempfile::tempdir()?;
        let mut r = pair(root.path(), |v| {
            for flag in ["queue_control", "agent_sessions"] {
                v[flag] = json!(true);
            }
        })
        .await?;
        for (op, paused) in [("hold", true), ("go", false)] {
            if paused || resumed {
                let ask = on("sessions.pause", TARGET, json!({"paused":paused}));
                r.calm(op, &ask).await?;
            }
        }
        r.apply("later", submit(TARGET, "later", json!({}))).await?;
        r.host.child.kill().await?;
        r.check_return(binary)?;
        r.restart_as(binary, "").await?;
        r.finish(TARGET, "EndTurn").await?;
        if resumed {
            r.until("the queue did not go on", |r| r.texts(TARGET).len() == 2)
                .await?;
        } else {
            r.pump(2000).await?;
            ensure!(r.texts(TARGET) == ["keep"], "{:?}", r.texts(TARGET));
        }
        r.host.stop().await?;
    }
    Ok(())
}
