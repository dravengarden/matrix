// A session creates another one for its owner.
use super::*;

fn open(v: &mut Value) {
    for flag in [
        "agent_create",
        "session_options",
        "rename",
        "create_context",
        "folders",
    ] {
        v[flag] = json!(true);
    }
}
fn make(body: Value, more: Value) -> Value {
    let mut input = json!({"body":body});
    for (key, value) in more.as_object().unwrap() {
        input[key] = value.clone();
    }
    json!({"name":"sessions.create","input":input})
}
fn job(text: &str) -> Value {
    json!({"preset":"codex/astra-6-3-medium","initial_prompt":text,"title":"Made"})
}
fn born(answer: &Value) -> Result<String> {
    ensure!(answer["value"]["status"] == "accepted", "{answer}");
    let id = answer["value"]["result"]["session_id"].as_str();
    Ok(id.context("no session")?.to_owned())
}

/// The answer is lost and the service dies. The repeat finds the one session.
#[tokio::test]
#[ignore = "staged service"]
async fn a_session_is_created_once_when_the_answer_is_lost() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), open).await?;
    // The account runs two turns at once.
    r.finish(TARGET, "EndTurn").await?;
    let ask = make(job("do it"), json!({"notify":true}));
    let mut action = invoke("control.apply", ask.clone());
    action["operation"] = json!("make");
    let grant = r.grants["n-a"].clone();
    let lost = json!({"type":"event","event":{"event":"managed_call","request_id":"lost","grant":grant,"action":action}});
    r.ws.send(Message::Text(lost.to_string().into())).await?;
    r.until("nothing was created", |r| {
        r.prompts.iter().any(|p| p.1 == "do it")
    })
    .await?;
    r.host.child.kill().await?;
    r.host = Process::start_with(&r.cfg, Path::new(BIN)).await?;
    let child = r.launched().last().context("no start")?.to_string();
    r.join(&["n-a", TARGET, &child]).await?;
    r.granted().await?;
    let sent = r.apply("make", ask.clone()).await?;
    assert_eq!(born(&sent)?, child);
    let receipt = &sent["value"];
    assert_eq!(receipt["http_status"], 201);
    assert_eq!(receipt["target"], json!(child));
    assert_eq!(receipt["prompt"], receipt["result"]["initial_prompt_id"]);
    assert_eq!(r.apply("make", ask).await?, sent);
    assert_eq!(r.control_receipt("make").await?, *receipt);
    let other = r.apply("make", make(job("other"), json!({}))).await?;
    assert_eq!(other["error"]["code"], "operation_conflict", "{other}");
    ensure!(r.launched().len() == 3 && r.texts(&child) == ["do it"]);
    let start = r.starts.last().context("no start")?;
    let options = &start["session"]["initial_config_preferences"];
    assert_eq!(options["model"], "gpt-6.3-astra", "{start}");
    assert_eq!(options["reasoning_effort"], "medium", "{start}");
    // It is a session of the person, under the title of its creator.
    let shown = r.hist(&child).await?["summary"].clone();
    assert_eq!(shown["title"], "Made", "{shown}");
    let more = r.apply("more", submit(&child, "more", json!({}))).await?;
    assert_eq!(more["value"]["status"], "accepted", "{more}");

    r.finish(&child, "EndTurn").await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("the caller was not told", |r| r.told().len() == 1)
        .await?;
    ensure!(
        r.told()[0].starts_with(&format!(
            "[Matrix] Session {child} (Made) finished the turn"
        )),
        "{:?}",
        r.told()
    );
    r.host.stop().await
}

