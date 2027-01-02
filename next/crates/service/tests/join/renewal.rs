//! A long conversation that rested longer than its prompt cache lives goes on
//! in a fresh one, with a worker that only pretends to be a provider.
use super::*;
use idle_recovery::*;
use pausing::{begins, ends, kill_host, pause, queue};
use trash::{again, older, soon};

const HOUR: u64 = 3_600_000;
const HEADERS: &str = "Cookie: __Host-session=synthetic\r\n";

async fn say(ws: &mut Socket, epoch: &str, seq: u64, event: Value) -> Result<()> {
    send(ws, json!({"type":"worker_event","session_id":"n-a","worker_epoch":epoch,"runtime_seq":seq,"event":event})).await
}
fn words(text: &str) -> Value {
    json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","messageId":"m","content":{"type":"text","text":text}}})
}
fn usage(used: u64) -> Value {
    json!({"event":"context_usage","used":used,"size":200_000,"raw":{},"observed_at_ms":1})
}

/// Who rests how long, in hours.
const PROVIDERS: [(&str, u64); 2] = [("codex", 4), ("antigravity", 1)];

/// One finished turn with an answer: worker "w", sequence 6, thread "thread".
async fn rested(provider: &str, used: u64) -> Result<Lab> {
    let mut l = lab_of(provider, 3_600_000, false, true, false, |cfg| {
        for flag in ["cache_renewal", "steer", "delivery_steer"] {
            cfg[flag] = json!(true);
        }
        cfg["agent_calls"] = json!({"mode":"tasks"});
    })
    .await?;
    say(&mut l.ws, "w", 4, words("the first answer")).await?;
    say(&mut l.ws, "w", 5, usage(used)).await?;
    let id = l.start["turn"].clone();
    say(&mut l.ws, "w", 6, json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn",
        "usage":{"total_tokens":110,"input_tokens":100,"output_tokens":10,"cached_input_tokens":80}})).await?;
    until(
        &l,
        "SELECT EXISTS(SELECT 1 FROM service_end WHERE session='n-a')",
    )
    .await?;
    Ok(l)
}
async fn until(l: &Lab, sql: &str) -> Result<()> {
    settled(&l.root().join("ledger/ledger.sqlite"), sql).await
}
async fn settled(ledger: &Path, sql: &str) -> Result<()> {
    let db = rusqlite::Connection::open(ledger)?;
    clock::timeout(Duration::from_secs(8), async {
        while !db.query_row(sql, [], |r| r.get::<_, bool>(0))? {
            clock::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await
    .with_context(|| format!("waiting for {sql}"))?
}
/// Everything so far happened that much earlier. The service is down.
fn earlier(l: &Lab, ms: u64) -> Result<()> {
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.execute("UPDATE service_frames SET changed=changed-?", [ms])?;
    // What was kept of the old times is read again.
    db.execute_batch("DELETE FROM service_cache_facts; DELETE FROM service_cache_turns;")?;
    Ok(())
}
async fn later(l: &mut Lab, ms: u64, workers: Vec<Value>) -> Result<()> {
    l.host.child.kill().await?;
    earlier(l, ms)?;
    l.host = Process::start(&l.cfg).await?;
    l.ws = line(&l.host, &l.key, &l.enc, workers).await?;
    Ok(())
}
async fn page(l: &Lab) -> Result<Value> {
    let (status, body) = l
        .host
        .request("/v1/transcript", Some(r#"{"session":"n-a"}"#), &signed())
        .await?;
    ensure!(status == 200, "{body}");
    Ok(serde_json::from_str(&body)?)
}
fn signed() -> String {
    format!("Origin: https://{NAME}\r\n{HEADERS}")
}
async fn cache(l: &Lab) -> Result<Value> {
    let (status, body) = l
        .host
        .request("/v1/cache", Some(r#"{"session":"n-a"}"#), &signed())
        .await?;
    ensure!(status == 200, "{status} {body}");
    Ok(serde_json::from_str(&body)?)
}
async fn put(l: &Lab, path: &str, body: Value) -> Result<(u16, Value)> {
    let (status, text) = l
        .host
        .request_method("PUT", NAME, path, Some(&body.to_string()), &signed())
        .await?;
    Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
}
fn markers(page: &Value) -> usize {
    page.to_string().matches("context_rolled_over").count()
}
fn text(prompt: &Value) -> String {
    prompt["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .into()
}
fn decisions(l: &Lab) -> Result<Vec<String>> {
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    let mut q = db.prepare("SELECT outcome FROM service_cache_decisions ORDER BY epoch")?;
    Ok(q.query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
/// The worker ends and says so.
async fn sleeps(l: &mut Lab, seq: u64) -> Result<()> {
    let end = workers::next(&mut l.ws, "hibernate_session").await?;
    assert_eq!(end["expected_worker_epoch"], "w");
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,seq)}),
    )
    .await?;
    until(
        l,
        "SELECT exited=1 AND restart=1 FROM service_runs WHERE session='n-a'",
    )
    .await
}

async fn renews(provider: &str, hours: u64, kill: usize) -> Result<()> {
    let mut l = rested(provider, 90_000).await?;
    let before = page(&l).await?["events"]
        .as_array()
        .context("events")?
        .len();
    // Nothing happens while the cache lives.
    let warm = cache(&l).await?;
    assert_eq!(
        warm["metrics"]["strategy"]["rollover"]["due"], false,
        "{warm}"
    );
    assert_eq!(
        warm["metrics"]["strategy"]["rollover"]["idle_minutes"],
        hours * 60
    );
    assert_eq!(
        warm["metrics"]["recent_turns"][0]["cached_input_share"], 0.8,
        "{warm}"
    );
    quiet(&mut l.ws).await?;
    let alive = vec![worker(&l.start, 6)];
    later(&mut l, hours * HOUR, alive.clone()).await?;
    again(&mut l, kill == 0, alive).await?;
    sleeps(&mut l, 6).await?;
    let gone = vec![slept(&l.start, 6)];
    again(&mut l, kill == 1, gone).await?;
    let cold = cache(&l).await?;
    assert_eq!(cold["renewal"]["due"], true, "{cold}");
    assert_eq!(cold["renewal"]["dormant"], true);
    assert_eq!(markers(&page(&l).await?), 0);
    soon(&l.host, &more("second")).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(start["session"]["agent_session_id"], Value::Null, "{start}");
    if kill == 2 {
        let mut started = worker(&start, 0);
        started["worker_epoch"] = json!("w2");
        started["agent_session_id"] = Value::Null;
        started["generation"] = start["session"]["generation"].clone();
        again(&mut l, true, vec![started]).await?;
    }
    let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
    let sent = text(&prompt);
    assert!(
        sent.starts_with("<system-reminder>\nLinked Matrix sessions: ["),
        "{sent}"
    );
    assert!(
        sent.contains("<first_request>\nhello\n</first_request>"),
        "{sent}"
    );
    assert!(
        sent.contains("<your_last_reply>\nthe first answer\n</your_last_reply>"),
        "{sent}"
    );
    assert!(
        sent.contains(&format!(
            "matrix.sessions.history('n-a', {{before:{}",
            before + 1
        )),
        "{sent}"
    );
    assert!(sent.ends_with("</system-reminder>\n\nsecond"), "{sent}");
    // Everything from before is still there, and one line says what happened.
    let shown = page(&l).await?;
    assert_eq!(markers(&shown), 1);
    let events = shown["events"].as_array().context("events")?;
    assert!(events.len() > before);
    assert!(events[before..].iter().any(|e| {
        e["frame"]
            .as_str()
            .is_some_and(|f| f.contains("context_rolled_over"))
    }));
    // The person reads only what they wrote.
    let items = history(&l.host, "n-a").await?;
    assert_eq!(items["items"][1]["text"], "second", "{items}");
    assert!(items["summary"].get("context").is_none(), "{items}");
    assert_eq!(decisions(&l)?, ["renewed"]);
    // An older release continues the fresh conversation, never the old one.
    assert_eq!(older(l.root())?, "");
    begins(&mut l.ws, "w2", 2, &prompt).await?;
    say(&mut l.ws, "w2", 3, words("again")).await?;
    ends(&mut l.ws, "w2", 4, &prompt).await?;
    soon(&l.host, &more("third")).await?;
    let third = workers::next(&mut l.ws, "prompt").await?;
    assert_eq!(text(&third), "third");
    quiet(&mut l.ws).await?;
    let row = cache(&l).await?;
    assert_eq!(row["metrics"]["totals"]["renewed_turns"], 1, "{row}");
    assert_eq!(row["metrics"]["active_turn"], false);
    l.host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn an_expired_cache_starts_a_fresh_conversation() -> Result<()> {
    for (provider, hours) in PROVIDERS {
        renews(provider, hours, usize::MAX)
            .await
            .context(provider)?;
    }
    Ok(())
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn a_renewal_survives_a_kill_at_each_step() -> Result<()> {
    for (provider, hours) in PROVIDERS {
        for kill in 0..3 {
            renews(provider, hours, kill)
                .await
                .context(format!("{provider} kill {kill}"))?;
        }
    }
    Ok(())
}

/// One prompt after a long rest. Returns what the worker got.
async fn after_rest(l: &mut Lab, ms: u64, ask: &Value) -> Result<(Value, String)> {
    after_rest_at(l, 6, ms, ask).await
}
async fn after_rest_at(l: &mut Lab, seq: u64, ms: u64, ask: &Value) -> Result<(Value, String)> {
    asleep_since(l, seq, ms).await?;
    soon(&l.host, ask).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
    l.start["second"] = start.clone();
    Ok((start["session"]["agent_session_id"].clone(), text(&prompt)))
}
/// The worker ended after its last turn, and that is long ago.
async fn asleep_since(l: &mut Lab, seq: u64, ms: u64) -> Result<()> {
    l.host.child.kill().await?;
    earlier(l, ms)?;
    // The worker ended by itself, for lack of use.
    let mut settings: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    settings["idle_hibernate_ms"] = json!(50);
    fs::write(&l.cfg, settings.to_string())?;
    l.host = Process::start(&l.cfg).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, seq)]).await?;
    sleeps(l, seq).await
}
async fn keeps(mut l: Lab, ms: u64, ask: &Value, outcome: &str) -> Result<()> {
    let (thread, sent) = after_rest(&mut l, ms, ask).await?;
    assert_eq!(thread, "thread", "{outcome}");
    assert_eq!(sent, ask["text"], "{outcome}");
    assert_eq!(markers(&page(&l).await?), 0);
    assert_eq!(decisions(&l)?, [outcome]);
    l.host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn what_is_warm_small_or_a_command_continues() -> Result<()> {
    let l = rested("codex", 90_000).await?;
    keeps(l, 4 * HOUR - 60_000, &more("second"), "cache_warm").await?;
    let l = rested("codex", 79_999).await?;
    keeps(l, 9 * HOUR, &more("second"), "small_context").await?;
    let l = rested("codex", 90_000).await?;
    let mut slash = more("slash");
    slash["text"] = json!("/compact");
    keeps(l, 9 * HOUR, &slash, "not_eligible").await?;
    // The figure is from before the compaction.
    let mut l = rested("codex", 90_000).await?;
    say(&mut l.ws, "w", 7, json!({"event":"update","update":{"sessionUpdate":"compaction_update","status":"completed"}})).await?;
    until(
        &l,
        "SELECT EXISTS(SELECT 1 FROM service_frames WHERE kind='compaction')",
    )
    .await?;
    l.host.child.kill().await?;
    earlier(&l, 9 * HOUR)?;
    l.host = Process::start(&l.cfg).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 7)]).await?;
    quiet(&mut l.ws).await?;
    let seen = cache(&l).await?;
    assert_eq!(
        (&seen["renewal"]["due"], &seen["renewal"]["context_stale"]),
        (&json!(false), &json!(true))
    );
    l.host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn a_person_can_switch_it_off_for_one_session_and_for_all() -> Result<()> {
    let choice = |on: Value| json!({"session":"n-a","enabled":on});
    let l = rested("codex", 90_000).await?;
    let (status, view) = put(&l, "/v1/cache/choice", choice(json!(false))).await?;
    assert_eq!(
        (status, &view["policy"]["session_override"]),
        (200, &json!(false)),
        "{view}"
    );
    keeps(l, 9 * HOUR, &more("second"), "disabled").await?;

    let l = rested("codex", 90_000).await?;
    let edit = json!({"operation":"off","expected_revision":0,"changes":{"enabled":false}});
    let (status, saved) = put(&l, "/v1/settings/cache", edit.clone()).await?;
    assert_eq!(
        (status, &saved["preferences"]["revision"]),
        (200, &json!(1)),
        "{saved}"
    );
    assert_eq!(put(&l, "/v1/settings/cache", edit).await?.1, saved);
    let (status, body) = l
        .host
        .request("/v1/settings/cache", None, &signed())
        .await?;
    ensure!(status == 200, "{body}");
    let shown: Value = serde_json::from_str(&body)?;
    let rest = |id: &str| {
        let all = shown["providers"].as_array()?;
        all.iter().find(|p| p["id"] == id)?["builtin_idle_minutes"].as_u64()
    };
    assert_eq!(
        ["codex", "antigravity", "claude-code"].map(rest),
        [Some(240), Some(60), Some(60)],
        "{shown}"
    );
    keeps(l, 9 * HOUR, &more("second"), "disabled").await?;

    // For this session although not for all, and back to the settings.
    let mut l = rested("codex", 90_000).await?;
    put(
        &l,
        "/v1/settings/cache",
        json!({"operation":"off","expected_revision":0,"changes":{"enabled":false}}),
    )
    .await?;
    put(&l, "/v1/cache/choice", choice(json!(true))).await?;
    put(&l, "/v1/cache/choice", choice(Value::Null)).await?;
    assert_eq!(cache(&l).await?["renewal"]["policy"]["enabled"], false);
    put(&l, "/v1/cache/choice", choice(json!(true))).await?;
    let (thread, sent) = after_rest(&mut l, 9 * HOUR, &more("second")).await?;
    assert_eq!(thread, Value::Null);
    assert!(sent.ends_with("second") && sent.contains("Context renewed"));
    l.host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn open_work_and_a_pause_keep_the_conversation() -> Result<()> {
    // A call this session made and was not told the end of. Another session
    // that it wrote to reports by itself, as in the previous Matrix.
    for (sql, blocked) in [
        (
            "INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms,state) VALUES('c','n-a','o','d','task','a','n-other','p','t',1,'open')",
            json!("background"),
        ),
        (
            "INSERT INTO agent_watches(call,caller,child,prompt,created_ms) VALUES('c','n-a','n-other','p',1)",
            Value::Null,
        ),
    ] {
        let mut l = rested("codex", 90_000).await?;
        l.host.child.kill().await?;
        earlier(&l, 9 * HOUR)?;
        let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
        db.execute_batch(&format!(
            "PRAGMA foreign_keys=OFF; PRAGMA ignore_check_constraints=ON; {sql}"
        ))?;
        drop(db);
        l.host = Process::start(&l.cfg).await?;
        l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 6)]).await?;
        if blocked.is_null() {
            sleeps(&mut l, 6).await?;
        }
        quiet(&mut l.ws).await?;
        let view = cache(&l).await?;
        assert_eq!(view["renewal"]["renewal_blocked_by"], blocked, "{view}");
        assert_eq!(view["renewal"]["due"], blocked.is_null(), "{view}");
        l.host.stop().await?;
    }

    // A paused queue stays as it is, also over the end of the worker.
    let mut l = rested("codex", 90_000).await?;
    soon(&l.host, &pause("halt", true)).await?;
    let alive = vec![worker(&l.start, 6)];
    later(&mut l, 9 * HOUR, alive).await?;
    sleeps(&mut l, 6).await?;
    soon(&l.host, &more("second")).await?;
    quiet(&mut l.ws).await?;
    assert_eq!(queue(&l).await?, json!(["second"]));
    assert_eq!(markers(&page(&l).await?), 0);
    soon(&l.host, &pause("go", false)).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(
        start["session"]["agent_session_id"],
        Value::Null,
        "{:?}",
        decisions(&l)?
    );
    let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
    assert!(text(&prompt).ends_with("\n\nsecond"));
    l.host.stop().await
}

/// The prompt that found the worker on its way out is delivered once, in the
/// fresh conversation, and a prompt that was not delivered keeps its words.
#[tasks::test]
#[ignore = "staged Pack"]
async fn a_prompt_during_the_end_goes_out_once() -> Result<()> {
    let mut l = rested("codex", 90_000).await?;
    let alive = vec![worker(&l.start, 6)];
    later(&mut l, 4 * HOUR, alive).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    soon(&l.host, &more("second")).await?;
    quiet(&mut l.ws).await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,6)}),
    )
    .await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(start["session"]["agent_session_id"], Value::Null);
    let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
    let first = text(&prompt);
    assert!(first.ends_with("\n\nsecond"));
    // The turn began and ended without a word. The next one still explains.
    begins(&mut l.ws, "w2", 2, &prompt).await?;
    ends(&mut l.ws, "w2", 3, &prompt).await?;
    soon(&l.host, &more("third")).await?;
    let next = workers::next(&mut l.ws, "prompt").await?;
    assert_eq!(text(&next), first.replace("\n\nsecond", "\n\nthird"));
    quiet(&mut l.ws).await?;
    assert_eq!(markers(&page(&l).await?), 1);
    l.host.stop().await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn without_the_switch_nothing_changes() -> Result<()> {
    let mut l = rested("codex", 90_000).await?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    settings["cache_renewal"] = json!(false);
    fs::write(&l.cfg, settings.to_string())?;
    kill_host(&mut l, true, 6).await?;
    assert_ne!(
        l.host
            .request("/v1/cache", Some(r#"{"session":"n-a"}"#), &signed())
            .await?
            .0,
        200
    );
    let (thread, sent) = after_rest(&mut l, 9 * HOUR, &more("second")).await?;
    assert_eq!((thread, sent.as_str()), (json!("thread"), "second"));
    assert_eq!(decisions(&l)?, Vec::<String>::new());
    l.host.stop().await
}

/// A fork's first turn reads its source's cache, and a session that another
/// agent made or wrote to is not this person's to renew.
#[tasks::test]
#[ignore = "staged Pack"]
async fn forks_calls_and_agents_keep_the_conversation() -> Result<()> {
    for (sql, outcome) in [
        (
            "INSERT INTO service_forks VALUES('n-a','n-other',x'7b7d','t',NULL,'',0)",
            "fork",
        ),
        (
            "INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms,state) VALUES('c','n-other','o','d','task','a','n-a','p','t',1,'finished')",
            "ineligible",
        ),
    ] {
        let mut l = rested("codex", 90_000).await?;
        l.host.child.kill().await?;
        let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
        db.execute_batch(&format!(
            "PRAGMA foreign_keys=OFF; PRAGMA ignore_check_constraints=ON; {sql}"
        ))
        .context(outcome)?;
        drop(db);
        l.host = Process::start(&l.cfg).await?;
        l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 6)]).await?;
        let on = json!({"session":"n-a","enabled":true});
        assert_eq!(put(&l, "/v1/cache/choice", on).await?.0, 422, "{outcome}");
        keeps(l, 9 * HOUR, &more("second"), outcome).await?;
    }
    Ok(())
}

