// Acceptance probes. A pumping scripted Machine around the real host process.
use super::*;
use std::collections::BTreeMap;

struct Rig {
    /// A slow Machine: it does this many orders, and the others wait in `held`.
    /// It always reads the answers to its own calls.
    orders: Option<usize>,
    held: Vec<Value>,
    /// The start of a child stays unanswered in `late` while this is set.
    defer_start: bool,
    late: Vec<Value>,
    defer_checkout: bool,
    /// The tree with which each checkout begins, and the reason to refuse them.
    bases: BTreeMap<String, Value>,
    no_checkout: Option<&'static str>,
    /// The copies that the children wanted, and the refusal of a preflight.
    rounds: Vec<Value>,
    preflight: Option<&'static str>,
    /// The requests that `defer_checkout` left without an answer.
    unanswered: Vec<(String, Value)>,
    host: Process,
    ws: Socket,
    grants: BTreeMap<String, Value>,
    seq: BTreeMap<String, u64>,
    prompts: Vec<(String, String, String)>, // session, text, id
    /// The last prompt as the worker got it.
    blocks: Value,
    trace: Value,
    replies: BTreeMap<String, Value>,
    other: Vec<String>,
    n: u64,
    epoch: BTreeMap<String, u64>,
    log: BTreeMap<String, Vec<(u64, Value)>>,
    /// A Machine that says nothing for 30 s loses its line.
    beat: clock::Instant,
    lag: u64, // ms between a prompt and turn_started, MAX: the test sends it
    /// The worker has its prompt and does not begin the turn.
    mute: bool,
    starts: Vec<Value>,
    slept: Vec<String>,
    /// The Machine is slow to end a worker.
    holds: bool,
    /// How the Machine answers the next notices and the next starts again.
    refuse: Vec<&'static str>,
    refuse_start: usize,
    refused: Vec<(clock::Instant, String)>,
    /// The Machine has no worker of this session and says nothing of its start.
    lost: Option<&'static str>,
    cfg: PathBuf,
    line: (PathBuf, String),
    extensions: control::installs::Extensions,
}
fn worker_of(start: &Value, seq: u64) -> Value {
    let mut launch = start.clone();
    launch["session"]
        .as_object_mut()
        .unwrap()
        .remove("initial_config_preferences");
    let mut w = snapshot(&launch);
    w["generation"] = start["session"]["generation"].clone();
    w["last_runtime_seq"] = json!(seq);
    w["agent_session_id"] = json!(format!(
        "thread-{}",
        start["session"]["session_id"].as_str().unwrap()
    ));
    w
}
impl Rig {
    async fn new(root: &Path, mode: Option<Value>, tweak: impl Fn(&mut Value)) -> Result<Self> {
        let cfg = config(root)?;
        let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
        if let Some(m) = mode {
            v["agent_calls"] = m;
        }
        // The limits of a real service. The 40 ms of the other fixtures close
        // the line on a busy host; slow.rs proves what happens then.
        v["account"]["policy"]["write_ms"] = json!(15_000);
        v["account"]["policy"]["lease_ms"] = json!(10_000);
        v["agent_messages"] = json!(true);
        tweak(&mut v);
        fs::write(&cfg, v.to_string())?;
        Self::launch(root, cfg, Path::new(BIN)).await
    }
    async fn launch(root: &Path, cfg: PathBuf, binary: &Path) -> Result<Self> {
        let host = Process::start_with(&cfg, binary).await?;
        let (key, enc) = enroll(&host, root).await?;
        // A tested build: its refusal of a start proves that nothing ran.
        let ws = trusted::connect(&host, &key, &enc, "0.1.0", &["/", "/source"]).await?;
        Ok(Self {
            orders: None,
            held: vec![],
            defer_checkout: false,
            bases: Default::default(),
            no_checkout: None,
            rounds: vec![],
            preflight: None,
            unanswered: vec![],
            defer_start: false,
            late: vec![],
            host,
            ws,
            grants: Default::default(),
            seq: Default::default(),
            prompts: vec![],
            blocks: Value::Null,
            trace: Value::Null,
            replies: Default::default(),
            other: vec![],
            n: 0,
            epoch: Default::default(),
            log: Default::default(),
            beat: clock::Instant::now(),
            lag: 0,
            mute: false,
            starts: vec![],
            slept: vec![],
            holds: false,
            refuse: vec![],
            refuse_start: 0,
            refused: vec![],
            lost: None,
            cfg,
            line: (key, enc),
            extensions: Default::default(),
        })
    }
    fn ep(&self, s: &str) -> String {
        format!("w-{s}-{}", self.epoch.get(s).copied().unwrap_or(0))
    }
    async fn ev(&mut self, s: &str, body: Value) -> Result<()> {
        let q = self.seq.entry(s.into()).or_default();
        *q += 1;
        let q = *q;
        self.log
            .entry(s.into())
            .or_default()
            .push((q, body.clone()));
        let e = self.ep(s);
        send(&mut self.ws, json!({"type":"worker_event","session_id":s,"worker_epoch":e,"runtime_seq":q,"event":body})).await
    }
    // Handle everything that arrives within ms.
    async fn pump(&mut self, ms: u64) -> Result<()> {
        let end = clock::Instant::now() + Duration::from_millis(ms);
        loop {
            if self.beat.elapsed() > Duration::from_secs(5) {
                self.beat = clock::Instant::now();
                let beat = json!({"type":"heartbeat","sent_at_ms":Time.now().day_ms});
                self.ws.send(Message::Text(beat.to_string().into())).await?;
            }
            let v = if !self.defer_start && !self.late.is_empty() {
                self.late.remove(0)
            } else if self.orders != Some(0) && !self.held.is_empty() {
                self.held.remove(0)
            } else {
                let m = match clock::timeout_at(end, self.ws.next()).await {
                    Err(_) => return Ok(()),
                    Ok(m) => m.context("line closed")??,
                };
                if !m.is_text() {
                    continue;
                }
                serde_json::from_str::<Value>(m.to_text()?)?
            };
            let c = &v["command"];
            if let Some(event) = self.extensions.answer(c)? {
                if !event.is_null() {
                    let event = json!({"type":"event","event":event});
                    self.ws
                        .send(Message::Text(event.to_string().into()))
                        .await?;
                }
                continue;
            }
            if let Some(left) = &mut self.orders
                && c["command"] != "managed_call_reply"
            {
                let Some(less) = left.checked_sub(1) else {
                    self.held.push(v);
                    continue;
                };
                *left = less;
            }
            match c["command"].as_str() {
                Some("adapter_request") => {
                    let s = c["payload"]["session_id"].as_str().unwrap().to_owned();
                    let base = c["payload"]["base_session_id"].clone();
                    self.bases.insert(s.clone(), base);
                    let all = c["payload"]["include_uncommitted"].clone();
                    self.bases.insert(format!("{s} all"), all);
                    if let Some(why) = self.no_checkout {
                        let no = json!({"type":"event","event":{"event":"adapter_response","request_id":c["request_id"],"accepted":false,"detail":why}});
                        self.ws.send(Message::Text(no.to_string().into())).await?;
                        continue;
                    }
                    if self.defer_checkout && s != "n-a" {
                        self.unanswered.push((s, c["request_id"].clone()));
                        continue;
                    }
                    reply(
                        &mut self.ws,
                        c["request_id"].clone(),
                        &format!("/worktrees/{s}"),
                        true,
                    )
                    .await?;
                }
                Some("execution") => {
                    let action = &c["request"]["action"];
                    let response = match action["kind"].as_str() {
                        Some("prepare_managed_round") => {
                            let round = &action["round"];
                            let child = round["child_session_id"].as_str().unwrap();
                            self.rounds.push(round.clone());
                            if self.defer_checkout {
                                continue;
                            }
                            match self.no_checkout {
                                Some(code) => json!({"kind":"managed_round_refused","code":code}),
                                None => {
                                    json!({"kind":"managed_round","prepared":{"cwd":format!("/state/managed/{child}/workspace"),
                                    "input_revision":format!("r{}", self.rounds.len()),"head":"","index_tree":"","worktree_tree":"","files":[]}})
                                }
                            }
                        }
                        Some("preflight_managed_round") => {
                            json!({"kind":"managed_round_preflight","refused":self.preflight})
                        }
                        _ => {
                            let g = action["grant"].clone();
                            self.grants
                                .insert(g["parent_session_id"].as_str().unwrap().into(), g);
                            json!({"kind":"call_gateway"})
                        }
                    };
                    let ack = json!({"type":"event","event":{"event":"execution_response","request_id":c["request_id"],"response":response}});
                    self.ws.send(Message::Text(ack.to_string().into())).await?;
                }
                Some(
                    "observe_plugin_installation"
                    | "uninstall_plugin_step"
                    | "query_plugin_uninstall_step",
                ) => {
                    if let Some(event) = control::plugins::answer(c, &mut self.other) {
                        let event = json!({"type":"event","event":event});
                        self.ws
                            .send(Message::Text(event.to_string().into()))
                            .await?;
                    }
                }
                Some("managed_call_reply") => {
                    self.replies.insert(
                        c["request_id"].as_str().unwrap().into(),
                        c["response"].clone(),
                    );
                }
                Some("browser") => {
                    let (id, asked) = (c["request_id"].clone(), c["browser"].clone());
                    let event = if asked["kind"] == "navigate" {
                        json!({"event":"command_result","request_id":id,"accepted":false,"detail":"no"})
                    } else {
                        let of = &asked["instance"];
                        let account = (asked.get("account_id")).unwrap_or(&of["account_id"]);
                        let name = (asked.get("instance_id")).unwrap_or(&of["instance_id"]);
                        let name = name.as_str().unwrap_or_default();
                        let state = match asked["kind"].as_str() {
                            Some("query" | "hibernate") => "hibernated",
                            _ => "detached",
                        };
                        json!({"event":"browser","browser":{"kind":"state","request_id":id,"state":state,
                            "instance":{"account_id":account,"instance_id":name,"incarnation":u64::from(!name.is_empty())},
                            "network":"ipv4_only_v1","policy_variant":"guarded","profile_revision":3,"observed_at_ms":5}})
                    };
                    self.other.push(format!("browser {asked}"));
                    let event = json!({"type":"event","event":event});
                    self.ws
                        .send(Message::Text(event.to_string().into()))
                        .await?;
                }
                Some(k @ ("begin_native_login" | "cancel_login_request")) => {
                    self.other.push(format!("{k} {c}"));
                }
                _ => {}
            }
            if v["frame"]["type"] == "replay" {
                let s = v["frame"]["session_id"].as_str().unwrap().to_owned();
                let after = v["frame"]["after_runtime_seq"].as_u64().unwrap();
                if v["frame"]["worker_epoch"] == json!(self.ep(&s)) {
                    let e = self.ep(&s);
                    for (q, body) in self.log.get(&s).cloned().unwrap_or_default() {
                        if q > after {
                            send(&mut self.ws, json!({"type":"worker_event","session_id":s,"worker_epoch":e,"runtime_seq":q,"event":body})).await?;
                        }
                    }
                }
            }
            if v["frame"]["type"] == "core_command" {
                let c = v["frame"]["command"].clone();
                match c["command"].as_str().unwrap() {
                    "ensure_session" => {
                        let s = c["session"]["session_id"].as_str().unwrap().to_owned();
                        if self.defer_start && s != "n-a" {
                            self.late.push(v);
                            continue;
                        }
                        if self.lost == Some(s.as_str()) {
                            self.starts.push(c.clone());
                            continue;
                        }
                        if self.refuse_start > 0 && self.epoch.contains_key(&s) {
                            self.refuse_start -= 1;
                            self.refused.push((clock::Instant::now(), s.clone()));
                            let cwd = c["session"]["cwd"].as_str().unwrap_or_default();
                            let reason = format!(
                                "session workspace is outside this Machine's trusted roots: {cwd}"
                            );
                            self.refusal(&s, &format!("ensure:{s}"), &reason).await?;
                            continue;
                        }
                        *self.epoch.entry(s.clone()).or_default() += 1;
                        self.log.remove(&s);
                        self.starts.push(c.clone());
                        let preferences = c["session"]["initial_config_preferences"].as_object();
                        let mut w = worker_of(&c, if preferences.is_some() { 2 } else { 1 });
                        w["worker_epoch"] = json!(self.ep(&s));
                        send(&mut self.ws, json!({"type":"snapshot","worker":w})).await?;
                        self.seq.insert(s.clone(), 0);
                        if let Some(prefs) = preferences {
                            let options = prefs
                                .iter()
                                .map(|(id, value)| json!({"id":id,"currentValue":value}))
                                .collect::<Vec<_>>();
                            self.ev(&s, json!({"event":"config_options","options":options}))
                                .await?;
                        }
                        self.ev(&s, json!({"event":"status","state":"running"}))
                            .await?;
                        self.ev(&s, json!({"event":"agent_session_id","agent_session_id":format!("thread-{s}"),"materialized":true})).await?;
                    }
                    "prompt" => {
                        let s = c["session_id"].as_str().unwrap().to_owned();
                        let id = c["command_id"].as_str().unwrap().to_owned();
                        // Attachments stand before the text.
                        let text = c["content"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find_map(|block| block["text"].as_str())
                            .unwrap_or_default();
                        if text.starts_with("Call ") && !self.refuse.is_empty() {
                            let reason = self.refuse.remove(0);
                            self.refused.push((clock::Instant::now(), text.to_owned()));
                            self.refusal(&s, &id, reason).await?;
                            continue;
                        }
                        if c["content"][0]["_meta"]["cowboyDelegationGoal"].is_object() {
                            assert_eq!(c["cmid"], format!("initial:{s}"));
                        }
                        self.blocks = c["content"].clone();
                        self.trace = c["trace"].clone();
                        self.prompts.push((s.clone(), text.to_owned(), id.clone()));
                        if self.lag == u64::MAX {
                            continue;
                        }
                        if self.lag > 0 {
                            clock::sleep(Duration::from_millis(self.lag)).await;
                        }
                        if self.mute {
                            continue;
                        }
                        self.ev(
                            &s,
                            json!({"event":"turn_started","command_id":id,"turn_id":id}),
                        )
                        .await?;
                    }
                    "hibernate_session" => {
                        let s = c["session_id"].as_str().unwrap().to_owned();
                        if self.lost == Some(s.as_str()) {
                            let id = c["command_id"].as_str().unwrap().to_owned();
                            self.refusal(&s, &id, "session has no live worker").await?;
                            continue;
                        }
                        if !self.holds {
                            self.asleep(s).await?;
                        }
                    }
                    k => self.other.push(format!("{k} {c}")),
                }
            }
        }
    }
    async fn asleep(&mut self, s: String) -> Result<()> {
        let mut w = self.worker(&s)?;
        w["state"] = json!("exited");
        w["exit_detail"] = json!("hibernated");
        self.slept.push(s);
        send(&mut self.ws, json!({"type":"snapshot","worker":w})).await
    }
    async fn refusal(&mut self, s: &str, id: &str, reason: &str) -> Result<()> {
        send(&mut self.ws, json!({"type":"command_ack","command_id":id,"session_id":s,"accepted":false,"reason":reason})).await
    }
    /// The newest worker of this session as the Machine reports it.
    fn worker(&self, s: &str) -> Result<Value> {
        let start = self
            .starts
            .iter()
            .rfind(|c| c["session"]["session_id"] == s)
            .context("no worker")?;
        let mut w = worker_of(start, self.seq[s]);
        w["worker_epoch"] = json!(self.ep(s));
        Ok(w)
    }
    fn launched(&self) -> Vec<&str> {
        self.starts
            .iter()
            .filter_map(|c| c["session"]["session_id"].as_str())
            .collect()
    }
    async fn finish(&mut self, s: &str, reason: &str) -> Result<()> {
        let id = self
            .prompts
            .iter()
            .rev()
            .find(|p| p.0 == s)
            .context("no turn")?
            .2
            .clone();
        self.ev(
            s,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":reason}),
        )
        .await
    }
    async fn raw(&mut self, g: Value, action: Value) -> Result<Value> {
        self.n += 1;
        let id = format!("q{}", self.n);
        let f = json!({"type":"event","event":{"event":"managed_call","request_id":id,"grant":g,"action":action}});
        self.ws.send(Message::Text(f.to_string().into())).await?;
        for () in asking() {
            self.pump(25).await?;
            if let Some(r) = self.replies.remove(&id) {
                return Ok(r);
            }
        }
        anyhow::bail!("no reply")
    }
    async fn ask(&mut self, s: &str, op: &str, name: &str, args: Value) -> Result<Value> {
        let g = self.grants.get(s).context("no grant")?.clone();
        let mut a = invoke(name, args);
        if op.is_empty() {
            a.as_object_mut().unwrap().remove("operation");
        } else {
            a["operation"] = json!(op);
        }
        self.raw(g, a).await
    }
    /// A call beside the end of another, as an agent makes it. The service does
    /// not try again by itself: it says that nothing was started, and the same
    /// operation is accepted soon.
    async fn ask_again(&mut self, s: &str, op: &str, name: &str, args: Value) -> Result<Value> {
        let mut answer = self.ask(s, op, name, args.clone()).await?;
        for _ in 0..40 {
            if answer["error"]["code"] != "account_changed" {
                break;
            }
            ensure!(answer["error"]["admission"] == "not_submitted", "{answer}");
            self.pump(50).await?;
            answer = self.ask(s, op, name, args.clone()).await?;
        }
        Ok(answer)
    }
    async fn hist(&mut self, s: &str) -> Result<Value> {
        self.person(json!({"tag":"history","session":s})).await
    }
    async fn person(&mut self, body: Value) -> Result<Value> {
        api(&self.host, &body).await
    }
    async fn idle(&mut self, s: &str) -> Result<()> {
        awaited(async {
            while self.hist(s).await?["summary"]["activity"] != "idle" {
                self.pump(25).await?;
            }
            anyhow::Ok(())
        })
        .await
    }
    fn texts(&self, s: &str) -> Vec<&str> {
        self.prompts
            .iter()
            .filter(|p| p.0 == s)
            .map(|p| p.1.as_str())
            .collect()
    }
}
fn job(text: &str) -> Value {
    json!({"provider":"codex","title":"t","purpose":"task","text":text})
}
fn tasks() -> Option<Value> {
    Some(json!({"mode":"tasks"}))
}
async fn ready(root: &Path, tweak: impl Fn(&mut Value)) -> Result<Rig> {
    let mut r = Rig::new(root, tasks(), tweak).await?;
    r.person(create("n-a")).await?;
    r.until("no first prompt", |r| !r.prompts.is_empty())
        .await?;
    // Nothing else may follow it.
    r.pump(1500).await?;
    ensure!(r.texts("n-a") == ["keep"], "{:?} {:?}", r.prompts, r.other);
    Ok(r)
}
async fn blocked_by_notice(
    root: &Path,
    allowed: usize,
    tweak: impl Fn(&mut Value),
) -> Result<(Rig, String)> {
    let mut r = ready(root, tweak).await?;

    for n in 0..=allowed {
        r.finish("n-a", "EndTurn").await?;
        r.idle("n-a").await?;
        let a = r
            .ask_again(
                "n-a",
                &format!("op{n}"),
                "calls.start",
                job(&format!("work {n}")),
            )
            .await?;
        ensure!(a["state"] == "ok", "{n} {a}");
        let child = a["value"]["child"].as_str().unwrap().to_owned();
        r.until("child did not start", |r| !r.texts(&child).is_empty())
            .await?;
        let call = a["value"]["call"].as_str().context("no call")?;
        r.finish(&child, "EndTurn").await?;
        if n < allowed {
            r.until("missing notice", |r| r.texts("n-a").len() >= n + 2)
                .await?;
            ensure!(r.texts("n-a")[n + 1].contains(call));
            ensure!(r.texts(&child) == [format!("work {n}")]);
            continue;
        }
        // The gate keeps this notice owed, outside the parent's queue.
        // Wait for the actual debt, not silence from a slow child.
        awaited(async {
            loop {
                r.pump(25).await?;
                ensure!(r.texts("n-a").len() == n + 1, "notice passed the limit");
                let row = &r.hist(&child).await?["summary"]["call"];
                if row["id"] == call && row["state"] == "finished" {
                    ensure!(row["notice"] == "owed", "{row}");
                    return anyhow::Ok(());
                }
            }
        })
        .await
        .context("notice never owed")?;
        ensure!(r.texts(&child) == [format!("work {n}")]);
        return Ok((r, call.into()));
    }
    anyhow::bail!("limit was not reached")
}

async fn person_after(mut r: Rig, last: String, retry: bool) -> Result<()> {
    let count = r.texts("n-a").len();
    let notice = format!("notice:{last}");
    r.person(json!({"tag":"prompt","session":"n-a","operation":"human","text":"person"}))
        .await?;
    r.until("person did not arrive", |r| r.texts("n-a").len() > count)
        .await?;
    ensure!(
        r.texts("n-a")[count..] == ["person"],
        "a notice blocked the person"
    );
    let h = r.hist("n-a").await?;
    ensure!(
        !h["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["prompt"] == notice)
    );
    if retry {
        r.finish("n-a", "EndTurn").await?;
        r.until("notice did not follow person", |r| {
            r.texts("n-a").len() > count + 1
        })
        .await?;
        ensure!(r.texts("n-a").len() == count + 2 && r.texts("n-a")[count + 1].contains(&last));
    } else {
        r.person(json!({"tag":"withdraw","session":"n-a","operation":"drop","prompt":notice}))
            .await?;
    }
    r.host.stop().await
}
#[tasks::test]
#[ignore = "staged service"]
async fn person_passes_consecutive_notice_limit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (r, last) = blocked_by_notice(root.path(), 1, |v| {
        v["account"]["policy"]["alone"]["unasked_in_row"] = json!(1);
    })
    .await?;
    person_after(r, last, true).await
}

#[path = "notice_wakes.rs"]
mod wakes;

#[path = "everyday.rs"]
mod everyday;
#[path = "places.rs"]
mod places;
#[path = "stuck_places.rs"]
mod stuck_places;

// When does the notice of a normally running child leave?
#[tasks::test]
#[ignore = "staged service"]
async fn running_child_waits_for_real_end() -> Result<()> {
    for lag in [0, 50, 200, 1000] {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |_| {}).await?;
        r.finish("n-a", "EndTurn").await?;
        r.lag = lag;
        let a = r
            .ask("n-a", "one", "calls.start", job("child work"))
            .await?;
        let child = a["value"]["child"].as_str().unwrap().to_owned();
        r.pump(2500).await?;
        r.lag = 0;
        // The child runs, nothing ended.
        let early = r.texts("n-a").len();
        let state = r
            .ask("n-a", "x", "calls.get", json!({"call":a["value"]["call"]}))
            .await?["value"]["state"]
            .clone();
        r.finish(&child, "EndTurn").await?;
        r.pump(2500).await?;
        ensure!(state == "open" && early == 1, "premature notice");
        ensure!(r.texts("n-a").len() == 2 && r.texts("n-a")[1].contains("ended: finished"));
        r.host.stop().await?;
    }