/// The executor gets the contract and the brief once, and its caller is told.
#[tokio::test]
#[ignore = "staged service"]
async fn a_task_is_delegated_once_when_the_service_dies() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        open(v);
        v["uploads"] = json!(true);
    })
    .await?;
    r.finish(TARGET, "EndTurn").await?;
    let task = |more: Value| {
        let mut input =
            json!({"title":"Build","task_id":"t-1","brief":"Do it.","base":{"branch":"main"}});
        for (key, value) in more.as_object().unwrap() {
            input[key] = value.clone();
        }
        json!({"name":"sessions.delegate","input":input})
    };
    for (op, more, code) in [
        (
            "no1",
            json!({"preset":"codex/sol-6-2-high"}),
            "model_retired",
        ),
        ("no2", json!({"task_id":"a b"}), "invalid_task_id"),
        ("no3", json!({"notify":true}), "invalid_argument"),
        (
            "no4",
            json!({"goal_mode":false,"goal_token_budget":2}),
            "invalid_argument",
        ),
    ] {
        let no = r.apply(op, task(more)).await?;
        assert_eq!(no["error"]["code"], code, "{no}");
    }
    let claude = task(json!({"preset":"claude-code/opus-default"}));
    let claude = r.apply("no5", claude).await?;
    ensure!(claude["value"]["status"] != "accepted", "{claude}");
    ensure!(r.launched().len() == 2);
    // Without a preset it is the first of the owner's choice that runs here.
    let ask = task(json!({"goal_token_budget":5000,"web_search":"cached","memory_recall":false}));
    let sent = r.apply("go", ask.clone()).await?;
    let child = born(&sent)?;
    let receipt = &sent["value"];
    assert_eq!(receipt["task_id"], "t-1", "{receipt}");
    assert_eq!(receipt["notify"], true, "{receipt}");
    assert_eq!(receipt["result"]["provider"], "codex", "{receipt}");
    r.until("the task did not arrive", |r| !r.texts(&child).is_empty())
        .await?;
    assert_eq!(
        r.blocks[0]["_meta"]["cowboyDelegationGoal"]["tokenBudget"],
        5000
    );
    let cfg = &r.starts.last().unwrap()["session"]["delegation_launch"]["codex"];
    assert_eq!(cfg["web_search"], "cached", "{cfg}");
    assert_eq!(cfg["memory_recall"], false);
    let text = r.texts(&child)[0].to_owned();
    ensure!(
        text.starts_with("Complete this delegated task autonomously"),
        "{text}"
    );
    ensure!(
        text.ends_with(
            "[Matrix delegation] task t-1 from n-a (\"keep\"); owned paths: as stated below\n\n\
             First, before anything else: git fetch origin main && git merge --no-edit FETCH_HEAD\n\
             If this step fails, report STATUS: blocked without resolving unrelated code.\n\nDo it."
        ),
        "{text}"
    );
    r.host.child.kill().await?;
    r.host = Process::start_with(&r.cfg, Path::new(BIN)).await?;
    r.join(&["n-a", TARGET, &child]).await?;
    r.granted().await?;
    assert_eq!(r.apply("go", ask).await?, sent);
    let list = api_reading(&r.host, &json!({"tag":"list"}), "planner,child_states").await?;
    let executor = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session"] == child)
        .unwrap();
    assert_eq!(executor["parent"], "n-a", "{list}");
    assert!(executor["call"].is_null());
    assert_eq!(executor["task"], "t-1");
    assert!(executor["broken"].is_null());
    assert!(r.hist(&child).await?["summary"]["parent"].is_null());
    r.pump(500).await?;
    ensure!(r.launched().len() == 3 && r.texts(&child).len() == 1);
    let update = |meta: Value| json!({"event":"update","update":{"sessionUpdate":"cowboy_goal_update","_meta":meta}});
    r.ev(&child, update(json!({"cowboyGoal":{"status":"active"}})))
        .await?;
    r.finish(&child, "EndTurn").await?;
    r.finish("n-a", "EndTurn").await?;
    r.pump(1500).await?;
    ensure!(r.told().is_empty(), "intermediate turn notified planner");
    r.ev(
        &child,
        update(json!({"cowboyGoalTurn":{"turnId":"second","phase":"started"}})),
    )
    .await?;
    r.says(&child, "final report\nSTATUS: done").await?;
    r.ev(
        &child,
        update(json!({"cowboyGoalTurn":{"turnId":"second","phase":"completed"}})),
    )
    .await?;
    r.until("the caller was not told", |r| r.told().len() == 1)
        .await?;
    ensure!(r.told()[0].contains("final report"));
    // The first release reads the next one's records with creation off.
    r.host.child.kill().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&r.cfg)?)?;
    cfg["agent_create"] = json!(false);
    fs::write(&r.cfg, cfg.to_string())?;
    r.host = Process::start_with(&r.cfg, Path::new(BIN)).await?;
    let list = api_reading(&r.host, &json!({"tag":"list"}), "planner").await?;
    ensure!(
        list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["session"] == child && s["parent"] == "n-a"),
        "{list}"
    );
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_created_session_waits_for_a_place_of_a_full_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        open(v);
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
    })
    .await?;
    let sent = r.apply("make", make(job("do it"), json!({}))).await?;
    let child = born(&sent)?;
    r.pump(2000).await?;
    ensure!(r.launched() == ["n-a"], "started without a place");
    r.finish("n-a", "EndTurn").await?;
    r.until("it did not start", |r| !r.texts(&child).is_empty())
        .await?;
    ensure!(r.slept == ["n-a"] && r.launched() == ["n-a", child.as_str()]);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_creation_stays_within_what_the_caller_may_do() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), open).await?;
    let code = |answer: &Value| {
        let error = &answer["error"]["code"];
        let said = if error.is_null() {
            &answer["value"]["error"]
        } else {
            error
        };
        said.as_str().unwrap_or_default().to_owned()
    };
    for (n, (body, more, expected)) in [
        (json!({}), json!({}), "invalid_argument"),
        (
            json!({"provider":"codex","owner_user_id":"x"}),
            json!({}),
            "invalid_argument",
        ),
        (
            json!({"provider":"codex","parent_session_id":"n-b"}),
            json!({}),
            "invalid_argument",
        ),
        (
            json!({"provider":"codex","title":" "}),
            json!({}),
            "invalid_argument",
        ),
        (
            json!({"provider":"codex"}),
            json!({"notify":true}),
            "notify_requires_initial_prompt",
        ),
        (
            job("x"),
            json!({"wait_ms_before_async":5}),
            "invalid_argument",
        ),
        (
            json!({"provider":"claude-code"}),
            json!({}),
            "provider_refused",
        ),
        (
            json!({"preset":"codex/astra-6-3-max"}),
            json!({}),
            "astra_max_approval_required",
        ),
        (
            json!({"preset":"codex/sol-6-2-high"}),
            json!({}),
            "model_retired",
        ),
        (
            json!({"provider":"antigravity"}),
            json!({}),
            "provider_not_installed",
        ),
        (
            json!({"provider":"codex","cwd":"nowhere"}),
            json!({}),
            "unknown_workspace",
        ),
        (
            json!({"provider":"codex","machine_id":"far"}),
            json!({}),
            "machine_scope_denied",
        ),
        (
            json!({"provider":"codex","runtime_machine_id":"far"}),
            json!({}),
            "runtime_policy",
        ),
        (
            json!({"provider":"codex","provider_account_id":"x"}),
            json!({}),
            "unavailable",
        ),
        (json!({"agent":"@review"}), json!({}), "route_not_found"),
    ]
    .into_iter()
    .enumerate()
    {
        let answer = r.apply(&format!("no{n}"), make(body.clone(), more)).await?;
        assert_eq!(code(&answer), expected, "{body} {answer}");
    }
    for (op, body) in [
        ("folder", json!({"provider":"codex","folder_id":"f-none"})),
        (
            "source",
            json!({"provider":"codex","context_sources":["n-none"]}),
        ),
    ] {
        let answer = r.apply(op, make(body, json!({}))).await?;
        assert_eq!(answer["value"]["status"], "rejected", "{answer}");
        assert_eq!(answer["value"]["http_status"], 409, "{answer}");
    }
    r.pump(1000).await?;
    ensure!(r.launched() == ["n-a", TARGET], "{:?}", r.launched());
    let all = r.person(json!({"tag":"list"})).await?;
    assert_eq!(all["sessions"].as_array().map(Vec::len), Some(2), "{all}");
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn a_created_session_is_filed_behind_its_creator() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        open(v);
        v["folder_defaults"] = json!(true);
    })
    .await?;
    for (n, change) in [
        json!({"tag":"create","id":"f-a","name":"One","defaults":[{"field":"preset","value":"codex/astra-6-3-medium"}]}),
        json!({"tag":"create","id":"f-sub","name":"Sub","parent":"f-a"}),
        json!({"tag":"file","sessions":["n-a"],"folder":"f-a"}),
        json!({"tag":"sort_sessions","order":["n-a",TARGET]}),
    ]
    .into_iter()
    .enumerate()
    {
        sessions::arrange(&r.host, &format!("file{n}"), change).await?;
    }
    let plain = |folder: Option<&str>| {
        let mut body = json!({"provider":"codex"});
        if let Some(folder) = folder {
            body["folder_id"] = json!(folder);
        }
        make(body, json!({}))
    };
    let inherited = born(
        &r.apply("nested", make(json!({"folder_id":"f-sub"}), json!({})))
            .await?,
    )?;
    let one = born(&r.apply("one", plain(None)).await?)?;
    let two = born(&r.apply("two", plain(None)).await?)?;
    let top = born(&r.apply("top", plain(Some(""))).await?)?;
    let head = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (_, now) = r.host.request("/v1/folders", None, &head).await?;
    let now: Value = serde_json::from_str(&now)?;
    assert_eq!(now["sessions"], json!(["n-a", one, two, TARGET]), "{now}");
    let filed = |s: &str| {
        let places = now["places"].as_array()?;
        let place = places.iter().find(|p| p["session"] == s)?;
        Some(place["folder"].as_str().unwrap_or_default().to_owned())
    };
    assert_eq!(filed(&inherited).as_deref(), Some("f-sub"), "{now}");
    assert_eq!(filed(&one).as_deref(), Some("f-a"), "{now}");
    assert_eq!(filed(&two).as_deref(), Some("f-a"), "{now}");
    ensure!(filed(&top).is_none_or(|folder| folder.is_empty()), "{now}");
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn parallel_results_arrive_together() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), open).await?;
    for msg in ["a", "b"] {
        let sent = r
            .apply(msg, submit(TARGET, msg, json!({"notify":true})))
            .await?;
        ensure!(sent["value"]["status"] == "accepted", "{sent}");
    }
    r.finish("n-a", "EndTurn").await?;
    r.finish(TARGET, "EndTurn").await?;
    for (n, text) in [(2, "first answer"), (3, "next answer")] {
        r.until("missing work", |r| r.texts(TARGET).len() == n)
            .await?;
        r.pump(800).await?;
        ensure!(r.told().is_empty(), "premature notification");
        r.says(TARGET, text).await?;
        r.finish(TARGET, "EndTurn").await?;
    }
    r.until("missing result", |r| !r.told().is_empty()).await?;
    let text = &r.told()[0];
    ensure!(
        text.starts_with("[Matrix] 2 watched sessions finished:")
            && text.contains("first answer")
            && text.contains("next answer"),
        "{text}"
    );
    r.finish("n-a", "EndTurn").await?;
    r.pump(1000).await?;
    ensure!(r.told().len() == 1);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn blocked_delegate_reports_before_peer_and_follows_parent_to_trash() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        open(v);
        v["uploads"] = json!(true);
        v["trash"] = json!(true);
        v["trash_children"] = json!(true);
    })
    .await?;
    r.finish(TARGET, "EndTurn").await?;
    let sent = r
        .apply(
            "go",
            json!({"name":"sessions.delegate","input":{
                "title":"Build","task_id":"t-1","brief":"Do it.","base":{"branch":"main"}
            }}),
        )
        .await?;
    let child = born(&sent)?;
    r.until("no task", |r| !r.texts(&child).is_empty())
        .await
        .context("start delegate")?;
    let peer = r
        .apply("peer", submit(TARGET, "later", json!({"notify":true})))
        .await?;
    ensure!(peer["value"]["status"] == "accepted", "{peer}");
    r.finish("n-a", "EndTurn").await?;
    r.idle("n-a").await.context("parent idle")?;
    let trash = |op: &str| json!({"tag":"trash","children":true,"session":"n-a","operation":op});
    ensure!(r.person(trash("busy")).await.is_err());
    ensure!(r.hist("n-a").await?["summary"]["trashed_ms"].is_null());
    r.says(
        &child,
        &format!(
            "STATUS: blocked\nQUESTION: help\nEVIDENCE: {}",
            "x".repeat(2000)
        ),
    )
    .await?;
    r.finish(&child, "EndTurn").await?;
    r.until("blocked reply waited for the other watch", |r| {
        !r.told().is_empty()
    })
    .await?;
    ensure!(r.told()[0].contains("STATUS: blocked"));
    r.finish("n-a", "EndTurn").await?;
    // Idle is also what it was before the last turn: every event must be read.
    for session in ["n-a", child.as_str()] {
        timeout(Duration::from_secs(60), async {
            loop {
                let row = r.hist(session).await?["summary"].take();
                if row["last"] == r.seq[session] && row["activity"] == "idle" {
                    return anyhow::Ok(());
                }
                r.pump(25).await?;
            }
        })
        .await
        .with_context(|| format!("{session} idle"))??;
    }
    r.person(trash("away")).await?;
    ensure!(r.hist(&child).await?["summary"]["trashed_ms"].is_u64());
    r.person(json!({"tag":"restore_shown","session":"n-a","operation":"back"}))
        .await?;
    ensure!(r.hist(&child).await?["summary"]["trashed_ms"].is_null());
    r.host.stop().await
}