/// A turn that a person stopped is over. A long rest after it counts.
#[tasks::test]
#[ignore = "staged Pack"]
async fn a_stopped_turn_can_be_followed_by_a_fresh_conversation() -> Result<()> {
    let mut l = rested("codex", 90_000).await?;
    soon(&l.host, &more("second")).await?;
    let prompt = workers::next(&mut l.ws, "prompt").await?;
    begins(&mut l.ws, "w", 7, &prompt).await?;
    say(&mut l.ws, "w", 8, usage(91_000)).await?;
    pausing::running(&l, "second").await?;
    soon(
        &l.host,
        &json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"second"}),
    )
    .await?;
    workers::next(&mut l.ws, "cancel_turn").await?;
    say(
        &mut l.ws,
        "w",
        9,
        json!({"event":"turn_ended","turn_id":prompt["command_id"],"stop_reason":"Cancelled"}),
    )
    .await?;
    until(&l, "SELECT count(*)=2 FROM service_end WHERE session='n-a'").await?;
    let alive = vec![worker(&l.start, 9)];
    later(&mut l, 4 * HOUR, alive).await?;
    sleeps(&mut l, 9).await?;
    soon(&l.host, &more("third")).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(start["session"]["agent_session_id"], Value::Null);
    let sent = text(&workers::ready(&mut l.ws, &start, "w2").await?);
    assert!(
        sent.contains("second") && sent.ends_with("\n\nthird"),
        "{sent}"
    );
    l.host.stop().await
}

