use super::*;
use idle_recovery::*;
use pausing::{begins, ends, kill_host, pause, queue, running, sent, state};
use trash::{again, older, refused, soon};

fn save(operation: &str, text: &str) -> Value {
    json!({"tag":"save_draft","session":"n-a","operation":operation,"text":text})
}
fn mark(id: &str, revision: u64) -> Value {
    json!({"id":id,"revision":revision})
}
fn with(mut request: Value, field: &str, value: Value) -> Value {
    request[field] = value;
    request
}
fn drop_draft(operation: &str, draft: Value) -> Value {
    json!({"tag":"drop_draft","session":"n-a","operation":operation,"draft":draft})
}
fn to_draft(operation: &str, prompt: &str) -> Value {
    json!({"tag":"withdraw","session":"n-a","operation":operation,"prompt":prompt,"to_draft":true})
}
async fn drafts(l: &Lab) -> Result<Value> {
    let page = api(&l.host, &json!({"tag":"drafts","session":"n-a"})).await?;
    ensure!(page["tag"] == "drafts" && page.get("next").is_none());
    Ok(page["items"].clone())
}

/// Kept, changed, sent and deleted, each exactly once and across a kill.
async fn keeps(kill: usize) -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    api(&l.host, &save("one", "a thought")).await?;
    kill_host(&mut l, kill == 0, 3).await?;
    api(&l.host, &save("one", "a thought")).await?;
    refused(&l.host, &save("one", "another"), "operation conflict").await?;
    let edit = with(save("edit", "a better thought"), "draft", mark("one", 1));
    api(&l.host, &edit).await?;
    kill_host(&mut l, kill == 1, 3).await?;
    api(&l.host, &edit).await?;
    // Another device still shows the first text.
    let late = with(save("late", "old"), "draft", mark("one", 1));
    refused(&l.host, &late, "another device").await?;
    assert_eq!(
        drafts(&l).await?,
        json!([{"id":"one","revision":2,"text":"a better thought"}])
    );

    let old = with(more("old"), "draft", mark("one", 1));
    refused(&l.host, &old, "another device").await?;
    let go = with(more("go"), "draft", mark("one", 2));
    api(&l.host, &go).await?;
    kill_host(&mut l, kill == 2, 3).await?;
    api(&l.host, &go).await?;
    let twice = with(more("twice"), "draft", mark("one", 2));
    refused(&l.host, &twice, "another device").await?;
    assert_eq!(drafts(&l).await?, json!([]));
    assert_eq!(queue(&l).await?, json!(["go"]));

    api(&l.host, &save("two", "never mind")).await?;
    api(&l.host, &drop_draft("bin", mark("two", 1))).await?;
    kill_host(&mut l, kill == 3, 3).await?;
    api(&l.host, &drop_draft("bin", mark("two", 1))).await?;
    let back = with(save("back", "x"), "draft", mark("two", 1));
    refused(&l.host, &back, "another device").await?;
    assert_eq!(drafts(&l).await?, json!([]));

    finish(&mut l).await?;
    let prompt = sent(&mut l.ws, "go").await?;
    begins(&mut l.ws, "w", 5, &prompt).await?;
    ends(&mut l.ws, "w", 6, &prompt).await?;
    quiet(&mut l.ws).await?;
    assert_eq!(older(l.root())?, "");
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn drafting_keeps_every_text() -> Result<()> {
    keeps(usize::MAX).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn drafting_survives_a_kill_at_each_step() -> Result<()> {
    for kill in 0..4 {
        keeps(kill).await.context(format!("kill {kill}"))?;
    }
    Ok(())
}

/// The text as it was last changed leaves the queue and is a draft at once.
#[tokio::test]
#[ignore = "staged Pack"]
async fn drafting_takes_a_queued_prompt() -> Result<()> {
    for kill in [false, true] {
        let mut l = lab_with(600_000, false, true).await?;
        let long = "x".repeat(9000);
        api(&l.host, &with(more("second"), "text", json!(long))).await?;
        api(&l.host, &more("third")).await?;
        api(&l.host, &json!({"tag":"replace","session":"n-a","operation":"r","prompt":"third","text":"new third"})).await?;
        api(&l.host, &to_draft("a", "second")).await?;
        api(&l.host, &to_draft("b", "third")).await?;
        kill_host(&mut l, kill, 3).await?;
        api(&l.host, &to_draft("b", "third")).await?;
        refused(&l.host, &to_draft("c", "third"), "no longer queued").await?;
        assert_eq!(queue(&l).await?, json!([]));
        assert_eq!(
            drafts(&l).await?,
            json!([{"id":"second","revision":1,"text":long},{"id":"third","revision":1,"text":"new third"}])
        );
        let page = history(&l.host, "n-a").await?;
        let row = &page["items"][2];
        assert_eq!(
            (&row["prompt"], &row["moved"]),
            (&json!("third"), &json!(true))
        );
        assert_eq!(row["state"]["reason"], "Moved to drafts by a person.");
        // An ordinary removal is no draft, and its receipt says so.
        api(&l.host, &more("fourth")).await?;
        api(
            &l.host,
            &with(to_draft("d", "fourth"), "to_draft", json!(false)),
        )
        .await?;
        refused(&l.host, &to_draft("d", "fourth"), "operation conflict").await?;
        assert_eq!(
            state(&l, "fourth").await?["reason"],
            "Removed from the queue by a person."
        );
        let after = history(&l.host, "n-a").await?;
        assert_eq!(
            after["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["prompt"] == "fourth")
                .unwrap()["moved"],
            false
        );
        finish(&mut l).await?;
        quiet(&mut l.ws).await?;
        l.host.stop().await?;
    }
    Ok(())
}

/// A draft starts a resting worker like any prompt, and a pause holds it.
#[tokio::test]
#[ignore = "staged Pack"]
async fn drafting_sends_to_a_resting_session() -> Result<()> {
    let mut l = lab_with(100, false, true).await?;
    finish(&mut l).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,4)}),
    )
    .await?;
    api(&l.host, &save("one", "later")).await?;
    quiet(&mut l.ws).await?;
    let go = with(more("go"), "draft", mark("one", 1));
    soon(&l.host, &go).await?;
    let start = workers::next(&mut l.ws, "ensure_session").await?;
    let mut started = worker(&start, 0);
    started["worker_epoch"] = json!("w2");
    started["generation"] = start["session"]["generation"].clone();
    again(&mut l, true, vec![started]).await?;
    let prompt = workers::ready(&mut l.ws, &start, "w2").await?;
    assert_eq!(prompt["content"][0]["text"], "go");
    api(&l.host, &go).await?;
    assert_eq!(drafts(&l).await?, json!([]));
    begins(&mut l.ws, "w2", 2, &prompt).await?;
    running(&l, "go").await?;
    api(&l.host, &pause("hold", true)).await?;
    api(&l.host, &save("two", "x")).await?;
    api(
        &l.host,
        &with(
            with(more("wait"), "draft", mark("two", 1)),
            "front",
            json!(true),
        ),
    )
    .await?;
    ends(&mut l.ws, "w2", 3, &prompt).await?;
    quiet(&mut l.ws).await?;
    assert_eq!(queue(&l).await?, json!(["wait"]));
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn drafting_belongs_to_a_person_and_an_offer() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    api(&l.host, &more("second")).await?;
    api(&l.host, &save("one", "private")).await?;
    let requests = [
        save("a", "x"),
        drop_draft("b", mark("one", 1)),
        to_draft("c", "second"),
        with(more("d"), "draft", mark("one", 1)),
        json!({"tag":"drafts","session":"n-a"}),
    ];
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    for request in &requests {
        let (status, body) = l
            .host
            .request(
                service::PATH,
                Some(&request.to_string()),
                &format!("Authorization: Bearer {token}\r\n"),
            )
            .await?;
        ensure!(
            status != 200 && !body.contains("private"),
            "{request} {body}"
        );
    }
    let mut settings: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    settings["drafts"] = json!(false);
    fs::write(&l.cfg, settings.to_string())?;
    kill_host(&mut l, true, 3).await?;
    for request in &requests[..4] {
        refused(&l.host, request, "not available").await?;
    }
    assert!(api(&l.host, &requests[4]).await.is_err());
    // Switched on again, the text is still there.
    settings["drafts"] = json!(true);
    fs::write(&l.cfg, settings.to_string())?;
    kill_host(&mut l, true, 3).await?;
    assert_eq!(drafts(&l).await?[0]["text"], "private");
    for n in 1..100 {
        api(&l.host, &save(&format!("n{n}"), &"y".repeat(2000))).await?;
    }
    refused(&l.host, &save("over", "z"), "100 drafts").await?;
    refused(&l.host, &to_draft("e", "second"), "100 drafts").await?;
    assert_eq!(queue(&l).await?, json!(["second"]));
    let (mut seen, mut after) = (0, Value::Null);
    loop {
        let mut ask = json!({"tag":"drafts","session":"n-a"});
        if !after.is_null() {
            ask["after"] = after;
        }
        let page = api(&l.host, &ask).await?;
        seen += page["items"].as_array().context("items")?.len();
        after = page["next"].clone();
        if after.is_null() {
            break;
        }
    }
    assert_eq!(seen, 100);
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn moving_survives_restart_and_rejects_stale_edits() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    api(&l.host, &create("n-b")).await?;
    api(&l.host, &save("mine", "parked")).await?;
    let send = |from: &str, to: &str, op: &str| json!({"session":from,"to_session":to,"operation":op,"draft":mark("mine",1)});
    async fn transfer(host: &Process, q: Value) -> Result<u16> {
        Ok(host
            .request(
                "/v1/drafts/move",
                Some(&q.to_string()),
                &format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n"),
            )
            .await?
            .0)
    }
    let go = send("n-a", "n-b", "go");
    assert_eq!(transfer(&l.host, go.clone()).await?, 200);
    assert_eq!(drafts(&l).await?, json!([]));
    kill_host(&mut l, true, 3).await?;
    assert_eq!(transfer(&l.host, go.clone()).await?, 200);
    assert_eq!(transfer(&l.host, send("n-b", "n-a", "return")).await?, 200);
    assert_eq!(transfer(&l.host, go).await?, 200);
    assert_eq!(transfer(&l.host, send("n-a", "n-b", "late")).await?, 409);
    assert_eq!(
        drafts(&l).await?,
        json!([{"id":"mine","revision":3,"text":"parked"}])
    );
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn timer_survives_restart_once_and_can_be_cancelled() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let set = |id: &str, time: u64| json!({"session":"n-a","operation":id,"text":id,"schedule":{"delivery":"back","fire_at_ms":time}});
    async fn post(host: &Process, q: Value) -> Result<u16> {
        Ok(host
            .request(
                "/v1/drafts/time",
                Some(&q.to_string()),
                &format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n"),
            )
            .await?
            .0)
    }
    let later = Time.now().day_ms + 60000;
    assert_eq!(post(&l.host, set("park", later)).await?, 200);
    assert_eq!(drafts(&l).await?[0]["schedule"]["fire_at_ms"], later);
    assert_eq!(
        post(
            &l.host,
            json!({"session":"n-a","operation":"cancel","draft":mark("park",1)})
        )
        .await?,
        200
    );
    let once = set("due", Time.now().day_ms + 500);
    assert_eq!(post(&l.host, once.clone()).await?, 200);
    kill_host(&mut l, true, 3).await?;
    tokio::time::sleep(Duration::from_millis(1700)).await;
    assert_eq!(post(&l.host, once).await?, 200);
    assert_eq!(
        drafts(&l).await?,
        json!([{"id":"park","revision":2,"text":"park"}])
    );
    assert_eq!(queue(&l).await?.as_array().unwrap().len(), 1);
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn timed_draft_in_trash_keeps_its_time_without_late_delivery() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    let due = Time.now().day_ms + 1500;
    let plan = json!({"fire_at_ms":due,"delivery":"back"});
    let q = json!({"session":"n-a","operation":"kept","text":"stay","schedule":plan});
    let (status, _) = l
        .host
        .request(
            "/v1/drafts/time",
            Some(&q.to_string()),
            &format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n"),
        )
        .await?;
    assert_eq!(status, 200);
    soon(&l.host, &trash::change("trash", "away")).await?;
    tokio::time::sleep(Duration::from_millis(3000)).await;
    soon(&l.host, &trash::change("restore_shown", "back")).await?;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let kept = drafts(&l).await?;
    assert_eq!(kept[0]["text"], "stay");
    assert_eq!(kept[0]["schedule"], plan);
    assert_eq!(kept[0]["missed_in_trash"], true);
    assert_eq!(kept[0]["revision"], 2);
    assert!(queue(&l).await?.as_array().unwrap().is_empty());
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn library_preserves_conflicts_and_purged_identity() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    async fn request(host: &Process, path: &str, q: Option<Value>, code: u16) -> Result<Value> {
        let binding = format!("{:x}", Sha256::digest("matrix.gui.off:person"));
        let headers = format!(
            "Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nMatrix-Library: {binding}\r\n"
        );
        let (status, body) = host
            .request(
                &format!("/v1/drafts/library{path}"),
                q.map(|v| v.to_string()).as_deref(),
                &headers,
            )
            .await?;
        ensure!(status == code, "{status} {body}");
        Ok(serde_json::from_str(&body)?)
    }
    let op = |operation: &str, rev: u64, change: Value| {
        Some(
            json!({"document_id":"doc","operation_id":operation,"expected_revision":rev,"change":change}),
        )
    };
    let create = op(
        "create",
        0,
        json!({"type":"create","kind":"document","body":"one","title":"Draft","parent_id":null,"attachments":[]}),
    );
    let m = "/mutations";
    assert_eq!(
        request(&l.host, m, create.clone(), 200).await?["revision"],
        1
    );
    let write = op(
        "write",
        1,
        json!({"type":"write","body":"two","attachments":[]}),
    );
    request(&l.host, m, write.clone(), 200).await?;
    kill_host(&mut l, true, 3).await?;
    assert_eq!(request(&l.host, m, write, 200).await?["revision"], 2);
    let rename = op("name", 1, json!({"type":"rename","title":"Renamed"}));
    assert_eq!(request(&l.host, m, rename, 200).await?["body"], "two");
    let stale = op(
        "stale",
        1,
        json!({"type":"write","body":"stale","attachments":[]}),
    );
    assert_eq!(
        request(&l.host, m, stale, 409).await?["current"]["body"],
        "two"
    );
    assert_eq!(
        request(&l.host, "/doc/history/index", None, 200).await?[0]["preview"],
        "one"
    );
    assert_eq!(
        request(&l.host, "/doc/history/1", None, 200).await?["body"],
        "one"
    );
    assert_eq!(
        request(&l.host, "", None, 200).await?["entries"][0]["title"],
        "Renamed"
    );
    let deleted = request(&l.host, m, op("trash", 3, json!({"type":"trash"})), 200).await?;
    let purge = json!({"targets":[{"id":"doc","expected_revision":4,"expected_trashed_at_ms":deleted["trashed_at_ms"]}]});
    request(&l.host, "/purge", Some(purge), 200).await?;
    request(&l.host, m, create, 410).await?;
    request(&l.host, "/doc/history/1", None, 404).await?;
    let denied=l.host.request("/v1/drafts/library",None,&format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nMatrix-Library: other\r\n")).await?;
    assert_eq!(denied.0, 403);
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn timer_follows_a_move_but_stale_cancellation_cannot_change_it() -> Result<()> {
    let l = lab_with(600_000, false, true).await?;
    api(&l.host, &create("n-b")).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let schedule = json!({"fire_at_ms":Time.now().day_ms+60000,"delivery":"front"});
    let q = json!({"operation":"plan","session":"n-a","text":"plan","schedule":schedule});
    let time = "/v1/drafts/time";
    assert_eq!(
        l.host
            .request(time, Some(&q.to_string()), &headers)
            .await?
            .0,
        200
    );
    let edit = with(save("change", "new plan"), "draft", mark("plan", 1));
    api(&l.host, &edit).await?;
    let mv = json!({"operation":"go","session":"n-a","to_session":"n-b","draft":mark("plan",2)});
    assert_eq!(
        l.host
            .request("/v1/drafts/move", Some(&mv.to_string()), &headers)
            .await?
            .0,
        200
    );
    let stale = json!({"operation":"late","session":"n-a","draft":mark("plan",2)});
    assert_eq!(
        l.host
            .request(time, Some(&stale.to_string()), &headers)
            .await?
            .0,
        409
    );
    let page = api(&l.host, &json!({"tag":"drafts","session":"n-b"})).await?;
    assert_eq!(
        page["items"],
        json!([{"id":"plan","text":"new plan","revision":1,"schedule":schedule}])
    );
    assert_eq!(drafts(&l).await?, json!([]));
    l.host.stop().await
}

#[path = "draft_guards.rs"]
mod guards;

async fn settings(l: &Lab, path: &str, body: Value) -> Result<(u16, Value)> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (code, text) = l
        .host
        .request(path, Some(&body.to_string()), &headers)
        .await?;
    Ok((code, serde_json::from_str(&text).unwrap_or(Value::Null)))
}