const AGENT_USE: &str = "/v1/settings/agent-use";

async fn agent_use(r: &Rig, edit: Option<Value>, headers: &str) -> Result<(u16, Value)> {
    let method = if edit.is_some() { "PUT" } else { "GET" };
    let body = edit.map(|v| v.to_string());
    let (status, text) = r
        .host
        .request_method(method, NAME, AGENT_USE, body.as_deref(), headers)
        .await?;
    Ok((status, serde_json::from_str(&text).unwrap_or_default()))
}

/// The owner closes an account for agents. No session of an agent starts there
/// any more, also after a restart, while the owner still starts one.
#[tokio::test]
#[ignore = "staged service"]
async fn an_account_can_be_closed_for_sessions_of_agents() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        open(v);
        for flag in ["settings_agents", "settings_providers"] {
            v[flag] = json!(true);
        }
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(6);
    })
    .await?;
    r.finish(TARGET, "EndTurn").await?;
    let me = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, first) = agent_use(&r, None, &me).await?;
    assert_eq!((status, &first["revision"]), (200, &json!(0)), "{first}");
    let account = first["accounts"]
        .as_object()
        .and_then(|all| all.keys().next())
        .context("no account")?
        .clone();
    assert_eq!(
        first["accounts"][&account],
        json!({"use":"allow","closed":false})
    );
    let edit = |operation: &str, revision: u64, value: &str| json!({"operation":operation,"expected_revision":revision,"account":account,"value":value});

    // Only a person in a browser chooses, and only for an account that exists.
    let token = admin(&r.cfg, "issue", "host", "fixture").await?;
    let bearer = format!("Authorization: Bearer {token}\r\n");
    for headers in [bearer.as_str(), ""] {
        let (status, _) = agent_use(&r, Some(edit("close", 0, "deny")), headers).await?;
        assert!(matches!(status, 401 | 403), "{status}");
    }
    let mut unknown = edit("close", 0, "deny");
    unknown["account"] = json!("nobody");
    assert_eq!(agent_use(&r, Some(unknown), &me).await?.0, 422);
    for _ in 0..2 {
        let (status, now) = agent_use(&r, Some(edit("close", 0, "deny")), &me).await?;
        assert_eq!((status, &now["revision"]), (200, &json!(1)), "{now}");
        assert_eq!(now["accounts"][&account]["use"], "deny");
    }
    let (status, late) = agent_use(&r, Some(edit("other", 0, "allow")), &me).await?;
    assert_eq!(status, 409);
    assert_eq!(late["error"]["code"], "revision_conflict");

    let refused = "agent_initiated_use_denied";
    for round in ["now", "later"] {
        let no = r
            .apply(&format!("make-{round}"), make(job("no"), json!({})))
            .await?;
        assert_eq!(no["error"]["code"], refused, "{no}");
        let call = json!({"provider":"codex","title":"t","purpose":"task","text":"no"});
        let no = r
            .ask("n-a", &format!("call-{round}"), "calls.start", call)
            .await?;
        assert_eq!(no["error"]["code"], refused, "{no}");
        r.pump(300).await?;
        ensure!(r.launched().len() == 2 && !r.prompts.iter().any(|p| p.1 == "no"));
        if round == "now" {
            r.restart_closed().await?;
        }
    }
    // The choice is not about the owner.
    r.person(create("n-mine")).await?;
    r.until("the owner could not start one", |r| {
        !r.texts("n-mine").is_empty()
    })
    .await?;
    r.finish("n-mine", "EndTurn").await?;

    assert_eq!(
        agent_use(&r, Some(edit("open", 1, "allow")), &me).await?.0,
        200
    );
    let sent = r.apply("make-3", make(job("do it"), json!({}))).await?;
    let child = born(&sent)?;
    r.until("the session did not start", |r| !r.texts(&child).is_empty())
        .await?;
    r.host.stop().await
}

