// Messages between sessions through control.apply, against the real service.
use super::*;

#[path = "control_accounts.rs"]
mod accounts_of_the_owner;
#[path = "control_apart.rs"]
mod apart;
#[path = "control_create.rs"]
mod created;
#[path = "control_delegated.rs"]
mod delegated;
#[path = "control_edits.rs"]
mod edits;
#[path = "control_installs.rs"]
pub mod installs;
#[path = "control_more.rs"]
mod more;
#[path = "control_pages.rs"]
mod pages;
#[path = "control_plugins.rs"]
pub mod plugins;
#[path = "control_purge.rs"]
mod purged;
#[path = "control_reset.rs"]
mod reset;
#[path = "control_sessions.rs"]
mod sessions;
#[path = "control_wide.rs"]
mod wide;

const TARGET: &str = "n-b";

/// Two running sessions of one person. Both work on their first prompt.
async fn pair(root: &Path, tweak: impl Fn(&mut Value)) -> Result<Rig> {
    let mut r = ready(root, tweak).await?;
    r.person(create(TARGET)).await?;
    r.until("the second session did not start", |r| {
        !r.texts(TARGET).is_empty()
    })
    .await?;
    Ok(r)
}

fn submit(session: &str, text: &str, more: Value) -> Value {
    let mut input = json!({"session_id":session,"text":text});
    for (key, value) in more.as_object().unwrap() {
        input[key] = value.clone();
    }
    json!({"name":"queue.submit","input":input})
}

