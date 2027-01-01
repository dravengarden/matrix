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

/// One finished turn with an answer: worker "w", sequence 6, thread "thread".
async fn rested(provider: &str, used: u64) -> Result<Lab> {
    let mut l = lab_of(provider, 3_600_000, false, true, false, |cfg| {
        cfg["cache_renewal"] = json!(true);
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
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    timeout(Duration::from_secs(8), async {
        while !db.query_row(sql, [], |r| r.get::<_, bool>(0))? {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await
    .with_context(|| format!("waiting for {sql}"))?
}
/// Everything so far happened that much earlier. The service is down.
fn earlier(l: &Lab, ms: u64) -> Result<()> {
    rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?
        .execute("UPDATE service_frames SET changed=changed-?", [ms])?;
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

#[tokio::test]
#[ignore = "staged Pack"]
async fn an_expired_cache_starts_a_fresh_conversation() -> Result<()> {
    renews("codex", 4, usize::MAX).await.context("codex")?;
    renews("antigravity", 1, usize::MAX)
        .await
        .context("antigravity")
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_renewal_survives_a_kill_at_each_step() -> Result<()> {
    for kill in 0..3 {
        renews("codex", 4, kill)
            .await
            .context(format!("kill {kill}"))?;
    }
    Ok(())
}

/// One prompt after a long rest. Returns what the worker got.
async fn after_rest(l: &mut Lab, ms: u64, ask: &Value) -> Result<(Value, String)> {
    l.host.child.kill().await?;
    earlier(l, ms)?;
    // The worker ended by itself, for lack of use.
    let mut settings: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    settings["idle_hibernate_ms"] = json!(50);
    fs::write(&l.cfg, settings.to_string())?;
    l.host = Process::start(&l.cfg).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 6)]).await?;
    sleeps(l, 6).await?;
    soon(&l.host, ask).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
    l.start["second"] = start.clone();
    Ok((start["session"]["agent_session_id"].clone(), text(&prompt)))
}
async fn keeps(mut l: Lab, ms: u64, ask: &Value, outcome: &str) -> Result<()> {
    let (thread, sent) = after_rest(&mut l, ms, ask).await?;
    assert_eq!(thread, "thread", "{outcome}");
    assert_eq!(sent, ask["text"], "{outcome}");
    assert_eq!(markers(&page(&l).await?), 0);
    assert_eq!(decisions(&l)?, [outcome]);
    l.host.stop().await
}

#[tokio::test]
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

#[tokio::test]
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
    assert_eq!(
        serde_json::from_str::<Value>(&body)?["providers"][0]["builtin_idle_minutes"],
        240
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

#[tokio::test]
#[ignore = "staged Pack"]
async fn open_work_and_a_pause_keep_the_conversation() -> Result<()> {
    // A call this session made and was not told the end of.
    let mut l = rested("codex", 90_000).await?;
    l.host.child.kill().await?;
    earlier(&l, 9 * HOUR)?;
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.execute_batch("PRAGMA foreign_keys=OFF;
        INSERT INTO agent_watches(call,caller,child,prompt,created_ms) VALUES('c','n-a','n-other','p',1);")?;
    drop(db);
    l.host = Process::start(&l.cfg).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 6)]).await?;
    quiet(&mut l.ws).await?;
    let view = cache(&l).await?;
    assert_eq!(
        view["renewal"]["renewal_blocked_by"], "background",
        "{view}"
    );
    l.host.stop().await?;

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
#[tokio::test]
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
#[tokio::test]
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
#[tokio::test]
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
#[tokio::test]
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
#[tokio::test]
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
