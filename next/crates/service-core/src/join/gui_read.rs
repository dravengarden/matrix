use super::*;
use axum::{
    Extension,
    body::{Body, to_bytes},
    http::Request as HttpRequest,
};
use futures_util::StreamExt;
use tower::ServiceExt;

fn fixture(count: usize) -> Result<(tempfile::TempDir, Joined)> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| {
        for n in 0..count {
            let reg = json!({"owner":{"Person":"reader"},"provider":"fixture","digest":"digest","creation":"one"});
            tx.execute("INSERT INTO service_sessions VALUES(?,?)",(format!("n-{n}"),serde_json::to_vec(&reg)?))?;
        }
        Ok(())
    })?;
    Ok((root, Joined::new(db, Arc::default(), "fixture".into())))
}
async fn post(s: &Joined, path: &str, value: Value, person: bool) -> axum::response::Response {
    let caller = if person {
        Caller::Person {
            subject: "reader".into(),
        }
    } else {
        Caller::AgentSession {
            session: "n-0".into(),
        }
    };
    s.clone()
        .read_routes()
        .layer(Extension(caller))
        .oneshot(
            HttpRequest::post(path)
                .header("content-type", "application/json")
                .body(Body::from(value.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}
async fn page(s: &Joined, body: Value) -> Transcript {
    let r = post(s, "/v1/transcript", body, true).await;
    assert_eq!(r.status(), 200);
    serde_json::from_slice(&to_bytes(r.into_body(), 8 << 20).await.unwrap()).unwrap()
}
#[tokio::test]
async fn pages() -> Result<()> {
    let (_root, s) = fixture(1)?;
    assert!(page(&s, json!({"session":"n-0"})).await.events.is_empty());
    Ok(())
}
#[tokio::test(start_paused = true)]
async fn notices() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let r = post(&s, "/v1/watch", json!({}), true).await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "application/x-ndjson");
    let mut lines = r.into_body().into_data_stream();
    assert_eq!(lines.next().await.unwrap()?, "{}\n");
    for _ in 0..300 {
        s.changed("n-0");
    }
    assert!(lines.next().await.is_none());
    let mut lines = post(&s, "/v1/watch", json!({}), true)
        .await
        .into_body()
        .into_data_stream();
    assert_eq!(lines.next().await.unwrap()?, "{}\n");
    s.changed("n-1");
    assert_eq!(lines.next().await.unwrap()?, "{\"session\":\"n-1\"}\n");
    tokio::time::advance(std::time::Duration::from_secs(10)).await;
    assert_eq!(lines.next().await.unwrap()?, "{}\n");
    Ok(())
}
#[tokio::test]
async fn entire_list() -> Result<()> {
    let (_root, s) = fixture(200)?;
    let Response::Listing(list) = s
        .execute(
            Caller::Person {
                subject: "reader".into(),
            },
            serde_json::from_value(json!({"tag":"list"}))?,
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(list.sessions.len(), 200);
    assert_eq!(list.next, None);
    Ok(())
}

fn raw(epoch: &str, seq: u64) -> String {
    let update = if seq == 2 {
        "user_message_chunk"
    } else {
        "agent_message_chunk"
    };
    format!(
        " {} ",
        json!({"type":"runtime","frame":{"type":"worker_event","session_id":"n-0","worker_epoch":epoch,"runtime_seq":seq,
 "event":{"event":"update","cmid":"attempt","update":{"sessionUpdate":update,"content":{"type":"text","text":seq.to_string()}}}}})
    )
}

#[tokio::test]
async fn twenty_thousand_frames() -> Result<()> {
    let (_root, s) = fixture(1)?;
    s.db.write_with(|tx| {
        for epoch in ["z", "a"] {
            tx.execute(
                "INSERT INTO transcript_heads VALUES('n-0',?,10000,10000,10000,0)",
                [epoch],
            )?;
            tx.execute(
                "INSERT INTO transcript_streams(session,epoch) VALUES('n-0',?)",
                [epoch],
            )?;
            let mut add = tx.prepare("INSERT INTO transcript_events VALUES('n-0',?,?,?)")?;
            for seq in 1..=10000 {
                add.execute((epoch, seq, raw(epoch, seq)))?;
            }
        }
        tx.execute(
            "INSERT INTO service_ops VALUES('n-0','command:original',?,'attempt')",
            [b"{}".to_vec()],
        )?;
        tx.execute(
            "INSERT INTO service_begin VALUES('attempt','n-0','z',1)",
            [],
        )?;
        Ok(())
    })?;
    Joined::install_events(&s.db)?;
    Joined::install_events(&s.db)?;
    let mut after = 0;
    while after < 20000 {
        let p = page(&s, json!({"session":"n-0","after":after})).await;
        assert_eq!((p.first, p.last), (1, 20000));
        assert!((1..=128).contains(&p.events.len()));
        for e in p.events {
            after += 1;
            assert_eq!(e.position, after);
            assert_eq!(
                e.frame,
                raw(
                    if after <= 10000 { "z" } else { "a" },
                    (after - 1) % 10000 + 1
                )
            );
            assert_eq!(e.prompt.as_deref(), (after == 2).then_some("original"));
        }
    }
    let mut before = 20001;
    while before > 1 {
        let p = page(&s, json!({"session":"n-0","before":before})).await;
        assert!(!p.events.is_empty());
        for e in p.events.iter().rev() {
            before -= 1;
            assert_eq!(e.position, before);
        }
    }
    let newest = page(&s, json!({"session":"n-0","limit":1})).await;
    assert_eq!(newest.events[0].position, 20000);
    Ok(())
}

#[tokio::test]
async fn private_and_strict() -> Result<()> {
    let (_root, s) = fixture(1)?;
    for p in ["/v1/transcript", "/v1/watch"] {
        assert_eq!(
            post(&s, p, json!({"session":"n-0"}), false).await.status(),
            403
        );
    }
    for ask in [
        json!({"session":"n-0","before":1,"after":0}),
        json!({"session":"n-0","limit":0}),
        json!({"session":"n-0","limit":129}),
        json!({"session":"n-0","x":1}),
    ] {
        assert_eq!(post(&s, "/v1/transcript", ask, true).await.status(), 422);
    }
    assert_eq!(
        post(&s, "/v1/transcript", json!({"session":"n-b"}), true)
            .await
            .status(),
        409
    );
    Ok(())
}

#[tokio::test]
async fn live_and_late() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let r = post(&s, "/v1/watch", json!({}), true).await;
    let mut lines = r.into_body().into_data_stream();
    assert_eq!(lines.next().await.unwrap()?, "{}\n");
    for (epoch, n) in [("z", 1), ("a", 1), ("z", 2)] {
        s.db.write_with(|tx| {
            transcript::Stream::new("n-0", epoch)?.receive(tx, raw(epoch, n))?;
            Ok(())
        })?;
        s.follow("n-0", epoch, n + 1).await?;
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), lines.next())
                .await?
                .unwrap()?,
            "{\"session\":\"n-0\"}\n"
        );
    }
    let p = page(&s, json!({"session":"n-0"})).await;
    assert_eq!(
        p.events.iter().map(|e| &e.frame).collect::<Vec<_>>(),
        [&raw("z", 1), &raw("a", 1), &raw("z", 2)]
    );
    Ok(())
}

#[tokio::test]
async fn one_large_event_is_never_skipped() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let large = raw("z", 1).replace(
        "\"text\":\"1\"",
        &format!("\"text\":\"{}\"", "x".repeat(crate::MAX_RESPONSE)),
    );
    s.db.write_with(|tx| {
        let stream = transcript::Stream::new("n-0", "z")?;
        stream.receive(tx, large.clone())?;
        stream.receive(tx, raw("z", 2))?;
        Ok(())
    })?;
    s.follow("n-0", "z", 2).await?;
    let p = page(&s, json!({"session":"n-0","after":0})).await;
    assert_eq!(p.last, 2);
    assert_eq!(p.events.len(), 1);
    assert_eq!(p.events[0].frame, large);
    assert_eq!(page(&s, json!({"session":"n-0"})).await.events.len(), 1);
    Ok(())
}