fn me() -> String {
    format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n")
}
async fn choose(r: &Rig, operation: &str, revision: u64, value: &str) -> Result<()> {
    let edit = json!({"operation":operation,"expected_revision":revision,"account":"fixture","value":value});
    let (status, now) = agent_use(r, Some(edit), &me()).await?;
    ensure!(status == 200, "{status} {now}");
    Ok(())
}
fn one_place(v: &mut Value) {
    open(v);
    for flag in ["settings_agents", "settings_providers"] {
        v[flag] = json!(true);
    }
    v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
}

/// `@coder` takes no agent whose account is closed, and the list says why.
#[tokio::test]
#[ignore = "staged service"]
async fn a_route_passes_by_an_account_closed_for_agents() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        one_place(v);
        v["agent_profiles"] = json!(true);
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(6);
    })
    .await?;
    let read = json!({"name":"agents.list","input":{},"selection":{"describe":false}});
    let list = |answer: &Value| answer["value"]["page"]["data"]["agents"][0].clone();
    let agent = list(&r.ask("n-a", "", "control.read", read.clone()).await?);
    let id = agent["id"].as_str().context("no agent")?;
    ensure!(agent["usable"] != false, "{agent}");
    r.ledger(&format!(
        "INSERT INTO service_agent_routes SELECT owner,'coder','implementer','routine',1,'[\"{id}\"]',1,NULL,NULL
         FROM service_agents WHERE id='{id}'"
    ))?;
    let coder = json!({"agent":"@coder","initial_prompt":"do it","title":"Made"});
    born(&r.apply("open", make(coder.clone(), json!({}))).await?)?;
    choose(&r, "close", 0, "deny").await?;
    let no = r.apply("closed", make(coder, json!({}))).await?;
    assert_eq!(no["error"]["code"], "route_exhausted", "{no}");
    let agent = list(&r.ask("n-a", "", "control.read", read.clone()).await?);
    assert_eq!(agent["usable"], false, "{agent}");
    assert_eq!(
        agent["unusable_reason"], "agent_initiated_use_denied",
        "{agent}"
    );
    r.host.stop().await
}

