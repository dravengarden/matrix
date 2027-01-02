use super::*;
use sha2::{Digest, Sha256};
use tower::ServiceExt;
fn prompt(op: &str) -> Value {
    json!({"tag":"prompt","session":"n-a","operation":op,"text":"hello"})
}
fn lookup(op: &str) -> Value {
    json!({"tag":"lookup","session":"n-a","operation":op})
}
async fn ask(s: &Joined, v: Value) -> String {
    match post(s, v).await {
        Ok((c, Response::Problem(p))) => format!("{c} {:?} | {:?}", p.rule, p),
        Ok((c, r)) => format!("{c} {}", serde_json::to_value(r).unwrap()["tag"]),
        Err(e) => format!("error {e}"),
    }
}
async fn setup() -> Result<(tempfile::TempDir, Joined, Journal)> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    call(
        &s,
        json!({"tag":"create","provider":"fixture","session":"n-a","operation":"one"}),
    )
    .await?;
    Ok((root, s, db))
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn dp_accepted_then_refused() -> Result<()> {
    let (root, s, db) = setup().await?;
    let s = s.with_uploads();
    let data = vec![42u8; 1024];
    let digest = format!("{:x}", Sha256::digest(&data));
    let mut req = axum::http::Request::builder()
        .method("PUT")
        .uri(format!("/v1/uploads/{digest}"))
        .header("content-type", "image/png")
        .body(axum::body::Body::from(data))?;
    req.extensions_mut().insert(Caller::Person {
        subject: "reader".into(),
    });
    assert_eq!(s.upload_routes().oneshot(req).await?.status(), 200);
    let picture = json!({"tag":"prompt","session":"n-a","operation":"pic","text":"look","content":[{"type":"image","digest":digest,"name":"image"}]});
    let long = json!({"tag":"prompt","session":"n-a","operation":"long","text":"x".repeat(9000)});
    let accepted = call(&s, picture.clone()).await?;
    assert_eq!(accepted, call(&s, picture.clone()).await?);
    let accepted_long = call(&s, long.clone()).await?;
    // The long prompt has a pre-upgrade receipt only.
    db.write_with(|tx| {
        tx.execute(
            "DELETE FROM service_reviews WHERE operation='request/long'",
            [],
        )?;
        Ok(())
    })?;
    drop(s);
    drop(db);
    let db = Journal::open(&root.path().join("db"), &root.path().join("stamp"))?;
    let off = fixture_service(db, catalog().await?, "fixture".into());
    assert_eq!(accepted, call(&off, picture.clone()).await?);
    assert_eq!(accepted_long, call(&off, long.clone()).await?);
    assert_eq!(call(&off, lookup("pic")).await?["tag"], "lookup_result");
    let mut changed = picture;
    changed["text"] = json!("different");
    assert!(
        matches!(post(&off,changed).await?,(status,Response::Problem(p)) if status==409 && p.rule=="operation conflict")
    );
    let mut new = long;
    new["operation"] = json!("new");
    assert!(ask(&off, new).await.contains("not accepted: uploads"));
    call(&off, prompt("plain")).await?;
    Ok(())
}
async fn seal(s: &Joined, q: Value) -> Result<Value> {
    let (status, _, value) = marked(s, q.clone(), None).await?;
    assert_eq!(status, 200, "{value}");
    assert_eq!(q["session"], value["session"]);
    assert_eq!(q["operation"], value["operation"]);
    Ok(value)
}
fn close(op: &str) -> Value {
    json!({"tag":"close","operation":op,"session":"n-a"})
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn dp_late_first() -> Result<()> {
    let (_root, s, db) = setup().await?;
    for _ in 0..2 {
        assert!(ask(&s, lookup("a")).await.contains("never accepted"));
    }
    assert_eq!(seal(&s, close("a")).await?["tag"], "closed");
    call(&s, prompt("b")).await?;
    assert_eq!(seal(&s, close("b")).await?["tag"], "accepted");
    for req in [lookup("a"), prompt("a")] {
        assert!(ask(&s, req).await.contains("operation closed"));
    }
    assert_eq!(history(&s).await?["items"].as_array().unwrap().len(), 1);
    // Even a writer that passed the first check before close must roll back.
    for sql in [
        "INSERT INTO service_ops(session,id,principal) VALUES('n-a','command:a',x'00')",
        "INSERT INTO service_reviews VALUES('n-a','a','id',x'00')",
    ] {
        assert!(
            db.write_with(|tx| {
                tx.execute(sql, [])?;
                Ok(())
            })
            .unwrap_err()
            .to_string()
            .contains("operation closed")
        );
    }
    let mut c = close("late");
    c["session"] = json!("n-new");
    assert_eq!(seal(&s, c).await?["tag"], "closed");
    assert!(
        ask(
            &s,
            json!({"tag":"create","session":"n-new","provider":"fixture","operation":"late"})
        )
        .await
        .contains("operation closed")
    );
    Ok(())
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn dp_repeat_storm() -> Result<()> {
    let (_root, s, _db) = setup().await?;
    let mut tally = std::collections::BTreeMap::<String, usize>::new();
    for op in 0..20 {
        let mut set = tokio::task::JoinSet::new();
        for _ in 0..10 {
            let s = s.clone();
            set.spawn(async move { ask(&s, prompt(&format!("r{op}"))).await });
        }
        while let Some(r) = set.join_next().await {
            *tally
                .entry(r?.split(" | ").next().unwrap().to_owned())
                .or_default() += 1;
        }
        let again = ask(&s, prompt(&format!("r{op}"))).await;
        assert!(again.starts_with("200"), "{again}");
    }
    assert_eq!(tally.values().sum::<usize>(), 200);
    assert!(
        tally
            .keys()
            .all(|k| k.starts_with("200") || k.contains("still in progress"))
    );
    assert_eq!(history(&s).await?["items"].as_array().unwrap().len(), 20);
    Ok(())
}
async fn marked(s: &Joined, body: Value, mark: Option<&str>) -> Result<(u16, String, Value)> {
    let mut http =
        axum::http::Request::post(service::PATH).header("content-type", "application/json");
    if let Some(m) = mark {
        http = http.header("Matrix-Ledger", m);
    }
    let resp = router(s.clone())
        .layer(axum::Extension(Caller::Person {
            subject: "reader".into(),
        }))
        .oneshot(http.body(axum::body::Body::from(body.to_string()))?)
        .await?;
    let mark = resp
        .headers()
        .get("matrix-ledger")
        .expect("restore mark")
        .to_str()?
        .to_owned();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), service::MAX_RESPONSE).await?;
    Ok((status.as_u16(), mark, serde_json::from_slice(&bytes)?))
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn dp_restore() -> Result<()> {
    let (root, s, db) = setup().await?;
    let copies = root.path().join("copies");
    fs::create_dir(&copies)?;
    let copy = db.backup(&copies)?;
    let (status, mut mark, _) = marked(&s, prompt("x"), None).await?;
    assert_eq!(status, 200);
    assert_eq!(mark.len(), 24);
    assert_eq!(marked(&s, lookup("x"), None).await?.1, mark);
    drop(s);
    drop(db);
    let path = root.path().join("db");
    for round in 0..2 {
        fs::rename(&path, root.path().join(format!("old{round}")))?;
        fs::create_dir(&path)?;
        fs::copy(&copy, path.join("ledger.sqlite"))?;
        let db = Journal::open(&path, &root.path().join("stamp"))?;
        assert!(db.needs_review());
        let blocked = fixture_service(db.clone(), catalog().await?, "fixture".into());
        assert!(!ask(&blocked, lookup("x")).await.contains("never accepted"));
        assert!(!ask(&blocked, prompt("x")).await.starts_with("200"));
        drop(blocked);
        db.release("reviewer", 100)?;
        let s = fixture_service(db, catalog().await?, "fixture".into());
        for req in [prompt("x"), close("x"), lookup("one")] {
            let (status, new, body) = marked(&s, req, Some(&mark)).await?;
            assert_ne!(mark, new);
            assert_eq!(status, 409);
            assert_eq!(body["rule"], "restored, check first");
        }
        assert!(ask(&s, lookup("x")).await.contains("never accepted"));
        mark = marked(&s, lookup("one"), None).await?.1;
        assert_eq!(marked(&s, prompt("x"), Some(&mark)).await?.0, 200);
    }
    Ok(())
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn dp_lost_frame() -> Result<()> {
    lost_frame(false, false).await?;
    lost_frame(true, false).await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn claude_safety_tests_no_end_anyway_even_after_cutover() -> Result<()> {
    let (_root, s, _) = setup().await?;
    let digest = catalog().await?.pin("fixture")?.digest().to_owned();
    let claude = s.with_provider_kinds([(digest, service::join::ProviderKind::Claude)]);
    // The policy must reject before requesting inventory, independently of
    // the two temporary admission gates and the Machine's availability.
    let reply = ask(
        &claude,
        json!({"tag":"end_anyway","session":"n-a","operation":"force","end_id":"end:n-a:1"}),
    )
    .await;
    assert!(
        reply.contains("End anyway is unavailable for Claude"),
        "{reply}"
    );
    assert!(
        ask(&claude, lookup("force"))
            .await
            .contains("never accepted")
    );
    Ok(())
}

// The standard fixture admits the first copy under its fake provider, then
// classifies its exact digest as Claude behind the cutover gate. Also run
// with a Claude-classified fixture from creation in a disposable gate build.
#[tasks::test]
#[ignore = "staged Pack"]
async fn claude_safety_tests_page_copies_stop_at_the_receipt() -> Result<()> {
    lost_frame(false, true).await?;
    lost_frame(true, true).await
}

async fn page_copies(s: &Joined) -> Result<()> {
    let (first, second) = tokio::join!(ask(s, prompt("two")), ask(s, prompt("two")));
    let replies = [first, second];
    assert!(replies.iter().any(|r| r.starts_with("200")), "{replies:?}");
    assert!(
        replies
            .iter()
            .all(|r| r.starts_with("200") || r.contains("still in progress"))
    );
    let digest = catalog().await?.pin("fixture")?.digest().to_owned();
    let claude = s
        .clone()
        .with_provider_kinds([(digest, service::join::ProviderKind::Claude)]);
    assert_eq!(call(&claude, prompt("two")).await?["tag"], "accepted");
    let mut changed = prompt("two");
    changed["text"] = json!("different");
    assert!(ask(&claude, changed).await.contains("operation conflict"));
    assert_eq!(seal(&claude, close("two")).await?["tag"], "accepted");
    assert_eq!(seal(&claude, close("late")).await?["tag"], "closed");
    assert!(
        ask(&claude, prompt("late"))
            .await
            .contains("operation closed")
    );
    assert_eq!(history(s).await?["items"].as_array().unwrap().len(), 1);
    Ok(())
}

async fn lost_frame(end: bool, copies: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    call(
        &s,
        json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture"}),
    )
    .await?;
    if copies {
        page_copies(&s).await?;
    } else {
        call(&s, prompt("two")).await?;
        call(&s, prompt("three")).await?;
    }
    let store = Store::default();
    let link = machine_link::Link::new(
        "node".into(),
        account::adapter(db.clone(), s.clone(), store.clone()),
        store.clone(),
    );
    let peer = Machine::new(&store, None);
    link.enroll(enrollment()).unwrap();
    link.bind(session("n-a", None)).unwrap();
    let c = link.connect(peer.clone(), challenge("first"), 0).unwrap();
    link.receive(c, &hello("first").to_string(), 1).unwrap();
    link.receive(c, &inventory(vec![]), 1).unwrap();
    let start = s.reserve("n-a")?.unwrap();
    let a0 = start.request().attempt.clone();
    start.send(&link).await?;
    link.bind(session("n-a", Some("w"))).unwrap();
    link.receive(c, &frame(json!({"type":"snapshot","worker":worker(0)})), 1)
        .unwrap();
    link.receive(c, &event(0, json!({"event":"status","state":"running"})), 1)
        .unwrap();
    s.record_result(
        &a0,
        &Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    )?;
    s.step("n-a", 1).await?;
    s.step("n-a", 1).await?;
    let p = s.reserve("n-a")?.unwrap();
    let id = p.request().attempt.attempt_id.clone();
    p.send(&link).await?;
    assert_eq!(peer.commands().len(), 2);
    assert_eq!(peer.commands()[1]["command"], "prompt");
    assert_eq!(peer.commands()[1]["content"][0]["text"], "hello");
    if copies {
        assert_eq!(call(&s, prompt("two")).await?["tag"], "accepted");
        assert_eq!(history(&s).await?["items"].as_array().unwrap().len(), 1);
        assert_eq!(peer.commands().len(), 2);
    }
    // The line is cut before the Machine reads the frame. The same worker is still there.
    let peer2 = Machine::new(&store, None);
    let c2 = link.connect(peer2.clone(), challenge("second"), 2).unwrap();
    link.receive(c2, &hello("second").to_string(), 3).unwrap();
    link.receive(c2, &inventory(vec![worker(0)]), 3).unwrap();
    for t in 0..5 {
        s.step("n-a", 1_800_000 * (t + 1)).await?;
        s.recover(1_800_000 * (t + 1)).await?;
    }
    assert!(peer2.commands().is_empty());
    assert!(s.reserve("n-a")?.is_none());
    let list = call(&s, json!({"tag":"list"})).await?;
    let page = history(&s).await?;
    assert_eq!(page["items"][0]["state"]["tag"], "unknown");
    assert_eq!(
        page["summary"]["issue"]["input_id"],
        format!("worker:delivery:{id}"),
        "{list}"
    );
    assert!(
        list["sessions"][0]["issue"]["reason"]
            .as_str()
            .unwrap()
            .contains("Reload")
    );
    assert_eq!(page["summary"]["worker"]["attempt_id"], id);
    assert!(ask(&s, prompt("four")).await.contains("unknown attempt"));
    assert!(
        ask(&s, json!({"tag":"resume","session":"n-a","operation":"re"}))
            .await
            .contains("worker not resolved")
    );
    if end {
        let request = json!({"tag":"end_worker","session":"n-a","operation":"end","attempt_id":id});
        let first = call(&s, request.clone()).await?;
        assert_eq!(first, call(&s, request).await?);
        let control = s.reserve("n-a")?.unwrap();
        assert!(!matches!(
            control.request().action,
            machine_link::Action::Prompt(_)
        ));
        control.send(&link).await?;
        assert_eq!(peer2.commands().len(), 1);
        assert_eq!(peer2.commands()[0]["command"], "hibernate_session");
        assert!(s.reserve("n-a")?.is_none());
        return Ok(());
    }
    link.receive(c2, &started(1, &id), 4).unwrap();
    assert!(matches!(
        db.attempt(&id)?.unwrap().2,
        Some(Outcome::Written(_))
    ));
    assert!(history(&s).await?["summary"]["issue"].is_null());
    assert!(peer2.commands().is_empty());
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn dp_reordered_copies_cuts_and_restarts() -> Result<()> {
    use std::collections::BTreeSet;
    let (root, mut s, db) = setup().await?;
    drop(db);
    let mut seed = 0x574b_ac92_u64;
    let mut draw = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        seed >> 32
    };
    let mut accepted = BTreeSet::new();
    let mut closed = BTreeSet::new();
    for round in 0..6 {
        let mut jobs = tokio::task::JoinSet::new();
        for n in 0..6 {
            let op = format!("r{round}-{n}");
            for copy in 0..6 {
                let delay = draw() % 20;
                let cut = draw() % 3;
                let body = if copy == 0 && n != 0 || n == 1 && copy == 1 {
                    close(&op)
                } else {
                    prompt(&op)
                };
                let s = s.clone();
                jobs.spawn(async move {
                    // In steps, or each request would be over before the next.
                    for _ in 0..delay {
                        tokio::task::yield_now().await;
                    }
                    if cut == 0 && copy > 1 {
                        return None;
                    }
                    let (_, _, value) = marked(&s, body.clone(), None).await.unwrap();
                    let result = serde_json::from_value::<CloseResult>(value).unwrap();
                    (cut != 1).then_some((body, result))
                });
            }
        }
        let mut seen = Vec::new();
        while let Some(r) = jobs.join_next().await {
            if let Some(answer) = r? {
                seen.push(answer)
            }
        }
        drop(s);
        let db = Journal::open(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        s = fixture_service(db, catalog().await?, "fixture".into());
        for n in 0..6 {
            let op = format!("r{round}-{n}");
            let outcome = seal(&s, close(&op)).await?;
            if outcome["tag"] == "closed" {
                assert_ne!(n, 0);
                assert!(ask(&s, prompt(&op)).await.contains("operation closed"));
                closed.insert(op);
            } else {
                assert_eq!(outcome["tag"], "accepted");
                call(&s, prompt(&op)).await?;
                accepted.insert(op);
            }
        }
        for (body, response) in seen {
            let op = body["operation"].as_str().unwrap();
            match response {
                CloseResult::Accepted(_) => assert!(accepted.contains(op)),
                CloseResult::Closed(_) => assert!(closed.contains(op)),
                CloseResult::Problem(p) if p.rule == "operation closed" => {
                    assert!(closed.contains(op))
                }
                CloseResult::Problem(p)
                    if p.rule == "still in progress" && body["tag"] == "prompt" => {}
                other => panic!("{other:?}"),
            }
        }
        let page = history(&s).await?;
        let rows = page["items"].as_array().unwrap();
        assert_eq!(rows.len(), accepted.len());
        assert_eq!(
            rows.iter()
                .map(|v| v["prompt"].as_str().unwrap().to_owned())
                .collect::<BTreeSet<_>>(),
            accepted
        );
    }
    assert!(!closed.is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack and Bun"]
async fn dp_page_model() -> Result<()> {
    let (root, service, db) = setup().await?;
    let copies = root.path().join("copies");
    fs::create_dir(&copies)?;
    let backup = db.backup(&copies)?;
    let home = root.path().join("restored");
    fs::create_dir(&home)?;
    fs::copy(backup, home.join("ledger.sqlite"))?;
    let restored = Journal::restore(&home, &root.path().join("restored-stamp"))?;
    assert!(restored.needs_review());
    restored.release("reviewer", 100)?;
    let mut driver = tokio::process::Command::new("bun");
    driver.arg("../../gui/fixture/deliveryModel.ts");
    for joined in [
        service,
        fixture_service(restored, catalog().await?, "fixture".into()),
    ] {
        let app = router(joined).layer(axum::Extension(Caller::Person {
            subject: "reader".into(),
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        driver.arg(format!("http://{}", listener.local_addr()?));
        tokio::spawn(async move { axum::serve(listener, app).await });
    }
    let result = awaited(driver.kill_on_drop(true).status()).await?;
    assert!(result.success());
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn delivery_prior_survives_an_unchecked_downgrade() -> Result<()> {
    let (_root, s, db) = setup().await?;
    call(&s, prompt("sent")).await?;
    db.write_with(|tx| {
        tx.execute("INSERT INTO service_closed VALUES('n-a','sent')", [])?;
        Ok(())
    })?;
    assert_eq!(call(&s, prompt("sent")).await?["tag"], "accepted");
    assert_eq!(call(&s, lookup("sent")).await?["tag"], "lookup_result");
    assert_eq!(seal(&s, close("sent")).await?["tag"], "accepted");
    assert_eq!(history(&s).await?["items"].as_array().unwrap().len(), 1);
    Ok(())
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn delivery_private_notice_number_cannot_be_closed() -> Result<()> {
    let (_root, s, _db) = setup().await?;
    assert_eq!(marked(&s, close("notice:c-call"), None).await?.0, 409);
    Ok(())
}

// Public session operations whose effects are outside the session Pack.
// Exercise the SQLite writer, including the loser already past admission.
#[tasks::test]
#[ignore = "staged Pack"]
async fn delivery_other_receipts_share_the_close_fence() -> Result<()> {
    let (_root, s, db) = setup().await?;
    call(
        &s,
        json!({"tag":"create","provider":"fixture","session":"n-b","operation":"one"}),
    )
    .await?;
    for (index,sql) in [
        "INSERT INTO work_stops VALUES('n-a',?1,'w',1,0)",
        "INSERT INTO call_visibility_receipts VALUES('n-a',?1,'{}','{}')",
        "INSERT INTO side_questions(session,operation,state) VALUES('n-a',?1,'refused')",
        "INSERT INTO service_handoff_receipts VALUES('n-a',?1,'n-b',x'00',x'00')",
        "INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms) VALUES('c-one','n-a',?1,'i','task','fixture','n-b','p','d',0)",
        "UPDATE agent_calls SET cancel_operation=?1 WHERE call='c-one'",
    ].iter().enumerate(){
        let write=|op:&str|db.write_with(|tx|Ok(tx.execute(sql,[op])?));
        let closed=format!("closed{index}");
        assert_eq!(seal(&s,close(&closed)).await?["tag"],"closed");
        assert!(write(&closed).unwrap_err().to_string().contains("operation closed"));
        let taken=format!("taken{index}");
        assert_eq!(write(&taken)?,1);
        assert_eq!(seal(&s,close(&taken)).await?["tag"],"accepted");
    }
    Ok(())
}