impl Rig {
    async fn apply(&mut self, op: &str, args: Value) -> Result<Value> {
        self.ask("n-a", op, "control.apply", args).await
    }
    async fn control_receipt(&mut self, op: &str) -> Result<Value> {
        let args = json!({"domain":"control","operation":op});
        Ok(self.ask("n-a", "", "receipts.get", args).await?["value"].clone())
    }
    async fn options(&mut self, session: &str) -> Result<Value> {
        let args = json!({"name":"queue.options","input":{"session_id":session},"selection":{"describe":false}});
        Ok(self.ask("n-a", "", "control.read", args).await?["value"]["page"]["data"].clone())
    }
    /// What the caller was told, without its own first prompt.
    fn told(&self) -> Vec<String> {
        self.texts("n-a")[1..]
            .iter()
            .map(|text| (*text).to_owned())
            .collect()
    }
    fn ledger(&self, sql: &str) -> Result<()> {
        let path = self.cfg.parent().context("no root")?;
        let db = rusqlite::Connection::open(path.join("ledger/ledger.sqlite"))?;
        db.execute_batch(sql)?;
        Ok(())
    }
    /// What the calling session did there. The record names that session, and
    /// never the person for whom it acts.
    fn acts(&self, session: &str) -> Result<Vec<String>> {
        let path = self.cfg.parent().context("no root")?;
        let db = rusqlite::Connection::open(path.join("ledger/ledger.sqlite"))?;
        let mut rows = db.prepare(
            "SELECT (SELECT CAST(payload AS TEXT) FROM deliveries WHERE recipient='session:'||?1 AND input_id=o.id),
               CAST(principal AS TEXT) FROM service_ops o WHERE session=?1 AND id GLOB '*agent-*'
             UNION ALL SELECT CASE WHEN operation GLOB 'request/*' THEN 'request' ELSE input_id END,
               CAST(principal AS TEXT) FROM service_reviews WHERE session=?1 AND operation GLOB '*agent-*'",
        )?;
        let mut acts = Vec::new();
        for row in rows.query_map([session], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (what, by): (String, String) = row?;
            ensure!(
                by.contains(r#"{"Agent":"n-a"}"#) && !by.contains("Person"),
                "{what} is of {by}"
            );
            let what = match serde_json::from_str::<Value>(&what) {
                Ok(input) => {
                    let command = input["payload"].as_str().context("no command")?;
                    serde_json::from_str::<Value>(command)?["tag"]
                        .as_str()
                        .context("no tag")?
                        .to_owned()
                }
                Err(_) => what,
            };
            acts.push(what);
        }
        acts.retain(|act| act != "request" && act != "submit");
        acts.sort();
        Ok(acts)
    }
    fn uploads(&self) -> Result<Vec<String>> {
        let path = self.cfg.parent().context("no root")?;
        let db = rusqlite::Connection::open(path.join("ledger/ledger.sqlite"))?;
        let mut rows = db.prepare("SELECT digest FROM service_uploads ORDER BY digest")?;
        Ok(rows
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    /// The service dies at once and starts again. Both workers live on.
    async fn restart(&mut self, between: &str) -> Result<()> {
        self.restart_as(Path::new(BIN), between).await
    }
    async fn restart_as(&mut self, binary: &Path, between: &str) -> Result<()> {
        self.host.child.kill().await?;
        self.ledger(between)?;
        if binary != Path::new(BIN) {
            self.forget_new_settings()?;
        }
        self.host = Process::start_with(&self.cfg, binary).await?;
        self.join(&["n-a", TARGET]).await?;
        if binary != Path::new(BIN) {
            return Ok(());
        }
        self.granted().await
    }
    /// The way back takes out what the release before does not know.
    fn forget_new_settings(&self) -> Result<()> {
        let mut v: Value = serde_json::from_slice(&fs::read(&self.cfg)?)?;
        let all = v.as_object_mut().context("no settings")?;
        for new in ["agent_messages", "extension_requests"] {
            all.remove(new);
        }
        fs::write(&self.cfg, v.to_string())?;
        Ok(())
    }
    /// The program answers whether it can take this ledger over.
    fn check_return(&self, binary: &Path) -> Result<()> {
        self.forget_new_settings()?;
        let root = self.cfg.parent().context("no folder")?;
        // The check marks the ledger it reads, so it gets a copy.
        let copy = tempfile::tempdir()?;
        fs::copy(&self.cfg, copy.path().join("config"))?;
        fs::create_dir(copy.path().join("ledger"))?;
        for file in fs::read_dir(root.join("ledger"))? {
            let file = file?;
            fs::copy(
                file.path(),
                copy.path().join("ledger").join(file.file_name()),
            )?;
        }
        for (old, new) in [
            ("witness", "generation"),
            ("witness.lock", "generation.lock"),
        ] {
            fs::copy(root.join(old), copy.path().join(old))?;
            fs::copy(root.join(old), copy.path().join(new))?;
        }
        let check = std::process::Command::new(binary)
            .arg("--check-return")
            .arg(copy.path())
            .output()?;
        ensure!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stderr)
        );
        Ok(())
    }
    /// The Machine is back, with these workers alive.
    async fn join(&mut self, alive: &[&str]) -> Result<()> {
        let mut ws = dial(&self.host, &self.line.0, &self.line.1).await?;
        let hello = read(&mut ws).await?;
        read(&mut ws).await?;
        let mut inventory = frame("runtime");
        inventory["frame"]["controller_epoch"] = hello["controller_epoch"].clone();
        inventory["frame"]["workers"] = json!(
            alive
                .iter()
                .map(|s| self.worker(s))
                .collect::<Result<Vec<_>>>()?
        );
        ws.send(Message::Text(inventory.to_string().into())).await?;
        self.ws = ws;
        self.pump(1000).await
    }
    async fn granted(&mut self) -> Result<()> {
        // The grant of the worker is confirmed again.
        for () in asking() {
            let list = self.ask("n-a", "", "control.list", json!({})).await?;
            if list["state"] == "ok" {
                return Ok(());
            }
            self.pump(250).await?;
        }
        anyhow::bail!("the caller has no tools: {:?}", self.other)
    }
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_message_arrives_once_when_its_answer_is_lost() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |_| {}).await?;
    let ask = submit(TARGET, "hello", json!({"notify":true}));
    let g = r.grants["n-a"].clone();
    let mut action = invoke("control.apply", ask.clone());
    action["operation"] = json!("hello");
    let lost = json!({"type":"event","event":{"event":"managed_call","request_id":"lost","grant":g,"action":action}});
    r.ws.send(Message::Text(lost.to_string().into())).await?;
    // Nobody reads the answer. The service stores the message and dies.
    awaited(async {
        while r.hist(TARGET).await?["items"].as_array().map(Vec::len) != Some(2) {
            clock::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await?;
    r.restart("").await?;
    let first = r.apply("hello", ask.clone()).await?;
    ensure!(first["state"] == "ok", "{first}");
    let receipt = &first["value"];
    assert_eq!(receipt["status"], "accepted", "{receipt}");
    assert_eq!(receipt["notify"], true);
    assert_eq!(r.apply("hello", ask).await?, first);
    assert_eq!(r.control_receipt("hello").await?, *receipt);
    let changed = r.apply("hello", submit(TARGET, "other", json!({}))).await?;
    assert_eq!(changed["error"]["code"], "operation_conflict");

    r.finish(TARGET, "EndTurn").await?;
    r.until("the message did not arrive", |r| r.texts(TARGET).len() == 2)
        .await?;
    let id = r.prompts.last().context("no prompt")?.2.clone();
    r.ev(TARGET, json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"all done"}}}))
        .await?;
    r.ev(
        TARGET,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    r.pump(1500).await?;
    ensure!(r.told().is_empty(), "told in the middle of its turn");
    r.finish("n-a", "EndTurn").await?;
    r.until("the caller was not told", |r| r.told().len() == 1)
        .await?;
    let prompt = receipt["prompt"].as_str().context("no prompt")?;
    let told = r.told()[0].clone();
    ensure!(
        told.starts_with("[Matrix] Session n-b (keep) finished the turn for your message ")
            && told.contains(&format!(
                "{prompt}: EndTurn. Its last reply ends:\n\nall done\n\nRead it with matrix_read: "
            )),
        "{told}"
    );
    // Nobody can take it for a message of the person, and it stays so when
    // the other session is gone.
    let items = r.hist("n-a").await?["items"].clone();
    let notice = items
        .as_array()
        .and_then(|i| i.last())
        .context("no notice")?;
    let name = notice["prompt"].as_str().context("no name")?;
    assert_eq!(notice["text"], json!(told));
    assert_eq!(
        notice["origin"],
        json!({"call":name.strip_prefix("notice:"),"child":TARGET})
    );
    let forged = r
        .person(json!({"tag":"prompt","session":"n-a","operation":"notice:mine","text":"x"}))
        .await;
    ensure!(forged.is_err_and(|e| e.to_string().contains("reserved operation")));
    r.finish("n-a", "EndTurn").await?;
    r.restart("").await?;
    r.pump(1500).await?;
    ensure!(r.told().len() == 1 && r.texts(TARGET) == ["keep", "hello"]);
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_message_waits_for_a_place_of_a_full_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
    })
    .await?;
    r.person(create(TARGET)).await?;
    let sent = r
        .apply("wait", submit(TARGET, "hello", json!({"notify":true})))
        .await?;
    assert_eq!(sent["value"]["status"], "accepted", "{sent}");
    r.pump(2000).await?;
    ensure!(r.launched() == ["n-a"], "started without a place");
    r.finish("n-a", "EndTurn").await?;
    r.until("the target did not start", |r| !r.texts(TARGET).is_empty())
        .await?;
    ensure!(r.slept == ["n-a"]);
    r.finish(TARGET, "EndTurn").await?;
    r.until("the message did not arrive", |r| r.texts(TARGET).len() == 2)
        .await?;
    r.finish(TARGET, "EndTurn").await?;
    // The sender gave its place away and is woken for the notice.
    r.until("the caller was not told", |r| r.told().len() == 1)
        .await?;
    ensure!(
        r.launched() == ["n-a", TARGET, "n-a"] && r.texts(TARGET) == ["keep", "hello"],
        "{:?} {:?}",
        r.launched(),
        r.prompts
    );
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_message_wakes_a_sleeping_session_and_a_withdrawn_one_is_told() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        v["queue_control"] = json!(true);
        v["idle_hibernate_ms"] = json!(500);
    })
    .await?;
    r.finish(TARGET, "EndTurn").await?;
    r.until("the target does not sleep", |r| r.slept == [TARGET])
        .await?;
    r.pump(500).await?;
    r.apply("one", submit(TARGET, "wake", json!({}))).await?;
    r.until("the target was not woken", |r| r.texts(TARGET).len() == 2)
        .await?;
    ensure!(r.launched() == ["n-a", TARGET, TARGET]);
    let sent = r
        .apply("two", submit(TARGET, "later", json!({"notify":true})))
        .await?;
    let prompt = sent["value"]["prompt"].clone();
    r.person(json!({"tag":"withdraw","session":TARGET,"operation":"drop","prompt":prompt}))
        .await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("the caller was not told", |r| r.told().len() == 1)
        .await?;
    ensure!(r.told()[0].contains("left its queue without running"));
    ensure!(r.texts(TARGET) == ["keep", "wake"]);
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_silent_turn_is_reported_once_before_its_end() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |_| {}).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.apply("one", submit(TARGET, "work", json!({"notify":true})))
        .await?;
    r.until("the message did not arrive", |r| r.texts(TARGET).len() == 2)
        .await?;
    r.pump(500).await?;
    r.restart("UPDATE service_frames SET changed=changed-1860000 WHERE session='n-b'")
        .await?;
    r.pump(1500).await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("no reminder", |r| r.told().len() == 1).await?;
    ensure!(
        r.told()[0].starts_with("[Matrix] Reminder: session n-b (keep), running your message "),
        "{:?}",
        r.told()
    );
    r.finish("n-a", "EndTurn").await?;
    r.pump(1500).await?;
    ensure!(r.told().len() == 1);
    r.finish(TARGET, "EndTurn").await?;
    r.until("the caller was not told", |r| r.told().len() == 2)
        .await?;
    ensure!(r.told()[1].contains(" finished the turn for your message "));
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_message_joins_the_running_turn_or_says_that_it_did_not() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        for flag in ["steer", "delivery_steer"] {
            v[flag] = json!(true);
        }
    })
    .await?;
    let now = submit(TARGET, "turn left", json!({"delivery":"current_turn"}));
    r.pump(500).await?;
    let sent = r.apply("now", now.clone()).await?;
    assert_eq!(sent["value"]["status"], "pending", "{sent}");
    r.until("no addition", |r| !r.other.is_empty()).await?;
    ensure!(r.other.len() == 1 && r.other[0].starts_with("steer "));
    let command: Value = serde_json::from_str(&r.other[0]["steer ".len()..])?;
    ensure!(command["session_id"] == TARGET && r.other[0].contains("turn left"));
    r.ev(TARGET, json!({"event":"update","update":{"sessionUpdate":"cowboy_steering_result","cmid":command["cmid"],"outcome":"injected"}}))
        .await?;
    r.pump(500).await?;
    let taken = r.apply("now", now).await?;
    assert_eq!(taken["value"]["status"], "injected", "{taken}");
    assert_eq!(r.control_receipt("now").await?, taken["value"]);
    // The conversation says who sent it. An old reader is not told.
    let ask = json!({"tag":"history","session":TARGET});
    let page = api_reading(&r.host, &ask, "senders").await?;
    let added = &page["items"][0]["steers"][0];
    assert_eq!(added["from_session"], "n-a", "{page}");
    assert_eq!(added["operation"], taken["value"]["domain_operation"]);
    let page = api(&r.host, &ask).await?;
    assert!(page["items"][0]["steers"][0]["from_session"].is_null());
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    let late = r
        .apply(
            "late",
            submit(TARGET, "x", json!({"delivery":"current_turn"})),
        )
        .await?;
    assert_eq!(late["value"]["status"], "not_delivered", "{late}");
    ensure!(r.other.len() == 1 && r.texts(TARGET) == ["keep"]);
    r.host.stop().await
}