/// A session and a call wait for the one place. The owner closes the account.
/// Neither starts when the place is free, and both say why. A person may
/// still start the session.
#[tokio::test]
#[ignore = "staged service"]
async fn waiting_work_of_an_agent_asks_again_at_its_place() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), one_place).await?;
    let child = born(&r.apply("make", make(job("do it"), json!({}))).await?)?;
    let call = json!({"provider":"codex","title":"t","purpose":"task","text":"look"});
    let call = r.ask("n-a", "call", "calls.start", call).await?;
    let called = call["value"]["child"]
        .as_str()
        .with_context(|| format!("{call}"))?
        .to_owned();
    r.pump(1500).await?;
    ensure!(r.launched() == ["n-a"], "started without a place");
    choose(&r, "close", 0, "deny").await?;
    r.pump(1500).await?;
    // It still waits. The question belongs to the place.
    for s in [&child, &called] {
        let start = r.hist(s).await?["summary"]["start"].take();
        ensure!(start["tag"] != "refused", "{start}");
    }
    r.finish("n-a", "EndTurn").await?;
    // The caller is told that its call failed and wakes for it. That turn
    // takes the one place again and has to end before the next one waits.
    let mut told = 0;
    let mut starts = Vec::new();
    for _ in 0..160 {
        r.pump(250).await?;
        if r.told().len() > told {
            told = r.told().len();
            r.finish("n-a", "EndTurn").await?;
        }
        starts.clear();
        for s in [&child, &called] {
            starts.push(r.hist(s).await?["summary"]["start"].take());
        }
        if told > 0 && starts.iter().all(|s| s["tag"] == "refused") {
            break;
        }
    }
    for start in &starts {
        assert_eq!(
            start["reason"],
            "Account \"fixture\" is owner-started only",
            "{starts:?} {:?}",
            r.told()
        );
    }
    ensure!(r.told()[0].contains("ended: failed"), "{:?}", r.told());
    // A message of the agent is no way around it.
    let before = r.texts("n-a").len();
    // The end of its turn can still be on the way: "session busy, retry".
    let on = json!({"tag":"prompt","session":"n-a","operation":"on","text":"go on"});
    for left in (0..50).rev() {
        match r.person(on.clone()).await {
            Err(e) if left > 0 && e.to_string().contains("retry") => r.pump(50).await?,
            end => {
                end?;
                break;
            }
        }
    }
    r.until("the caller did not go on", |r| {
        r.texts("n-a").len() > before
    })
    .await?;
    r.granted().await?;
    r.apply("again", submit(&child, "again", json!({}))).await?;
    r.finish("n-a", "EndTurn").await?;
    r.pump(3000).await?;
    ensure!(
        r.launched().iter().all(|s| *s == "n-a"),
        "{:?}",
        r.launched()
    );
    r.person(json!({"tag":"resume","operation":"mine","session":child}))
        .await?;
    r.until("the owner could not start it", |r| {
        !r.texts(&child).is_empty()
    })
    .await?;
    r.host.stop().await
}

