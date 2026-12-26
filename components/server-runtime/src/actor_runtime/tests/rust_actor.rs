//! Rust actors beside a Pack, over a real ledger.
use super::*;
use crate::actor_ledger::{
    Connection, CoreMessage, CoreSent, CoreTables, DeliveryCounts, EffectClass,
};
use futures::future::BoxFuture;
use serde::Deserialize;
use tokio::sync::watch;

/// Adds numbers up, and keeps each command as a Core row.
struct Tally;

#[derive(Debug, Default, Deserialize, Serialize)]
struct Total {
    sum: i64,
    heard: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Command {
    Add(i64),
    AddTwice(i64),
    Look,
    Tell(String),
    Send(String),
    /// Whoever hears this says it back.
    Echo(String),
    SendAs(String),
    Remind(i64),
    Panic,
}

struct Rows;

impl CoreTables for Rows {
    const NAME: &'static str = "tally";
    const STEPS: &'static [&'static str] = &[
        "CREATE TABLE core_tally_rows (receipt INTEGER PRIMARY KEY, n INTEGER NOT NULL UNIQUE) STRICT",
    ];
}

impl RustActor for Tally {
    const COMPONENT: &'static str = "tally";
    const PREFIX: &'static str = "tally:";
    type State = Total;
    type Command = Command;
    type Facts = i64;
    type Reply = i64;

    fn facts(&self, db: &Connection, _: ActorCall<'_>, _: &ActorInput<Command>) -> Result<i64> {
        Ok(db.query_row("SELECT count(*) FROM core_tally_rows", [], |r| r.get(0))?)
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Total>,
        input: ActorInput<Command>,
        rows: i64,
    ) -> Result<Decision<Total, i64>> {
        let mut total = state.unwrap_or_default();
        let add = |mut total: Total, n: i64| {
            total.sum += n;
            let sum = total.sum;
            let mut decision = Decision::change(total, sum);
            decision.rows = Some(Box::new(move |home, receipt| {
                let id = receipt.id;
                home.core::<Rows, _>(|tx| {
                    tx.execute("INSERT INTO core_tally_rows VALUES(?,?)", [id, n])?;
                    Ok(())
                })
            }));
            decision
        };
        Ok(match input {
            ActorInput::Command(Command::Add(n)) => {
                anyhow::ensure!(n > 0, "only upwards");
                add(total, n)
            }
            ActorInput::Command(Command::AddTwice(n)) => add(total, 2 * n),
            ActorInput::Command(Command::Look) => Decision::keep(rows),
            ActorInput::Command(Command::Tell(recipient)) => {
                let mut decision = Decision::keep(0);
                decision.messages.push((recipient, json!("hello")));
                decision
            }
            ActorInput::Command(Command::Echo(recipient)) => {
                let mut decision = Decision::keep(0);
                decision.messages.push((recipient, json!("echo")));
                decision
            }
            ActorInput::Delivered(Delivered::Message { from, payload }) if payload == "echo" => {
                let mut decision = Decision::keep(0);
                decision.messages.push((from, payload));
                decision
            }
            ActorInput::Command(Command::Send(kind)) => {
                let mut decision = Decision::keep(0);
                decision.effects.push(NewEffect {
                    effect_id: format!("tally/{}/send", call.op_id),
                    class: EffectClass::Unverifiable,
                    payload: json!({"kind": kind}),
                });
                decision
            }
            ActorInput::Command(Command::SendAs(effect_id)) => {
                let mut decision = add(total, 1);
                decision.effects.push(NewEffect {
                    effect_id,
                    class: EffectClass::Unverifiable,
                    payload: json!({}),
                });
                decision
            }
            ActorInput::Command(Command::Remind(after)) => {
                let mut decision = Decision::keep(0);
                decision.wakes.push((call.now_ms + after, json!("due")));
                decision
            }
            ActorInput::Command(Command::Panic) => panic!("a bug in the rules"),
            ActorInput::Delivered(Delivered::Message { payload, .. }) if payload == "poison" => {
                panic!("a bug in the rules")
            }
            ActorInput::Delivered(delivered) => {
                total.heard.push(match delivered {
                    Delivered::Message { from, payload } => format!("{from}: {payload}"),
                    Delivered::Wake { payload, .. } => format!("wake: {payload}"),
                    Delivered::Effect { payload } => format!("effect: {}", payload["outcome"]),
                    Delivered::Undelivered { recipient, .. } => format!("lost: {recipient}"),
                });
                Decision::change(total, 0)
            }
        })
    }
}

pub(super) async fn tally(path: &Path) -> Result<Arc<Host>> {
    let host = open(path).await?.with_rust_actor(Tally);
    host.ledger().install_core::<Rows>()?;
    Ok(Arc::new(host))
}