/// It replaces the turn it names, once, and nothing else of the queue.
#[tasks::test]
#[ignore = "staged service"]
async fn an_interrupt_replaces_the_turn_it_names() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        v["send_first"] = json!(true);
        v["queue_control"] = json!(true);
    })
    .await?;
    r.pump(500).await?;
    let options = r.options(TARGET).await?;
    let target = options["target"].clone();
    ensure!(target["turn_id"].is_string(), "{options}");
    assert_eq!(options["paused"], false, "{options}");
    r.apply("later", submit(TARGET, "later", json!({}))).await?;
    let without = submit(TARGET, "x", json!({"delivery":"interrupt"}));
    let without = r.apply("without", without).await?;
    assert_eq!(
        without["value"]["error"], "interrupt_requires_target_from_queue_options",
        "{without}"
    );
    let mut other = target.clone();
    other["turn_id"] = json!("another");
    let other = submit(TARGET, "x", json!({"delivery":"interrupt","target":other}));
    let other = r.apply("other", other).await?;
    assert_eq!(other["value"]["status"], "not_delivered", "{other}");
    assert_eq!(other["value"]["message"], "the captured turn has changed");
    ensure!(r.other.is_empty(), "{:?}", r.other);
    let ask = submit(
        TARGET,
        "now",
        json!({"delivery":"interrupt","target":target}),
    );
    let sent = r.apply("now", ask.clone()).await?;
    assert_eq!(sent["value"]["status"], "pending", "{sent}");
    ensure!(
        r.other.len() == 1 && r.other[0].contains("cancel"),
        "{:?}",
        r.other
    );
    ensure!(r.texts(TARGET) == ["keep"], "sent into the old turn");
    r.finish(TARGET, "Cancelled").await?;
    r.until("the message did not run", |r| r.texts(TARGET).len() == 2)
        .await?;
    let known = r.apply("now", ask).await?;
    assert_eq!(known["value"]["status"], "submitted", "{known}");
    assert_eq!(r.control_receipt("now").await?, known["value"]);
    r.finish(TARGET, "EndTurn").await?;
    r.until("the queue did not go on", |r| r.texts(TARGET).len() == 3)
        .await?;
    ensure!(r.texts(TARGET) == ["keep", "now", "later"] && r.other.len() == 1);
    let acts = r.acts(TARGET)?;
    ensure!(acts == ["stop"], "{acts:?}");
    r.host.stop().await
}

/// The service dies after it stored the message and before it stored the Stop.
#[tasks::test]
#[ignore = "staged service"]
async fn an_interrupt_stops_its_turn_after_a_crash() -> Result<()> {
    // No Stop can be stored, as if the service had died before it.
    const CRASH: &str = "CREATE TRIGGER crash BEFORE INSERT ON service_ops
         WHEN NEW.id GLOB 'command:stop-agent-*' BEGIN SELECT RAISE(ABORT,'crash'); END";
    for later in [false, true] {
        let root = tempfile::tempdir()?;
        let mut r = pair(root.path(), |v| {
            v["send_first"] = json!(true);
            v["queue_control"] = json!(true);
        })
        .await?;
        r.pump(500).await?;
        r.restart(CRASH).await?;
        let target = r.options(TARGET).await?["target"].clone();
        let ask = submit(
            TARGET,
            "now",
            json!({"delivery":"interrupt","target":target}),
        );
        // Its answer is lost with the service.
        let mut action = invoke("control.apply", ask.clone());
        action["operation"] = json!("now");
        let call = json!({"type":"event","event":{"event":"managed_call","request_id":"lost","grant":r.grants["n-a"],"action":action}});
        r.ws.send(Message::Text(call.to_string().into())).await?;
        r.pump(2000).await?;
        ensure!(r.other.is_empty(), "{:?}", r.other);
        ensure!(r.acts(TARGET)?.is_empty());
        if later {
            // The turn ended before the service was back. The next one stays.
            r.finish(TARGET, "EndTurn").await?;
            r.until("the message did not run", |r| r.texts(TARGET).len() == 2)
                .await?;
        }
        r.restart("DROP TRIGGER crash").await?;
        if later {
            r.pump(1500).await?;
            ensure!(r.other.is_empty(), "stopped a later turn: {:?}", r.other);
            ensure!(r.texts(TARGET) == ["keep", "now"]);
            r.host.stop().await?;
            continue;
        }
        r.until("the turn was not stopped", |r| !r.other.is_empty())
            .await?;
        ensure!(r.other.len() == 1 && r.other[0].contains("cancel"));
        let again = r.apply("now", ask.clone()).await?;
        assert_eq!(again["value"]["status"], "pending", "{again}");
        assert!(again["value"]["past"].is_null(), "{again}");
        r.finish(TARGET, "Cancelled").await?;
        r.until("the message did not run", |r| r.texts(TARGET).len() == 2)
            .await?;
        assert_eq!(r.apply("now", ask).await?["value"]["status"], "submitted");
        r.pump(1000).await?;
        ensure!(r.texts(TARGET) == ["keep", "now"] && r.other.len() == 1);
        ensure!(r.acts(TARGET)? == ["stop"]);
        r.host.stop().await?;
    }
    Ok(())
}