    Ok(())
}

#[tasks::test]
#[ignore = "staged service"]
async fn person_passes_spent_notice_points() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (r, last) = blocked_by_notice(root.path(), 2, |v| {
        v["account"]["policy"]["alone"]["account"] = json!({"full":5,"back_ms":600000});
    })
    .await?;
    person_after(r, last, false).await
}

#[tasks::test]
#[ignore = "staged service"]
async fn tool_limit_refuses_new_work_but_preserves_the_original_receipt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut rig = ready(root.path(), |v| {
        v["agent_calls"]["limits"] = json!({"hourly":1})
    })
    .await?;
    let mut first = rig
        .ask("n-a", "first-call", "calls.start", job("one"))
        .await?;
    // Only before the child runs.
    first["value"].as_object_mut().unwrap().remove("reason");
    assert_eq!(first["state"], "ok", "{first}");
    // Startup changes the account fence. Wait for the first child to be
    // running so the second request reaches the hourly budget.
    let child = first["value"]["child"].as_str().context("child")?;
    awaited(async {
        while rig.texts(child).is_empty() {
            rig.pump(100).await?;
        }
        Result::<()>::Ok(())
    })
    .await?;
    assert_eq!(rig.texts(child), ["one"]);
    tool_refusal(
        &rig.ask("n-a", "second-call", "calls.start", job("two"))
            .await?,
    );
    let conflict = rig
        .ask("n-a", "first-call", "calls.start", job("different"))
        .await?;
    assert_eq!(
        conflict["error"],
        json!({"admission":"unknown","code":"check_original_receipt","message":r#"Check matrix_receipt with the original operation and domain calls before retrying. See matrix_read({help:"actions"})."#})
    );
    let replay = rig
        .ask("n-a", "first-call", "calls.start", job("one"))
        .await?;
    assert_eq!(replay["value"]["call"], first["value"]["call"]);
    let list = rig.ask("n-a", "list", "calls.list", json!({})).await?;
    assert_eq!(list["value"]["calls"], json!([first["value"]]), "{list}");
    rig.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn folder_trash_refuses_an_idle_caller_while_its_child_runs() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = Rig::new(root.path(), tasks(), |cfg| {
        for offer in ["folders", "trash", "folder_trash"] {
            cfg[offer] = json!(true);
        }
    })
    .await?;
    r.person(create("n-a")).await?;
    awaited(async {
        while r.texts("n-a").is_empty() {
            r.pump(50).await?;
        }
        anyhow::Ok(())
    })
    .await?;
    r.finish("n-a", "EndTurn").await?;
    awaited(async {
        while r.hist("n-a").await?["items"][0]["state"]["tag"] != "ended" {
            r.pump(25).await?;
        }
        anyhow::Ok(())
    })
    .await?;

    // File only the idle caller. A running turn in the folder would mask
    // the call guard even if the guard were removed.
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let path = "/v1/folders";
    for body in [
        json!({"operation":"one","change":{"tag":"create","id":"a","name":"One"}}),
        json!({"operation":"two","change":{"tag":"file","sessions":["n-a"],"folder":"a"}}),
    ] {
        let (status, text) = r
            .host
            .request(path, Some(&body.to_string()), &headers)
            .await?;
        assert_eq!(status, 200, "{text}");
    }
    let a = r
        .ask("n-a", "job", "calls.start", job("child work"))
        .await?;
    let child = a["value"]["child"].as_str().context("missing child")?;
    awaited(async {
        while r.texts(child).is_empty() {
            r.pump(50).await?;
        }
        anyhow::Ok(())
    })
    .await?;
    assert_eq!(r.hist("n-a").await?["summary"]["activity"], "idle");
    let before = r.host.request(path, None, &headers).await?;
    assert_eq!(before.0, 200);
    let body = json!({"operation":"move","change":{"tag":"folder_trash","id":"a","revision":2}});
    let (status, text) = r
        .host
        .request(path, Some(&body.to_string()), &headers)
        .await?;
    assert_eq!(status, 409, "{text}");
    assert_eq!(
        serde_json::from_str::<Value>(&text)?["reason"],
        "a call is running"
    );
    assert_eq!(r.host.request(path, None, &headers).await?, before);
    assert!(r.hist("n-a").await?["summary"]["trashed_ms"].is_null());
    let call = r
        .ask(
            "n-a",
            "read",
            "calls.get",
            json!({"call":a["value"]["call"]}),
        )
        .await?;
    assert_eq!(call["value"]["state"], "open", "{call}");
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn delivery_call_behind_a_starting_prompt() -> Result<()> {
    for lag in [0, 1000] {
        let root = tempfile::tempdir()?;
        let mut r = ready(root.path(), |_| {}).await?;
        r.finish("n-a", "EndTurn").await?;
        r.idle("n-a").await?;
        let a = r
            .ask("n-a", "one", "calls.start", job("child work"))
            .await?;
        let child = a["value"]["child"].as_str().unwrap().to_owned();
        r.until("the child did not start", |r| r.texts(&child).len() == 1)
            .await?;
        // The first call ends. The person then sends two prompts to the child.
        r.finish(&child, "EndTurn").await?;
        r.until("no notice of the first call", |r| r.texts("n-a").len() == 2)
            .await?;
        r.idle(&child).await?;
        for op in ["person1", "person2"] {
            r.say(&child, op).await?;
        }
        r.until("the person's first prompt did not start", |r| {
            r.texts(&child).len() == 2
        })
        .await?;
        r.finish("n-a", "EndTurn").await?;
        r.idle("n-a").await?;
        let b = r
            .ask_again(
                "n-a",
                "two",
                "calls.continue",
                json!({"call":a["value"]["call"],"text":"more work"}),
            )
            .await?;
        ensure!(b["state"] == "ok", "{b}");
        r.lag = lag;
        r.finish(&child, "EndTurn").await?;
        r.until("the person's second prompt did not start", |r| {
            r.texts(&child).len() == 3
        })
        .await?;
        // Time for a wrong end of the call that only waits behind it.
        r.pump(1500).await?;
        r.lag = 0;
        let state = r
            .ask("n-a", "x", "calls.get", json!({"call":b["value"]["call"]}))
            .await?["value"]
            .clone();
        assert_eq!(state["state"], "open");
        // Everything then goes well.
        r.finish(&child, "EndTurn").await?;
        r.until("the second call did not start", |r| {
            r.texts(&child).last() == Some(&"more work")
        })
        .await?;
        r.finish(&child, "EndTurn").await?;
        r.until("no notice of the second call", |r| {
            r.texts("n-a").len() == 3
        })
        .await?;
        r.finish("n-a", "EndTurn").await?;
        // Time for a second notice of the same call.
        r.pump(1500).await?;
        let state = r
            .ask("n-a", "x", "calls.get", json!({"call":b["value"]["call"]}))
            .await?["value"]
            .clone();
        assert_eq!(state["state"], "finished");
        let expected = format!(
            "Call {} ended: finished.",
            b["value"]["call"].as_str().unwrap()
        );
        assert_eq!(
            r.texts("n-a")
                .iter()
                .filter(|t| t.starts_with(&expected))
                .count(),
            1
        );
        r.host.stop().await?;
    }
    Ok(())
}

#[path = "call_upgrade.rs"]
mod upgrade;

#[path = "control.rs"]
mod control;

#[tasks::test]
#[ignore = "staged service"]
async fn worker_timings_follow_the_bound_prompt_without_text() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("collector");
    let listener = tokio::net::UnixListener::bind(&path)?;
    let mut r = ready(root.path(), |v| v["timings"] = json!(path)).await?;
    let mut context = r.trace["context"].clone();
    let parent = context["traceparent"]
        .as_str()
        .context("missing prompt trace")?
        .to_owned();
    let trace = &parent[3..35];
    context["traceparent"] = json!(format!("00-{trace}-123456789abcdef0-01"));
    let record = json!({"context":context,"parent_span_id":&parent[36..52],"stage":"worker_first_output",
        "started_ns":1_000_000,"duration_ns":3_000_000,"outcome":"ok"});
    let s = "n-a";
    let seq = r.seq[s] + 1;
    let epoch = r.ep(s);
    let event = json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"private output"}}});
    send(&mut r.ws,json!({"type":"worker_event","session_id":s,"worker_epoch":epoch,"runtime_seq":seq,"event":event,
        "diagnostics":[record,record]})).await?;
    let mut reports = String::new();
    awaited(async {
        while !reports.contains("cowboy.worker.first_output") {
            reports.push_str(&timing_batch(&listener).await?);
        }
        anyhow::Ok(())
    })
    .await?;
    for name in [
        "cowboy.machine.connect",
        "cowboy.controller.bind",
        "cowboy.worker.start",
        "cowboy.controller.delivery",
        "cowboy.controller.queue",
        "machine.line",
        "service.started",
        "service.version",
        trace,
    ] {
        ensure!(reports.contains(name), "missing {name}");
    }
    ensure!(reports.matches("cowboy.worker.first_output").count() == 1);
    ensure!(!reports.contains("private output") && !reports.contains("keep"));
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn waiting_checkout_reports_one_bind_during_streaming_and_disconnect() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("collector");
    let listener = tokio::net::UnixListener::bind(&path)?;
    let mut binds = Vec::new();
    let collect = async {
        loop {
            let batch = timing_batch(&listener).await?;
            let report: Value = serde_json::from_str(&batch)?;
            for resource in report["resourceLogs"].as_array().unwrap() {
                for row in resource["scopeLogs"][0]["logRecords"].as_array().unwrap() {
                    if row["eventName"] == "cowboy.controller.bind" {
                        let attr = |key: &str| {
                            row["attributes"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .find(|a| a["key"] == key)
                                .unwrap()["value"]["stringValue"]
                                .clone()
                        };
                        if attr("matrix.session.id") == "n-wait" {
                            binds.push(attr("outcome"));
                        }
                    }
                }
            }
        }
    };
    let exercise = async {
        let mut r = ready(root.path(), |v| v["timings"] = json!(path)).await?;
        r.defer_checkout = true;
        r.person(create("n-wait")).await?;
        r.pump(1200).await?;
        for _ in 0..24 {
            r.ev("n-a", json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"chunk"}}})).await?;
            r.pump(50).await?;
        }
        drop(r.ws);
        clock::sleep(Duration::from_secs(2)).await;
        r.host.stop().await
    };
    tokio::select! {
        result = collect => return result,
        result = exercise => result?,
    }
    assert_eq!(binds, [json!("waiting")]);
    Ok(())
}

async fn timing_batch(listener: &tokio::net::UnixListener) -> Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut socket, _) = listener.accept().await?;
    let mut buf = Vec::new();
    let report = loop {
        ensure!(socket.read_buf(&mut buf).await? > 0);
        if let Some((_, body)) = String::from_utf8_lossy(&buf).split_once("\r\n\r\n")
            && serde_json::from_str::<Value>(body).is_ok()
        {
            break body.to_string();
        }
    };
    socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
    Ok(report)
}
