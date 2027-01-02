//! The real service with a scripted Machine for tests/slow-line. Not a gate test.
//! SLOW_ROOT holds the ledger. SLOW_SERVICE may name another build of the service.
use super::*;
use std::collections::{BTreeMap, BinaryHeap};
use std::{cmp::Reverse, time::Instant};

fn root() -> Result<PathBuf> {
    Ok(std::env::var("SLOW_ROOT")?.into())
}
fn binary() -> PathBuf {
    std::env::var("SLOW_SERVICE")
        .unwrap_or_else(|_| BIN.into())
        .into()
}
pub(super) fn relax(p: &mut account_authority::Policy) {
    if std::env::var("SLOW_ROOT").is_err() {
        return;
    }
    p.limits = account_authority::Limits {
        sessions_at_once: 64,
        turns_at_once: 32,
        starts_per_hour: 1000,
        sessions_kept: 10000,
    };
    let free = || account_authority::Points {
        full: 1000,
        back_ms: 1,
    };
    p.alone.account = free();
    p.alone.session = free();
    p.alone.unasked_in_row = 1000;
}
fn sign_in(root: &Path) -> Result<()> {
    let cfg: Value = serde_json::from_slice(&fs::read(root.join("settings.json"))?)?;
    fs::write(root.join("auth/persons").join(format!("{:x}", Sha256::digest(b"synthetic"))),
        json!({"issuer":cfg["signin"]["issuer"],"subject":"person","expires":Time.now().day_ms/1000+43_000}).to_string())?;
    Ok(())
}