async fn enable(l: &mut Lab, offer: &str) -> Result<()> {
    let mut config: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    config[offer] = json!(true);
    fs::write(&l.cfg, config.to_string())?;
    let live = worker(&l.start, 3);
    again(l, true, vec![live]).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn shared_delivery_policy_is_revisioned_and_durable() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    let path = "/v1/delivery-policy";
    let read = json!({"session":"n-a"});
    assert_ne!(settings(&l, path, read.clone()).await?.0, 200);
    enable(&mut l, "delivery_policy").await?;
    assert_eq!(
        settings(&l, path, read.clone()).await?,
        (200, json!({"mode":"steer","revision":0}))
    );
    let set = |mode: &str, revision: u64| json!({"session":"n-a","policy":{"mode":mode,"revision":revision}});
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    assert_eq!(
        l.host
            .request(
                path,
                Some(&set("next_turn", 0).to_string()),
                &format!("Authorization: Bearer {token}\r\n")
            )
            .await?
            .0,
        403
    );
    assert_ne!(settings(&l, path, set("other", 0)).await?.0, 200);
    let (a, b) = tokio::try_join!(
        settings(&l, path, set("tool_boundary", 0)),
        settings(&l, path, set("next_turn", 0))
    )?;
    assert!(matches!((a.0, b.0), (200, 409) | (409, 200)));
    assert_eq!(a.1, b.1);
    assert_eq!(a.1["revision"], 1);
    kill_host(&mut l, true, 3).await?;
    assert_eq!(settings(&l, path, read).await?, (200, a.1));
    assert_eq!(
        settings(&l, path, set("steer", 1)).await?,
        (200, json!({"mode":"steer","revision":2}))
    );
    assert_eq!(queue(&l).await?, json!([]));
    assert_eq!(
        history(&l.host, "n-a").await?["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn shared_draft_order_serializes_devices_and_preserves_content() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    running(&l, "first").await?;
    for id in ["a", "b", "c"] {
        api(&l.host, &save(id, &format!("body-{id}"))).await?;
    }
    let path = "/v1/drafts/order";
    let order =
        |revision: u64, ids: Vec<&str>| json!({"session":"n-a","expected":revision,"order":ids});
    let a = order(3, vec!["c", "a", "b"]);
    let b = order(3, vec!["b", "c", "a"]);
    assert_ne!(settings(&l, path, a.clone()).await?.0, 200);
    enable(&mut l, "draft_order").await?;
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    assert_eq!(
        l.host
            .request(
                path,
                Some(&a.to_string()),
                &format!("Authorization: Bearer {token}\r\n")
            )
            .await?
            .0,
        403
    );
    for ids in [
        vec!["a", "b"],
        vec!["a", "a", "c"],
        vec!["a", "b", "foreign"],
    ] {
        assert_eq!(settings(&l, path, order(3, ids)).await?.0, 409);
    }
    let (x, y) = tokio::try_join!(settings(&l, path, a.clone()), settings(&l, path, b.clone()))?;
    let winning = match (x.0, y.0) {
        (200, 409) => a.clone(),
        (409, 200) => b,
        _ => anyhow::bail!("expected one winner {x:?} {y:?}"),
    };
    assert_eq!(settings(&l, path, a).await?.0, 409);
    kill_host(&mut l, true, 3).await?;
    let rows = drafts(&l).await?;
    for (i, id) in winning["order"].as_array().unwrap().iter().enumerate() {
        assert_eq!(
            rows[i],
            json!({"id":id,"revision":1,"text":format!("body-{}",id.as_str().unwrap())})
        );
    }
    assert_eq!(history(&l.host, "n-a").await?["summary"]["drafts"], 4);
    api(
        &l.host,
        &with(save("edit", "edited"), "draft", mark("a", 1)),
    )
    .await?;
    assert_eq!(
        settings(&l, path, order(4, vec!["a", "b", "c"])).await?.0,
        409
    );
    api(&l.host, &drop_draft("drop", mark("b", 1))).await?;
    api(&l.host, &save("d", "appended")).await?;
    let rows = drafts(&l).await?;
    assert_eq!(rows[2]["id"], "d");
    assert_eq!(rows[0]["id"], "c");
    assert_eq!(rows[1], json!({"id":"a","revision":2,"text":"edited"}));
    for n in 0..31 {
        api(&l.host, &save(&format!("z{n}"), "more")).await?;
    }
    let page = api(
        &l.host,
        &json!({"tag":"drafts","session":"n-a","expected":38}),
    )
    .await?;
    let mut ids = vec!["c".to_owned(), "a".into(), "d".into()];
    ids.extend((0..31).map(|n| format!("z{n}")));
    ids.reverse();
    assert_eq!(
        settings(&l, path, json!({"session":"n-a","expected":38,"order":ids}))
            .await?
            .0,
        200
    );
    assert!(
        api(
            &l.host,
            &json!({"tag":"drafts","session":"n-a","expected":38,"after":page["next"]})
        )
        .await
        .is_err()
    );
    let page = api(
        &l.host,
        &json!({"tag":"drafts","session":"n-a","expected":39}),
    )
    .await?;
    let end = api(
        &l.host,
        &json!({"tag":"drafts","session":"n-a","expected":39,"after":page["next"]}),
    )
    .await?;
    assert_eq!(page["items"][0]["id"], "z30");
    assert_eq!(end["items"][1]["id"], "c");
    assert_eq!(queue(&l).await?, json!([]));
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn timer_removal_on_two_pages_survives_restart_and_reports_admission() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    async fn post(host: &Process, q: &Value) -> Result<(u16, String)> {
        let path = if q.get("action").is_some() {
            "/v1/drafts/library/session/change"
        } else {
            "/v1/drafts/time"
        };
        let binding = format!("{:x}", Sha256::digest("matrix.gui.off:person"));
        host.request(path, Some(&q.to_string()), &format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nMatrix-Library: {binding}\r\n")).await
    }
    let plan = json!({"delivery":"back","fire_at_ms":Time.now().day_ms+2000});
    let set = |id: &str| json!({"session":"n-a","operation":id,"text":id,"schedule":plan});
    let trash = |id: &str| json!({"action":"trash","session":"n-a","id":id,"operation_id":format!("remove-{id}"),"expected_text":id,"expected_content":[],"expected_schedule":plan,"title":id,"attachments":[]});
    let cancel =
        |id: &str| json!({"session":"n-a","operation":format!("cancel-{id}"),"draft":mark(id,1)});
    for id in ["park", "keep", "sent"] {
        assert_eq!(post(&l.host, &set(id)).await?.0, 200);
    }
    let mut stale = trash("park");
    stale["expected_schedule"]["delivery"] = json!("front");
    assert_eq!(post(&l.host, &stale).await?.0, 409);
    stale["expected_schedule"] = plan.clone();
    stale["expected_schedule"]["fire_at_ms"] = json!(1);
    assert_eq!(post(&l.host, &stale).await?.0, 409);
    stale["expected_schedule"] = Value::Null;
    assert_eq!(post(&l.host, &stale).await?.0, 409);
    let remove = trash("park");
    let (a, b) = tokio::try_join!(post(&l.host, &remove), post(&l.host, &remove))?;
    assert_eq!(a.0, 200, "{a:?}");
    assert_eq!(a, b);
    let stop = cancel("keep");
    let (a, b) = tokio::try_join!(post(&l.host, &stop), post(&l.host, &stop))?;
    assert_eq!(a.0, 200);
    assert_eq!(a, b);
    // Dispatch may already have read the due revision on another connection.
    for id in ["park", "keep"] {
        let late = with(more(id), "draft", mark(id, 1));
        refused(&l.host, &late, "another device").await?;
    }
    assert_eq!(post(&l.host, &trash("keep")).await?.0, 409);
    kill_host(&mut l, true, 3).await?;
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(post(&l.host, &remove).await?.0, 200);
    assert_eq!(post(&l.host, &stop).await?.0, 200);
    assert_eq!(
        drafts(&l).await?,
        json!([{"id":"keep","revision":2,"text":"keep"}])
    );
    assert_eq!(queue(&l).await?.as_array().unwrap().len(), 1);
    kill_host(&mut l, true, 3).await?;
    for (request, code) in [(cancel("sent"), 409), (trash("sent"), 410)] {
        let (status, reason) = post(&l.host, &request).await?;
        assert!(
            status == code && reason.contains("already accepted"),
            "{status} {reason}"
        );
    }
    assert_eq!(queue(&l).await?.as_array().unwrap().len(), 1);
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn overdue_drafts_keep_the_account_gap_across_restart() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let due = Time.now().day_ms + 2000;
    let plan = |id: &str, at: u64| {
        json!({"session":"n-a","operation":id,"text":id,
        "schedule":{"fire_at_ms":at,"delivery":"back"}})
    };
    for id in ["earlier", "later"] {
        let q = plan(id, due);
        assert_eq!(settings(&l, "/v1/drafts/time", q).await?.0, 200);
    }
    l.host.child.kill().await?;
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let before = Time.now().day_ms;
    l.host = Process::start(&l.cfg).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 3)]).await?;
    async fn wait_for(l: &Lab, n: usize) -> Result<Value> {
        awaited(async {
            loop {
                let q = queue(l).await?;
                if q.as_array().unwrap().len() >= n {
                    return Ok(q);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
    }
    assert_eq!(wait_for(&l, 1).await?.as_array().unwrap().len(), 1);
    assert_eq!(drafts(&l).await?[0]["text"], "later");
    kill_host(&mut l, true, 3).await?;
    // A schedule arriving late while running must also wait, but a
    // future appointment still fires on time. The waiting one can cancel.
    let now = Time.now().day_ms;
    for req in [plan("late", now), plan("regular", now + 800)] {
        assert_eq!(settings(&l, "/v1/drafts/time", req).await?.0, 200);
    }
    let claim = "a future appointment fires on time, not with the late one after 15 s";
    let next = within(Duration::from_secs(10), claim, wait_for(&l, 2)).await?;
    assert_eq!(next.as_array().unwrap().len(), 2);
    let cancel = json!({"session":"n-a","operation":"cancel","draft":mark("late",1)});
    assert_eq!(settings(&l, "/v1/drafts/time", cancel).await?.0, 200);
    assert_eq!(wait_for(&l, 3).await?.as_array().unwrap().len(), 3);
    assert!(Time.now().day_ms >= before + 15_000);
    assert_eq!(
        drafts(&l).await?,
        json!([{"id":"late","revision":2,"text":"late"}])
    );
    l.host.stop().await
}
