// What the parent shows of the sessions that it started, and the answer that
// the person gives there.
use super::*;

const COOKIE: &str = "Origin: https://matrix.example.test\r\nCookie: __Host-session=synthetic\r\n";

fn asks(id: &str) -> Value {
    json!({"event":"permission_request","request_id":id,
        "tool_call":{"toolCallId":id,"title":"Run it","kind":"execute","rawInput":{"command":"ls"}},
        "options":[{"optionId":"yes","name":"Yes","kind":"allow_once"},{"optionId":"no","name":"No","kind":"reject_once"}]})
}

impl Rig {
    async fn delegated(&self, session: &str, children: &[&str]) -> Result<Value> {
        let (status, body) = self
            .host
            .request(
                "/v1/delegated",
                Some(&json!({"session":session,"children":children}).to_string()),
                &COOKIE.replace("matrix.example.test", NAME),
            )
            .await?;
        ensure!(status == 200, "{status} {body}");
        Ok(serde_json::from_str(&body)?)
    }
    async fn task(&mut self) -> Result<String> {
        let input = json!({"name":"sessions.delegate","input":{"title":"Build","task_id":"t-1","brief":"Do it.","base":{"branch":"main"}}});
        let sent = self.apply("go", input).await?;
        let id = sent["value"]["result"]["session_id"].as_str();
        let child = id.with_context(|| sent.to_string())?.to_owned();
        self.until("no task", |r| !r.texts(&child).is_empty())
            .await?;
        Ok(child)
    }
    async fn asked(&mut self, session: &str, asker: &str) -> Result<Value> {
        for _ in 0..200 {
            self.pump(25).await?;
            let seen = self.delegated(session, &[asker]).await?;
            if !seen["inputs"].as_array().context("inputs")?.is_empty() {
                return Ok(seen);
            }
        }
        anyhow::bail!("no request seen")
    }
}