/// SLOW_PROVIDER, or the one that the other measurements use.
fn provider() -> String {
    std::env::var("SLOW_PROVIDER").unwrap_or_else(|_| "codex".into())
}
/// SLOW_USED: how full a context is after each turn. Nine tenths of it were
/// read from the cache.
fn used(turns: u64) -> u64 {
    std::env::var("SLOW_USED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20_000 + turns)
}

struct Worker {
    launch: Value,
    epoch: String,
    seq: u64,
    log: Vec<(u64, Value)>,
    /// The open turn, its question, and how often its text was replaced.
    turn: Option<(Value, Option<String>)>,
    /// Work that goes on after the turn.
    background: usize,
}
/// What the Machine still has to say, by time.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Later(Instant, u64, String, String, String);

#[derive(Default)]
struct Peer {
    workers: BTreeMap<String, Worker>,
    later: BinaryHeap<Reverse<Later>>,
    count: u64,
    turns: u64,
    quick: bool,
    noise: u64,
}
impl Peer {
    fn state(&self, id: &str, state: &str) -> Value {
        let w = &self.workers[id];
        let mut v = snapshot(&json!({"session":w.launch}));
        v["worker_epoch"] = json!(w.epoch);
        v["generation"] = w.launch["generation"].clone();
        v["last_runtime_seq"] = json!(w.seq);
        v["state"] = json!(state);
        v["background_tasks"] = json!(w.background);
        v
    }
    async fn tell(&mut self, ws: &mut Socket, id: &str, body: Value) -> Result<()> {
        let w = self.workers.get_mut(id).context("no worker")?;
        w.seq += 1;
        let f = json!({"type":"worker_event","session_id":id,"worker_epoch":w.epoch,"runtime_seq":w.seq,"event":body});
        w.log.push((w.seq, f.clone()));
        send(ws, f).await
    }
    fn say(&mut self, id: &str, after: u64, body: &Value) {
        let Some((turn, _)) = &self.workers[id].turn else {
            return;
        };
        self.count += 1;
        let ms = if self.quick { 0 } else { after };
        self.later.push(Reverse(Later(
            Instant::now() + Duration::from_millis(ms),
            self.count,
            id.into(),
            turn.to_string(),
            body.to_string(),
        )));
    }
    /// Text that packs about as well as real English, never the same twice.
    fn prose(&mut self, count: u64) -> String {
        const WORDS: &str = "the module reads its callers before change and returns value when test fails because lock was held by another task so we move check into function that owns state then run suite again to see whether error remains in log file for line where parser expected token but found end of input this means buffer must be flushed after each write or reader waits until timeout without any hint about cause";
        let words: Vec<&str> = WORDS.split(' ').collect();
        let mut out = String::new();
        for _ in 0..count {
            self.noise = self
                .noise
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let pick = usize::try_from(self.noise >> 40).unwrap();
            out.push_str(words[pick % words.len()]);
            if pick % 11 == 0 {
                out.push_str(&format!(" `{:x}`", self.noise >> 50));
            }
            out.push(' ');
        }
        out
    }
    fn text(part: &str) -> Value {
        json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":part}}})
    }
    /// One turn as an agent makes it. The words of the prompt choose its kind.
    fn turn(&mut self, id: &str, cmd: &Value) {
        let t = cmd["command_id"].clone();
        let words = cmd["content"][0]["text"].as_str().unwrap_or("").to_owned();
        self.turns += 1;
        let ask = words
            .contains("may I")
            .then(|| format!("ask-{}", self.turns));
        self.workers.get_mut(id).unwrap().turn = Some((t.clone(), ask.clone()));
        self.say(
            id,
            0,
            &json!({"event":"turn_started","turn_id":t,"command_id":t}),
        );
        self.say(id, 0, &json!({"event":"update","cmid":t,"update":{"sessionUpdate":"user_message_chunk","content":cmd["content"][0]}}));
        if let Some(ask) = ask {
            return self.say(id, 300, &json!({"event":"permission_request","request_id":ask,"tool_call":{"toolCallId":t,"title":"cargo test","kind":"execute"},
                "options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"},{"optionId":"deny","name":"Reject","kind":"reject_once"}]}));
        }
        // It works until a person stops it.
        if words.contains("keep working") {
            return self.say(id, 300, &Self::text("Still at it. "));
        }
        // The worker goes away in the middle of this turn.
        if words.contains("die at work") {
            self.say(id, 300, &Self::text("It breaks off "));
            return self.say(
                id,
                600,
                &json!({"event":"status","state":"exited","detail":"killed"}),
            );
        }
        // A server that stays, and with "and wait" also work with an end.
        if words.contains("serve a page") {
            let task = |n: u32, kind: &str| json!({"entity_type":"terminal","task_id":n.to_string(),"status":"running","title":kind,"task_kind":kind});
            let mut tasks = vec![task(1, "daemon")];
            if words.contains("and wait") {
                tasks.push(task(2, "command"));
            }
            self.workers.get_mut(id).unwrap().background = tasks.len();
            self.say(
                id,
                100,
                &json!({"event":"update","update":{"sessionUpdate":"cowboy_worker_task_report",
                "report":{"source":"native_acp","owner":id,"fresh":true,"tasks":tasks}}}),
            );
        }
        let mut at = 300;
        if words.contains("work on") {
            for n in 0..12 {
                let call = format!("{}-{n}", self.turns);
                for part in 0..2 {
                    let prose = self.prose(55);
                    self.say(
                        id,
                        at,
                        &Self::text(&format!("Step {n}.{part} of turn {}. {prose}", self.turns)),
                    );
                }
                self.say(id, at, &json!({"event":"update","update":{"sessionUpdate":"tool_call","toolCallId":call,"title":format!("sed -n 1,200p src/file{n}.rs"),"kind":"execute","status":"in_progress","rawInput":{"command":"sed -n 1,200p src/file.rs"}}}));
                let output: String = (0..90).map(|_| self.prose(10) + "\n").collect();
                self.say(id, at, &json!({"event":"update","update":{"sessionUpdate":"tool_call_update","toolCallId":call,"status":"completed","content":[{"type":"content","content":{"type":"text","text":output}}]}}));
                at += 200;
            }
        }
        // "talk long" streams for a minute. Anything else answers in two seconds.
        // Its words carry the mark of the prompt, so no older answer looks like it.
        let mark: String = words
            .strip_prefix("mark")
            .map(|rest| rest.chars().take_while(char::is_ascii_digit).collect())
            .unwrap_or_default();
        let (parts, word) = if words.contains("talk long") {
            (1200, format!("flow{mark}x"))
        } else {
            (40, "word".to_owned())
        };
        self.say(
            id,
            at,
            &Self::text(&format!("ANSWER-{} begins. reply{mark} ", self.turns)),
        );
        for n in 0..parts {
            self.say(id, at + n * 50, &Self::text(&format!("{word}{n} ")));
        }
        at += parts * 50;
        self.say(
            id,
            at,
            &json!({"event":"context_usage","used":used(self.turns),"size":258_400}),
        );
        self.say(
            id,
            at,
            &json!({"event":"turn_ended","turn_id":t,"stop_reason":"EndTurn","usage":{
                "total_tokens":used(self.turns) + 40,"input_tokens":used(self.turns),
                "output_tokens":40,"cached_input_tokens":used(self.turns) / 10 * 9}}),
        );
    }
    async fn hear(&mut self, ws: &mut Socket, msg: &Value) -> Result<()> {
        let f = &msg["frame"];
        let named = f["session_id"].as_str().unwrap_or_default().to_owned();
        match f["type"].as_str() {
            Some("ack") => {
                if let Some(w) = self.workers.get_mut(&named) {
                    let to = f["runtime_seq"].as_u64().unwrap_or(0);
                    w.log.retain(|(n, _)| *n > to);
                }
            }
            Some("replay") => {
                let after = f["after_runtime_seq"].as_u64().unwrap_or(0);
                for (_, e) in self
                    .workers
                    .get(&named)
                    .iter()
                    .flat_map(|w| &w.log)
                    .filter(|(n, _)| *n > after)
                {
                    send(ws, e.clone()).await?;
                }
            }
            Some("core_command") => {
                let cmd = f["command"].clone();
                let id = cmd["session_id"]
                    .as_str()
                    .or(cmd["session"]["session_id"].as_str())
                    .unwrap_or_default()
                    .to_owned();
                let known = self.workers.contains_key(&id);
                println!("MACHINE {} {id} {}", millis(), cmd["command"]);
                // Which message it was, to count that each one runs once.
                let text = cmd["content"][0]["text"].as_str().unwrap_or("");
                if let Some(mark) = text.split(' ').next().filter(|t| t.starts_with("mark")) {
                    println!("prompt {mark} arrived");
                }
                match cmd["command"].as_str() {
                    // SLOW_NEVER names, by number, the one that cannot start.
                    Some("ensure_session")
                        if std::env::var("SLOW_NEVER")
                            .is_ok_and(|n| id == format!("n-t{n:0>7}")) =>
                    {
                        self.count += 1;
                        let worker = Worker {
                            launch: cmd["session"].clone(),
                            epoch: format!("w{}-{}", millis(), self.count),
                            seq: 0,
                            log: vec![],
                            turn: None,
                            background: 0,
                        };
                        self.workers.insert(id.clone(), worker);
                        let v = self.state(&id, "starting");
                        send(ws, json!({"type":"snapshot","worker":v})).await?;
                        self.tell(
                            ws,
                            &id,
                            json!({"event":"status","state":"crashed","detail":"no login"}),
                        )
                        .await?;
                        let v = self.state(&id, "crashed");
                        send(ws, json!({"type":"snapshot","worker":v})).await?;
                    }
                    Some("ensure_session") => {
                        self.count += 1;
                        let epoch = format!("w{}-{}", millis(), self.count);
                        self.workers.insert(
                            id.clone(),
                            Worker {
                                launch: cmd["session"].clone(),
                                epoch,
                                seq: 0,
                                log: vec![],
                                turn: None,
                                background: 0,
                            },
                        );
                        send(
                            ws,
                            json!({"type":"snapshot","worker":self.state(&id,"running")}),
                        )
                        .await?;
                        self.tell(ws, &id, json!({"event":"ready","agent_session_id":null}))
                            .await?;
                        self.tell(ws, &id, json!({"event":"agent_session_id","agent_session_id":format!("thread-{id}"),"materialized":true})).await?;
                    }
                    Some("prompt") if known => self.turn(&id, &cmd),
                    Some("permission") if known => {
                        let w = self.workers.get_mut(&id).unwrap();
                        if let Some((t, Some(ask))) = w.turn.clone() {
                            self.tell(ws, &id, json!({"event":"permission_resolved","request_id":ask,"option_id":cmd["option_id"]})).await?;
                            self.tell(ws, &id, Self::text("APPROVED and done.")).await?;
                            self.workers.get_mut(&id).unwrap().turn = None;
                            self.tell(
                                ws,
                                &id,
                                json!({"event":"turn_ended","turn_id":t,"stop_reason":"EndTurn"}),
                            )
                            .await?;
                        }
                    }
                    Some("cancel_turn") if known => {
                        if let Some((t, _)) = self.workers.get_mut(&id).unwrap().turn.take() {
                            self.tell(
                                ws,
                                &id,
                                json!({"event":"turn_ended","turn_id":t,"stop_reason":"cancelled"}),
                            )
                            .await?;
                        }
                    }
                    Some("hibernate_session" | "stop_session") if known => {
                        let mut v = self.state(&id, "exited");
                        v["exit_detail"] = json!("hibernated");
                        send(ws, json!({"type":"snapshot","worker":v})).await?;
                        self.workers.remove(&id);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }
    /// Listen and speak until `done`, or until the line ends.
    async fn run(
        &mut self,
        ws: &mut Socket,
        within: Duration,
        done: impl Fn(&Self) -> bool,
    ) -> Result<bool> {
        let end = Instant::now() + within;
        let mut beat = tokio::time::interval(Duration::from_secs(8));
        while !done(self) {
            ensure!(Instant::now() < end, "the scripted Machine waits too long");
            let due = self
                .later
                .peek()
                .map_or(Duration::from_millis(100), |Reverse(l)| {
                    l.0.saturating_duration_since(Instant::now())
                })
                .min(Duration::from_millis(100));
            tokio::select! {
                _ = beat.tick() => ws.send(Message::Text(json!({"type":"heartbeat","sent_at_ms":millis()}).to_string().into())).await?,
                line = ws.next() => match line {
                    Some(Ok(Message::Text(t))) => {
                        let msg = serde_json::from_str(&t)?;
                        self.hear(ws, &msg).await?;
                    }
                    Some(Ok(Message::Ping(bytes))) => {
                        if let Some(facts) = crate::floor::reply(&bytes)? {
                            ws.send(Message::Text(facts.into())).await?;
                        }
                    }
                    Some(Ok(_)) => {}
                    _ => return Ok(false),
                },
                () = tokio::time::sleep(due) => {}
            }
            while self
                .later
                .peek()
                .is_some_and(|Reverse(l)| l.0 <= Instant::now())
            {
                let Reverse(Later(_, _, id, turn, body)) = self.later.pop().unwrap();
                let open = self
                    .workers
                    .get(&id)
                    .and_then(|w| w.turn.as_ref())
                    .is_some_and(|(t, _)| serde_json::to_string(t).is_ok_and(|t| t == turn));
                if !open {
                    continue;
                }
                let body: Value = serde_json::from_str(&body)?;
                let ends = body["event"] == "turn_ended";
                let exits = body["event"] == "status" && body["state"] == "exited";
                if ends || exits {
                    self.workers.get_mut(&id).unwrap().turn = None;
                }
                self.tell(ws, &id, body).await?;
                if exits || (ends && self.workers[&id].background > 0) {
                    let v = self.state(&id, if exits { "exited" } else { "running" });
                    send(ws, json!({"type":"snapshot","worker":v})).await?;
                }
            }
        }
        Ok(true)
    }
    async fn dial(&mut self, host: &Process, key: &Path, enc: &str) -> Result<Socket> {
        let mut ws = dial(host, key, enc).await?;
        let mut fake = Machine::new(&Store::default(), None);
        for _ in 0..2 {
            let msg = read_any(&mut ws).await?;
            machine_link::Channel::control(&mut fake, &msg.to_string()).unwrap();
        }
        let mut inventory = frame("runtime");
        inventory["frame"]["controller_epoch"] = fake.sent()[0]["controller_epoch"].clone();
        inventory["frame"]["workers"] = json!(
            self.workers
                .keys()
                .map(|id| self.state(id, "running"))
                .collect::<Vec<_>>()
        );
        ws.send(Message::Text(inventory.to_string().into())).await?;
        Ok(ws)
    }
}
fn millis() -> u64 {
    Time.now().day_ms
}
async fn ask(host: &Process, body: &Value) -> Result<Value> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    for _ in 0..100 {
        let (code, text) = host
            .request(service::PATH, Some(&body.to_string()), &headers)
            .await?;
        // As the page does: the same command with the same number.
        if code == 409 && text.contains("retry with the same operation ID") {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        ensure!(code == 200, "{code} {text}");
        return Ok(serde_json::from_str(&text)?);
    }
    anyhow::bail!("busy {body}")
}

/// A small real ledger: SLOW_SESSIONS finished sessions of SLOW_PROMPTS prompts.
#[tokio::test]
#[ignore = "slow line stand"]
async fn seed() -> Result<()> {
    // Only for the stand. The other ignored tests run without it.
    let Ok(root) = root() else { return Ok(()) };
    fs::create_dir_all(&root)?;
    let session = PathBuf::from(std::env::var("SESSION_FIXTURE")?).canonicalize()?;
    let provider = provider();
    let cfg = initialize_account(&root, &provider, true, &binary(), &session)?;
    let mut config: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    config["signin"]["session_seconds"] = json!(43200);
    if provider == "antigravity" {
        config["floors"] = json!({"fixture":crate::floor::set(&root)?});
    }
    if let Ok(more) = std::env::var("SLOW_OFFERS") {
        let offers: serde_json::Map<String, Value> = serde_json::from_slice(&fs::read(more)?)?;
        config.as_object_mut().unwrap().extend(offers);
    }
    fs::write(&cfg, config.to_string())?;
    sign_in(&root)?;
    let host = Process::start_with(&cfg, &binary()).await?;
    let (key, enc) = enroll(&host, &root).await?;
    fs::write(
        root.join("machine"),
        json!({"key":key,"encryption":enc}).to_string(),
    )?;
    let mut peer = Peer {
        quick: true,
        ..Peer::default()
    };
    let mut ws = peer.dial(&host, &key, &enc).await?;
    let count = |name: &str, other: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(other)
    };
    let minute = Duration::from_secs(60);
    // SLOW_FAMILY: the later sessions carry out tasks of the first one.
    let family = |s: u64| {
        if s > 0 && std::env::var("SLOW_FAMILY").is_ok() {
            format!(
                "\n\n[Matrix delegation] task t{s}-demo from n-t0000000 (\"Plan\"); owned paths: as stated below\n\nDo it."
            )
        } else {
            String::new()
        }
    };
    for s in 0..count("SLOW_SESSIONS", 5) {
        let id = format!("n-t{s:07}");
        ask(&host, &json!({"tag":"create","session":id,"operation":format!("c-{s:07}"),"provider":provider,"first":format!("Please work on module {s} and repair the failing test.{}", family(s))})).await?;
        if std::env::var("SLOW_NEVER").is_ok_and(|n| n == s.to_string()) {
            let until = Instant::now() + Duration::from_secs(2);
            peer.run(&mut ws, minute, |_| Instant::now() > until)
                .await?;
            continue;
        }
        // Every fifth is as long as a day of work.
        for n in 0..count("SLOW_PROMPTS", if s % 5 == 4 { 28 } else { 15 }) {
            if n > 0 {
                ask(&host, &json!({"tag":"prompt","session":id,"operation":format!("p-{s:07}-{n:04}"),"text":format!("Now work on step {n}. {}", "Keep the interface as it is. ".repeat(10))})).await?;
            }
            let want = peer.turns + 1;
            ensure!(
                peer.run(&mut ws, minute, |p| p.turns >= want
                    && p.workers
                        .get(&id)
                        .is_some_and(|w| w.turn.is_none() && w.log.is_empty()))
                    .await?
            );
        }
        for n in 0..100 {
            let v = ask(&host, &json!({"tag":"history","session":id})).await?;
            let worker = &v["summary"]["worker"];
            if worker["state"] == "ended" {
                break;
            }
            if worker["state"] == "available" {
                // A conversation that a prompt alone wakes again was put to sleep.
                let end = if std::env::var_os("SLOW_USED").is_some() {
                    json!({"tag":"hibernate","operation":format!("end-{s}-{n}"),"session":id})
                } else {
                    json!({"tag":"end_worker","operation":format!("end-{s}-{n}"),"session":id,"attempt_id":worker["attempt_id"]})
                };
                let _ = ask(&host, &end).await;
            }
            let until = Instant::now() + Duration::from_millis(100);
            peer.run(&mut ws, minute, |_| Instant::now() > until)
                .await?;
        }
        println!("seeded {id}");
    }
    // The timers of the last turns still run. An old session has none left.
    let db = rusqlite::Connection::open_with_flags(
        &host.ledger,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let begin = Instant::now();
    while db.query_row(
        "SELECT count(*) FROM deliveries WHERE consumed IS NULL AND parked=0",
        [],
        |r| r.get::<_, u64>(0),
    )? > 0
        && begin.elapsed() < Duration::from_secs(900)
    {
        let until = Instant::now() + Duration::from_secs(1);
        peer.run(&mut ws, minute, |_| Instant::now() > until)
            .await?;
    }
    drop(db);
    host.stop().await
}

/// Serve the ledger until the file SLOW_ROOT/stop appears. The file
/// SLOW_ROOT/restart asks for a new process and goes when that answers.
#[tokio::test]
#[ignore = "slow line stand"]
async fn serve() -> Result<()> {
    let Ok(root) = root() else { return Ok(()) };
    let cfg = root.join("settings.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    config["page"] = json!(std::env::var("SLOW_PAGE")?);
    config["listen"] =
        json!(std::env::var("SLOW_LISTEN").unwrap_or_else(|_| "127.0.0.1:8081".into()));
    if let Ok(more) = std::env::var("SLOW_CONFIG") {
        let more: serde_json::Map<String, Value> = serde_json::from_str(&more)?;
        config.as_object_mut().unwrap().extend(more);
    }
    fs::write(&cfg, config.to_string())?;
    sign_in(&root)?;
    let machine: Value = serde_json::from_slice(&fs::read(root.join("machine"))?)?;
    let key = PathBuf::from(machine["key"].as_str().unwrap());
    let enc = machine["encryption"].as_str().unwrap().to_owned();
    if config["floors"].is_object() {
        crate::floor::set(&root)?;
    }
    let mut host = Process::start_with(&cfg, &binary()).await?;
    let mut peer = Peer::default();
    let mut ws = peer.dial(&host, &key, &enc).await?;
    // The person measures in the first session, so its agent runs again.
    // SLOW_RESUME names more sessions, by number.
    let more = std::env::var("SLOW_RESUME").unwrap_or_default();
    for n in std::iter::once("0").chain(more.split_whitespace()) {
        let id = format!("n-t{n:0>7}");
        println!(
            "{}",
            ask(
                &host,
                &json!({"tag":"resume","operation":format!("r-{n}-{}",millis()),"session":id})
            )
            .await?
        );
        peer.run(&mut ws, Duration::from_secs(20), |p| {
            p.workers.contains_key(&id)
        })
        .await?;
    }
    fs::write(root.join("ready"), "")?;
    let stop = root.join("stop");
    let day = Duration::from_secs(86_400);
    let again = root.join("restart");
    while !stop.exists() {
        let mut open = peer
            .run(&mut ws, day, |_| stop.exists() || again.exists())
            .await?;
        if again.exists() {
            host.stop().await?;
            host = Process::start_with(&cfg, &binary()).await?;
            fs::remove_file(&again)?;
            open = false;
        }
        if !open {
            ws = peer.dial(&host, &key, &enc).await?;
        }
    }
    host.stop().await
}