/// The target has an input that cannot be taken for a while. The Stop that is
/// still owed waits for it and is not forgotten.
#[tasks::test]
#[ignore = "staged service"]
async fn an_owed_stop_outlives_an_input_that_waits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        v["send_first"] = json!(true);
        v["queue_control"] = json!(true);
    })
    .await?;
    r.pump(500).await?;
    r.restart(
        "CREATE TRIGGER crash BEFORE INSERT ON service_ops
         WHEN NEW.id GLOB 'command:stop-agent-*' BEGIN SELECT RAISE(ABORT,'crash'); END",
    )
    .await?;
    let target = r.options(TARGET).await?["target"].clone();
    let ask = submit(
        TARGET,
        "now",
        json!({"delivery":"interrupt","target":target}),
    );
    let mut action = invoke("control.apply", ask);
    action["operation"] = json!("now");
    let call = json!({"type":"event","event":{"event":"managed_call","request_id":"lost","grant":r.grants["n-a"],"action":action}});
    r.ws.send(Message::Text(call.to_string().into())).await?;
    r.pump(2000).await?;
    r.restart(
        r#"DROP TRIGGER crash;
         CREATE TRIGGER stuck BEFORE INSERT ON log WHEN NEW.actor='session:n-b' BEGIN SELECT RAISE(ABORT,'stuck'); END;
         INSERT INTO deliveries(recipient,input_id,due_at_ms,payload)
         VALUES('session:n-b','waits',0,CAST('{"tag":"timer","timer_id":"t","payload":"none"}' AS BLOB))"#,
    )
    .await?;
    r.pump(4000).await?;
    ensure!(r.other.is_empty(), "{:?}", r.other);
    r.ledger("DROP TRIGGER stuck")?;
    r.until("the turn was not stopped", |r| !r.other.is_empty())
        .await?;
    ensure!(r.other.len() == 1 && r.other[0].contains("cancel"));
    r.finish(TARGET, "Cancelled").await?;
    r.until("the message did not run", |r| r.texts(TARGET).len() == 2)
        .await?;
    ensure!(r.texts(TARGET) == ["keep", "now"] && r.acts(TARGET)? == ["stop"]);
    r.host.stop().await
}

/// It passes a pause alone. The others behind it wait on.
#[tasks::test]
#[ignore = "staged service"]
async fn a_forced_message_passes_the_turn_and_the_pause() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        v["send_first"] = json!(true);
        v["queue_control"] = json!(true);
    })
    .await?;
    r.pump(500).await?;
    r.apply("later", submit(TARGET, "later", json!({}))).await?;
    r.person(json!({"tag":"pause","session":TARGET,"operation":"rest","paused":true}))
        .await?;
    let sent = r
        .apply("cut", submit(TARGET, "cut", json!({"force":true})))
        .await?;
    assert_eq!(sent["value"]["status"], "accepted", "{sent}");
    r.until("the turn was not cut", |r| !r.other.is_empty())
        .await?;
    ensure!(r.other.len() == 1, "{:?}", r.other);
    r.finish(TARGET, "Cancelled").await?;
    r.until("the first did not run", |r| r.texts(TARGET).len() == 2)
        .await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    ensure!(r.texts(TARGET) == ["keep", "cut"], "the pause was lifted");
    assert_eq!(r.options(TARGET).await?["paused"], true);
    r.apply("idle", submit(TARGET, "idle", json!({"force":true})))
        .await?;
    r.until("the second did not run", |r| r.texts(TARGET).len() == 3)
        .await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    ensure!(r.texts(TARGET) == ["keep", "cut", "idle"] && r.other.len() == 1);
    let acts = r.acts(TARGET)?;
    ensure!(acts == ["send_now", "send_now", "stop"], "{acts:?}");
    let both = submit(TARGET, "x", json!({"force":true,"notify":true}));
    let both = r.apply("both", both).await?;
    assert_eq!(both["value"]["error"], "notify_requires_next_turn");
    r.host.stop().await
}

/// The blocks of the old Matrix arrive as text and attachments.
#[tasks::test]
#[ignore = "staged service"]
async fn a_message_carries_images_and_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| v["uploads"] = json!(true)).await?;
    r.finish(TARGET, "EndTurn").await?;
    let content = json!([
        {"type":"text","text":"look"},
        {"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="},
        {"type":"resource","resource":{"uri":"file:///x/notes.md","mimeType":"text/markdown","text":"a note"}},
    ]);
    let ask = submit(TARGET, "title", json!({"content":content}));
    let sent = r.apply("files", ask.clone()).await?;
    assert_eq!(sent["value"]["status"], "accepted", "{sent}");
    r.until("the message did not arrive", |r| r.texts(TARGET).len() == 2)
        .await?;
    ensure!(r.texts(TARGET)[1] == "look");
    assert_eq!(r.blocks[0]["data"], "iVBORw0KGgo=", "{}", r.blocks);
    assert_eq!(r.blocks[1]["resource"]["text"], "a note", "{}", r.blocks);
    assert_eq!(r.apply("files", ask).await?, sent);
    let audio = submit(
        TARGET,
        "x",
        json!({"content":[{"type":"audio","data":"AAAA"}]}),
    );
    let audio = r.apply("audio", audio).await?;
    assert_eq!(audio["value"]["status"], "rejected", "{audio}");
    r.pump(500).await?;
    ensure!(r.texts(TARGET).len() == 2);
    r.host.stop().await
}

/// What another message uses stays, also when the same file comes again.
#[tasks::test]
#[ignore = "staged service"]
async fn a_refused_message_leaves_no_file_behind() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| v["uploads"] = json!(true)).await?;
    let file = |text: &str| json!({"type":"resource","resource":{"uri":"file:///x/a.md","mimeType":"text/markdown","text":text}});
    let sent = submit(TARGET, "x", json!({"content":[file("used")]}));
    let sent = r.apply("sent", sent).await?;
    assert_eq!(sent["value"]["status"], "accepted", "{sent}");
    let before = r.uploads()?;
    ensure!(!before.is_empty());
    // Only the store refuses this: sending first is not offered here.
    let more = json!({"force":true,"content":[file("used"),file("new")]});
    let no = r.apply("no", submit(TARGET, "x", more.clone())).await?;
    assert_eq!(no["value"]["status"], "rejected", "{no}");
    assert_eq!(r.uploads()?, before);
    // Nothing is stored for a target that is not of this person.
    let gone = r.apply("gone", submit("n-x", "x", more)).await?;
    assert_eq!(gone["error"]["code"], "not_found", "{gone}");
    assert_eq!(r.uploads()?, before);
    r.finish(TARGET, "EndTurn").await?;
    r.until("the message did not arrive", |r| r.texts(TARGET).len() == 2)
        .await?;
    assert_eq!(r.blocks[0]["resource"]["text"], "used", "{}", r.blocks);
    r.host.stop().await
}

