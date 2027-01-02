// What stands beside one conversation, under the old names: lineage, calls,
// folders, Machines, accounts and the documents of the person.
use super::*;

const FLAGS: &[&str] = &[
    "activity",
    "agent_sessions",
    "drafts",
    "draft_library",
    "folders",
    "folder_defaults",
    "rename",
    "call_view",
    "call_stop",
    "hibernate",
    "session_reload",
    "worker_subagents",
    "settings_about",
    "settings_capacity",
    "settings_machines",
    "settings_maintenance",
    "settings_upgrades",
    "settings_usage",
    "settings_quota",
    "queue_control",
    "fork",
    "fork_target",
    "create_context",
    "session_replace",
    "session_options",
];

async fn rig(root: &Path, all: bool) -> Result<Rig> {
    pair(root, |v| {
        for flag in FLAGS {
            v[*flag] = json!(true);
        }
        v["agent_reach"] = if all { json!(["fixture"]) } else { json!([]) };
    })
    .await
}

fn on(name: &str, input: Value) -> Value {
    json!({"name":name,"input":input})
}

impl Rig {
    async fn seen(&mut self, name: &str, input: Value) -> Result<Value> {
        let args = json!({"name":name,"input":input,"selection":{"limit":200,"chars":4000,"describe":false}});
        let answer = self.ask("n-a", "", "control.read", args).await?;
        ensure!(answer["state"] == "ok", "{name} {answer}");
        Ok(answer["value"]["page"]["data"].clone())
    }
    async fn code(&mut self, op: &str, args: Value) -> Result<String> {
        let said = self.apply(op, args).await?;
        let code = said["error"]["code"].as_str();
        Ok(code
            .or(said["value"]["status"].as_str())
            .unwrap_or("none")
            .to_owned())
    }
}

fn set(revision: &Value, changes: Value) -> Value {
    on(
        "configuration.service_set",
        json!({"expected_revision":revision,"changes":changes}),
    )
}

#[tasks::test]
#[ignore = "staged service"]
async fn the_service_file_changes_only_by_its_revision_and_within_reach() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), true).await?;
    let before = r.seen("configuration.service", json!({})).await?;
    let first = before["revision"].clone();
    let good = set(&first, json!({"plugins.auto_update_idle_limit":"3h"}));
    assert_eq!(r.code("s1", good.clone()).await?, "accepted");
    // The same number again changes nothing and tells the same.
    assert_eq!(r.code("s1", good).await?, "accepted");
    let after = r.seen("configuration.service", json!({})).await?;
    assert_eq!(
        after["values"]["plugins"]["auto_update_idle_limit"], "3h",
        "{after}"
    );
    assert_ne!(after["revision"], first);
    let second = after["revision"].clone();
    for (op, revision, changes, code) in [
        (
            "s2",
            &first,
            json!({"plugins.auto_update_idle_limit":"4h"}),
            "rejected",
        ),
        (
            "s3",
            &second,
            json!({"plugins.auto_update_idle_limit":"x"}),
            "rejected",
        ),
        ("s4", &second, json!({"evals.enabled":true}), "rejected"),
        ("s5", &second, json!({}), "rejected"),
        (
            "s6",
            &second,
            json!({"accounts.hold_after_restore":null}),
            "owner_only_preference",
        ),
        (
            "s7",
            &second,
            json!({"capabilities.commands":["*:*"]}),
            "tools_widening_denied",
        ),
    ] {
        assert_eq!(r.code(op, set(revision, changes)).await?, code, "{op}");
    }
    let same = r.seen("configuration.service", json!({})).await?;
    assert_eq!(same["revision"], second);
    let reset = set(&second, json!({"plugins.auto_update_idle_limit":null}));
    assert_eq!(r.code("s8", reset).await?, "accepted");
    r.host.stop().await?;

    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), false).await?;
    let now = r.seen("configuration.service", json!({})).await?;
    let narrow = set(
        &now["revision"],
        json!({"plugins.auto_update_idle_limit":"4h"}),
    );
    assert_eq!(r.code("s1", narrow).await?, "machine_scope_denied");
    r.host.stop().await
}