fn with_tasks(v: &mut Value) {
    for flag in [
        "agent_create",
        "session_options",
        "rename",
        "create_context",
        "folders",
        "uploads",
    ] {
        v[flag] = json!(true);
    }
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_parent_sees_its_task_and_one_answer_counts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), with_tasks).await?;
    r.finish(TARGET, "EndTurn").await?;
    let child = r.task().await?;
    let seen = r.delegated("n-a", &[]).await?;
    let row = &seen["watches"][0];
    assert_eq!(seen["watches"].as_array().unwrap().len(), 1, "{seen}");
    assert_eq!(row["child"], json!(child));
    assert_eq!(row["task"], "t-1");
    assert_eq!(
        (&row["created"], &row["offline"]),
        (&json!(true), &json!(false))
    );
    r.ev(&child, asks("7")).await?;
    // A turn takes one answer after the other, so the second request waits.
    r.ev(&child, asks("8")).await?;
    let seen = r.asked("n-a", &child).await?;
    assert_eq!(seen["watches"][0]["running"], true);
    // Named as a child as well, it is still one request.
    assert_eq!(seen["inputs"].as_array().unwrap().len(), 1, "{seen}");
    let frame: Value = serde_json::from_str(seen["inputs"][0]["frame"].as_str().context("frame")?)?;
    assert_eq!(frame["frame"]["event"]["request_id"], "7");
    // The other way round nothing is seen, and nobody else may ask.
    assert_eq!(
        r.delegated(&child, &[]).await?,
        json!({"watches":[],"inputs":[]})
    );
    let body = json!({"session":"n-a","children":[]}).to_string();
    let (status, _) = r.host.request("/v1/delegated", Some(&body), "").await?;
    assert_eq!(status, 401);
    let unknown = json!({"session":"n-none","children":[child]}).to_string();
    let cookie = COOKIE.replace("matrix.example.test", NAME);
    let (status, _) = r
        .host
        .request("/v1/delegated", Some(&unknown), &cookie)
        .await?;
    assert_eq!(status, 403);

    // Two tabs answer. One of them counts, and the worker hears it once.
    let record = r.hist(&child).await?;
    let question = record["items"][0]["state"]["approval"].clone();
    let answer = |op: &str, option: &str| {
        json!({"tag":"approve","session":child,"operation":op,"epoch":question["epoch"],
            "sequence":question["sequence"],"request":question["request"],"option":option})
    };
    r.person(answer("one", "yes")).await?;
    let second = r.person(answer("two", "no")).await.unwrap_err().to_string();
    assert!(second.contains("stale approval"), "{second}");
    r.until("the answer did not arrive", |r| !r.other.is_empty())
        .await?;
    r.ev(
        &child,
        json!({"event":"permission_resolved","request_id":"7","option_id":"yes"}),
    )
    .await?;
    r.pump(500).await?;
    assert_eq!(r.other.len(), 1, "{:?}", r.other);
    assert!(r.other[0].contains(r#""option_id":"yes""#), "{:?}", r.other);
    let next = r.delegated("n-a", &[&child]).await?;
    assert_eq!(next["inputs"][0]["request"], "8", "{next}");
    r.ev(
        &child,
        json!({"event":"permission_resolved","request_id":"8","option_id":null}),
    )
    .await?;
    r.pump(500).await?;
    assert_eq!(r.delegated("n-a", &[&child]).await?["inputs"], json!([]));
    r.finish(&child, "EndTurn").await?;
    r.until("the task did not end", |r| r.seq[&child] > 0)
        .await?;
    r.host.stop().await
}

/// The ID of a question says nothing about its content: each worker of a
/// session counts from the start. The answer to "ls" never approves another
/// command.
#[tasks::test]
#[ignore = "staged service"]
async fn an_answer_to_a_past_question_never_approves_the_next_one() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        with_tasks(v);
        v["idle_hibernate_ms"] = json!(500);
    })
    .await?;
    r.finish(TARGET, "EndTurn").await?;
    let child = r.task().await?;
    // A session answers its own question in the same way.
    for (parent, session) in [(child.as_str(), "n-a"), ("n-a", child.as_str())] {
        r.ev(session, asks("0")).await?;
        let first = r.asked(parent, session).await?["inputs"][0]["position"].clone();
        r.ev(
            session,
            json!({"event":"permission_resolved","request_id":"0","option_id":null}),
        )
        .await?;
        r.finish(session, "EndTurn").await?;
        // The next worker of the same session asks with the same ID.
        r.until("it does not sleep", |r| {
            r.slept.iter().any(|s| s == session)
        })
        .await?;
        r.pump(500).await?;
        let turns = r.texts(session).len();
        r.person(json!({"tag":"prompt","session":session,"operation":"on","text":"go on"}))
            .await?;
        r.until("no second worker", |r| r.texts(session).len() > turns)
            .await?;
        let mut other = asks("0");
        other["tool_call"]["rawInput"]["command"] = json!("rm -rf build");
        r.ev(session, other).await?;
        let second = loop {
            let seen = r.asked(parent, session).await?["inputs"][0]["position"].clone();
            if seen != first {
                break seen;
            }
        };
        // The page finds the open question by its ID, so this is what it sends.
        let question = r.hist(session).await?["items"]
            .as_array()
            .context("items")?
            .iter()
            .find_map(|i| i["state"].get("approval").filter(|a| !a.is_null()).cloned())
            .context("no open question")?;
        let answer = |op: &str, position: &Value| {
            json!({"tag":"approve","session":session,"operation":op,"epoch":question["epoch"],
                "sequence":question["sequence"],"request":question["request"],"option":"yes","position":position})
        };
        let heard = r.other.len();
        let old = r.person(answer("old", &first)).await;
        let old = old.expect_err("the old answer approved a new command");
        assert!(old.to_string().contains("stale approval"), "{old}");
        r.pump(300).await?;
        assert_eq!(r.other.len(), heard, "{:?}", r.other);
        r.person(answer("new", &second)).await?;
        // The same order again is the same answer.
        r.person(answer("new", &second)).await?;
        r.until("the answer did not arrive", |r| r.other.len() > heard)
            .await?;
    }
    // The release before reads the same store and answers as it did.
    if let Some(before) = std::env::var_os("BACK") {
        r.host.child.kill().await?;
        r.host = Process::start_with(&r.cfg, Path::new(&before)).await?;
        r.join(&["n-a", TARGET, &child]).await?;
        r.ev(&child, asks("1")).await?;
        let mut question = json!({});
        for _ in 0..200 {
            r.pump(25).await?;
            let record = r.hist(&child).await?;
            let items = record["items"].as_array().context("items")?;
            let mut all = items.iter().map(|i| &i["state"]["approval"]);
            if let Some(asked) = all.find(|a| a.is_object()) {
                question = asked.clone();
                break;
            }
        }
        ensure!(question.is_object() && question["epoch"] == 2, "{question}");
        let heard = r.other.len();
        r.person(
            json!({"tag":"approve","session":child,"operation":"back","epoch":question["epoch"],
            "sequence":question["sequence"],"request":question["request"],"option":"no"}),
        )
        .await?;
        r.until("the answer did not arrive", |r| r.other.len() > heard)
            .await?;
    }
    r.host.stop().await
}

/// A held result goes out two minutes after another child began to ask.
#[tasks::test]
#[ignore = "staged service"]
async fn a_long_question_of_one_child_releases_the_result_of_another() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), with_tasks).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.apply("peer", submit(TARGET, "work", json!({"notify":true})))
        .await?;
    r.until("no work", |r| r.texts(TARGET).len() == 2).await?;
    r.finish("n-a", "EndTurn").await?;
    r.idle("n-a").await?;
    let child = r.task().await?;
    r.ev(&child, asks("7")).await?;
    r.asked("n-a", &child).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(2500).await?;
    ensure!(
        r.told().is_empty(),
        "the result was not held: {:?}",
        r.told()
    );
    r.host.child.kill().await?;
    r.ledger(
        "UPDATE service_frames SET changed=changed-119000;
        UPDATE agent_watches SET created_ms=created_ms-119000 WHERE state='open'",
    )?;
    r.host = Process::start_with(&r.cfg, Path::new(BIN)).await?;
    r.join(&["n-a", TARGET, &child]).await?;
    r.until("the result stayed held", |r| !r.told().is_empty())
        .await?;
    ensure!(
        r.told()[0].contains(" finished the turn for your message "),
        "{:?}",
        r.told()
    );
    r.pump(2500).await?;
    ensure!(r.told().len() == 1, "{:?}", r.told());
    r.host.stop().await
}