fn command<'a>(host: &Host, actor: &'a str, op_id: &'a str, input: Value) -> Turn<'a> {
    Turn {
        component: Some("tally"),
        input,
        ..request(host.ledger().epoch(), actor, op_id, 0)
    }
}

async fn ask(host: &Host, actor: &str, op: &str, input: Value) -> Result<TurnOutcome> {
    host.turn_reply(&command(host, actor, op, input), None)
        .await
}

/// The two answer each other from now on, without an end.
pub(super) async fn echoes(host: &Host, one: &str, other: &str) -> Result<()> {
    ask(host, one, "echo", json!({"echo": other})).await?;
    Ok(())
}

fn heard(host: &Host, actor: &str) -> Value {
    let state = host.actor_state(actor, AUTH.owner_scope).unwrap();
    state.unwrap_or_default()["heard"].clone()
}

#[tokio::test]
async fn a_command_answers_once_and_its_state_survives_a_restart() -> Result<()> {
    let dir = tempdir()?;
    let host = tally(dir.path()).await?;
    assert_eq!(
        ask(&host, "tally:a", "1", json!({"add":2})).await?.reply,
        Some(json!(2))
    );
    let second = ask(&host, "tally:a", "2", json!({"add":3})).await?;
    assert_eq!((second.receipt.revision, second.reply), (2, Some(json!(5))));
    let again = ask(&host, "tally:a", "2", json!({"add":3})).await?;
    assert_eq!(
        (again.receipt.id, again.receipt.replay),
        (second.receipt.id, true)
    );
    assert_eq!(again.reply, None);
    let other = ask(&host, "tally:a", "2", json!({"add":4})).await;
    assert_eq!(other.err().unwrap().to_string(), "operation conflict");
    host.shutdown().await?;
    drop(host);

    let host = tally(dir.path()).await?;
    assert_eq!(
        ask(&host, "tally:a", "3", json!({"add":1})).await?.reply,
        Some(json!(6))
    );
    assert_eq!(
        ask(&host, "tally:b", "4", json!("look")).await?.reply,
        Some(json!(3))
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_refusal_a_panic_or_a_failed_row_writes_nothing() -> Result<()> {
    let dir = tempdir()?;
    let host = tally(dir.path()).await?;
    ask(&host, "tally:a", "1", json!({"add":2})).await?;
    for (input, reason) in [
        (json!({"add":-1}), "only upwards"),
        (json!("panic"), "actor panicked"),
        (json!({"unknown":1}), "invalid command"),
        // Its row repeats a number, which only the commit can see.
        (
            json!({"addTwice":1}),
            "UNIQUE constraint failed: core_tally_rows.n",
        ),
    ] {
        let error = ask(&host, "tally:a", "2", input).await.err().unwrap();
        assert_eq!(error.to_string(), reason);
    }
    assert_eq!(host.scalar("SELECT count(*) FROM core_tally_rows"), 1);
    // The refused operation is free, and the actor goes on.
    let next = ask(&host, "tally:a", "2", json!({"add":5})).await?;
    assert_eq!((next.receipt.revision, next.reply), (2, Some(json!(7))));

    // The caller's rows share the commit with the actor's own.
    let refuse: CoreRows = Box::new(|_, _| anyhow::bail!("caller refused"));
    let turn = command(&host, "tally:a", "3", json!({"add":9}));
    let error = host.turn_reply(&turn, Some(refuse)).await.err().unwrap();
    assert_eq!(error.to_string(), "caller refused");
    assert_eq!(host.scalar("SELECT count(*) FROM core_tally_rows"), 2);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn an_unreadable_state_is_refused_and_kept() -> Result<()> {
    let dir = tempdir()?;
    let host = tally(dir.path()).await?;
    ask(&host, "tally:a", "1", json!({"add":2})).await?;
    host.ledger().write(WriteClass::Control, |home| {
        // As a newer release could have left it.
        let state = r#"{"state":{"sum":"two"},"atMs":0,"opId":"x"}"#;
        home.db()
            .execute("UPDATE actors SET state=?", [state.as_bytes()])?;
        Ok(())
    })?;
    let error = ask(&host, "tally:a", "2", json!({"add":1}))
        .await
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "unreadable actor state");
    assert_eq!(
        host.actor_state("tally:a", AUTH.owner_scope)?,
        Some(json!({"sum":"two"}))
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn names_decide_who_evaluates_an_actor() -> Result<()> {
    let dir = tempdir()?;
    let host = tally(dir.path()).await?;
    let epoch = host.ledger().epoch();
    // Neither an unnamed turn nor another component takes a Rust actor's name.
    let mut turn = request(epoch, "tally:a", "op", 0);
    for component in [None, Some("default")] {
        turn.component = component;
        let error = host.turn(&turn).await.unwrap_err();
        assert_eq!(error.to_string(), "component mismatch");
    }
    let foreign = ask(&host, "actor", "op", json!({"add":1})).await;
    assert_eq!(foreign.err().unwrap().to_string(), "component mismatch");
    // A command cannot claim to come from the queue.
    let forged = json!({"type":"matrix.message","from":"x","payload":1});
    assert!(ask(&host, "tally:a", "op", forged).await.is_err());

    // Core reaches a new Rust actor by its name.
    say(&host, "tally:new", "hi").await?;
    assert_eq!(host.deliver_due().await?, 1);
    assert_eq!(heard(&host, "tally:new"), json!(["matrix.core: \"hi\""]));
    host.shutdown().await?;
    Ok(())
}

/// A message to the Rust actor `recipient`.
async fn say(host: &Host, recipient: &'static str, text: &'static str) -> Result<()> {
    let ledger = host.ledger();
    let send = ledger.core::<Rows, _>(WriteClass::Control, move |tx| {
        tx.send(&CoreMessage {
            owner_scope: AUTH.owner_scope,
            component: Tally::COMPONENT,
            recipient,
            payload: json!(text).to_string().as_bytes(),
        })
    });
    assert_eq!(send.await?, CoreSent::Queued);
    Ok(())
}

/// Not even to one that this Home does not run.
#[tokio::test]
async fn a_pack_sends_nothing_to_a_rust_actor() -> Result<()> {
    let dir = tempdir()?;
    let host = tally(dir.path()).await?;
    ask(&host, "tally:a", "1", json!({"add":1})).await?;
    let before = host.scalar("SELECT count(*) FROM log");
    let mut turn = request(host.ledger().epoch(), "actor", "op", 0);
    for recipient in [
        "tally:a",
        "session:s",
        "notices:s",
        "call:c",
        "approvals:s",
        "task:t",
        "workflow:w",
        "library",
        "catalog:c",
        "principal:p",
    ] {
        turn.input["messages"] =
            json!([{"recipient":"next","payload":1},{"recipient":recipient,"payload":1}]);
        let error = host.turn(&turn).await.unwrap_err();
        assert_eq!(error.to_string(), "recipient not for a Pack", "{recipient}");
    }
    assert_eq!(host.scalar("SELECT count(*) FROM log"), before);
    assert_eq!(host.scalar("SELECT count(*) FROM deliveries"), 0);
    // Packs still reach each other.
    turn.input["messages"] = json!([{"recipient":"swarm:s","payload":1}]);
    host.turn(&turn).await?;
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn messages_wakes_and_undelivered_mail_reach_a_rust_actor() -> Result<()> {
    let dir = tempdir()?;
    let host = tally(dir.path()).await?;
    host.replay_journal(RecoveryEvidence {
        deleted: &["tally:gone"],
        revoked: &[],
    })?;
    ask(&host, "tally:a", "1", json!({"tell":"tally:b"})).await?;
    ask(&host, "tally:a", "2", json!({"tell":"tally:gone"})).await?;
    ask(&host, "tally:a", "3", json!({"remind":0})).await?;
    host.deliver_all().await?;
    assert_eq!(heard(&host, "tally:b"), json!(["tally:a: \"hello\""]));
    assert_eq!(
        heard(&host, "tally:a"),
        json!(["lost: tally:gone", "wake: \"due\""])
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_message_that_panics_counts_as_failed_and_is_parked() -> Result<()> {
    let dir = tempdir()?;
    let host = tally(dir.path()).await?;
    say(&host, "tally:a", "poison").await?;
    host.ledger().write(WriteClass::Control, |home| {
        home.delivery_failed(1, super::super::driver::MAX_ATTEMPTS - 1, 0, false, "again")
    })?;
    assert_eq!(host.deliver_due().await?, 1);
    let parked = host.parked_deliveries(10)?;
    assert_eq!(parked.len(), 1);
    assert_eq!(parked[0].error.as_deref(), Some("actor panicked"));
    let counts = host.diagnostics()?.deliveries;
    assert_eq!(
        counts,
        DeliveryCounts {
            pending: 0,
            parked: 1
        }
    );
    host.shutdown().await?;
    Ok(())
}

struct Applied(Arc<Mutex<Vec<String>>>);

impl EffectHandler for Applied {
    fn sends_prompt(&self) -> bool {
        false
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            self.0.lock().push(request.effect_id);
            Ok(EffectReply {
                outcome: EffectOutcome::Applied,
                actual_minor: 0,
                result: Value::Null,
            })
        })
    }
}

#[tokio::test]
async fn an_effect_of_a_rust_actor_runs_once_and_reports_back() -> Result<()> {
    let dir = tempdir()?;
    let host = tally(dir.path()).await?;
    ask(&host, "tally:a", "1", json!({"send":"mail"})).await?;
    ask(&host, "tally:a", "1", json!({"send":"mail"})).await?;
    let sent = Arc::<Mutex<Vec<String>>>::default();
    let handlers = EffectHandlers::default().with("tally", "mail", Applied(sent.clone()));
    let (stop, stopped) = watch::channel(false);
    let effects = tokio::spawn(host.clone().run_effects(handlers, stopped));
    let reported = async {
        while host.deliver_due().await? == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        anyhow::Ok(())
    };
    tokio::time::timeout(Duration::from_secs(20), reported).await??;
    stop.send_replace(true);
    effects.await?;
    assert_eq!(*sent.lock(), ["tally/1/send"]);
    assert_eq!(heard(&host, "tally:a").as_array().map(Vec::len), Some(1));
    host.shutdown().await?;
    Ok(())
}

/// Every effect has one key in the ledger, whoever asks for it.
#[tokio::test]
async fn a_pack_cannot_take_the_effect_id_of_a_rust_actor() -> Result<()> {
    let dir = tempdir()?;
    let host = tally(dir.path()).await?;
    let effect = |id: &str| {
        let mut turn = request(host.ledger().epoch(), "actor", "op", 0);
        turn.input["effects"] =
            json!([{"effectId": id, "class": "idempotent", "payload": {"kind": "mail"}}]);
        turn
    };
    for id in [
        "tally/1/send",
        "session/s/prompt/1/1",
        "command/c/start",
        "push/op",
        "session-create:r",
    ] {
        let error = host.turn(&effect(id)).await.unwrap_err();
        assert_eq!(error.to_string(), "effect ID not for a Pack", "{id}");
    }
    assert_eq!(host.scalar("SELECT count(*) FROM log"), 0);
    // The IDs of the Packs in use.
    for (nth, id) in [
        "auto-1:due:5",
        "arun-1:start",
        "arun-1:push:failed:0a",
        "swarm-0a:start:m1",
        "matrix.wake.1.7:stop:m1",
        "sw-1:wake:3",
        "sessions/1",
    ]
    .into_iter()
    .enumerate()
    {
        let (actor, op) = (format!("pack-{nth}"), format!("op-{nth}"));
        let mut turn = effect(id);
        (turn.actor, turn.op_id) = (&actor, &op);
        (turn.input["actorId"], turn.input["opId"]) = (json!(actor), json!(op));
        host.turn(&turn).await?;
    }
    ask(&host, "tally:a", "1", json!({"send":"mail"})).await?;
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_rust_actor_needs_no_pack() -> Result<()> {
    let dir = tempdir()?;
    let writer = HomeWriter::open(dir.path(), 10, 1024, Startup::Live, EMPTY)?;
    let admission = TurnAdmission::new(
        "example.com",
        "https://example.com",
        vec![fixtures::owner_key()],
        NetmapFloorState::default(),
        |_| Ok(()),
    )?;
    let host = Host::new(
        writer,
        admission,
        Backend(Arc::default()),
        0,
        Executor::default(),
    )
    .with_rust_actor(Tally);
    host.ledger().install_core::<Rows>()?;
    assert_eq!(
        ask(&host, "tally:a", "1", json!({"add":1})).await?.reply,
        Some(json!(1))
    );
    host.shutdown().await?;
    Ok(())
}

/// Packs may use every effect ID that `names` does not list.
#[tokio::test]
async fn a_rust_actor_uses_listed_effect_ids_only() -> Result<()> {
    let dir = tempdir()?;
    let host = tally(dir.path()).await?;
    let send = |id: &str| json!({"sendAs": id});
    for (n, id) in ["other/1", "tally", "swarm-1:start", " tally/1", ""]
        .into_iter()
        .enumerate()
    {
        let said = ask(&host, "tally:a", &format!("no-{n}"), send(id)).await;
        let error = said.err().expect(id).to_string();
        assert_eq!(error, "`names` does not list this effect ID", "{id}");
    }
    // Nothing of such a turn stays.
    for table in ["effects", "core_tally_rows", "log"] {
        let rows = host.scalar(&format!("SELECT count(*) FROM {table}"));
        assert_eq!(rows, 0, "{table}");
    }
    ask(&host, "tally:a", "yes", send("tally/1")).await?;
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 1);
    host.shutdown().await?;
    Ok(())
}