/// The owner lowered them in the file. No session raises, lowers or clears
/// one, also not beside a setting that it may change or under an old number.
#[tasks::test]
#[ignore = "staged service"]
async fn a_lowered_limit_stays_whatever_a_session_sends() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), true).await?;
    super::super::everyday::everyday(
        root.path(),
        "[sessions]\nhibernate_after = \"2h\"\n[accounts]\nmax_sessions_per_account = 2\nmax_turns_per_account = 1\nmax_starts_per_hour_per_account = 3\n\
         [calls]\nmax_active_per_parent = 1\nmax_children_per_parent = 2\nmax_per_hour_per_parent = 2\nmax_per_hour = 2\n",
    )?;
    r.pump(6500).await?;
    let before = r.seen("configuration.service", json!({})).await?;
    let text = fs::read_to_string(root.path().join("config/matrix-service.toml"))?;
    let revision = before["revision"].clone();
    let keys: Vec<String> = before["fields"]
        .as_array()
        .context("no fields")?
        .iter()
        .filter_map(|field| field["key"].as_str())
        .filter(|key| !key.starts_with("plugins."))
        .map(str::to_owned)
        .collect();
    assert_eq!(keys.len(), 8, "{before}");
    for (n, key) in keys.iter().enumerate() {
        let high = if key.starts_with("sessions.") {
            json!("168h")
        } else {
            json!(1024)
        };
        for (m, value) in [Value::Null, high, json!(1)].into_iter().enumerate() {
            let beside = json!({"plugins.auto_update_idle_limit":"5h",(key):value});
            for changes in [json!({(key):value}), beside] {
                let ask = set(&revision, changes);
                for _ in 0..2 {
                    let said = r.apply(&format!("low-{n}-{m}"), ask.clone()).await?;
                    assert_eq!(said["error"]["code"], "owner_only_preference", "{said}");
                    ensure!(said.to_string().contains("matrix-service.toml"), "{said}");
                }
            }
        }
    }
    // A number that was used for something allowed carries nothing else.
    let fine = set(&revision, json!({"plugins.auto_update_idle_limit":"5h"}));
    assert_eq!(r.code("used", fine).await?, "accepted");
    let now = r.seen("configuration.service", json!({})).await?["revision"].clone();
    let other = set(&now, json!({"calls.max_per_hour":null}));
    assert_eq!(r.code("used", other).await?, "operation_conflict");
    r.pump(6500).await?;
    let after = r.seen("configuration.service", json!({})).await?;
    let limits = |seen: &Value| -> Vec<Value> {
        let all = seen["fields"].as_array().into_iter().flatten();
        all.filter(|field| {
            !field["key"]
                .as_str()
                .is_some_and(|k| k.starts_with("plugins."))
        })
        .cloned()
        .collect()
    };
    assert_eq!(limits(&after), limits(&before));
    let now = fs::read_to_string(root.path().join("config/matrix-service.toml"))?;
    for line in text
        .lines()
        .filter(|line| line.contains("max_") || line.contains("hibernate"))
    {
        ensure!(now.contains(line), "{line} is gone\n{now}");
    }
    r.host.stop().await
}

