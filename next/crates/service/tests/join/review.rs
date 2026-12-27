use super::*;
use service::http::Backend;
fn person() -> Caller {
    Caller::Person {
        subject: "reader".into(),
    }
}
fn agent() -> Caller {
    Caller::AgentSession {
        session: "other".into(),
    }
}
fn create() -> Value {
    json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture","first":"first"})
}
async fn setup() -> Result<(tempfile::TempDir, Journal, Joined)> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    let service = Joined::new(db.clone(), catalog().await?, "fixture".into());
    Ok((dir, db, service))
}
fn receive(db: &Journal, pos: u64, raw: &str) -> Result<()> {
    Joined::receive(
        db,
        &machine_link::Source {
            session: "n-a",
            epoch: "w",
            position: pos,
            raw,
            event: None,
        },
    )
}
async fn running(db: &Journal, s: &Joined, by: Caller) -> Result<String> {
    s.execute(by, serde_json::from_value(create())?)
        .await
        .unwrap();
    let mut id = String::new();
    for n in 1..=2 {
        let claim = s.reserve("n-a")?.unwrap();
        let a = &claim.request().attempt;
        id = a.attempt_id.clone();
        s.record_result(
            a,
            &Outcome::Written(a::Written {
                tag: a::WrittenTag::Written,
            }),
        )?;
        s.step("n-a", n).await?;
    }
    receive(db, 1, &started(0, &id))?;
    s.follow("n-a", "w", 3).await?;
    Ok(id)
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn person_resumes_after_stop() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    let id = running(&db, &s, agent()).await?;
    let prompt = json!({"tag":"prompt","session":"n-a","operation":"two","text":"later"});
    s.execute(agent(), serde_json::from_value(prompt)?)
        .await
        .unwrap();
    call(
        &s,
        json!({"tag":"stop","session":"n-a","operation":"stop","prompt":"one"}),
    )
    .await?;
    let c = s.reserve("n-a")?.unwrap();
    s.record_result(
        &c.request().attempt,
        &Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    )?;
    s.step("n-a", 4).await?;
    receive(
        &db,
        2,
        &event(
            1,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"cancelled"}),
        ),
    )?;
    s.follow("n-a", "w", 5).await?;
    assert!(s.reserve("n-a")?.is_none());
    let resume = json!({"tag":"resume","session":"n-a","operation":"resume"});
    assert!(
        s.execute(agent(), serde_json::from_value(resume.clone())?)
            .await
            .is_err()
    );
    call(&s, resume).await?;
    assert!(s.reserve("n-a")?.is_some(), "second prompt never resumed");
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn sent_states_and_approval() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    let id = running(&db, &s, agent()).await?;
    assert_eq!(history(&s).await?["items"][0]["state"]["tag"], "running");
    receive(
        &db,
        2,
        &event(
            1,
            json!({"event":"permission_request","request_id":"req","tool_call":{"title":"Allow?"},"options":[{"option_id":"yes"}]}),
        ),
    )?;
    s.follow("n-a", "w", 4).await?;
    let approve = json!({"tag":"approve","operation":"ok","session":"n-a","request":"req","option":"yes","epoch":1,"sequence":1});
    assert!(
        s.execute(agent(), serde_json::from_value(approve.clone())?)
            .await
            .is_err()
    );
    call(&s, approve).await?;
    receive(
        &db,
        3,
        &event(
            2,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"cancelled"}),
        ),
    )?;
    s.follow("n-a", "w", 5).await?;
    let page = history(&s).await?;
    assert_eq!(page["items"][0]["state"]["tag"], "ended");
    assert!(
        page["items"][0]["state"]["reason"]
            .as_str()
            .unwrap()
            .contains("sent")
    );
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn long_answer() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    let id = running(&db, &s, person()).await?;
    call(
        &s,
        json!({"tag":"prompt","operation":"two","session":"n-a","text":"other"}),
    )
    .await?;
    for (n, text) in ["🌿".repeat(8192), "!".into()].into_iter().enumerate() {
        receive(
            &db,
            n as u64 + 2,
            &event(
                n as u64 + 1,
                json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}),
            ),
        )?;
    }
    receive(
        &db,
        4,
        &event(
            3,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"end_turn"}),
        ),
    )?;
    s.follow("n-a", "w", 5).await?;
    let page = history(&s).await?;
    let item = &page["items"][0]["state"];
    assert_eq!(item["tag"], "delivered");
    assert_eq!(item["reply"], "🌿".repeat(8192));
    assert!(
        item["reference"]
            .as_str()
            .is_some_and(|r| r.contains("n-a"))
    );
    assert_eq!(page["items"][1]["text"], "other");
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn start_identity() -> Result<()> {
    let (_dir, _db, s) = setup().await?;
    let created = call(&s, create()).await?;
    assert_eq!(created["start"]["tag"], "starting");
    let claim = s.reserve("n-a")?.unwrap();
    let a = &claim.request().attempt;
    assert_ne!(a.attempt_id, "one");
    assert_eq!(history(&s).await?["summary"]["start"]["tag"], "starting");
    s.record_result(
        a,
        &Outcome::Unknown(a::Unknown {
            tag: a::UnknownTag::Unknown,
        }),
    )?;
    let answer = call(&s, create()).await?;
    assert_eq!(answer["start"]["tag"], "unknown");
    assert_eq!(answer["start"]["attempt_id"], a.attempt_id);
    let mut wrong = answer;
    wrong["start"]["link"] = json!("/sessions/n-other");
    assert!(
        !serde_json::from_value::<Response>(wrong)?
            .matches_request(&serde_json::from_value(create())?)
    );
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn refused_without_item() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    call(&s, create()).await?;
    let bad = json!({"tag":"stop","session":"n-a","operation":"no","prompt":"one"});
    let refusal = s
        .execute(person(), serde_json::from_value(bad)?)
        .await
        .unwrap_err();
    assert!(
        refusal.rule.contains("not accepted") && refusal.rule.contains("not running"),
        "{refusal:?}"
    );
    assert!(db.item("session:n-a", "command:no")?.is_none());
    assert_eq!(history(&s).await?["items"].as_array().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn unknown_start_is_session_bound() -> Result<()> {
    let (_dir, _db, s) = setup().await?;
    call(&s, create()).await?;
    let claim = s.reserve("n-a")?.unwrap();
    let a = &claim.request().attempt;
    s.record_result(
        a,
        &Outcome::Unknown(a::Unknown {
            tag: a::UnknownTag::Unknown,
        }),
    )?;
    let mut value = call(&s, create()).await?;
    assert_eq!(value["start"]["attempt_id"], a.attempt_id);
    value["start"]["link"] = json!("/sessions/n-other");
    assert!(
        !serde_json::from_value::<Response>(value)?
            .matches_request(&serde_json::from_value(create())?)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn disconnect_is_local() -> Result<()> {
    use tokio::sync::Notify;
    use tower::ServiceExt;
    struct Slow {
        s: Joined,
        entered: Arc<Notify>,
        resume: Arc<Notify>,
        done: Arc<Notify>,
    }
    impl Backend for Slow {
        async fn execute(&self, c: Caller, r: Request) -> Result<Response, Problem> {
            if let Request::Create(x) = &r {
                if x.session == "n-fail" {
                    panic!("deliberate fixture failure");
                }
                if x.session == "n-a" {
                    self.entered.notify_one();
                    self.resume.notified().await;
                    let outcome = self.s.execute(c, r).await;
                    self.done.notify_one();
                    return outcome;
                }
            }
            self.s.execute(c, r).await
        }
    }
    let (_dir, _db, s) = setup().await?;
    let entered = Arc::new(Notify::new());
    let resume = Arc::new(Notify::new());
    let done = Arc::new(Notify::new());
    let app = router(Slow {
        s: s.clone(),
        entered: entered.clone(),
        resume: resume.clone(),
        done: done.clone(),
    })
    .layer(axum::Extension(person()));
    let post = |session: &str| {
        let mut body = create();
        body["session"] = json!(session);
        app.clone().oneshot(
            axum::http::Request::post(service::PATH)
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap(),
        )
    };
    let slow = tokio::spawn(post("n-a"));
    entered.notified().await;
    slow.abort();
    assert!(slow.await.unwrap_err().is_cancelled());
    let failed = tokio::spawn(post("n-fail")).await;
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(3), post("n-b"))
            .await??
            .status()
            .is_success()
    );
    resume.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(2), done.notified()).await?;
    assert_eq!(history(&s).await?["items"][0]["text"], "first");
    assert!(failed?.unwrap().status().is_server_error());
    Ok(())
}