/// The service ends after the prompt left and before the worker answered. It
/// is not sent again, and the session stays in its fresh conversation.
#[tasks::test]
#[ignore = "staged Pack"]
async fn a_prompt_in_doubt_is_not_sent_again() -> Result<()> {
    let mut l = rested("codex", 90_000).await?;
    let (thread, _) = after_rest(&mut l, 4 * HOUR, &more("second")).await?;
    assert_eq!(thread, Value::Null);
    let mut started = worker(&l.start, 1);
    started["worker_epoch"] = json!("w2");
    started["agent_session_id"] = Value::Null;
    started["generation"] = l.start["second"]["session"]["generation"].clone();
    again(&mut l, true, vec![started]).await?;
    quiet(&mut l.ws).await?;
    assert_eq!(markers(&page(&l).await?), 1);
    assert_eq!(decisions(&l)?, ["renewed"]);
    l.host.stop().await
}

/// What a person added to a running turn is often the last thing they wanted.
#[tasks::test]
#[ignore = "staged Pack"]
async fn the_digest_quotes_what_was_added_to_a_turn() -> Result<()> {
    let mut l = rested("codex", 90_000).await?;
    soon(&l.host, &more("second")).await?;
    let prompt = workers::next(&mut l.ws, "prompt").await?;
    begins(&mut l.ws, "w", 7, &prompt).await?;
    pausing::running(&l, "second").await?;
    soon(&l.host, &json!({"tag":"steer","operation":"add","session":"n-a","prompt":"second","text":"only the small one"})).await?;
    let steer = workers::next(&mut l.ws, "steer").await?;
    say(&mut l.ws, "w", 8, json!({"event":"update","update":{"sessionUpdate":"cowboy_steering_result","cmid":steer["cmid"],"outcome":"injected"}})).await?;
    say(&mut l.ws, "w", 9, usage(91_000)).await?;
    ends(&mut l.ws, "w", 10, &prompt).await?;
    until(&l, "SELECT count(*)=2 FROM service_end WHERE session='n-a'").await?;
    until(
        &l,
        "SELECT state='taken' FROM service_steers WHERE operation='add'",
    )
    .await?;
    let (thread, sent) = after_rest_at(&mut l, 10, 9 * HOUR, &more("third")).await?;
    assert_eq!(thread, Value::Null);
    let (asked, added) = (sent.find("second"), sent.find("only the small one"));
    assert!(asked.is_some() && asked < added, "{sent}");
    l.host.stop().await
}