/// A page that does not know the field yet gets the answer it knows.
#[tasks::test]
#[ignore = "staged service"]
async fn a_message_shows_which_session_sent_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |_| {}).await?;
    for text in ["one", "two"] {
        r.apply(text, submit(TARGET, text, json!({}))).await?;
    }
    let ask = json!({"tag":"history","session":TARGET});
    let page = api_reading(&r.host, &ask, "senders").await?;
    let last = page["items"][2]["prompt"].clone();
    r.person(json!({"tag":"withdraw","session":TARGET,"operation":"off","prompt":last}))
        .await?;
    let page = api_reading(&r.host, &ask, "senders").await?;
    let items = page["items"].as_array().context("no items")?;
    let from: Vec<_> = items.iter().map(|i| i["from_session"].clone()).collect();
    assert_eq!(from, [Value::Null, json!("n-a"), json!("n-a")], "{page}");
    assert_eq!(items[2]["state"]["tag"], "kept", "{page}");
    let old = r.hist(TARGET).await?;
    ensure!(!old.to_string().contains("from_session"), "{old}");
    r.host.stop().await
}

impl Rig {
    /// Sends a watched message whose answer waits, and gives its number.
    async fn waiting(&mut self, op: &str, ms: u64) -> Result<String> {
        let ask = submit(TARGET, op, json!({"notify":true,"wait_ms_before_async":ms}));
        let mut action = invoke("control.apply", ask);
        action["operation"] = json!(op);
        action["peer_wait_ms"] = json!(ms);
        let id = format!("waits-{op}");
        let call = json!({"type":"event","event":{"event":"managed_call","request_id":id,"grant":self.grants["n-a"],"action":action}});
        self.ws.send(Message::Text(call.to_string().into())).await?;
        Ok(id)
    }
    async fn says(&mut self, session: &str, text: &str) -> Result<()> {
        self.ev(session, json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}))
            .await
    }
}

/// The notice is the fallback of an answer that waited. It stays away only
/// after the answer arrived and the sender went on.
#[tasks::test]
#[ignore = "staged service"]
async fn an_answer_can_wait_for_the_result() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |_| {}).await?;
    let status = r
        .raw(r.grants["n-a"].clone(), json!({"kind":"agent_status"}))
        .await?;
    assert_eq!(status["peer_wait_limit_ms"], 60000, "{status}");
    r.finish(TARGET, "EndTurn").await?;
    let late = r.waiting("late", 300).await?;
    r.until("no answer", |r| r.replies.contains_key(&late))
        .await?;
    let late = r.replies.remove(&late).context("no reply")?["value"].clone();
    assert_eq!(late["notify"], true, "{late}");
    ensure!(late["waited_ms"].as_u64().is_some_and(|ms| ms <= 300));
    assert_eq!(late["wait_limit_ms"], 60000);
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1000).await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("the caller was not told", |r| r.told().len() == 1)
        .await?;
    ensure!(!r.told()[0].contains("inline"));
    // The words before the answer say nothing about its arrival.
    for (op, handed, end, told) in [
        ("seen", true, "EndTurn", 1),
        ("cut", true, "Cancelled", 2),
        ("unseen", false, "EndTurn", 3),
    ] {
        r.says("n-a", "I ask").await?;
        let id = r.waiting(op, 9000).await?;
        r.until("the message did not arrive", |r| {
            r.texts(TARGET).last() == Some(&op)
        })
        .await?;
        r.pump(500).await?;
        ensure!(!r.replies.contains_key(&id), "did not wait");
        r.says(TARGET, "all done").await?;
        r.finish(TARGET, "EndTurn").await?;
        r.until("no answer", |r| r.replies.contains_key(&id))
            .await?;
        let value = r.replies.remove(&id).context("no reply")?["value"].clone();
        assert_eq!(value["notify"], "delivered_inline", "{value}");
        assert_eq!(value["next"], "Read the result in this receipt.");
        assert_eq!(value["result"]["outcome"], "finished");
        assert_eq!(value["result"]["stop_reason"], "EndTurn");
        assert_eq!(value["result"]["reply_tail"], "all done");
        assert_eq!(r.control_receipt(op).await?, value);
        if handed {
            let mut handoff = invoke("control.peer_inline_handoff", json!({}));
            handoff["operation"] = json!(op);
            let done = r.raw(r.grants["n-a"].clone(), handoff).await?;
            assert_eq!(done["state"], "ok", "{done}");
            r.pump(1000).await?;
        }
        if end == "EndTurn" {
            r.says("n-a", "I see").await?;
            r.pump(1000).await?;
        }
        r.finish("n-a", end).await?;
        let all = |r: &Rig| {
            r.told()
                .iter()
                .filter(|t| t.starts_with("[Matrix]"))
                .count()
        };
        r.until("the caller was not told", |r| all(r) >= told)
            .await?;
        r.pump(1500).await?;
        let texts = r.told();
        let notices: Vec<_> = texts
            .iter()
            .filter(|text| text.starts_with("[Matrix]"))
            .collect();
        assert_eq!(notices.len(), told, "{op}: {texts:?}");
        ensure!(told == 1 || notices[told - 1].ends_with("ignore it if you saw it."));
        if told == 1 {
            // It needs a turn for the next call.
            r.person(json!({"tag":"prompt","session":"n-a","operation":"on","text":"go on"}))
                .await?;
            r.until("no turn", |r| r.texts("n-a").last() == Some(&"go on"))
                .await?;
        }
    }
    r.host.stop().await
}