/// Closed and opened again before the place was free: nothing was lost.
#[tokio::test]
#[ignore = "staged service"]
async fn waiting_work_starts_when_the_account_is_open_again() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), one_place).await?;
    let child = born(&r.apply("make", make(job("do it"), json!({}))).await?)?;
    choose(&r, "close", 0, "deny").await?;
    r.pump(1500).await?;
    choose(&r, "open", 1, "allow").await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("it did not start", |r| !r.texts(&child).is_empty())
        .await?;
    r.host.stop().await
}

/// The release before does not know the choice. With these settings off it
/// starts nothing for an agent either. `AGENT_USE_OLD` names its program;
/// without it the choice is taken out of the ledger, which is the same to it.
#[tokio::test]
#[ignore = "staged service"]
async fn the_way_back_needs_agent_starts_switched_off() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        one_place(v);
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(6);
    })
    .await?;
    choose(&r, "close", 0, "deny").await?;
    let before = std::env::var_os("AGENT_USE_OLD");
    let old = before.as_deref().map_or(Path::new(BIN), Path::new);
    let forget = if before.is_some() {
        ""
    } else {
        "DELETE FROM service_about_layout WHERE owner GLOB 'agent-use*'"
    };
    let call = json!({"provider":"codex","title":"t","purpose":"task","text":"look"});
    for held in [false, true] {
        r.host.child.kill().await?;
        r.ledger(forget)?;
        if held {
            let mut cfg: Value = serde_json::from_slice(&fs::read(&r.cfg)?)?;
            let all = cfg.as_object_mut().context("no settings")?;
            all.remove("agent_create");
            all.remove("agent_calls");
            fs::write(&r.cfg, cfg.to_string())?;
        }
        r.host = Process::start_with(&r.cfg, old).await?;
        r.join(&["n-a", TARGET]).await?;
        let started = r.launched().len();
        if !held {
            r.granted().await?;
            // This is why a hold is needed.
            born(&r.apply("free", make(job("free"), json!({}))).await?)?;
            r.until("it did not start", |r| r.launched().len() == started + 1)
                .await?;
            continue;
        }
        let _ = r.apply("held", make(job("held"), json!({}))).await;
        let _ = r.ask("n-a", "held-call", "calls.start", call.clone()).await;
        r.pump(2000).await?;
        ensure!(r.launched().len() == started, "{:?}", r.launched());
    }
    r.host.stop().await
}

impl Rig {
    async fn restart_closed(&mut self) -> Result<()> {
        self.host.child.kill().await?;
        self.host = Process::start_with(&self.cfg, Path::new(BIN)).await?;
        self.join(&["n-a", TARGET]).await?;
        self.granted().await
    }
}