/// A fault while the fresh conversation is prepared, or after it began, never
/// keeps the prompt from going out.
#[tasks::test]
#[ignore = "staged Pack"]
async fn a_fault_of_the_renewal_never_fails_the_prompt() -> Result<()> {
    const FACTS: &str = "UPDATE service_cache_facts SET body='broken'";
    for (before, after) in [(FACTS, ""), ("", FACTS)] {
        let mut l = rested("codex", 90_000).await?;
        asleep_since(&mut l, 6, 9 * HOUR).await?;
        let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(before)?;
        soon(&l.host, &more("second")).await.context(before)?;
        let start = workers::next(&mut l.ws, "ensure_session").await?;
        db.execute_batch(after)?;
        let sent = text(&workers::ready(&mut l.ws, &start, "w2").await?);
        let thread = &start["session"]["agent_session_id"];
        if before.is_empty() {
            assert!(thread.is_null() && sent.contains("Context renewed"));
            assert!(sent.ends_with("\n\nsecond"), "{sent}");
        } else {
            assert_eq!((thread, sent.as_str()), (&json!("thread"), "second"));
            assert_eq!(markers(&page(&l).await?), 0);
            assert_eq!(decisions(&l)?, ["record_failed"]);
        }
        quiet(&mut l.ws).await?;
        l.host.stop().await?;
    }
    Ok(())
}