/// A person puts the waiting message into the running turn.
#[tasks::test]
#[ignore = "staged service"]
async fn a_watched_message_that_a_person_adds_to_a_turn_ends_with_it() -> Result<()> {
    for outcome in ["injected", "not_delivered"] {
        let root = tempfile::tempdir()?;
        let mut r = pair(root.path(), |v| {
            for flag in ["steer", "delivery_steer", "steer_source"] {
                v[flag] = json!(true);
            }
        })
        .await?;
        r.finish("n-a", "EndTurn").await?;
        let sent = r
            .apply("one", submit(TARGET, "left", json!({"notify":true})))
            .await?;
        let id = sent["value"]["prompt"].clone();
        r.pump(500).await?;
        let page = json!({"tag":"history","session":TARGET});
        let page = api_reading(&r.host, &page, "delivery").await?;
        let mut steer = json!({"tag":"steer","operation":"take","session":TARGET,"text":"left","target":page["summary"]["steer"]["target"],
            "consume_source":{"kind":"queued","id":id}});
        steer["prompt"] = page["summary"]["steer"]["prompt"].clone();
        let taken = r.person(steer).await?;
        ensure!(taken["tag"] == "accepted", "{taken} {page}");
        r.until("no addition", |r| !r.other.is_empty()).await?;
        r.pump(1500).await?;
        ensure!(r.told().is_empty(), "told before anybody knew");
        let command: Value = serde_json::from_str(&r.other[0]["steer ".len()..])?;
        r.ev(TARGET, json!({"event":"update","update":{"sessionUpdate":"cowboy_steering_result","cmid":command["cmid"],"outcome":outcome}}))
            .await?;
        r.pump(1500).await?;
        ensure!(r.told().is_empty(), "told in the middle of the turn");
        r.finish(TARGET, "EndTurn").await?;
        if outcome == "not_delivered" {
            r.until("the message did not run", |r| r.texts(TARGET).len() == 2)
                .await?;
            r.pump(1500).await?;
            ensure!(r.told().is_empty(), "told before its own turn ended");
            r.finish(TARGET, "EndTurn").await?;
        }
        r.until("the caller was not told", |r| r.told().len() == 1)
            .await?;
        ensure!(r.told()[0].contains(" finished the turn for your message "));
        r.host.stop().await?;
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_repeat_at_the_same_time_says_only_what_is_known() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |_| {}).await?;
    let ask = submit(TARGET, "hello", json!({}));
    for n in 0..5 {
        let mut action = invoke("control.apply", ask.clone());
        action["operation"] = json!(format!("at-once-{n}"));
        for id in ["left", "right"] {
            let call = json!({"type":"event","event":{"event":"managed_call","request_id":format!("{id}-{n}"),"grant":r.grants["n-a"],"action":action}});
            r.ws.send(Message::Text(call.to_string().into())).await?;
        }
        let ids = [format!("left-{n}"), format!("right-{n}")];
        r.until("no answers", |r| {
            ids.iter().all(|id| r.replies.contains_key(id))
        })
        .await?;
        let mut stored = 0;
        for id in &ids {
            let reply = r.replies.remove(id).context("no reply")?;
            if reply["state"] == "ok" {
                assert_eq!(reply["value"]["status"], "accepted", "{reply}");
                stored += 1;
            } else {
                assert_eq!(reply["error"]["code"], "outcome_unknown", "{reply}");
                assert_eq!(reply["error"]["admission"], "unknown");
            }
        }
        ensure!(stored > 0);
    }
    assert_eq!(
        r.hist(TARGET).await?["items"].as_array().map(Vec::len),
        Some(6)
    );
    // The wait is no part of the message only where it is accepted.
    let wait = submit(TARGET, "hello", json!({"wait_ms_before_async":100}));
    let changed = r.apply("at-once-0", wait).await?;
    assert_eq!(changed["error"]["code"], "operation_conflict");
    for selection in [json!([]), json!(false)] {
        let read = json!({"name":"operations.receipt","input":{"operation":"at-once-0"},"selection":selection});
        let read = r.ask("n-a", "", "control.read", read).await?;
        assert_eq!(read["error"]["code"], "invalid_argument", "{read}");
    }
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn only_open_sessions_of_the_same_person_take_messages() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |_| {}).await?;
    // Two turns at once is the limit of the account.
    r.finish(TARGET, "EndTurn").await?;
    let child = r.ask("n-a", "call", "calls.start", job("child")).await?;
    let child = child["value"]["child"].as_str().context("no child")?;
    r.until("the child did not start", |r| !r.texts(child).is_empty())
        .await?;
    let own = r.apply("child", submit(child, "x", json!({}))).await?;
    assert_eq!(
        own["value"]["error"], "subagent_or_managed_child_protected",
        "{own}"
    );
    // The child itself gets no tools at all, so it cannot send either.
    ensure!(!r.grants.contains_key(child));
    let registration = |path: &str, value: &str| {
        format!(
            "UPDATE service_sessions SET registration=CAST(json_set(CAST(registration AS TEXT),'{path}','{value}') AS BLOB) WHERE session='n-b'"
        )
    };
    r.pump(1500).await?;
    ensure!(r.texts(TARGET) == ["keep"] && r.texts(child) == ["child"]);
    r.host.stop().await?;
    for (path, value, code) in [
        ("$.provider", "claude-code", "provider_refused"),
        ("$.owner.Person", "somebody", "not_found"),
    ] {
        let root = tempfile::tempdir()?;
        let mut r = pair(root.path(), |_| {}).await?;
        r.restart(&registration(path, value)).await?;
        let sent = r.apply(code, submit(TARGET, "x", json!({}))).await?;
        let said = [&sent["value"]["error"], &sent["error"]["code"]];
        ensure!(said.iter().any(|said| **said == code), "{code}: {sent}");
        r.pump(500).await?;
        ensure!(r.texts(TARGET) == ["keep"]);
        r.host.stop().await?;
    }
    Ok(())
}

/// Back to the release before this one, which knows only the tables, and
/// forward again. Without RETURN_SERVICE it is a plain restart.
#[tasks::test]
#[ignore = "staged service"]
async fn stored_messages_survive_a_return_to_the_release_before() -> Result<()> {
    let before = std::env::var_os("RETURN_SERVICE").map(PathBuf::from);
    let binary = before.as_deref().unwrap_or(Path::new(BIN));
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        v["account"]["policy"]["alone"]["unasked_in_row"] = json!(5);
    })
    .await?;
    for text in ["one", "two", "three"] {
        let sent = r
            .apply(text, submit(TARGET, text, json!({"notify":true})))
            .await?;
        assert_eq!(sent["value"]["status"], "accepted", "{sent}");
    }
    r.finish(TARGET, "EndTurn").await?;
    r.until("one did not run", |r| r.texts(TARGET).len() == 2)
        .await?;
    r.finish(TARGET, "EndTurn").await?;
    r.until("two did not run", |r| r.texts(TARGET).len() == 3)
        .await?;
    // One is told later, two runs, three waits.
    r.pump(1500).await?;
    ensure!(r.told().is_empty());
    r.host.child.kill().await?;
    r.check_return(binary)?;
    r.restart_as(binary, "").await?;
    r.finish(TARGET, "EndTurn").await?;
    r.until("three did not run", |r| r.texts(TARGET).len() == 4)
        .await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("one was not told", |r| r.told().len() == 1).await?;
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1500).await?;
    r.restart("").await?;
    for count in [2, 3] {
        r.finish("n-a", "EndTurn").await?;
        r.until("not told after the way forward", |r| {
            r.told().len() == count
        })
        .await?;
    }
    r.finish("n-a", "EndTurn").await?;
    r.pump(1500).await?;
    ensure!(r.told().len() == 3 && r.texts(TARGET) == ["keep", "one", "two", "three"]);
    r.host.stop().await
}

/// A Stop is still owed. The release before gives it once, or does not know it
/// and lets the turn end. The message goes once, and the way forward stops no
/// later turn.
#[tasks::test]
#[ignore = "staged service"]
async fn an_open_interrupt_survives_a_return_to_the_release_before() -> Result<()> {
    const CRASH: &str = "CREATE TRIGGER crash BEFORE INSERT ON service_ops
         WHEN NEW.id GLOB 'command:stop-agent-*' BEGIN SELECT RAISE(ABORT,'crash'); END";
    let Some(before) = std::env::var_os("RETURN_SERVICE").map(PathBuf::from) else {
        return Ok(());
    };
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        v["send_first"] = json!(true);
        v["queue_control"] = json!(true);
    })
    .await?;
    r.pump(500).await?;
    r.restart(CRASH).await?;
    let target = r.options(TARGET).await?["target"].clone();
    let ask = submit(
        TARGET,
        "now",
        json!({"delivery":"interrupt","target":target}),
    );
    let mut action = invoke("control.apply", ask);
    action["operation"] = json!("now");
    let call = json!({"type":"event","event":{"event":"managed_call","request_id":"lost","grant":r.grants["n-a"],"action":action}});
    r.ws.send(Message::Text(call.to_string().into())).await?;
    r.pump(2000).await?;
    ensure!(r.other.is_empty() && r.acts(TARGET)?.is_empty());
    r.host.child.kill().await?;
    r.ledger("DROP TRIGGER crash")?;
    r.check_return(&before)?;
    r.restart_as(&before, "").await?;
    r.pump(1500).await?;
    let stops = r.other.len();
    ensure!(
        stops <= 1 && r.other.iter().all(|c| c.starts_with("cancel_turn ")),
        "{:?}",
        r.other
    );
    ensure!(r.texts(TARGET) == ["keep"]);
    r.finish(TARGET, "EndTurn").await?;
    r.until("the message did not run", |r| r.texts(TARGET).len() == 2)
        .await?;
    // The third start within the window brakes the account, so nobody has tools.
    r.host.child.kill().await?;
    r.host = Process::start_with(&r.cfg, Path::new(BIN)).await?;
    r.join(&["n-a", TARGET]).await?;
    r.pump(3000).await?;
    ensure!(
        r.other.len() == stops,
        "stopped a later turn: {:?}",
        r.other
    );
    ensure!(r.texts(TARGET) == ["keep", "now"], "{:?}", r.texts(TARGET));
    // The act is written with its Stop, and no more than that one.
    ensure!(r.acts(TARGET)?.len() == stops, "{:?}", r.acts(TARGET)?);
    r.host.stop().await
}