#[test]
fn generated_limits() {
    for text in [
        r#"{"session":"n-a","before":9007199254740992}"#,
        r#"{"session":"n-a","after":null}"#,
        r#"{"session":"n-a","limit":129}"#,
    ] {
        assert!(serde_json::from_str::<TranscriptAsk>(text).is_err());
    }
    let mut summary = json!({"session":"n-a","provider":"fixture","start":{"tag":"ready"},"title":"a","created_ms":0,"changed_ms":1,"last":2,"activity":"idle","approvals":0,"questions":0,"queued":1,"options":[{"id":"model","values":[1,true,null]}]});
    let row: Summary = serde_json::from_value(summary.clone()).unwrap();
    assert_eq!(serde_json::to_value(row).unwrap(), summary);
    summary["options"] = json!("🌱".repeat(4096));
    assert!(serde_json::from_value::<Summary>(summary).is_err());
}

#[tokio::test]
async fn metadata_uses_only_applied_frames() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let options = json!([{"id":"mode","values":["fast","slow"]}]);
    let stream = transcript::Stream::new("n-0", "z")?;
    for (n, event) in [
        (
            1,
            json!({"event":"context_usage","used":51,"size":1024,"observed_at_ms":123}),
        ),
        (2, json!({"event":"config_options","options":options})),
        (4, json!({"event":"context_usage","used":103,"size":1024})),
    ] {
        let mut frame: Value = serde_json::from_str(&raw("z", n))?;
        frame["frame"]["event"] = event;
        s.db.write_with(|tx| {
            stream.receive(tx, frame.to_string())?;
            Ok(())
        })?;
    }
    s.follow("n-0", "z", 1234).await?;
    let reg = s.registration("n-0")?;
    let summary = s.summary("n-0", &reg)?;
    assert_eq!(summary.options, Some(options));
    assert_eq!(
        summary.context,
        Some(UsageContext {
            used: 51,
            size: 1024,
            observed_at_ms: Some(123),
        })
    );
    assert_eq!((summary.last, summary.changed_ms), (2, 1234));
    Ok(())
}

#[test]
fn r7_preferences_are_person_only_and_use_the_pinned_kind() -> Result<()> {
    let (_root, service) = fixture(1)?;
    let person = Principal::Person("reader".into());
    let agent = Principal::Agent("n-0".into());
    let set = |value: Value| -> Result<SetOption> {
        Ok(serde_json::from_value(
            json!({"tag":"set_option","session":"n-0","operation":"edit","option":"effort","value":value}),
        )?)
    };
    let q = set(json!("high"))?;
    let service = service.with_provider_kinds([("digest".into(), ProviderKind::Antigravity)]);
    assert!(service.store_option(&person, &q).is_err());
    let service = service.with_options(true);
    assert!(service.store_option(&agent, &q).is_err());
    let closed = service
        .clone()
        .with_provider_kinds([("digest".into(), ProviderKind::Claude)]);
    assert!(closed.store_option(&person, &q).is_err());
    for bad in [json!(1), json!({}), json!(" ")] {
        assert!(service.store_option(&person, &set(bad)?).is_err());
    }
    assert!(!service.review_exists("n-0", "edit")?);
    service.store_option(&person, &q)?;
    service.db.read_with(|tx| {
        let mut options = json!([{"id":"thought_level","nextValue":"fake","currentValue":"low"}]);
        service.describe_choices(tx, "n-0", &mut options)?;
        assert_eq!(options[0]["nextValue"], "high");
        assert_eq!(options[0]["currentValue"], "low");
        options[0].as_object_mut().unwrap().remove("nextValue");
        options[0]["name"] = json!("");
        options[0]["name"] = json!("a".repeat(8192 - serde_json::to_vec(&options)?.len()));
        service.describe_choices(tx, "n-0", &mut options)?;
        assert_eq!(serde_json::to_vec(&options)?.len(), 8192);
        assert!(options[0].get("nextValue").is_none());
        Ok(())
    })?;
    assert_eq!(
        json!(service.initial_options("n-0")?),
        json!({"thought_level":"high"})
    );
    Ok(())
}

#[test]
fn accepted_form_text_needs_a_unique_answer_in_this_worker() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = &db.transaction()?;
    form::install(tx)?;
    tx.execute_batch(
        "CREATE TABLE log (receipt,actor,input_id);
         CREATE TABLE effects (effect_id,receipt);
         CREATE TABLE attempts (attempt_id,destination,outcome);
         CREATE TABLE link_targets (id,worker,action);",
    )?;
    let frame = |choice: &str| {
        json!({"frame":{"event":{"event":"permission_resolved","request_id":"q","option_id":choice}}}).to_string()
    };
    let text = r#"{"pick":"red"}"#;
    for n in [1, 2] {
        let id = format!("answer{n}");
        let action = machine_link::Action::Permission {
            answer: id.clone(),
            request: "q".into(),
            option: format!("accept:{text}"),
        };
        tx.execute("INSERT INTO log VALUES(?,'session:n-0',?)", (n, &id))?;
        tx.execute("INSERT INTO effects VALUES(?,?)", (&id, n))?;
        tx.execute("INSERT INTO attempts VALUES(?,'n-0',NULL)", [&id])?;
        tx.execute(
            "INSERT INTO link_targets VALUES(?,'w',?)",
            (&id, serde_json::to_vec(&action)?),
        )?;
        form::save(tx, "n-0", &id, text)?;
        let answer = |worker, choice| form::confirmed(tx, "n-0", worker, &frame(choice));
        assert_eq!(answer("w", "accept")?.as_deref(), (n == 1).then_some(text));
        assert_eq!(answer("other", "accept")?, None);
        assert_eq!(answer("w", "decline")?, None);
    }
    Ok(())
}

#[test]
fn literal_digest_prompt_needs_no_upload_row() -> Result<()> {
    let (_root, service) = fixture(0)?;
    let literal = format!("prompt-sha256:{}", "a".repeat(64));
    let more = uploads::More {
        text: "stored separately".into(),
        content: None,
    };
    service.db.write_with(|tx| more.save(tx, "n-a", "other"))?;
    assert!(service.more("n-a", "plain", &literal)?.is_none());
    assert!(service.more("n-b", "other", &literal)?.is_none());
    assert!(service.more("n-a", "other", &literal).is_err());
    assert_eq!(
        service
            .more("n-a", "other", &more.reference()?)?
            .unwrap()
            .text,
        more.text
    );
    Ok(())
}

#[path = "link_tests.rs"]
mod link_tests;

// The worker has reported the previous turn. No dispatcher is available
// during this burst, so every command reaches the pre-admission deadline.
#[tokio::test(start_paused = true)]
async fn slow_prior_input_refuses_before_admission() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let s = s
        .hosted("fixture")
        .with_provider_kinds([("digest".into(), ProviderKind::Codex)]);
    s.db.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_paused(session,since) VALUES('n-0',1)",
            [],
        )?;
        Ok(())
    })?;
    s.db.accept(
        "session:n-0",
        "prior",
        &a::Input::WorkerEvent(a::WorkerEvent {
            tag: a::WorkerEventTag::WorkerEvent,
            payload: "{}".into(),
        }),
    )?;
    let app = crate::http::router(s.clone()).layer(Extension(Caller::Person {
        subject: "reader".into(),
    }));
    let send = |body: Value| {
        app.clone().oneshot(
            HttpRequest::post(crate::PATH)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };
    let mut pending = Vec::new();
    for n in 0..16 {
        pending.push(tokio::spawn(send(json!({"tag":"prompt","session":"n-0","operation":format!("second-{n}"),"text":"private"}))));
    }
    s.dispatch.notified().await;
    let lookup = |n| json!({"tag":"lookup","session":"n-0","operation":format!("second-{n}")});
    let body = |r: axum::response::Response| async move {
        let status = r.status();
        let v: Value =
            serde_json::from_slice(&to_bytes(r.into_body(), 8192).await.unwrap()).unwrap();
        (status, v)
    };
    let (_, active) = body(send(lookup(0)).await?).await;
    assert_eq!(active["rule"], crate::http::IN_PROGRESS);
    for (n, task) in pending.into_iter().enumerate() {
        let (status, reply) = body(task.await??).await;
        let (_, receipt) = body(send(lookup(n)).await?).await;
        assert_eq!(receipt["rule"], "never accepted");
        assert_eq!(status, 409, "{reply}");
        assert_eq!(
            reply["rule"],
            "not accepted: previous input still pending, command not sent"
        );
    }
    Ok(())
}