/// The worker is gone without being asked, and the person presses Resume
/// after a long rest. Only a clean end is followed by a fresh conversation.
#[tasks::test]
#[ignore = "staged Pack"]
async fn resuming_after_the_end_of_the_worker() -> Result<()> {
    for (state, renewed) in [("exited", true), ("crashed", false)] {
        let mut l = rested("codex", 90_000).await?;
        let status = json!({"event":"status","state":state,"detail":"gone"});
        say(&mut l.ws, "w", 7, status).await?;
        let mut gone = worker(&l.start, 7);
        gone["state"] = json!(state);
        send(&mut l.ws, json!({"type":"snapshot","worker":gone.clone()})).await?;
        until(
            &l,
            "SELECT count(*)=7 FROM service_frames WHERE session='n-a'",
        )
        .await?;
        later(&mut l, 9 * HOUR, vec![gone.clone()]).await?;
        soon(&l.host, &more("second")).await?;
        quiet(&mut l.ws).await?;
        let resume = json!({"tag":"resume","session":"n-a","operation":"again"});
        soon(&l.host, &resume).await.context(state)?;
        if !renewed {
            workers::next(&mut l.ws, "drain_crashed_worker").await?;
            let drained = slept(&l.start, 7);
            send(&mut l.ws, json!({"type":"snapshot","worker":drained})).await?;
        }
        let start = workers::next(&mut l.ws, "ensure_session")
            .await
            .context(state)?;
        let thread = &start["session"]["agent_session_id"];
        let sent = text(&workers::ready(&mut l.ws, &start, "w2").await?);
        let (kept, outcome) = if renewed {
            assert!(sent.contains("Context renewed") && sent.ends_with("\n\nsecond"));
            (Value::Null, "renewed")
        } else {
            assert_eq!(sent, "second");
            (json!("thread"), "interrupted")
        };
        assert_eq!((thread, decisions(&l)?), (&kept, vec![outcome.to_owned()]));
        quiet(&mut l.ws).await?;
        l.host.stop().await?;
    }
    Ok(())
}

/// The start of the fresh conversation never arrived. The prompt is held,
/// and the next start carries the same words once.
#[tasks::test]
#[ignore = "staged Pack"]
async fn a_held_start_resumes_in_the_fresh_conversation() -> Result<()> {
    for (provider, hours) in PROVIDERS {
        let mut l = rested(provider, 90_000).await?;
        // The line stays up for more than a minute.
        let mut settings: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
        settings["account"]["policy"]["write_ms"] = json!(15_000);
        settings["account"]["policy"]["lease_ms"] = json!(10_000);
        fs::write(&l.cfg, settings.to_string())?;
        let alive = vec![worker(&l.start, 6)];
        later(&mut l, hours * HOUR, alive).await?;
        sleeps(&mut l, 6).await?;
        soon(&l.host, &more("second")).await?;
        let lost = workers::next(&mut l.ws, "ensure_session").await?;
        assert_eq!(lost["session"]["agent_session_id"], Value::Null);
        let gone = vec![slept(&l.start, 6)];
        again(&mut l, true, gone).await?;
        quiet(&mut l.ws).await?;
        let items = history(&l.host, "n-a").await?;
        assert_eq!(items["items"][1]["state"]["tag"], "held", "{items}");
        assert_eq!(markers(&page(&l).await?), 1);
        // After a quiet minute without that worker the start is settled.
        clock::timeout(Duration::from_secs(100), async {
            while history(&l.host, "n-a").await?["summary"]["start"]["tag"] == "unknown" {
                let beat = json!({"type":"heartbeat","sent_at_ms":1}).to_string();
                l.ws.send(Message::Text(beat.into())).await?;
                quiet(&mut l.ws).await?;
            }
            anyhow::Ok(())
        })
        .await??;
        soon(
            &l.host,
            &json!({"tag":"resume","session":"n-a","operation":"again"}),
        )
        .await?;
        let start = match workers::next(&mut l.ws, "ensure_session").await {
            Ok(start) => start,
            Err(e) => anyhow::bail!("{e:#} {items} {}", history(&l.host, "n-a").await?),
        };
        assert_eq!(start["session"]["agent_session_id"], Value::Null);
        let sent = text(&workers::ready(&mut l.ws, &start, "w3").await?);
        assert_eq!(sent.matches("Context renewed").count(), 1, "{sent}");
        assert!(sent.contains("the first answer") && sent.ends_with("\n\nsecond"));
        quiet(&mut l.ws).await?;
        assert_eq!(markers(&page(&l).await?), 1);
        l.host.stop().await?;
    }
    Ok(())
}

