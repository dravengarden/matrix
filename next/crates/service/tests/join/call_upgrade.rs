// Use the previous binary for both initialization and call admission.
// Without a previous binary the staged suite exercises same-build restart.
use super::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pending {
    Task,
    Review,
    Continued,
    Held,
}

async fn upgrade(which: Pending) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path();
    let old = std::env::var_os("PREVIOUS_CALL_SERVICE").map(PathBuf::from);
    let binary = old.as_deref().unwrap_or(Path::new(BIN));
    let pack = PathBuf::from(std::env::var("SESSION_FIXTURE")?).canonicalize()?;
    let cfg = initialize_account(path, "codex", true, binary, &pack)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["projects"] = json!([{"name":"demo","machine":"fixture","source_path":"/source"}]);
    v["agent_calls"] = json!({"mode":"reviews"});
    for key in [
        "settings_agents",
        "settings_integration",
        "session_tools",
        "session_tiers",
        "session_options",
        "review_routing",
    ] {
        v[key] = json!(true);
    }
    if which == Pending::Continued {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
    }
    fs::write(&cfg, v.to_string())?;
    let ledger = || Journal::open(&path.join("ledger"), &path.join("witness"));
    ledger()?.write_with(|tx|{
        tx.execute_batch("CREATE TABLE IF NOT EXISTS service_session_tools(session TEXT PRIMARY KEY,policy TEXT NOT NULL) STRICT;")?;
        let rules=json!({"session":"n-a","provider":"codex","base":0,"revision":1,"rules":{"targets":["codex"]}});
        tx.execute("INSERT INTO service_session_tools VALUES('n-a',?)",[rules.to_string()])?;
        Ok(())
    })?;
    let mut r = Rig::launch(path, cfg, binary).await?;
    r.person(create("n-a")).await?;
    r.until("no parent", |r| r.texts("n-a") == ["keep"]).await?;
    let continued = which == Pending::Continued;
    r.defer_checkout = !continued;
    let args = if which == Pending::Task {
        job("work")
    } else {
        json!({"provider":"codex","title":"diff","purpose":"review","text":"check","base":"a".repeat(40),"commit":"b".repeat(40)})
    };
    let a = r.ask("n-a", "one", "calls.start", args).await?;
    ensure!(a["state"] == "ok", "{a}");
    let child = a["value"]["child"].as_str().context("no child")?;
    if continued {
        r.finish("n-a", "EndTurn").await?;
        r.until("no first review", |r| r.texts(child).len() == 1)
            .await?;
        r.finish(child, "EndTurn").await?;
        r.person(json!({"tag":"prompt","session":"n-a","operation":"wake","text":"next"}))
            .await?;
        r.until("no caller wake", |r| r.texts("n-a").len() == 2)
            .await?;
        ensure!(r.slept.iter().any(|s| s == child));
        let b = r
            .ask(
                "n-a",
                "two",
                "calls.continue",
                json!({"call":a["value"]["call"],"text":"continue review"}),
            )
            .await?;
        ensure!(b["state"] == "ok", "{b}");
    }
    let held = which == Pending::Held;
    let holds = if held {
        r.finish(
            "n-a",
            r#"error: Internal error: {"codexErrorInfo":"misalignmentPolicyViolation"}"#,
        )
        .await?;
        wait_holds(&r.host).await?
    } else {
        vec![]
    };
    let before = r.starts.len();
    assert_eq!(r.texts(child).len(), usize::from(continued));
    let parent = r.worker("n-a")?;
    drop(r.ws);
    r.host.stop().await?;
    let expected = saved_options(ledger()?, child, which, old.is_some())?;
    r.host = Process::start(&r.cfg).await?;
    r.defer_checkout = false;
    r.ws = workers::inventory(&r.host, &r.line.0, &r.line.1, parent).await?;
    if held {
        assert_eq!(wait_holds(&r.host).await?, holds);
        r.pump(1200).await?;
        assert_eq!(r.starts.len(), before);
        ensure!(r.texts(child).is_empty());
        for h in holds {
            account_request(
                &r.host,
                json!({"tag":"release","id":h["id"],"reason":h["reason"]}),
            )
            .await?;
        }
    }
    if continued {
        r.finish("n-a", "EndTurn").await?;
        // A pending completion notice may take the only place first.
        r.until("no handoff", |r| {
            r.texts("n-a").len() > 2 || r.texts(child).len() > 1
        })
        .await?;
        if r.texts("n-a").len() > 2 {
            ensure!(r.texts("n-a")[2].starts_with("Call "));
            r.finish("n-a", "EndTurn").await?;
        }
    }
    r.until("no child after upgrade", |r| {
        r.texts(child).len() > usize::from(continued)
    })
    .await?;
    let starts: Vec<_> = r.starts[before..]
        .iter()
        .filter(|s| s["session"]["session_id"] == child)
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["session"]["initial_config_preferences"], expected);
    let texts = r.texts(child);
    assert_eq!(texts.len(), 1 + usize::from(continued));
    ensure!(
        texts.last().unwrap().ends_with(match which {
            Pending::Task => "work",
            Pending::Continued => "continue review",
            _ => "check",
        }),
        "{texts:?}"
    );
    r.host.stop().await
}

fn saved_options(ledger: Journal, child: &str, which: Pending, previous: bool) -> Result<Value> {
    let expected = if previous && which == Pending::Task {
        Value::Null
    } else {
        json!({"model":"gpt-6.3-astra","reasoning_effort":"medium"})
    };
    ledger.read_with(|tx| {
        let policy: String = tx.query_row(
            "SELECT policy FROM service_session_tools WHERE session=?",
            [child],
            |r| r.get(0),
        )?;
        let policy: Value = serde_json::from_str(&policy)?;
        assert_eq!(policy["rules"]["codex_preset"].is_null(), previous);
        let mut saved = Value::Null;
        let mut stmt =
            tx.prepare("SELECT name,initial,desired FROM service_options WHERE session=?")?;
        let mut rows = stmt.query([child])?;
        while let Some(row) = rows.next()? {
            let initial: String = row.get(1)?;
            assert_eq!(initial, row.get::<_, String>(2)?);
            saved[row.get::<_, String>(0)?] = serde_json::from_str(&initial)?;
        }
        assert_eq!(saved, expected);
        Ok(())
    })?;
    Ok(expected)
}

#[tasks::test]
#[ignore = "staged service"]
async fn waiting_task() -> Result<()> {
    upgrade(Pending::Task).await
}
#[tasks::test]
#[ignore = "staged service"]
async fn waiting_review() -> Result<()> {
    upgrade(Pending::Review).await
}
#[tasks::test]
#[ignore = "staged service"]
async fn continued_review() -> Result<()> {
    upgrade(Pending::Continued).await
}
#[tasks::test]
#[ignore = "staged service"]
async fn held_review() -> Result<()> {
    upgrade(Pending::Held).await
}