/// What the turns read from the prompt cache, and the choice of one session.
#[tasks::test]
#[ignore = "staged service"]
async fn the_cache_of_a_session_is_read_and_its_renewal_chosen() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in FLAGS
            .iter()
            .chain(&["cache_renewal", "steer", "delivery_steer"])
        {
            v[*flag] = json!(true);
        }
        v["agent_reach"] = json!([]);
    })
    .await?;
    let turn = r
        .prompts
        .iter()
        .rev()
        .find(|p| p.0 == TARGET)
        .context("no prompt")?
        .2
        .clone();
    r.ev(
        TARGET,
        json!({"event":"turn_ended","turn_id":turn,"stop_reason":"EndTurn",
        "usage":{"total_tokens":110,"input_tokens":100,"output_tokens":10,"cached_input_tokens":80}}),
    )
    .await?;
    r.pump(1500).await?;
    let of = json!({"session_id":TARGET,"query":{"limit":5}});
    let seen = r.seen("sessions.cache_metrics", of).await?;
    assert_eq!(seen["totals"]["cached_read_tokens"], 80, "{seen}");
    assert_eq!(seen["totals"]["cached_input_share"], 0.8, "{seen}");
    assert_eq!(seen["recent_turns"][0]["inclusive_input_tokens"], 100);
    assert_eq!(seen["by_model"][0]["totals"]["total_turns"], 1, "{seen}");
    for key in ["capabilities", "strategy", "coverage", "idle_ms"] {
        ensure!(!seen[key].is_null(), "{key} {seen}");
    }
    let accounts = r.ask("n-a", "", "usage.list", json!({})).await?;
    let account = accounts["value"]["accounts"][0]["account"].clone();
    let of = json!({"account":account,"query":{"window":"24h"}});
    let seen = r.seen("accounts.cache_metrics", of).await?;
    assert_eq!(seen["totals"]["cached_read_tokens"], 80, "{seen}");
    assert_eq!(seen["by_model"], json!([]));
    let now = seen["to_ms"].as_u64().context("no time")?;
    let exact = json!({"from_ms":now - 3_600_000,"to_ms":now + 60_000});
    let of = json!({"account":account,"query":exact});
    let seen = r.seen("accounts.cache_metrics", of.clone()).await?;
    assert_eq!(seen["totals"]["cached_read_tokens"], 80, "{seen}");
    let seen = r.seen("usage.activity", of).await?;
    assert_eq!(seen["totals"]["input"], 100, "{seen}");
    assert_eq!(seen["timeline"].as_array().map(Vec::len), Some(1), "{seen}");
    // The log of the old Matrix had the turns that failed.
    r.ledger("UPDATE transcript_events SET frame=replace(frame,'\"EndTurn\"','\"error: context window is full\"')")?;
    let seen = r.seen("diagnostics.logs", json!({})).await?;
    let row = &seen["items"][0];
    assert_eq!(row["classification"], "provider_context_limit", "{seen}");
    assert_eq!(row["session_ref"], TARGET);
    let one = r.seen("diagnostics.log", json!({"id":row["id"]})).await?;
    assert_eq!(one["summary"], "context window is full", "{one}");
    let filtered = json!({"query":{"kind":"cache_anomaly","window":"24h"}});
    let seen = r.seen("diagnostics.logs", filtered).await?;
    assert_eq!(seen["items"], json!([]), "{seen}");
    let b = json!({"session_id":TARGET});
    let args = json!({"scope":"context_rollover"});
    let owners = r.ask("n-a", "", "preferences.get", args).await?;
    assert_eq!(
        owners["value"]["preferences"]["values"]["enabled"], true,
        "{owners}"
    );
    let usual = r.seen("sessions.context_rollover", b.clone()).await?;
    ensure!(usual["policy"]["session_override"].is_null(), "{usual}");
    let choose = |enabled: Value| {
        on(
            "sessions.context_rollover_set",
            json!({"session_id":TARGET,"body":{"enabled":enabled}}),
        )
    };
    for (op, enabled) in [
        ("on", json!(true)),
        ("off", json!(false)),
        ("as", Value::Null),
    ] {
        let said = r.apply(op, choose(enabled.clone())).await?;
        assert_eq!(said["value"]["status"], "accepted", "{said}");
        let now = r.seen("sessions.context_rollover", b.clone()).await?;
        let kept = &now["policy"]["session_override"];
        ensure!(*kept == enabled, "{op} {now}");
    }
    // A repeat tells what was, and changes nothing.
    assert_eq!(r.code("on", choose(json!(true))).await?, "accepted");
    let now = r.seen("sessions.context_rollover", b.clone()).await?;
    ensure!(now["policy"]["session_override"].is_null(), "{now}");
    assert_eq!(r.code("bad", choose(json!("yes"))).await?, "rejected");
    let none = on(
        "sessions.context_rollover_set",
        json!({"session_id":"n-none","body":{"enabled":true}}),
    );
    assert_eq!(r.code("none", none).await?, "not_found");
    let back = r.seen("sessions.config_revert", b).await?;
    assert_eq!(back["values"], json!({}), "{back}");
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn the_other_reads_answer_from_what_the_page_shows() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), true).await?;
    let b = json!({"session_id":TARGET});
    let index = r.seen("sessions.questions", b.clone()).await?;
    assert_eq!(index["pages"][0]["text"], "keep", "{index}");
    let question = json!({"session_id":TARGET,"page":index["pages"][0]["page"]});
    assert_eq!(r.seen("sessions.question", question).await?["text"], "keep");
    for name in [
        "sessions.reload_plan",
        "sessions.context",
        "sessions.lineage",
        "sessions.calls",
        "tools.session",
        "tools.capabilities",
    ] {
        r.seen(name, b.clone()).await?;
    }
    let sol = r
        .seen("sessions.sol_delegation", json!({"session_id":"n-a"}))
        .await?;
    assert_eq!(sol["retired"], true);
    for name in [
        "tools.defaults",
        "tools.resources",
        "plugins.catalog",
        "folders.list",
        "machines.maintenance",
        "projects.policies",
        "configuration.service",
        "usage.logs",
    ] {
        r.seen(name, json!({})).await?;
    }
    let machines = r.seen("machines.maintenance", json!({})).await?;
    let machine = machines["machines"][0]["machine"].clone();
    for name in [
        "machines.health",
        "machines.durable_state",
        "plugins.installations",
        "projects.placements",
    ] {
        r.seen(name, json!({"machine":machine})).await?;
    }
    let kept = r
        .seen("machines.durable_state", json!({"machine":machine}))
        .await?;
    assert_eq!(kept["sessions"].as_array().map(Vec::len), Some(2), "{kept}");
    let owner = format!(
        "Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nMatrix-Library: {:x}\r\n",
        <sha2::Sha256 as sha2::Digest>::digest("matrix.gui.off:person")
    );
    for (n, body) in ["first", "second"].into_iter().enumerate() {
        let change = if n == 0 {
            json!({"type":"create","kind":"document","title":"Plan","body":body,"parent_id":null,"attachments":[]})
        } else {
            json!({"type":"write","body":body,"attachments":[]})
        };
        let put =
            json!({"document_id":"plan","operation_id":body,"expected_revision":n,"change":change});
        let path = "/v1/drafts/library/mutations";
        let (status, said) = r.host.request(path, Some(&put.to_string()), &owner).await?;
        ensure!(status == 200, "{status} {said}");
    }
    let history = r.seen("documents.history", json!({"id":"plan"})).await?;
    assert_eq!(
        history["revisions"].as_array().map(Vec::len),
        Some(1),
        "{history}"
    );
    let old = r
        .seen(
            "documents.history_snapshot",
            json!({"id":"plan","revision":"1"}),
        )
        .await?;
    ensure!(old.to_string().contains("first"), "{old}");
    for (name, input) in [
        ("sessions.lineage", json!({"session_id":"n-x"})),
        ("machines.health", json!({"machine":"none"})),
        ("plugins.installations", json!({"machine":"none"})),
        ("folders.defaults", json!({"folder":"none"})),
        ("documents.history", json!({"id":"none"})),
        ("agents.get", json!({"id":"none"})),
    ] {
        let args = json!({"name":name,"input":input});
        let answer = r.ask("n-a", "", "control.read", args).await?;
        assert_eq!(answer["error"]["code"], "not_found", "{name} {answer}");
    }
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn folders_belong_to_sessions_that_reach_every_machine() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), true).await?;
    let make = on(
        "folders.create",
        json!({"body":{"name":"Work","defaults":{"provider":"codex","preset":null}}}),
    );
    let made = r.apply("make", make.clone()).await?;
    assert_eq!(made["value"]["status"], "accepted", "{made}");
    let list = r.seen("folders.list", json!({})).await?;
    assert_eq!(list["folders"][0]["name"], "Work", "{list}");
    let id = list["folders"][0]["id"].clone();
    let set = on(
        "folders.defaults_set",
        json!({"folder":id,"body":{"values":{"language_servers":"off"},"inherit":["preset"]}}),
    );
    assert_eq!(r.code("set", set).await?, "accepted");
    let now = r.seen("folders.defaults", json!({"folder":id})).await?;
    assert_eq!(now["effective"]["provider"]["value"], "codex", "{now}");
    assert_eq!(now["effective"]["language_servers"]["value"], "off");
    ensure!(now["effective"]["preset"].is_null(), "{now}");
    r.restart("").await?;
    assert_eq!(r.apply("make", make).await?, made);
    let list = r.seen("folders.list", json!({})).await?;
    assert_eq!(list["folders"].as_array().map(Vec::len), Some(1));
    for (op, body) in [
        ("odd", json!({"name":"x","defaults":{"color":"red"}})),
        ("none", json!({"name":""})),
        ("more", json!({"name":"x","secret":1})),
    ] {
        let bad = on("folders.create", json!({"body":body}));
        assert_eq!(r.code(op, bad).await?, "rejected", "{op}");
    }
    r.host.stop().await?;

    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), false).await?;
    // Elsewhere a session files and orders those of its own Machine, no more.
    let sync = |state: &str, name: &str, args: Value| {
        on("sync.apply", json!({"state":state,"name":name,"args":args}))
    };
    for (op, args) in [
        ("s1", sync("folders", "remove", json!({"id":"x"}))),
        (
            "s2",
            sync("workspace-order", "reorder", json!({"order":[]})),
        ),
    ] {
        assert_eq!(r.code(op, args).await?, "machine_scope_denied", "{op}");
    }
    let own = sync("order", "reorder", json!({"order":["n-b","n-a"]}));
    assert_eq!(r.code("s3", own).await?, "accepted");
    for (op, args) in [
        ("f1", on("folders.create", json!({"body":{"name":"x"}}))),
        (
            "f2",
            on(
                "folders.defaults_set",
                json!({"folder":"x","body":{"values":{}}}),
            ),
        ),
        ("f3", on("machines.refresh", json!({"machine":"elsewhere"}))),
    ] {
        assert_eq!(r.code(op, args).await?, "machine_scope_denied", "{op}");
    }
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn the_session_list_is_arranged_in_the_old_words() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), true).await?;
    for (n, (state, name, args)) in [
        (
            "folders",
            "create",
            json!({"id":"up","name":"Up","parent":null,"project":null,"defaults":{}}),
        ),
        (
            "folders",
            "create",
            json!({"id":"in","name":"In","parent":"up"}),
        ),
        ("folders", "rename", json!({"id":"in","name":"Inside"})),
        (
            "folders",
            "place",
            json!({"session_ids":["n-b"],"folder":"in"}),
        ),
        ("folders", "remove", json!({"id":"in"})),
        ("order", "reorder", json!({"order":["n-b"]})),
        (
            "title",
            "rename",
            json!({"session_id":"n-b","title":"Named"}),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let input = json!({"state":state,"name":name,"args":args});
        let code = r.code(&format!("o{n}"), on("sync.apply", input)).await?;
        assert_eq!(code, "accepted", "{state} {name}");
    }
    let now = r.seen("sync.read", json!({"state":"folders"})).await?;
    let up = json!([{"id":"up","name":"Up","parent":null,"position":0,"project":null}]);
    let mut folders = now["folders"].clone();
    folders[0]
        .as_object_mut()
        .context("folder")?
        .remove("defaults");
    assert_eq!(folders, up, "{now}");
    assert_eq!(now["placement"]["n-b"], "up", "{now}");
    let order = r.seen("sync.read", json!({"state":"order"})).await?;
    ensure!(
        order
            .as_array()
            .is_some_and(|all| all.contains(&json!("n-b"))),
        "{order}"
    );
    let titles = r.seen("sync.read", json!({"state":"title"})).await?;
    assert_eq!(titles["n-b"], "Named");
    let queue = json!({"state":"queue:n-b","name":"reorder","args":{}});
    assert_eq!(r.code("queue", on("sync.apply", queue)).await?, "rejected");
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_subagent_ends_while_its_turn_goes_on() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), true).await?;
    let stop = |id: &str| {
        on(
            "sessions.cancel_subagent",
            json!({"session_id":TARGET,"subagent_session_id":id}),
        )
    };
    r.ev(TARGET, json!({"event":"update","update":{"sessionUpdate":"cowboy_subagent","sessionId":"child","title":"Check","state":"running","cancellable":true}})).await?;
    r.pump(500).await?;
    assert_eq!(r.code("other", stop("nobody")).await?, "rejected");
    // This worker cannot do it, and nothing else ends instead.
    assert_eq!(r.code("child", stop("child")).await?, "rejected");
    let mut worker = r.worker(TARGET)?;
    worker["supports_subagent_cancel"] = json!(true);
    worker["state"] = json!("busy");
    send(&mut r.ws, json!({"type":"snapshot","worker":worker})).await?;
    r.pump(500).await?;
    let done = r.apply("now", stop("child")).await?;
    assert_eq!(done["value"]["http_status"], 202, "{done}");
    assert_eq!(r.apply("now", stop("child")).await?, done);
    ensure!(r.hist(TARGET).await?["summary"]["activity"] == "busy");
    let call = on(
        "sessions.call_cancel",
        json!({"session_id":TARGET,"call":"c-none"}),
    );
    assert_eq!(r.code("call", call).await?, "rejected");
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn only_an_untouched_copy_is_taken_back() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), true).await?;
    for (op, text) in [("one", "same"), ("two", "mine")] {
        let add = on("drafts.add", json!({"session_id":TARGET,"text":text}));
        assert_eq!(r.code(op, add).await?, "accepted");
    }
    let list = api(&r.host, &json!({"tag":"drafts","session":TARGET})).await?;
    let rows = list["items"].as_array().context("no drafts")?.clone();
    let undo = |id: &Value| {
        on(
            "documents.undo_copy",
            json!({"session_id":TARGET,"cmid":id,"body":{"text":"same","content":[]}}),
        )
    };
    for (n, row) in rows.iter().enumerate() {
        let wanted = if row["text"] == "same" {
            "accepted"
        } else {
            "rejected"
        };
        assert_eq!(
            r.code(&format!("undo-{n}"), undo(&row["id"])).await?,
            wanted
        );
    }
    let list = api(&r.host, &json!({"tag":"drafts","session":TARGET})).await?;
    assert_eq!(list["items"].as_array().map(Vec::len), Some(1), "{list}");
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn what_only_a_person_decides_is_refused_before_anything_else() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), true).await?;
    for name in [
        "queue.release_hold",
        "accounts.browser_reset",
        "agents.create",
    ] {
        let code = r.code(name, on(name, json!({"session_id":TARGET}))).await?;
        assert_eq!(code, "owner_only_preference", "{name}");
    }
    let machines = r.seen("machines.maintenance", json!({})).await?;
    let machine = &machines["machines"][0]["machine"];
    let look = on("machines.refresh", json!({"machine":machine}));
    assert_eq!(r.code("look", look).await?, "accepted");
    let none = on("usage.refresh", json!({"account":"none"}));
    assert_eq!(r.code("none", none).await?, "not_found");
    let all = r.apply("all", on("usage.refresh", json!({}))).await?;
    ensure!(
        ["accepted", "rejected"].contains(&all["value"]["status"].as_str().unwrap_or("")),
        "{all}"
    );
    r.host.stop().await
}