/// Reading a long conversation is never one long read, and no write waits
/// for it. What was not read in yet decides nothing.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_long_conversation_holds_up_no_write() -> Result<()> {
    const TURNS: u64 = 2_000;
    const FRAMES: u64 = 40;
    let mut l = rested("codex", 90_000).await?;
    l.host.child.kill().await?;
    {
        let mut db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
        // Old turns of an earlier worker stand before the one that there is.
        db.execute_batch("PRAGMA foreign_keys=OFF;")?;
        let tx = db.transaction()?;
        let all = TURNS * FRAMES;
        tx.execute(
            "UPDATE service_frames SET position=position+? WHERE session='n-a'",
            [all * 2],
        )?;
        tx.execute(
            "UPDATE service_frames SET position=position-? WHERE session='n-a'",
            [all],
        )?;
        tx.execute_batch("INSERT INTO transcript_heads SELECT session,'old',0,0,0,0 FROM transcript_heads WHERE session='n-a' LIMIT 1;")?;
        {
            let who: Vec<u8> = tx.query_row(
                "SELECT principal FROM service_ops WHERE session='n-a' LIMIT 1",
                [],
                |r| r.get(0),
            )?;
            let mut event = tx.prepare("INSERT INTO transcript_events VALUES('n-a','old',?,?)")?;
            let mut row =
                tx.prepare("INSERT INTO service_frames VALUES('n-a',?1,'old',?1,?2,?3)")?;
            for n in 0..TURNS {
                let id = format!("old-{n}");
                for k in 1..=FRAMES {
                    let at = n * FRAMES + k;
                    let (body, kind) = match k {
                        1 => (json!({"event":"turn_started","turn_id":id}), None),
                        FRAMES => (
                            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn",
                            "usage":{"input_tokens":100,"output_tokens":10,"cached_input_tokens":90}}),
                            None,
                        ),
                        2 => (usage(90_000), Some("context_usage")),
                        _ => (words(&"word ".repeat(60)), None),
                    };
                    let frame = json!({"type":"runtime","frame":{"type":"worker_event","session_id":"n-a","worker_epoch":"old","runtime_seq":at,"event":body}});
                    event.execute((at, frame.to_string()))?;
                    row.execute((at, 1_700_000_000_000 + at, kind))?;
                }
                tx.execute(
                    "INSERT INTO service_begin VALUES(?,'n-a','old',?)",
                    (&id, n * FRAMES + 1),
                )?;
                tx.execute(
                    "INSERT INTO service_end VALUES(?,'n-a','old',?)",
                    (&id, (n + 1) * FRAMES),
                )?;
                tx.execute(
                    "INSERT INTO service_ops VALUES('n-a',?,?,?)",
                    (format!("command:{id}"), &who, &id),
                )?;
            }
        }
        tx.execute_batch("DELETE FROM service_cache_facts; DELETE FROM service_cache_turns;")?;
        tx.commit()?;
    }
    l.host = Process::start(&l.cfg).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 6)]).await?;
    let first = cache(&l).await?;
    assert_eq!(
        first["metrics"]["coverage"]["backfill_complete"], false,
        "{}",
        first["metrics"]["coverage"]
    );
    // One write after the other, alone and while the page is asked for
    // without a pause. Until it is read in, each look takes in a part.
    let write = async |n: u64| {
        let edit = json!({"operation":format!("e{n}"),"expected_revision":n,"changes":{"enabled":n % 2 == 1}});
        let at = clock::Instant::now();
        let (status, saved) = put(&l, "/v1/settings/cache", edit).await?;
        ensure!(status == 200, "{status} {saved}");
        anyhow::Ok(at.elapsed().as_millis())
    };
    let done = std::cell::Cell::new(false);
    let complete = std::cell::Cell::new(false);
    let look = async || {
        let mut shown = Vec::new();
        while !done.get() {
            let at = clock::Instant::now();
            let seen = cache(&l).await?;
            shown.push(at.elapsed().as_millis());
            if seen["metrics"]["coverage"]["backfill_complete"] == true {
                complete.set(true);
            }
        }
        anyhow::Ok(shown)
    };
    let writes = async {
        let mut beside = Vec::new();
        while !complete.get() || beside.len() < 100 {
            beside.push(write(beside.len() as u64).await?);
            clock::sleep(Duration::from_millis(5)).await;
            ensure!(beside.len() < 5_000, "never read in");
        }
        done.set(true);
        anyhow::Ok(beside)
    };
    let (beside, one, two) = tokio::join!(writes, look(), look());
    let (mut beside, mut shown) = (beside?, one?);
    shown.extend(two?);
    let n = beside.len() as u64;
    let mut alone = Vec::new();
    for k in n..n + 100 {
        alone.push(write(k).await?);
    }
    for times in [&mut beside, &mut shown, &mut alone] {
        times.sort_unstable();
    }
    let mid = |t: &[u128]| t[t.len() / 2];
    println!(
        "ms, middle/longest: write alone {}/{}, beside {}/{}, view {}/{} ({} looks)",
        mid(&alone),
        alone[alone.len() - 1],
        mid(&beside),
        beside[beside.len() - 1],
        mid(&shown),
        shown[shown.len() - 1],
        shown.len()
    );
    let seen = cache(&l).await?;
    assert_eq!(seen["metrics"]["totals"]["total_turns"], 1000, "{seen}");
    assert_eq!(seen["metrics"]["totals"]["renewed_turns"], 0);
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    let kept: (u64, u64) = db.query_row(
        "SELECT (SELECT count(*) FROM service_cache_turns),through FROM service_cache_facts",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(kept, (TURNS + 1, TURNS * FRAMES + 6));
    assert!(mid(&beside) < mid(&alone) * 4 + 15, "{beside:?} {alone:?}");
    l.host.stop().await
}