#[tokio::test]
async fn receipt_guard_survives_a_panicking_holder() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let service = s.clone();
    assert!(
        tokio::spawn(async move {
            let _guard = service.active.lock().unwrap();
            panic!("scripted registry failure")
        })
        .await
        .unwrap_err()
        .is_panic()
    );
    let q: Request =
        serde_json::from_value(json!({"tag":"lookup","session":"n-0","operation":"unknown"}))?;
    let owner = Principal::Person("reader".into());
    assert!(s.entering(&owner, &q).unwrap().is_none());
    let command: Request = serde_json::from_value(
        json!({"tag":"prompt","session":"n-0","operation":"unknown","text":"x"}),
    )?;
    let guard = s.entering(&owner, &command).unwrap();
    assert!(matches!(s.entering(&owner,&q),Err(p) if p.rule==crate::http::IN_PROGRESS));
    drop(guard);
    assert!(s.entering(&owner, &q).unwrap().is_none());
    Ok(())
}

fn said(seq: u64, update: Value) -> String {
    json!({"type":"runtime","frame":{"type":"worker_event","session_id":"n-0","worker_epoch":"z","runtime_seq":seq,
        "event":{"event":"update","cmid":"attempt","update":update}}})
    .to_string()
}
async fn add(s: &Joined, seq: u64, update: Value) -> Result<()> {
    s.db.write_with(|tx| {
        transcript::Stream::new("n-0", "z")?.receive(tx, said(seq, update))?;
        Ok(())
    })?;
    s.follow("n-0", "z", seq + 1).await?;
    Ok(())
}
// Receive the historical prefix in one transaction. Use the dispatcher's
// text batching for catch-up. Live frames still arrive through add().
async fn history(s: &Joined, first: u64, last: u64, update: impl Fn(u64) -> Value) -> Result<()> {
    s.db.write_with(|tx| {
        let stream = transcript::Stream::new("n-0", "z")?;
        for seq in first..=last {
            stream.receive(tx, said(seq, update(seq)))?;
        }
        Ok(())
    })?;
    s.follow_limit(
        "n-0",
        "z",
        last + 1,
        usize::try_from(last - first + 1)?,
        last,
    )
    .await
}

/// As the command does it, in a stream of its own.
async fn clear(s: &Joined) -> Result<()> {
    let marker = json!({"sessionUpdate":"context_cleared","at":1});
    let marker = said(1, marker).replace("\"z\"", "\"cleared:c\"");
    s.db.write_with(|tx| Ok(transcript::Stream::new("n-0", "cleared:c")?.receive(tx, marker)?))?;
    s.follow("n-0", "cleared:c", 2).await?;
    Ok(())
}
fn chunk(kind: &str, message: &str, text: &str) -> Value {
    json!({"sessionUpdate":kind,"messageId":message,"content":{"type":"text","text":text}})
}

/// The words of a message arrive in pieces, and the oldest one counts as much
/// as the newest.
#[tokio::test]
async fn a_whole_conversation_is_searched() -> Result<()> {
    let (_root, mut s) = fixture(1)?;
    let ask = async |s: &Joined, body: Value| -> Result<SearchResult> {
        let r = post(s, "/v1/transcript/search", body, true).await;
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["cache-control"], "no-store");
        Ok(serde_json::from_slice(
            &to_bytes(r.into_body(), 1 << 20).await?,
        )?)
    };
    let off = post(
        &s,
        "/v1/transcript/search",
        json!({"session":"n-0","text":"a"}),
        true,
    )
    .await;
    assert_eq!(off.status(), 404);
    s.offers.transcript_search = true;
    let mut seq = 0;
    let mut say = async |s: &Joined, update: Value| {
        seq += 1;
        add(s, seq, update).await
    };
    say(&s, chunk("user_message_chunk", "u", "Look for the Peli")).await?;
    say(&s, chunk("agent_message_chunk", "a", "It is a peli")).await?;
    say(&s, chunk("agent_message_chunk", "a", "can in the")).await?;
    say(
        &s,
        json!({"sessionUpdate":"tool_call_update","content":"pelican"}),
    )
    .await?;
    say(&s, chunk("agent_message_chunk", "a", " harbour")).await?;
    say(&s, chunk("agent_message_chunk", "b", "Another message")).await?;
    say(
        &s,
        json!({"sessionUpdate":"tool_call","toolCallId":"t","title":"pelican"}),
    )
    .await?;
    let first = seq + 1;
    history(&s, first, seq + 600, |n| {
        chunk(
            "agent_message_chunk",
            &format!("m{}", n - first),
            "nothing here",
        )
    })
    .await?;
    add(
        &s,
        seq + 601,
        chunk("user_message_chunk", "v", "PELICAN again"),
    )
    .await?;
    let all = ask(&s, json!({"session":"n-0","text":"  pelican "})).await?;
    let places: Vec<_> = all.found.iter().map(|f| (f.position, f.person)).collect();
    // Named by its first frame, as the page names it.
    assert_eq!(places, [(608, true), (2, false)]);
    assert_eq!(all.found[1].text, "It is a pelican in the harbour");
    assert_eq!(all.before, None);
    // A full answer says where to go on, and nothing is missed or doubled.
    let mut before: Option<u64> = None;
    let mut seen = 0;
    loop {
        let mut body = json!({"session":"n-0","text":"nothing"});
        if let Some(before) = before {
            body["before"] = json!(before);
        }
        let part = ask(&s, body).await?;
        seen += part.found.len();
        assert!(part.found.len() <= 30);
        before = part.before;
        if before.is_none() {
            break;
        }
    }
    assert_eq!(seen, 600);
    for (path, body, person, status) in [
        (
            "/v1/transcript/search",
            json!({"session":"n-0","text":"a"}),
            false,
            403,
        ),
        (
            "/v1/transcript/search",
            json!({"session":"n-0","text":" "}),
            true,
            422,
        ),
        ("/v1/transcript/search", json!({"session":"n-0"}), true, 422),
        (
            "/v1/transcript/search",
            json!({"session":"n-b","text":"a"}),
            true,
            409,
        ),
    ] {
        assert_eq!(
            post(&s, path, body.clone(), person).await.status(),
            status,
            "{body}"
        );
    }
    // What came before a clear is not shown, so it is not found either.
    clear(&s).await?;
    let none = ask(&s, json!({"session":"n-0","text":"pelican"})).await?;
    assert!(none.found.is_empty() && none.before.is_none());
    // Nor by a question that goes on from before the clear.
    let on = ask(&s, json!({"session":"n-0","text":"pelican","before":500})).await?;
    assert!(on.found.is_empty() && on.before.is_none());
    add(&s, 609, chunk("agent_message_chunk", "n", "a pelican")).await?;
    let new = ask(&s, json!({"session":"n-0","text":"pelican"})).await?;
    assert_eq!(new.found.len(), 1);
    // A copy may still show the beginning of a deleted session. Its own number
    // finds nothing.
    s.db.write_with(|tx| {
        tx.execute("DELETE FROM service_sessions", [])?;
        tx.execute(
            "INSERT INTO service_deletions(session,archive,cleaned) VALUES('n-0',610,1)",
            [],
        )?;
        Ok(())
    })?;
    assert!(s.db.read_with(|tx| purge::archive(tx, "n-0"))?.is_some());
    let gone = json!({"session":"n-0","text":"pelican"});
    let gone = post(&s, "/v1/transcript/search", gone, true).await;
    assert_eq!(gone.status(), 409);
    Ok(())
}