/// Release 31 accepts no message this large, but reads and delivers one.
#[tasks::test]
#[ignore = "staged service"]
async fn a_large_picture_survives_a_return_to_the_release_before() -> Result<()> {
    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let before = std::env::var_os("RETURN_SERVICE").map(PathBuf::from);
    let binary = before.as_deref().unwrap_or(Path::new(BIN));
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| v["uploads"] = json!(true)).await?;
    let data = "*".repeat(9 * 1024 * 1024 + 1);
    let digest = format!("{:x}", Sha256::digest(&data));
    let mut stream = r.host.connect().await?;
    let request = format!(
        "PUT /v1/uploads/{digest} HTTP/1.1\r\nHost: {NAME}\r\nOrigin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
        data.len()
    );
    stream.write_all(request.as_bytes()).await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    ensure!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    for operation in ["large", "later"] {
        r.person(
            json!({"tag":"prompt","session":TARGET,"operation":operation,"text":operation,
            "content":[{"type":"image","digest":digest,"name":"picture"}]}),
        )
        .await?;
    }
    r.host.child.kill().await?;
    r.check_return(binary)?;
    r.restart_as(binary, "").await?;
    for (count, forward) in [(2, false), (3, true)] {
        if forward {
            r.restart("").await?;
        }
        r.finish(TARGET, "EndTurn").await?;
        r.until("the picture did not arrive", |r| {
            r.texts(TARGET).len() == count
        })
        .await?;
        let picture = r
            .blocks
            .as_array()
            .context("no blocks")?
            .iter()
            .find_map(|block| block["data"].as_str())
            .context("no picture")?;
        assert_eq!(picture.len(), data.len().div_ceil(3) * 4);
    }
    ensure!(r.texts(TARGET) == ["keep", "large", "later"]);
    r.host.stop().await
}

/// Without the setting the operation is as if missing, and nothing is stored.
#[tasks::test]
#[ignore = "staged service"]
async fn no_session_writes_to_another_without_the_setting() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| {
        v.as_object_mut().unwrap().remove("agent_messages");
        v["send_first"] = json!(true);
        v["queue_control"] = json!(true);
        v["agent_reach"] = json!(["fixture"]);
    })
    .await?;
    let list = r.ask("n-a", "", "control.list", json!({})).await?;
    ensure!(list["state"] == "ok" && !list.to_string().contains("queue.submit"));
    for more in [json!({}), json!({"force":true})] {
        let sent = r.apply("closed", submit(TARGET, "x", more)).await?;
        ensure!(sent["state"] == "error", "{sent}");
    }
    r.finish(TARGET, "EndTurn").await?;
    r.pump(1500).await?;
    ensure!(r.texts(TARGET) == ["keep"] && r.acts(TARGET)?.is_empty());
    r.host.stop().await
}

/// Without the setting no agent publishes a widget and no page can answer one.
#[tasks::test]
#[ignore = "staged service"]
async fn no_session_publishes_a_widget_without_the_setting() -> Result<()> {
    let document = json!({"schema":"cowboy.widget/1","title":"Q","root":{"type":"button","id":"yes","label":"Yes","action":{"kind":"prompt"}}});
    for open in [false, true] {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |v| {
            if open {
                v["agent_widgets"] = json!(true);
            }
        })
        .await?;
        let state = if open { "ok" } else { "error" };
        let publish = json!({"widget_id":"q","document":document});
        for (op, name, args) in [
            ("w", "widgets.publish", publish),
            ("", "widgets.list", json!({})),
            ("", "widgets.read", json!({"widget_id":"q"})),
            (
                "",
                "receipts.get",
                json!({"domain":"widgets","operation":"w"}),
            ),
        ] {
            let answer = r.ask("n-a", op, name, args).await?;
            assert_eq!(answer["state"], state, "{name} {answer}");
        }
        let (code, _) = r
            .host
            .request(
                "/v1/widgets/n-a/q/interactions",
                Some(r#"{"node_id":"yes","revision":1,"values":[]}"#),
                &format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n"),
            )
            .await?;
        assert_eq!(code, if open { 200 } else { 404 });
        let db = rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?;
        let count = |table: &str| {
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get::<_, i64>(0)
            })
        };
        assert_eq!(count("session_widgets")?, i64::from(open));
        assert_eq!(count("widget_receipts")?, i64::from(open));
        r.host.stop().await?;
    }
    Ok(())
}

/// "far" is a second Machine. Only the ledger says who is there.
#[tasks::test]
#[ignore = "staged service"]
async fn a_message_leaves_its_machine_only_from_a_named_one() -> Result<()> {
    for (reach, moved, allowed) in [
        (json!(["fixture"]), TARGET, true),
        (json!([]), TARGET, false),
        (json!(["fixture"]), "n-a", false),
        (json!(["far"]), "n-a", true),
    ] {
        let root = tempfile::tempdir()?;
        let mut r = pair(root.path(), |v| {
            v["machines"]["far"] = json!("0".repeat(64));
            v["agent_reach"] = reach.clone();
        })
        .await?;
        r.ledger(&format!(
            "UPDATE service_projects SET machine='far' WHERE session='{moved}'"
        ))?;
        let sent = r.apply("far", submit(TARGET, "x", json!({}))).await?;
        if allowed {
            assert_eq!(sent["value"]["status"], "accepted", "{sent}");
        } else {
            assert_eq!(sent["error"]["code"], "machine_scope_denied", "{sent}");
            assert_eq!(r.control_receipt("far").await?["status"], "unknown");
        }
        let own = r.apply("own", submit("n-a", "later", json!({}))).await?;
        assert_eq!(own["value"]["status"], "accepted", "{own}");
        r.host.stop().await?;
    }
    Ok(())
}

