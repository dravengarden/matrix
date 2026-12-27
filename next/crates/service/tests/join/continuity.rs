use super::*;

#[tokio::test]
#[ignore = "staged Pack"]
async fn pages_continue_after_thirty_two_prompts() -> Result<()> {
    let (_dir, _db, s) = setup().await?;
    call(&s, create()).await?;
    for i in 1..35 {
        call(&s,json!({"tag":"prompt","session":"n-a","operation":format!("p{i}"),"text":format!("text {i}")})).await?;
    }
    let first = history(&s).await?;
    assert_eq!(first["items"].as_array().unwrap().len(), 32);
    let second = call(
        &s,
        json!({"tag":"history","session":"n-a","after":first["next"]}),
    )
    .await?;
    assert_eq!(second["items"].as_array().unwrap().len(), 3);
    assert_eq!(second["items"][0]["prompt"], "p32");
    assert_eq!(second["items"][2]["prompt"], "p34");
    assert!(second["next"].is_null());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn directory_continues_after_two_hundred_sessions() -> Result<()> {
    let (_dir, _db, s) = setup().await?;
    for i in 0..201 {
        call(&s,json!({"tag":"create","session":format!("n-{i}"),"operation":format!("op{i}"),"provider":"fixture"})).await?;
    }
    let first = call(&s, json!({"tag":"list"})).await?;
    assert_eq!(first["sessions"].as_array().unwrap().len(), 200);
    let second = call(&s, json!({"tag":"list","after":first["next"]})).await?;
    assert_eq!(second["sessions"][0]["session"], "n-200");
    assert!(second["next"].is_null());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn replacement_does_not_interrupt_running_worker() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into());
    let id = running(&db, &s, person()).await?;
    receive(
        &db,
        2,
        &event(
            1,
            json!({"event":"permission_request","request_id":"rq","tool_call":{"title":"Continue?"},"options":[{"optionId":"yes"}]}),
        ),
    )?;
    s.follow("n-a", "w", 4).await?;
    let old = cat.pin("fixture")?.digest().to_owned();
    let tmp = tempfile::tempdir()?;
    fs::write(tmp.path().join("manifest.json"),json!({"id":"fixture","version":"2","actors":[],"requested_rights":[],"settings_schema":"{}","machine_program":"fake","contract_version":"1"}).to_string())?;
    let d = Directory::read(tmp.path())?;
    let hash = d.digest().to_owned();
    cat.install(
        d,
        &hash,
        Some(&old),
        Runtime::pinned().await?,
        Limits::default(),
        &[],
    )
    .await?;
    call(&s,json!({"tag":"approve","session":"n-a","operation":"ap","request":"rq","epoch":1,"sequence":1,"option":"yes"})).await?;
    assert!(matches!(
        fixture_claim(&db, &s, "n-a")?.request().action,
        machine_link::Action::Permission { .. }
    ));
    call(
        &s,
        json!({"tag":"prompt","session":"n-a","operation":"two","text":"other"}),
    )
    .await?;
    call(
        &s,
        json!({"tag":"stop","session":"n-a","operation":"st","prompt":"one"}),
    )
    .await?;
    receive(
        &db,
        3,
        &event(
            2,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"end_turn"}),
        ),
    )?;
    s.follow("n-a", "w", 5).await?;
    assert_eq!(history(&s).await?["items"][0]["state"]["tag"], "ended");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_receipt_is_unknown_and_same_id_recovers() -> Result<()> {
    use tower::ServiceExt;
    struct Lost(Joined);
    impl Backend for Lost {
        async fn execute(&self, c: Caller, r: Request) -> Result<Response, Problem> {
            self.0.execute(c, r).await?;
            Err(service::problem("operation", "outcome unknown", ""))
        }
    }
    let (_dir, db, s) = setup().await?;
    let app = router(Lost(s.clone())).layer(axum::Extension(person()));
    let request = axum::http::Request::post(service::PATH)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(create().to_string()))?;
    let response = app.oneshot(request).await?;
    assert_eq!(response.status(), 500);
    let reply: Value =
        serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 4096).await?)?;
    assert!(reply["rule"].as_str().unwrap().contains("unknown"));
    assert_eq!(call(&s, create()).await?["operation"], "one");
    assert_eq!(db.unclaimed(0, 10)?.len(), 1);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn long_question_can_be_read_and_answered() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    running(&db, &s, person()).await?;
    let title = "🦀".repeat(9000);
    receive(
        &db,
        2,
        &event(
            1,
            json!({"event":"permission_request","request_id":"rq","tool_call":{"title":title},"options":[{"optionId":"yes"}]}),
        ),
    )?;
    s.follow("n-a", "w", 4).await?;
    let h = history(&s).await?;
    let q = &h["items"][0]["state"]["approval"];
    let part = q["question"].as_str().unwrap();
    assert_eq!(part.chars().count(), 8192);
    let page = call(
        &s,
        json!({"tag":"reply","session":"n-a","reference":q["reference"],"offset":8192}),
    )
    .await?;
    assert_eq!(page["next"], 0);
    assert_eq!(format!("{part}{}", page["text"].as_str().unwrap()), title);
    assert!(
        !db.read("session:n-a", None)?
            .unwrap()
            .proposal
            .state
            .contains('🦀')
    );
    call(&s,json!({"tag":"approve","session":"n-a","operation":"ap","request":"rq","epoch":1,"sequence":1,"option":"yes"})).await?;
    assert!(history(&s).await?["items"][0]["state"]["approval"].is_null());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn finished_prompts_leave_working_state_and_later_turns_can_stop() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    let mut attempt = running(&db, &s, person()).await?;
    for i in 1..=33 {
        receive(
            &db,
            2 * i,
            &event(
                2 * i - 1,
                json!({"event":"turn_ended","turn_id":attempt,"stop_reason":"end_turn"}),
            ),
        )?;
        s.follow("n-a", "w", 3 * i + 1).await?;
        let state: Value =
            serde_json::from_str(&db.read("session:n-a", None)?.unwrap().proposal.state)?;
        assert_eq!(state["prompts"], json!([]));
        call(&s,json!({"tag":"prompt","session":"n-a","operation":format!("p{i}"),"text":format!("prompt {i}")})).await?;
        let claim = fixture_claim(&db, &s, "n-a")?;
        let a = &claim.request().attempt;
        attempt = a.attempt_id.clone();
        s.record_result(
            a,
            &Outcome::Written(a::Written {
                tag: a::WrittenTag::Written,
            }),
        )?;
        s.step("n-a", 3 * i + 2).await?;
        receive(&db, 2 * i + 1, &started(2 * i, &attempt))?;
        s.follow("n-a", "w", 3 * i + 3).await?;
    }
    let last = call(
        &s,
        json!({"tag":"lookup","session":"n-a","operation":"p33"}),
    )
    .await?;
    assert_eq!(last["record"]["items"][0]["text"], "prompt 33");
    call(
        &s,
        json!({"tag":"stop","session":"n-a","operation":"stop","prompt":"p33"}),
    )
    .await?;
    assert!(matches!(
        fixture_claim(&db, &s, "n-a")?.request().action,
        machine_link::Action::Cancel
    ));
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn blocked_turn_still_accepts_stop_without_reopening_the_input() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    running(&db, &s, person()).await?;
    let actor = "session:n-a";
    let t = db.read(actor, None)?.unwrap();
    let input = a::Input::WorkerEvent(a::WorkerEvent {
        tag: a::WorkerEventTag::WorkerEvent,
        payload: "{}".into(),
    });
    db.accept(actor, "bad", &input)?;
    db.set_aside(
        actor,
        "bad",
        t.expected_rev + 1,
        ledger::Cause::Failed,
        "review required",
        None,
    )?;
    assert_eq!(history(&s).await?["items"][0]["state"]["tag"], "held");
    let stop = json!({"tag":"stop","session":"n-a","operation":"stop","prompt":"one"});
    for rejected in [
        json!({"tag":"stop","session":"n-a","operation":"stop","prompt":"different"}),
        json!({"tag":"prompt","session":"n-a","operation":"other","text":"later"}),
    ] {
        assert!(
            s.execute(person(), serde_json::from_value(rejected)?)
                .await
                .is_err()
        );
    }
    assert!(s.pending_sessions()?.is_empty());
    call(&s, stop.clone()).await?;
    assert_eq!(s.pending_sessions()?, ["n-a"]);
    call(&s, stop).await?;
    assert!(matches!(
        fixture_claim(&db, &s, "n-a")?.request().action,
        machine_link::Action::Cancel
    ));
    assert!(s.reserve("n-a")?.is_none());
    assert!(matches!(
        db.item(actor, "bad")?.unwrap().status,
        ledger::Status::Held(_)
    ));
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn gui_summary_live() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    let s = s.with_clock(|| 500);
    call(&s, create()).await?;
    let row = &call(&s, json!({"tag":"list"})).await?["sessions"][0];
    assert_eq!(row["title"], "first");
    assert_eq!(row["created_ms"], 500);
    assert_eq!(row["activity"], "starting");
    assert_eq!(row["queued"], 1);
    let stream = transcript::Stream::new("n-a", "w")?;
    for (i, body) in [
        json!({"event":"context_usage","used":37,"size":99}),
        json!({"event":"config_options","options":[{"id":"model"}]}),
    ]
    .into_iter()
    .enumerate()
    {
        db.write_with(|tx| {
            stream.receive(tx, event(i as u64, body))?;
            Ok(())
        })?;
    }
    s.follow("n-a", "w", 700).await?;
    let row = &call(&s, json!({"tag":"list"})).await?["sessions"][0];
    assert_eq!(row["last"], 2);
    assert_eq!(row["changed_ms"], 700);
    assert_eq!(row["context"], json!({"used":37,"size":99}));
    assert_eq!(row["options"], json!([{"id":"model"}]));
    Ok(())
}