/// What a person did not write is never told as theirs.
#[tokio::test]
async fn a_search_names_who_wrote_a_message() -> Result<()> {
    let (_root, mut s) = fixture(1)?;
    s.offers.transcript_search = true;
    for (seq, op) in [(1, "mine"), (2, "agent-1"), (3, "notice:w")] {
        let text = said(seq, chunk("user_message_chunk", op, "a pelican"));
        s.db.write_with(|tx| {
            let text = text.replace(r#""cmid":"attempt""#, &format!(r#""cmid":"{op}""#));
            transcript::Stream::new("n-0", "z")?.receive(tx, text)?;
            tx.execute(
                "INSERT INTO service_ops VALUES('n-0',?,?,?)",
                (format!("command:{op}"), b"{}".to_vec(), op),
            )?;
            tx.execute("INSERT INTO service_begin VALUES(?,'n-0','z',?)", (op, seq))?;
            Ok(())
        })?;
        s.follow("n-0", "z", seq + 1).await?;
    }
    let ask = |reads: &'static str| {
        let s = s.clone();
        async move {
            let r = s
                .read_routes()
                .layer(Extension(Caller::Person {
                    subject: "reader".into(),
                }))
                .oneshot(
                    HttpRequest::post("/v1/transcript/search")
                        .header("content-type", "application/json")
                        .header("matrix-reads", reads)
                        .body(Body::from(
                            json!({"session":"n-0","text":"pelican"}).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let found: Value = serde_json::from_slice(&to_bytes(r.into_body(), 1 << 20).await?)?;
            let hits = found["found"].as_array().context("no hits")?.clone();
            anyhow::Ok(
                hits.iter()
                    .map(|h| (h["person"] == true, h["by"].clone()))
                    .collect::<Vec<_>>(),
            )
        }
    };
    assert_eq!(
        ask("found_by").await?,
        [
            (false, json!("notice")),
            (false, json!("session")),
            (true, Value::Null)
        ]
    );
    // An older page refuses a field it does not know.
    assert_eq!(
        ask("files").await?,
        [
            (false, Value::Null),
            (false, Value::Null),
            (true, Value::Null)
        ]
    );
    Ok(())
}

/// The clear between two reads of one question.
#[tokio::test]
async fn a_clear_during_a_search_takes_back_what_was_found() -> Result<()> {
    let (_root, s) = fixture(1)?;
    history(&s, 1, 300, |seq| {
        let text = if seq == 299 { "a needle" } else { "nothing" };
        chunk("agent_message_chunk", &format!("m{seq}"), text)
    })
    .await?;
    let q = serde_json::from_value(json!({"session":"n-0","text":"needle"}))?;
    let mut found = search::Search::new(&q);
    s.db.read_with(|tx| found.read(tx, "n-0"))?;
    assert_eq!(found.found.len(), 1);
    clear(&s).await?;
    s.db.read_with(|tx| found.read(tx, "n-0"))?;
    assert!(found.end && found.found.is_empty());
    Ok(())
}

/// A page compares states by their numbers. One with a higher number than a
/// notice has what the notice is about.
#[tokio::test]
async fn states_and_notices_have_one_order() -> Result<()> {
    let (_root, mut s) = fixture(1)?;
    s.offers.transcript_follow = true;
    let app = s.clone().read_routes().layer(Extension(Caller::Person {
        subject: "reader".into(),
    }));
    let open = async |path: &str, body: Value| -> Result<_> {
        let request = HttpRequest::post(path)
            .header("matrix-reads", "order")
            .body(Body::from(body.to_string()))?;
        let reply = app.clone().oneshot(request).await?;
        assert_eq!(reply.status(), 200);
        Ok(reply.into_body().into_data_stream())
    };
    let mut watch = open("/v1/watch", json!({})).await?;
    let mut lines = open("/v1/transcript/follow", json!({"session":"n-0","after":0})).await?;
    assert_eq!(&watch.next().await.unwrap()?[..], b"{}\n");
    let first: Followed = serde_json::from_slice(&lines.next().await.unwrap()?)?;
    let shown = first.record.unwrap().summary.order.unwrap();
    assert!(shown > first.order.unwrap());
    // Nothing that is shown changed. The line still says that it looked.
    for _ in 0..3 {
        s.changed("n-0");
        let notice: Notice = serde_json::from_slice(&watch.next().await.unwrap()?)?;
        let line: Followed = serde_json::from_slice(&lines.next().await.unwrap()?)?;
        assert!(line.page.events.is_empty() && line.record.is_none());
        assert!(line.order.unwrap() > notice.order.unwrap() && notice.order.unwrap() > shown);
    }
    let list = Request::ListSessions(serde_json::from_value(json!({"tag":"list"}))?);
    let Response::Listing(list) = s.read(&Principal::Person("reader".into()), &list)? else {
        bail!("no list")
    };
    assert!(list.sessions[0].order.unwrap() > shown);
    // A reader that does not know the number must not meet it.
    let mut old = Response::Listing(list);
    crate::http::readable(&mut old, &axum::http::HeaderMap::new());
    assert!(!serde_json::to_string(&old)?.contains("order"));
    Ok(())
}

/// Every frame once, in order, without a question for each.
#[tokio::test]
async fn an_open_conversation_is_sent_as_it_grows() -> Result<()> {
    let (_root, mut s) = fixture(1)?;
    let body = json!({"session":"n-0","after":0});
    assert_eq!(
        post(&s, "/v1/transcript/follow", body.clone(), true)
            .await
            .status(),
        404
    );
    s.offers.transcript_follow = true;
    assert_eq!(
        post(&s, "/v1/transcript/follow", body.clone(), false)
            .await
            .status(),
        403
    );
    let other = json!({"session":"n-b","after":0});
    assert_eq!(
        post(&s, "/v1/transcript/follow", other, true)
            .await
            .status(),
        409
    );
    history(&s, 1, 200, |_| chunk("agent_message_chunk", "a", "word ")).await?;
    let r = post(&s, "/v1/transcript/follow", body, true).await;
    assert_eq!(r.status(), 200);
    let mut lines = r.into_body().into_data_stream();
    let mut line = async || -> Result<Followed> {
        let next = tokio::time::timeout(std::time::Duration::from_secs(2), lines.next()).await?;
        let bytes = next.context("ended")??;
        assert_eq!(bytes.last(), Some(&b'\n'));
        Ok(serde_json::from_slice(&bytes)?)
    };
    let first = line().await?;
    assert_eq!((first.page.events.len(), first.page.last), (128, 200));
    assert!(first.record.is_none());
    let second = line().await?;
    assert_eq!(second.page.events[0].position, 129);
    assert_eq!(second.page.events.len(), 72);
    assert_eq!(second.record.unwrap().summary.last, 200);
    add(&s, 201, chunk("agent_message_chunk", "a", "more")).await?;
    // Another session, and the same one without a change, say nothing.
    s.changed("n-1");
    s.changed("n-0");
    let third = line().await?;
    assert_eq!(third.page.events.len(), 1);
    assert_eq!(third.page.events[0].position, 201);
    // Only its length changed, so the state of its messages stays out.
    assert!(third.record.is_none());
    // With the real follow stream caught up, only its idle deadline
    // should end this read. A closed stream is not a quiet one.
    tokio::time::pause();
    assert!(
        line()
            .await
            .is_err_and(|e| e.is::<tokio::time::error::Elapsed>())
    );
    tokio::time::resume();
    // A missed notice ends the stream.
    for _ in 0..300 {
        s.changed("n-1");
    }
    assert!(lines.next().await.is_none());
    Ok(())
}

#[test]
fn call_start_refuses_drift_from_the_saved_child_rule() -> Result<()> {
    for (provider, preset, model, key, effort) in [
        (
            "codex",
            "astra-6-3-medium",
            "gpt-6.3-astra",
            "reasoning_effort",
            "medium",
        ),
        (
            "antigravity",
            "gemini-helium-low",
            "gemini-helium",
            "thought_level",
            "low",
        ),
    ] {
        let (_root, service) = fixture(2)?;
        let service = service.with_options(true);
        let rule = json!({"session":"n-1","provider":provider,"revision":1,"base":0,
            "rules":{"targets":[provider],(format!("{provider}_preset")):preset}});
        service.db.write_with(|tx|{
            let reg=json!({"owner":{"Agent":"n-0"},"provider":provider,"digest":"digest","creation":"one"});
            tx.execute("UPDATE service_sessions SET registration=? WHERE session='n-1'",[serde_json::to_vec(&reg)?])?;
            tx.execute("INSERT INTO agent_calls(call,caller,child,operation,input_digest,purpose,account,prompt,text_digest,created_ms)
             VALUES('c','n-0','n-1','op','hash','review','a','p','text',1)",[])?;
            tx.execute("INSERT INTO agent_call_models VALUES('n-1',?)",[preset])?;
            tx.execute("INSERT INTO service_session_tools VALUES('n-1',?)",[rule.to_string()])?;
            options::create(tx,"n-1",json!({"model":model,(key):effort}).as_object().unwrap())
        })?;
        let start = || service.initial_options("n-1");
        assert_eq!(json!(start()?), json!({"model":model,(key):effort}));
        for column in ["desired", "initial"] {
            for (name, correct) in [("model", model), (key, effort)] {
                let set = |value: &str| {
                    service.db.write_with(|tx|{
                    tx.execute(&format!("UPDATE service_options SET {column}=? WHERE session='n-1' AND name=?"),(json!(value).to_string(),name))?;
                    Ok(())
                })
                };
                set("different")?;
                assert!(start().is_err(), "{provider} {column} {name}");
                set(correct)?;
                assert!(start().is_ok());
            }
        }
        service.db.write_with(|tx| {
            tx.execute("DELETE FROM service_session_tools WHERE session='n-1'", [])?;
            Ok(())
        })?;
        assert!(start().is_err());
        // A lost rule and missing options together cannot turn a new
        // child into an older one or silently select the worker default.
        service.db.write_with(|tx| {
            tx.execute("DELETE FROM service_options WHERE session='n-1'", [])?;
            Ok(())
        })?;
        assert!(start().is_err());
    }
    Ok(())
}

#[tokio::test]
async fn text_work_stops_at_a_control_and_at_the_received_prefix() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let stream = transcript::Stream::new("n-0", "z")?;
    s.db.write_with(|tx| {
        for seq in 1..=28 {
            let update = if seq == 20 {
                json!({"sessionUpdate":"available_commands_update","availableCommands":[]})
            } else {
                chunk("agent_message_chunk", "m", "word")
            };
            stream.receive(tx, said(seq, update))?;
        }
        Ok(())
    })?;
    let mut notices = s.notices.subscribe();
    for expected in [16, 19, 20, 24] {
        s.follow_limit("n-0", "z", 1, 1, 24).await?;
        let pos = s.db.read_with(|tx| Ok(stream.position(tx)?))?;
        assert_eq!(pos.through, expected);
    }
    assert_eq!(notices.len(), 24);
    while notices.try_recv().is_ok() {}
    let p = page(&s, json!({"session":"n-0","after":0})).await;
    assert_eq!(p.events.len(), 24);
    assert!(p.events[19].frame.contains("available_commands_update"));
    s.follow_limit("n-0", "z", 1, 1, 0).await?;
    s.db.accept(
        "session:n-0",
        "pending",
        &a::Input::Message(a::Message {
            tag: a::MessageTag::Message,
            payload: "{}".into(),
        }),
    )?;
    s.follow_limit("n-0", "z", 1, 1, 28).await?;
    assert_eq!(s.db.read_with(|tx| Ok(stream.position(tx)?))?.through, 26);
    assert_eq!(notices.len(), 2);
    Ok(())
}

#[tokio::test]
async fn quiet_list_rechecks_access_and_keeps_fresh_orders_without_a_body() -> Result<()> {
    let (_root, service) = fixture(2)?;
    let read = |subject: &str, known: &str| {
        crate::http::router(service.clone())
            .layer(Extension(Caller::Person {
                subject: subject.into(),
            }))
            .oneshot(
                HttpRequest::post(crate::PATH)
                    .header("content-type", "application/json")
                    .header("matrix-reads", "order,versions")
                    .header("matrix-known", known)
                    .body(Body::from(r#"{"tag":"list"}"#))
                    .unwrap(),
            )
    };
    let first = read("reader", "").await?;
    let version = first
        .headers()
        .get("matrix-version")
        .context("missing version")?
        .to_str()?;
    let next = read("reader", version).await?;
    assert_eq!(next.status(), 204);
    assert_eq!(
        next.headers()["matrix-orders"].to_str()?.split(',').count(),
        2
    );
    assert_eq!(to_bytes(next.into_body(), 0).await?.len(), 0);
    let other = read("another", version).await?;
    assert_eq!(other.status(), 200);
    let data: Value = serde_json::from_slice(&to_bytes(other.into_body(), 4096).await?)?;
    // People can see shared sessions, but never reuse another person's answer.
    assert_eq!(data["sessions"].as_array().unwrap().len(), 2);
    service.db.write_with(|tx| {
        tx.execute("DELETE FROM service_sessions WHERE session='n-1'", [])?;
        Ok(())
    })?;
    let changed = read("reader", version).await?;
    assert_eq!(changed.status(), 200);
    let data: Value = serde_json::from_slice(&to_bytes(changed.into_body(), 4096).await?)?;
    assert_eq!(data["sessions"].as_array().unwrap().len(), 1);
    Ok(())
}

/// A page that asks for its list together with the notices reads it again only
/// when the list may have begun before the notices did.
#[tokio::test]
async fn a_list_tells_which_changes_it_cannot_miss() -> Result<()> {
    let (_root, service) = fixture(1)?;
    let app = crate::http::router(service.clone())
        .merge(service.clone().read_routes())
        .layer(Extension(Caller::Person {
            subject: "reader".into(),
        }));
    let ask = async |path: &str, body: &'static str, reads: &str| {
        let request = HttpRequest::post(path)
            .header("content-type", "application/json")
            .header("matrix-reads", reads)
            .body(Body::from(body))?;
        anyhow::Ok(app.clone().oneshot(request).await?)
    };
    let began = async |known: &str| -> Result<u64> {
        let list = ask(crate::PATH, r#"{"tag":"list"}"#, known).await?;
        Ok(list.headers()["matrix-began"].to_str()?.parse()?)
    };
    let greeting = async || -> Result<u64> {
        // As the page asks.
        let reply = ask("/v1/watch", "{}", "order,began,beat").await?;
        let mut watch = reply.into_body().into_data_stream();
        let line: Value = serde_json::from_slice(&watch.next().await.unwrap()?)?;
        line["order"].as_u64().context("no order")
    };
    // Both were asked for at once, and nothing changed between them.
    let list = began("began").await?;
    assert!(list > greeting().await?);
    // This change is in neither.
    service.changed("n-0");
    assert!(list < greeting().await?);
    assert!(began("began").await? > greeting().await?);
    // An older page meets neither.
    let old = ask(crate::PATH, r#"{"tag":"list"}"#, "order").await?;
    assert!(!old.headers().contains_key("matrix-began"));
    let mut old = ask("/v1/watch", "{}", "order")
        .await?
        .into_body()
        .into_data_stream();
    assert_eq!(&old.next().await.unwrap()?[..], b"{}\n");
    Ok(())
}

#[tokio::test]
async fn quiet_recent_list_starts_with_the_newest_and_visits_every_row_once() -> Result<()> {
    let (_root, service) = fixture(59)?;
    let mut request = json!({"tag":"list"});
    let mut sessions = Vec::new();
    loop {
        let reply = crate::http::router(service.clone())
            .layer(Extension(Caller::Person {
                subject: "reader".into(),
            }))
            .oneshot(
                HttpRequest::post(crate::PATH)
                    .header("content-type", "application/json")
                    .header("matrix-reads", "order,versions,recent")
                    .header("matrix-focus", "n-2")
                    .body(Body::from(request.to_string()))?,
            )
            .await?;
        let bytes = to_bytes(reply.into_body(), 1 << 20).await?;
        let page: Listing = serde_json::from_slice(&bytes)?;
        assert!(page.sessions.len() <= 12);
        sessions.extend(page.sessions.into_iter().map(|s| s.session));
        let Some(next) = page.next else { break };
        assert!(sessions.len() < 59);
        request["after"] = serde_json::to_value(next)?;
    }
    assert_eq!(
        sessions,
        std::iter::once(2)
            .chain((0..59).rev().filter(|i| *i != 2))
            .map(|i| format!("n-{i}"))
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[tokio::test]
async fn quiet_record_preserves_notices_and_recovery_text() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let request = serde_json::from_value(json!({"tag":"history","session":"n-0"}))?;
    let mut response = s.read(&Principal::Person("reader".into()), &request)?;
    let Response::RecordPage(page) = &mut response else {
        bail!("history")
    };
    page.items = serde_json::from_value(json!([
        {"prompt":"one","text":"p".repeat(7000),"state":{"tag":"delivered","reply":"r".repeat(7000)}},
        {"prompt":"two","text":"notice","origin":{"call":"c","child":"n-1"},"state":{"tag":"delivered","reply":""}},
        {"prompt":"three","text":"recover","state":{"tag":"kept","reason":"stopped"}},
        {"prompt":"bad","text":"","state":{"tag":"delivered","reply":"answer"}}
    ]))?;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("matrix-reads", "brief,queue_only,call_notes,calls".parse()?);
    let (status, axum::Json(response)) = crate::http::reply(request, headers, Ok(response));
    assert_eq!(status, 200);
    let Response::RecordPage(page) = response else {
        bail!("history")
    };
    assert!(serde_json::to_vec(&page)?.len() < 2048);
    assert!(matches!(page.items[0].state, Visible::Delivered(_)));
    assert!(page.items[0].text.is_empty());
    assert!(matches!(page.items[3].state, Visible::Held(_)));
    assert_eq!(page.items[3].text, "Prompt text unavailable in this view");
    assert_eq!(page.items[1].text, "notice");
    assert_eq!(page.items[2].text, "recover");
    Ok(())
}

#[test]
fn antigravity_reports_its_own_command_list_only_when_offered() -> Result<()> {
    let (_root, service) = fixture(1)?;
    let mut service = service.with_provider_kinds([("digest".into(), ProviderKind::Antigravity)]);
    let reg = service.registration("n-0")?;
    assert_eq!(service.summary("n-0", &reg)?.commands, None);
    service.offers.commands = true;
    assert_eq!(service.summary("n-0", &reg)?.commands, Some(0));
    Ok(())
}

#[tokio::test]
async fn saved_tail_requires_exact_overlap() -> Result<()> {
    use sha2::{Digest, Sha256};
    let (_root, s) = fixture(1)?;
    let ask = json!({"session":"n-0","limit":2});
    let read = |hint: String| {
        let app = s.clone().read_routes().layer(Extension(Caller::Person {
            subject: "reader".into(),
        }));
        let req = HttpRequest::post("/v1/transcript")
            .header("matrix-tail", hint)
            .body(Body::from(ask.to_string()))
            .unwrap();
        async move {
            let res = app.oneshot(req).await.unwrap();
            assert_eq!(res.status(), 200);
            serde_json::from_slice::<Value>(&to_bytes(res.into_body(), 1 << 20).await.unwrap())
                .unwrap()
        }
    };
    let mut hint = String::new();
    for n in 1..=4 {
        s.db.write_with(|tx| {
            transcript::Stream::new("n-0", "z")?.receive(tx, raw("z", n))?;
            Ok(())
        })?;
        s.follow("n-0", "z", n + 1).await?;
        if n == 2 {
            let full = page(&s, ask.clone()).await;
            hint = format!(
                "1-2:{:x}",
                Sha256::digest(serde_json::to_vec(&full.events)?)
            );
            assert_eq!(read(hint.clone()).await["events"], json!([]));
        }
        if n == 3 {
            let short = read(hint.clone()).await;
            assert_eq!(short["reuse"], 1);
            assert_eq!(short["events"][0]["position"], 3);
            for bad in [format!("{hint}0"), hint.replace("1-2", "3-4")] {
                assert_eq!(read(bad).await["events"].as_array().unwrap().len(), 2);
            }
        }
    }
    assert_eq!(read(hint).await["events"].as_array().unwrap().len(), 2);
    Ok(())
}

// A tool call whose arguments an agent nested too deeply. It is stored as
// it came, but no strict decoder reads it.
fn deep(epoch: &str, seq: u64, depth: usize, text: &str) -> String {
    let nested = format!("{}\"{text}\"{}", "[".repeat(depth), "]".repeat(depth));
    raw(epoch, seq)
        .replace("agent_message_chunk", "tool_call")
        .replace("user_message_chunk", "tool_call")
        .replace(
            "\"content\":",
            &format!("\"rawInput\":{nested},\"content\":"),
        )
}

fn event(tx: &rusqlite::Transaction<'_>, seq: u64, raw: String) -> Result<()> {
    transcript::Stream::new("n-0", "z")?.receive_report(tx, raw, seq, false)?;
    Ok(())
}

#[tokio::test]
async fn a_deep_event_hides_only_itself() -> Result<()> {
    for (depth, text, readable) in [
        (200, "plain", true),
        (100, "widget", true),
        (200, "widget", false),
        (200, r"\u001b[0m", false),
        // Beyond the limit of SQLite as well.
        (2000, "cowboy_subagent widget", false),
    ] {
        let (_root, s) = fixture(1)?;
        let odd = deep("z", 2, depth, text);
        s.db.write_with(|tx| {
            event(tx, 1, raw("z", 1))?;
            event(tx, 2, odd.clone())?;
            event(tx, 3, raw("z", 3))
        })?;
        s.follow("n-0", "z", 3).await?;
        // The first page, an older one and what the open line reads next.
        for ask in [
            json!({"session":"n-0"}),
            json!({"session":"n-0","before":3}),
            json!({"session":"n-0","after":1}),
        ] {
            let got = page(&s, ask).await;
            let at = |n| got.events.iter().find(|e| e.position == n);
            for n in [1, 3] {
                assert!(at(n).is_none_or(|e| e.frame == raw("z", n)));
            }
            let shown = &at(2).context("position lost")?.frame;
            if readable {
                assert_eq!(*shown, odd);
                continue;
            }
            let shown: Value = serde_json::from_str(shown)?;
            assert_eq!(
                shown["frame"],
                json!({"type":"worker_event","session_id":"n-0","event":{"event":"update","update":{
                    "sessionUpdate":"notice","title":"This event cannot be shown","severity":"warning"}}})
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_deep_event_beside_a_picture_an_inline_answer_and_a_link() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let call = |seq, body: Value| {
        json!({"type":"runtime","frame":{"type":"worker_event","session_id":"n-0","worker_epoch":"z","runtime_seq":seq,
            "event":{"event":"update","update":body}}})
        .to_string()
    };
    s.db.write_with(|tx| {
        event(tx, 1, call(1, json!({"sessionUpdate":"tool_call","toolCallId":"a","title":"look"})))?;
        event(tx, 2, call(2, json!({"sessionUpdate":"tool_call_update","toolCallId":"a","content":[
            {"type":"content","content":{"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="}}]})))?;
        event(tx, 3, deep("z", 3, 200, "widget"))?;
        event(tx, 4, raw("z", 4))
    })?;
    s.follow("n-0", "z", 4).await?;
    let picture = |seq| {
        json!({"document":{"schema":"cowboy.widget/1","title":"t","root":
            {"type":"image","alt":"a","src":{"kind":"event","seq":seq}}}})
    };
    let publish = |op, seq| {
        s.write_widget(
            "n-0",
            op,
            "widgets.publish",
            &picture(seq),
            &Default::default(),
            |_| Ok(true),
        )
    };
    assert_eq!(publish("one", 1)?["state"], "ok");
    assert_eq!(publish("two", 3)?["error"]["code"], "invalid_widget");
    let source = serde_json::from_value(json!({"session":"n-0","before":4,"available":true}))?;
    assert_eq!(
        s.db.read_with(|tx| super::linked::excerpt(tx, &source, 100))?,
        "4"
    );
    assert!(s.inline_seen(&super::control::inline::Offered::after("n-0", "z", 2))?);
    Ok(())
}

#[tokio::test]
async fn a_widget_is_sent_at_its_first_and_latest_position() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let document = |n: u64| json!({"schema":"cowboy.widget/1","title":format!("step {n}"),"root":{"type":"text","text":"x".repeat(4000)}});
    let write = |n: u64, action, args| -> Result<()> {
        let done = s.write_widget(
            "n-0",
            &format!("op{n}"),
            action,
            &args,
            &Default::default(),
            |_| Ok(true),
        )?;
        assert_eq!(done["state"], "ok", "{done}");
        Ok(())
    };
    write(
        1,
        "widgets.publish",
        json!({"widget_id":"a","document":document(1)}),
    )?;
    for n in 2..=200 {
        let update = json!({"widget_id":"a","expected_revision":n - 1,"change":{"type":"replace","document":document(n)}});
        write(n, "widgets.update", update)?;
    }
    // Every position stays, so no page and no cursor changes.
    let mut full = Vec::new();
    for ask in [
        json!({"session":"n-0","before":73}),
        json!({"session":"n-0"}),
    ] {
        let read = page(&s, ask).await;
        assert!(serde_json::to_vec(&read)?.len() < 64 * 1024);
        for e in read.events {
            let frame: Value = serde_json::from_str(&e.frame)?;
            let event = &frame["frame"]["event"];
            if event["event"] == "presentation" {
                continue;
            }
            assert_eq!(event["update"]["title"], "step 200");
            full.push(e.position);
        }
    }
    assert_eq!(full, [1, 200]);
    Ok(())
}

#[test]
fn sidebar_open_watches_match_the_sender_only() -> Result<()> {
    let (_dir, s) = fixture(3)?;
    s.db.write_with(|tx| {
        tx.execute_batch(
            "INSERT INTO agent_watches(call,caller,child,prompt,created_ms) VALUES
        ('a','n-0','n-1','p',40),('b','n-0','n-1','q',35),('c','n-1','n-0','p',10);
        INSERT INTO agent_watches(call,caller,child,prompt,created_ms,state,notice)
        VALUES('d','n-0','n-1','z',1,'ended','dropped');",
        )?;
        Ok(())
    })?;
    let read = |id: &str| -> Result<Value> {
        Ok(serde_json::to_value(s.summary(id, &s.registration(id)?)?)?)
    };
    assert_eq!(read("n-0")?["watching"], json!({"count":2,"oldest":35}));
    assert_eq!(read("n-1")?["watching"]["count"], 1);
    assert!(read("n-2")?.get("watching").is_none());
    Ok(())
}

#[tokio::test]
async fn sidebar_sender_sees_watched_resolution_and_end() -> Result<()> {
    let (_dir, s) = fixture(3)?;
    s.db.write_with(|tx| {
        tx.execute_batch("INSERT INTO agent_watches(call,caller,child,prompt,created_ms) VALUES
        ('a','n-1','n-0','p',40),('b','n-1','n-2','q',35);
        INSERT INTO service_cursor VALUES('n-0',0,'t');
        INSERT INTO service_begin VALUES('t','n-0','z',0);
        INSERT INTO service_ops VALUES('n-0','command:p',x'00',NULL),('n-2','command:q',x'00',NULL);")?;
        let mut frame:Value=serde_json::from_str(&raw("z",1))?;
        frame["frame"]["event"]=json!({"event":"permission_resolved","request_id":"42","option_id":"yes"});
        event(tx,1,frame.to_string())
    })?;
    let mut notices = s.notices.subscribe();
    s.follow("n-0", "z", 50).await?;
    let mut told = || {
        std::iter::from_fn(|| notices.try_recv().ok())
            .map(|n| n.0)
            .collect::<Vec<_>>()
    };
    let resolution = told();
    s.db.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_dropped VALUES('n-0','command:p','drop')",
            [],
        )?;
        Ok(())
    })?;
    s.settle_watches(100)?;
    let end = told();
    for rows in [&resolution, &end] {
        assert!(
            rows.iter().any(|r| r == "n-1") && rows.iter().any(|r| r == "n-0"),
            "resolution={resolution:?}, end={end:?}"
        );
    }
    Ok(())
}

impl Joined {
    pub(crate) fn check_sidebar_disconnect(&self, journal: impl machine_link::Ledger) {
        self.runtime
            .lock()
            .unwrap()
            .background
            .insert("n-test".into(), ("epoch".into(), 2));
        let mut notices = self.notices.subscribe();
        journal.line_closed().unwrap();
        assert!(self.runtime.lock().unwrap().background.is_empty());
        assert_eq!(notices.try_recv().unwrap().0, "n-test");
        journal.line_closed().unwrap();
        assert!(notices.try_recv().is_err());
    }
}

#[tokio::test]
async fn reply_boundary_text_runs_keep_exact_frame_bytes() -> Result<()> {
    let (_root, s) = fixture(1)?;
    history(&s, 1, 150, |i| {
        chunk("agent_message_chunk", "a", &format!("猫 \"{i}\"\n"))
    })
    .await?;
    let body = json!({"session":"n-0","before":151,"limit":128});
    let full = page(&s, body.clone()).await;
    assert_eq!(full.events.len(), 128);
    let req = HttpRequest::post("/v1/transcript")
        .header("matrix-reads", "text_runs")
        .body(Body::from(body.to_string()))?;
    let res = s
        .clone()
        .read_routes()
        .layer(Extension(Caller::Person {
            subject: "reader".into(),
        }))
        .oneshot(req)
        .await?;
    let bytes = to_bytes(res.into_body(), 1 << 20).await?;
    let packed: Value = serde_json::from_slice(&bytes)?;
    let run = &packed["pieces"][0];
    assert_eq!(run["position"], 23);
    assert!(bytes.len() * 4 < serde_json::to_vec(&full)?.len());
    for (i, event) in full.events.iter().enumerate() {
        let seq = (run["seq"].as_u64().unwrap() + i as u64).to_string();
        let text = run["texts"][i].as_str().unwrap();
        let (a, b) = if run["text_first"] == true {
            (text, seq.as_str())
        } else {
            (seq.as_str(), text)
        };
        assert_eq!(
            event.frame,
            format!(
                "{}{a}{}{b}{}",
                run["left"].as_str().unwrap(),
                run["middle"].as_str().unwrap(),
                run["right"].as_str().unwrap()
            )
        );
    }
    Ok(())
}

#[tokio::test]
async fn reply_boundary_complete_small_opening_only_by_agreement() -> Result<()> {
    let (_root, s) = fixture(1)?;
    history(&s, 1, 80, |i| {
        if i == 24 {
            chunk("user_message_chunk", "q", "dance")
        } else {
            chunk("agent_message_chunk", "a", "word ")
        }
    })
    .await?;
    let body = json!({"session":"n-0","limit":32});
    assert_eq!(page(&s, body.clone()).await.events.len(), 32);
    for (reads, position) in [("text_runs", 49), ("text_runs,complete64", 24)] {
        let req = HttpRequest::post("/v1/transcript")
            .header("matrix-reads", reads)
            .body(Body::from(body.to_string()))?;
        let res = s
            .clone()
            .read_routes()
            .layer(Extension(Caller::Person {
                subject: "reader".into(),
            }))
            .oneshot(req)
            .await?;
        let bytes = to_bytes(res.into_body(), 1 << 20).await?;
        let packed: Value = serde_json::from_slice(&bytes)?;
        assert_eq!(packed["pieces"][0]["position"], position);
        assert!(bytes.len() < 12 * 1024);
    }
    Ok(())
}

#[tokio::test]
async fn reply_boundary_phone_takes_thirteen_short_exchanges_in_one_read() -> Result<()> {
    let (_root, s) = fixture(1)?;
    history(&s, 1, 660, |i| {
        if i % 11 == 1 {
            chunk("user_message_chunk", "q", "Ping")
        } else {
            chunk("agent_message_chunk", &format!("m{}", (i - 1) / 11), "a")
        }
    })
    .await?;
    let req = HttpRequest::post("/v1/transcript")
        .header("matrix-reads", "text_runs,complete64,screen160")
        .body(Body::from(json!({"session":"n-0","limit":32}).to_string()))?;
    let res = s
        .clone()
        .read_routes()
        .layer(Extension(Caller::Person {
            subject: "reader".into(),
        }))
        .oneshot(req)
        .await?;
    let bytes = to_bytes(res.into_body(), 1 << 20).await?;
    let packed: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(packed["screen"][0]["pieces"][0]["position"], 518);
    assert_eq!(packed["screen"].as_array().unwrap().len(), 2);
    assert!(bytes.len() <= 12 * 1024);
    Ok(())
}

#[tokio::test]
async fn reply_boundary_packed_tail_matches_service_37() -> Result<()> {
    let (_root, s) = fixture(1)?;
    history(&s, 1, 3, |i| {
        if i == 1 {
            chunk("user_message_chunk", "u", "hello")
        } else {
            chunk("agent_message_chunk", "a", &format!("猫 {i}"))
        }
    })
    .await?;
    let read = async |hint: &str| -> Result<axum::body::Bytes> {
        let req = HttpRequest::post("/v1/transcript")
            .header("matrix-reads", "text_runs")
            .header("matrix-tail", hint)
            .body(Body::from(json!({"session":"n-0","limit":32}).to_string()))?;
        let res = s
            .clone()
            .read_routes()
            .layer(Extension(Caller::Person {
                subject: "reader".into(),
            }))
            .oneshot(req)
            .await?;
        assert_eq!(res.status(), 200);
        Ok(to_bytes(res.into_body(), 1 << 20).await?)
    };
    let bytes = read("").await?;
    use sha2::{Digest, Sha256};
    let full = page(&s, json!({"session":"n-0","limit":32})).await;
    let events = serde_json::to_string(&full.events)?;
    // Raw events array from the service 37 route (41ef6fa317), before JSON parsing.
    let digest = format!("{:x}", Sha256::digest(events.as_bytes()));
    assert_eq!(
        digest,
        "57bd2ac048e3cf09ff80a3ac01990f365db19bb826d48d422a75e0abf4c70fed"
    );
    // JSON.stringify preserves the keys in each literal in their wire order.
    let literal = serde_json::to_string(&full.events[0])?;
    assert!(std::str::from_utf8(&bytes)?.contains(&format!("\"pieces\":[{literal},")));
    let packed: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(packed["pieces"][1]["texts"].as_array().unwrap().len(), 2);
    let hint = format!("1-3:{digest}");
    let reused: Value = serde_json::from_slice(&read(&hint).await?)?;
    assert_eq!(reused["reuse"], 3);
    add(&s, 4, chunk("agent_message_chunk", "a", "more")).await?;
    let delta = read(&hint).await?;
    let next = page(&s, json!({"session":"n-0","limit":32})).await;
    let appended = serde_json::to_string(&next.events[3..])?;
    assert!(std::str::from_utf8(&delta)?.contains(&format!("\"events\":{appended}")));
    Ok(())
}

/// A report replaces the tasks of its owner, and a daemon is no reason to wait.
#[tokio::test]
async fn daemons_are_counted_apart_from_other_work() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let report = |seq: u64, owner: &str, tasks: &[(&str, &str)]| {
        let mut frame: Value = serde_json::from_str(&raw("z", 1)).unwrap();
        frame["frame"]["runtime_seq"] = json!(seq);
        let tasks: Vec<_> = tasks
            .iter()
            .map(|(kind, status)| json!({"entity_type":"terminal","task_id":"1","status":status,"title":"t","task_kind":kind}))
            .collect();
        frame["frame"]["event"]["update"] = json!({"sessionUpdate":"cowboy_worker_task_report",
            "report":{"source":"native_acp","owner":owner,"fresh":true,"tasks":tasks}});
        frame.to_string()
    };
    let add = |seq: u64, text: String| {
        s.db.write_with(|tx| {
            event(tx, seq, text)?;
            reads::index(tx, "n-0", "z", seq, 1)
        })
    };
    let count = || s.db.read_with(|tx| states::daemons(tx, "n-0", 2));
    s.db.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_runs(session,revision,epoch,worker) VALUES('n-0',1,1,'z')",
            [],
        )?;
        Ok(())
    })?;
    assert_eq!(count()?, None);
    add(
        1,
        report(
            1,
            "a",
            &[
                ("daemon", "running"),
                ("command", "running"),
                ("daemon", "done"),
            ],
        ),
    )?;
    assert_eq!(count()?, Some(1));
    add(
        2,
        report(2, "b", &[("daemon", "running"), ("daemon", "starting")]),
    )?;
    // Never more than the worker counts.
    assert_eq!(count()?, Some(2));
    add(3, report(3, "b", &[]))?;
    assert_eq!(count()?, Some(1));
    // The tasks of an earlier worker are gone with it.
    s.db.write_with(|tx| {
        tx.execute("UPDATE service_runs SET worker='y'", [])?;
        Ok(())
    })?;
    assert_eq!(count()?, None);
    Ok(())
}

/// The reports of earlier workers are never searched for those of this one.
#[tokio::test]
async fn old_reports_do_not_make_the_daemons_dearer() -> Result<()> {
    let (_root, s) = fixture(1)?;
    s.db.write_with(|tx| {
        tx.execute_batch(
            "INSERT INTO service_runs(session,revision,epoch,worker) VALUES('n-0',1,1,'now')",
        )?;
        Ok(())
    })?;
    let mut steps = Vec::new();
    for (from, to) in [(1, 100), (101, 100_000)] {
        s.db.write_with(|tx| {
            tx.execute(
                "WITH RECURSIVE n(i) AS (SELECT ?1 UNION ALL SELECT i+1 FROM n WHERE i<?2)
                 INSERT INTO service_frames SELECT 'n-0',i,'old',i,0,'worker_tasks' FROM n",
                (from, to),
            )?;
            Ok(())
        })?;
        let begun = std::time::Instant::now();
        steps.push(s.db.read_with(|tx| {
            let mut q = tx.prepare(states::REPORTED)?;
            assert!(q.query(("n-0", states::REPORTS))?.next()?.is_none());
            Ok(q.get_status(rusqlite::StatementStatus::VmStep))
        })?);
        println!("{to} reports: {steps:?} steps, {:?}", begun.elapsed());
    }
    assert_eq!(steps[0], steps[1]);
    Ok(())
}

/// Nothing was ever begun: the child never started. A call has its own row.
#[tokio::test]
async fn a_child_that_never_worked_failed_to_start() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let mut row = s.summary("n-0", &s.registration("n-0")?)?;
    row.start = serde_json::from_value(json!({"tag":"refused","reason":"no place"}))?;
    let broken = |row: &Summary| -> Result<Option<Broken>> {
        let mut row = row.clone();
        s.describe_states(&mut row, None)?;
        Ok(row.broken)
    };
    assert!(broken(&row)?.is_none(), "a person's own session");
    row.parent = Some("n-9".into());
    assert!(matches!(broken(&row)?, Some(Broken::FailedStart)));
    s.db.write_with(|tx| {
        tx.execute("INSERT INTO service_begin VALUES('t','n-0','z',1)", [])?;
        Ok(())
    })?;
    assert!(broken(&row)?.is_none(), "it has worked before");
    Ok(())
}