/// The same requests as the recording of the old Matrix (444e09200a; the
/// skills come from its catalog code), with
/// its answers in control-answers.json. Every difference is named here.
#[tasks::test]
#[ignore = "staged service"]
async fn answers_are_those_of_the_old_matrix() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |v| v["settings_integration"] = json!(true)).await?;
    let requests: Vec<(String, String, Value, Option<String>)> =
        serde_json::from_str(include_str!("../data/control-requests.json"))?;
    let old: BTreeMap<String, Value> =
        serde_json::from_str(include_str!("../data/control-answers.json"))?;
    let mut different = BTreeMap::new();
    for (name, action, args, operation) in requests {
        let args = args
            .to_string()
            .replace("PEER", TARGET)
            .replace("ME", "n-a");
        let answer = r
            .ask(
                "n-a",
                operation.as_deref().unwrap_or_default(),
                &action,
                serde_json::from_str(&args)?,
            )
            .await?;
        if let Some(difference) = compare(&old[&name], &answer) {
            different.insert(name, difference);
        }
    }
    if let Some(path) = std::env::var_os("RECORD_DIFFERENCES") {
        std::fs::write(path, serde_json::to_string_pretty(&different)? + "\n")?;
        return r.host.stop().await;
    }
    let expected: BTreeMap<String, String> =
        serde_json::from_str(include_str!("../data/control-differences.json"))?;
    ensure!(
        different == expected,
        "{}",
        serde_json::to_string_pretty(&different)?
    );
    r.host.stop().await
}

/// The fields that differ, with the text of both.
fn compare(old: &Value, new: &Value) -> Option<String> {
    fn flat(prefix: &str, value: &Value, out: &mut BTreeMap<String, String>) {
        match value {
            Value::Object(map) => map
                .iter()
                .for_each(|(key, value)| flat(&format!("{prefix}/{key}"), value, out)),
            other => {
                let text = other
                    .to_string()
                    .replace("PEER", TARGET)
                    .replace("ME", "n-a");
                // Numbers made of hashes differ, their form does not.
                let text = match text.find("agent-") {
                    Some(at) if prefix.ends_with("prompt") || prefix.ends_with("operation") => {
                        assert_eq!(text.len() - at, "agent-".len() + 64 + 1, "{text}");
                        "a number".into()
                    }
                    _ => text,
                };
                out.insert(prefix.into(), text);
            }
        }
    }
    let (mut before, mut after) = (BTreeMap::new(), BTreeMap::new());
    flat("", old, &mut before);
    flat("", new, &mut after);
    let keys: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let lines: Vec<_> = keys
        .into_iter()
        .filter(|key| {
            before.get(*key) != after.get(*key)
                && !matches!(
                    key.as_str(),
                    "/value/watch" | "/value/revision" | "/error/admission"
                )
        })
        .map(|key| {
            let show = |side: &BTreeMap<String, String>| {
                side.get(key).map_or("-".into(), |text| {
                    text.chars().take(1200).collect::<String>()
                })
            };
            format!("{key}: {} => {}", show(&before), show(&after))
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[tasks::test]
#[ignore = "staged service"]
async fn agent_stages_over_an_approved_plan_through_the_gateway() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |cfg| {
        for key in ["agent_resources", "settings_automations", "access_modes"] {
            cfg[key] = json!(true);
        }
    })
    .await?;
    let path = "/v1/automations";
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let page = json!({"action":"stage","id":"job","operation":"initial","expected":0,
        "plan":{"account":"fixture","machine":"fixture","title":"Daily","project":"demo",
            "text":"approved","every_ms":3600000,"window_ms":0}});
    let (code, body) = r
        .host
        .request(path, Some(&page.to_string()), &headers)
        .await?;
    assert_eq!(code, 200, "{body}");
    // As in the staged owner test, only the stopped fixture simulates approval.
    r.restart(
        "UPDATE automations SET state='active',revision=2,due=4102444800000,
         binding=replace(binding,'}',',\"approved\":{}}') WHERE id='job'",
    )
    .await?;
    let ask = json!({"agent_id":"service:codex:fixture","prompt_text":"proposal","spec":{
        "schema":"cowboy.automation/v1","slug":"job","title":"New",
        "agent":{"provider":"codex","execution_profile":"read_only_offline"},
        "trigger":{"kind":"manual"},"prompt":{"file":"task"},
        "target":{"machine":"fixture","workspace":{"mode":"isolated_worktree","project":"demo"}}}});
    for repeated in [false, true] {
        let result = r
            .ask("n-a", "proposal", "automations.stage", ask.clone())
            .await?;
        assert_eq!(result["value"]["status"], "committed", "{result}");
        assert_eq!(result["value"]["replayed"], repeated);
        assert_eq!(result["value"]["automation"]["proposal"], 3);
    }
    let show = json!({"action":"show","id":"job"}).to_string();
    let (code, body) = r.host.request(path, Some(&show), &headers).await?;
    assert_eq!(code, 200, "{body}");
    let view: Value = serde_json::from_str(&body)?;
    assert_eq!(view["rows"][0]["revision"], 2);
    assert_eq!(view["rows"][0]["state"], "active");
    assert_eq!(view["rows"][0]["due"], 4_102_444_800_000_u64);
    assert_eq!(view["plan"]["text"], "approved");
    assert_eq!(view["proposed_plan"]["text"], "proposal");
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn shutdown_returns_the_inline_receipt_and_preserves_one_notice() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = pair(root.path(), |_| {}).await?;
    r.finish(TARGET, "EndTurn").await?;
    let id = r.waiting("cut", 60000).await?;
    r.until("not delivered", |r| r.texts(TARGET).last() == Some(&"cut"))
        .await?;
    ensure!(!r.replies.contains_key(&id), "did not wait");
    let ws = &mut r.ws;
    let receive = async {
        loop {
            let text = ws.next().await.context("closed before receipt")??;
            let frame: Value = serde_json::from_str(text.to_text()?)?;
            if frame["command"]["request_id"] == id {
                return Ok::<_, anyhow::Error>(frame["command"]["response"].clone());
            }
        }
    };
    let (reply, stop) = tokio::join!(
        within(
            Duration::from_secs(8),
            "the stop answers, not the end of the 60 s it asked to wait",
            receive
        ),
        r.host.stop()
    );
    stop?;
    let reply = reply?;
    let receipt = &reply["value"];
    assert_eq!(receipt["status"], "accepted", "{reply}");
    assert_eq!(receipt["notify"], true);
    ensure!(receipt["watch"].is_string());
    r.host = Process::start_with(&r.cfg, Path::new(BIN)).await?;
    r.join(&["n-a", TARGET]).await?;
    r.granted().await?;
    let found = r.control_receipt("cut").await?;
    assert_eq!(found["watch"], receipt["watch"], "{found}");
    r.finish(TARGET, "EndTurn").await?;
    r.finish("n-a", "EndTurn").await?;
    r.until("missing notice", |r| !r.told().is_empty()).await?;
    r.pump(500).await?;
    assert_eq!(r.told().len(), 1);
    assert!(r.told()[0].starts_with("[Matrix]"));
    assert_eq!(r.texts(TARGET).iter().filter(|s| **s == "cut").count(), 1);
    r.host.stop().await
}