/// The program runs on one Machine, the files are on another one. Both answer
/// like their executors: one workspace is made, and later only found again.
struct Apart {
    host: Process,
    cfg: PathBuf,
    enc: String,
    head: (PathBuf, Socket),
    hands: (PathBuf, Socket),
    asked: Vec<String>,
}
impl Apart {
    async fn connect(
        host: &Process,
        key: &Path,
        enc: &str,
        name: &str,
        w: Value,
    ) -> Result<Socket> {
        let mut ws = prove_on(host, key, enc, false, name).await?;
        let welcome = read(&mut ws).await?;
        read(&mut ws).await?;
        let mut inv = frame("runtime");
        inv["frame"]["controller_epoch"] = welcome["controller_epoch"].clone();
        inv["frame"]["workers"] = w;
        ws.send(Message::Text(inv.to_string().into())).await?;
        Ok(ws)
    }
    async fn open(root: &Path, provider: &str) -> Result<Self> {
        let cfg = config_for(root, provider, Some(3_600_000), 1)?;
        let mut set: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
        for flag in ["cache_renewal", "hibernate", "session_reload"] {
            set[flag] = json!(true);
        }
        if provider == "antigravity" {
            set["floors"] = json!({"fixture":crate::floor::set(root)?});
        }
        for (name, part) in files_elsewhere(provider) {
            set[name] = part;
        }
        fs::write(&cfg, set.to_string())?;
        let host = Process::start(&cfg).await?;
        let (key, enc) = enroll(&host, root).await?;
        let files = root.join("hands-key");
        let body = serde_json::to_string(&EnrollmentRequest {
            token: "hands-token",
            public_key: &keypair(&files)?,
            encryption_public_key: &enc,
        })?;
        assert_eq!(host.http("/api/machine/enroll", Some(&body)).await?.0, 200);
        // A network rule signs for the line that came last.
        let hands = Self::connect(&host, &files, &enc, "hands", json!([])).await?;
        let head = Self::connect(&host, &key, &enc, "fixture", json!([])).await?;
        Ok(Self {
            host,
            cfg,
            enc,
            head: (key, head),
            hands: (files, hands),
            asked: vec![],
        })
    }
    /// The service was killed, and both lines come back.
    async fn again(&mut self, workers: Value) -> Result<()> {
        self.host.child.kill().await?;
        self.host = Process::start(&self.cfg).await?;
        let (key, files) = (&self.head.0, &self.hands.0);
        self.hands.1 = Self::connect(&self.host, files, &self.enc, "hands", json!([])).await?;
        self.head.1 = Self::connect(&self.host, key, &self.enc, "fixture", workers).await?;
        Ok(())
    }
    /// The next order for the worker. What the service asks of the executors
    /// before it is answered and noted.
    async fn next(&mut self, kind: &str) -> Result<Value> {
        let told = clock::timeout(Duration::from_secs(800), async {
            // A Claude account waits ten minutes after two crashes, and a line
            // that says nothing for so long is given up.
            let mut turn = 0_u64;
            loop {
                turn += 1;
                let wait = Duration::from_millis(if turn < 100 { 20 } else { 200 });
                if turn.is_multiple_of(25) {
                    for ws in [&mut self.head.1, &mut self.hands.1] {
                        let beat = json!({"type":"heartbeat","sent_at_ms":1});
                        ws.send(Message::Text(beat.to_string().into())).await?;
                    }
                }
                for head in [true, false] {
                    let ws = if head {
                        &mut self.head.1
                    } else {
                        &mut self.hands.1
                    };
                    let Ok(got) = clock::timeout(wait, read_any(ws)).await else {
                        continue;
                    };
                    let got = got?;
                    let command = if got["type"] == "command" {
                        &got["command"]
                    } else {
                        &got["frame"]["command"]
                    };
                    if command["command"] == "execution" {
                        let action = &command["request"]["action"];
                        let (place, response) =
                            (if head { "head" } else { "hands" }, answer(action));
                        self.asked
                            .push(format!("{place} {}", action["kind"].as_str().unwrap_or("")));
                        let reply = json!({"type":"event","event":{"event":"execution_response",
                            "request_id":command["request_id"],"response":response?}});
                        ws.send(Message::Text(reply.to_string().into())).await?;
                    } else if command["command"] == kind {
                        ensure!(head, "the files' Machine got {kind}");
                        return Ok(command.clone());
                    } else {
                        ensure!(command.is_null(), "{command} instead of {kind}");
                    }
                }
            }
        })
        .await;
        match told {
            Ok(told) => told,
            Err(_) => anyhow::bail!(
                "waiting for {kind}, asked {:?}, {}",
                self.asked,
                history(&self.host, "n-a").await?
            ),
        }
    }
    async fn ready(&mut self, start: &Value, epoch: &str) -> Result<Value> {
        let mut w = worker(start, 0);
        w["worker_epoch"] = json!(epoch);
        w["agent_session_id"] = start["session"]["agent_session_id"].clone();
        w["generation"] = start["session"]["generation"].clone();
        send(&mut self.head.1, json!({"type":"snapshot","worker":w})).await?;
        say(
            &mut self.head.1,
            epoch,
            1,
            json!({"event":"status","state":"running"}),
        )
        .await?;
        self.next("prompt").await
    }
}
fn answer(action: &Value) -> Result<Value> {
    let session = action["session_id"].as_str().unwrap_or_default();
    Ok(match action["kind"].as_str() {
        Some("prepare_runtime") => json!({"kind":"runtime_prepared",
            "runtime":{"machine_id":"fixture","cwd":format!("/head/{session}")}}),
        Some("prepare") => json!({"kind":"prepared","binding":{
            "schema":1,"id":"binding","revision":1,"runtime":action["runtime"],
            "environment":{"machine_id":"hands","id":"env","incarnation":"inc",
                "executor_digest":format!("sha256:{}", "a".repeat(64)),"protocol":1},
            "workspace":{"id":action["workspace_id"],"worktree_id":session,
                "source_path":"/source","cwd":format!("/work/{session}")},
            "access":"project"}}),
        Some("call") if action["command"]["kind"] == "describe" => {
            let b = &action["binding"];
            json!({"kind":"call","response":{"kind":"ready","initialization":{},"event_cursor":0,
                "scope":{"binding_id":b["id"],"revision":b["revision"],
                    "incarnation":b["environment"]["incarnation"]}}})
        }
        Some("install_call_gateway" | "revoke_call_gateway") => json!({"kind":"call_gateway"}),
        _ => anyhow::bail!("unexpected {action}"),
    })
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn a_program_away_from_its_files_starts_fresh_beside_the_same_worktree() -> Result<()> {
    // Claude Code runs only there, and only in a build with the gate open.
    let claude = cfg!(feature = "claude-open").then_some(("claude-code", 1));
    for (provider, hours) in PROVIDERS.into_iter().chain(claude) {
        for kill in 0..4 {
            renews_apart(provider, hours, kill)
                .await
                .with_context(|| format!("{provider} kill {kill}"))?;
        }
    }
    Ok(())
}
async fn renews_apart(provider: &str, hours: u64, kill: usize) -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut l = Apart::open(root.path(), provider).await?;
    api(
        &l.host,
        &json!({"tag":"create","provider":provider,"session":"n-a","operation":"one",
        "project":"demo","first":"hello"}),
    )
    .await?;
    let first = l.next("ensure_session").await?;
    let binding = first["session"]["execution_binding"].clone();
    assert!(binding.to_string().contains("/work/n-a"), "{first}");
    assert_eq!(l.asked[..2], ["head prepare_runtime", "hands prepare"]);
    let prompt = l.ready(&first, "w").await?;
    let id = &prompt["command_id"];
    // Only Claude Code says what it wrote to the cache.
    let written = (provider == "claude-code").then_some(15);
    let ws = &mut l.head.1;
    for (seq, event) in [
        (
            2,
            json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
        ),
        (
            3,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        ),
        (4, words("the first answer")),
        (5, usage(90_000)),
        (
            6,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn",
                "usage":{"total_tokens":110,"input_tokens":100,"output_tokens":10,"cached_input_tokens":80,
                    "cache_write_tokens":written}}),
        ),
    ] {
        say(ws, "w", seq, event).await?;
    }
    let ledger = root.path().join("ledger/ledger.sqlite");
    settled(
        &ledger,
        "SELECT EXISTS(SELECT 1 FROM service_end WHERE session='n-a')",
    )
    .await?;

    // Both lines come back after the cache is gone, and the worker ends.
    l.host.child.kill().await?;
    let db = rusqlite::Connection::open(&ledger)?;
    db.execute(
        "UPDATE service_frames SET changed=changed-?",
        [hours * HOUR],
    )?;
    db.execute_batch("DELETE FROM service_cache_facts; DELETE FROM service_cache_turns;")?;
    drop(db);
    let mut set: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    set["idle_hibernate_ms"] = json!(50);
    fs::write(&l.cfg, set.to_string())?;
    let alive = json!([worker(&first, 6)]);
    l.again(alive.clone()).await?;
    let (status, seen) = l
        .host
        .request("/v1/cache", Some(r#"{"session":"n-a"}"#), &signed())
        .await?;
    ensure!(status == 200, "{status} {seen}");
    let seen: Value = serde_json::from_str(&seen)?;
    for known in [
        &seen["metrics"]["recent_turns"][0],
        &seen["metrics"]["totals"],
    ] {
        assert_eq!(known["uncached_input_tokens"], 20, "{seen}");
        assert_eq!(known["cache_write_tokens"], json!(written), "{seen}");
        assert_eq!(
            known["other_uncached_input_tokens"],
            json!(written.map(|n| 20 - n)),
            "{seen}"
        );
    }
    let strategy = &seen["metrics"]["strategy"]["rollover"];
    assert_eq!(strategy["idle_minutes"], hours * 60, "{seen}");
    if kill == 0 {
        l.again(alive).await?;
    }
    l.next("hibernate_session").await?;
    send(
        &mut l.head.1,
        json!({"type":"snapshot","worker":slept(&first, 6)}),
    )
    .await?;
    settled(
        &ledger,
        "SELECT exited=1 AND restart=1 FROM service_runs WHERE session='n-a'",
    )
    .await?;

    if kill == 1 {
        l.again(json!([slept(&first, 6)])).await?;
    }
    l.asked.clear();
    soon(&l.host, &more("second")).await?;
    let start = l.next("ensure_session").await?;
    assert_eq!(start["session"]["agent_session_id"], Value::Null, "{start}");
    assert_eq!(start["session"]["execution_binding"], binding, "{start}");
    assert_eq!(start["session"]["cwd"], first["session"]["cwd"]);
    // The worktree was found, not made.
    assert!(!l.asked.is_empty(), "the files' Machine was not asked");
    assert!(l.asked.iter().all(|a| a == "hands call"), "{:?}", l.asked);
    if kill == 2 {
        let mut started = worker(&start, 0);
        started["worker_epoch"] = json!("w2");
        started["agent_session_id"] = Value::Null;
        started["generation"] = start["session"]["generation"].clone();
        l.again(json!([started])).await?;
    }
    let sent = text(&l.ready(&start, "w2").await?);
    assert!(
        sent.contains("<your_last_reply>\nthe first answer\n</your_last_reply>")
            && sent.ends_with("</system-reminder>\n\nsecond"),
        "{sent}"
    );
    // It went out once.
    let second = clock::timeout(Duration::from_secs(1), l.next("prompt")).await;
    assert!(second.is_err(), "{:?}", second.map(|p| p.is_ok()));
    l.host.stop().await
}
