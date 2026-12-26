//! Real session moves, turns, effect receipts and recovery. The binding owner
//! supplies its own tables independently. Only this fixture stands in for it.
use super::*;
use crate::{
    actor_ledger::{Authority, Connection, CoreTables, EffectClass, EffectOutcome, LedgerReads},
    server::session_actor::release::{Action, Candidate, Lane, Request, View, Worker},
    session_rows::Tx,
    store::{preferences::faults, session_marks::LeftOut},
};
use cowboy::session_binding::{Binding, Release, Stored};

#[cfg(target_os = "linux")]
mod crash;

const AUTH: Authority<'static> = Authority {
    owner_scope: SCOPE,
    device: "matrix.local-loopback",
    generation: 1,
};

struct Fixture;

impl CoreTables for Fixture {
    const NAME: &'static str = "session_fixture";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_session_fixture_binding(
            session_id TEXT PRIMARY KEY, revision INTEGER, version TEXT, digest TEXT,
            behavior TEXT, pending TEXT, worker TEXT, provider TEXT
        ) STRICT;
        INSERT INTO core_session_fixture_binding VALUES
            ('sess-1',0,'1.0.0','old','{}',NULL,'old','codex');
    "];
}

fn candidate() -> Release {
    Release {
        version: Some("2.0.0".into()),
        digest: Some("new".into()),
        behavior: Some(json!({"new":true})),
    }
}

impl Lane for Fixture {
    fn read(&self, db: &Connection, session: &str) -> Result<Option<View>> {
        let Some(part) = rows::generation(db, session)? else {
            return Ok(None);
        };
        let sql = "SELECT revision,version,digest,behavior,pending,worker,provider
            FROM core_session_fixture_binding WHERE session_id=?";
        let (revision, version, digest, behavior, pending, worker, provider) =
            db.query_row(sql, [session], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                    row.get(6)?,
                ))
            })?;
        let binding = Binding {
            agent_no: 1,
            release: Release {
                version,
                digest,
                behavior: Some(serde_json::from_str(&behavior)?),
            },
            auth_generation: Some(4),
            execution: None,
            cwd: "/tmp".into(),
            native_id: Some("saved".into()),
            colocated_failure: None,
            colocated_request: None,
            cleared_natives: None,
            reload_rollback: pending.as_deref().map(serde_json::from_str).transpose()?,
            auth_recovery: None,
            update_when_idle: None,
            mcp: None,
        };
        let worker = match worker.as_str() {
            "old" => Worker::Idle {
                epoch: "one".into(),
                version: "1.0.0".into(),
                digest: worker,
            },
            "new" => Worker::Idle {
                epoch: "two".into(),
                version: "2.0.0".into(),
                digest: worker,
            },
            _ => Worker::Absent,
        };
        Ok(Some(View {
            part,
            stored: Stored { revision, binding },
            machine: "local".into(),
            providers: vec![provider],
            worker,
            portable: true,
            named: false,
            candidate: Some(Candidate {
                release: candidate(),
                carried_login: None,
            }),
        }))
    }

    fn write(&self, tx: &Tx<'_>, session: &str, before: &View, next: &Binding) -> Result<()> {
        let revision = before.stored.revision;
        let release = &next.release;
        let pending = next.reload_rollback.as_ref().map(Value::to_string);
        let behavior = release.behavior.as_ref().unwrap().to_string();
        let n = tx.execute(
            "UPDATE core_session_fixture_binding SET revision=revision+1,version=?,
            digest=?,behavior=?,pending=? WHERE session_id=? AND revision=?",
            (
                &release.version,
                &release.digest,
                behavior,
                pending,
                session,
                revision,
            ),
        )?;
        assert_eq!(n, 1);
        faults::hit(&format!("inside binding {revision}"))
    }
}

async fn fixture() -> Desk {
    let desk = Desk::configured(Seed::default(), |actor| {
        actor.with_releases(Arc::new(Fixture))
    })
    .await;
    desk.host.ledger().install_core::<Fixture>().unwrap();
    desk
}

fn view(host: &Host) -> View {
    host.ledger()
        .read(|db| Fixture.read(db, S))
        .unwrap()
        .unwrap()
}

fn operation(host: &Host) -> String {
    let record = view(host).stored.binding.reload_rollback.unwrap();
    record["operation_id"].as_str().unwrap().to_owned()
}

async fn change(desk: &mut Desk, action: Action) -> Result<()> {
    let before = view(&desk.host);
    let request = Request {
        generation: desk.owned().unwrap(),
        part: before.part,
        revision: before.stored.revision,
        action,
    };
    desk.turn(Command::Release(Box::new(request))).await?;
    Ok(())
}

async fn set(desk: &Desk, sql: &'static str) -> Result<()> {
    desk.host
        .ledger()
        .core::<SessionTables, _>(WriteClass::Control, move |tx| {
            tx.execute(sql, [])?;
            Ok(())
        })
        .await
}

fn reload() -> Action {
    Action::Reload {
        version: "2.0.0".into(),
        digest: "new".into(),
    }
}

async fn attempt(desk: &mut Desk, op: &str) -> Result<()> {
    change(
        desk,
        Action::Attempt {
            operation: op.into(),
        },
    )
    .await
}

async fn undo(desk: &mut Desk, op: &str) -> Result<()> {
    change(
        desk,
        Action::Undo {
            operation: op.into(),
        },
    )
    .await
}

fn report(host: &Host, op: &str, refused: bool) -> Result<()> {
    let id = format!("{op}/stop");
    // Match dispatch_reported: the writer commits the attempt and permission
    // together before dispatch. A receipt always belongs to a later commit.
    let attempt = host.ledger().write(WriteClass::Control, move |home| {
        let effect = home.effect(AUTH, &id)?;
        assert_eq!(effect.class, EffectClass::Unverifiable);
        let attempt = home.start_attempt(&effect.attempt)?;
        home.mark_may_have_sent(&attempt)?;
        faults::hit("inside stop permission")?;
        Ok(attempt)
    })?;
    faults::hit("after stop permission")?;
    host.ledger().write(WriteClass::Control, move |home| {
        let id = &attempt.effect_id;
        let (outcome, payload) = if refused {
            (
                EffectOutcome::NotApplied,
                json!({"effectId":id,"outcome":"not_applied","result":{"refusedStop":id}}),
            )
        } else {
            (
                EffectOutcome::Applied,
                json!({"effectId":id,"outcome":"applied"}),
            )
        };
        home.complete_with_report(&attempt, outcome, 0, &serde_json::to_vec(&payload)?)
    })
}

#[tokio::test]
async fn offers_are_passive_and_dormant_pins_need_no_effect() -> Result<()> {
    let mut desk = fixture().await;
    desk.moves().to_actor(S).await?;
    let current = view(&desk.host);
    let offer = current.offer(&desk.state()).unwrap();
    assert_eq!(offer.version, "2.0.0");
    assert!(!offer.on_open && offer.automatic_after.is_none());
    let pin = Action::Pin {
        version: offer.version,
        digest: offer.digest,
    };
    assert!(change(&mut desk, pin.clone()).await.is_err());
    assert_eq!(view(&desk.host), current);
    set(
        &desk,
        "UPDATE core_session_fixture_binding SET worker='none'",
    )
    .await?;
    desk.give(
        Rule::StatusChanged {
            to: RuleStatus::Exited,
            reason: crate::matrix_session_rules::stop::Reason::Other,
            by_restart: false,
        },
        None,
    )
    .await?;
    change(&mut desk, pin).await?;
    let after = view(&desk.host);
    assert_eq!(after.stored.binding.release, candidate());
    assert_eq!(
        after.stored.binding.native_id,
        current.stored.binding.native_id
    );
    assert!(after.offer(&desk.state()).is_none());
    assert_eq!(desk.host.scalar("SELECT count(*) FROM effects"), 0);
    desk.end().await;
    Ok(())
}

#[tokio::test]
async fn claude_is_refused_even_in_history_and_no_stale_generation_can_act() -> Result<()> {
    let mut desk = fixture().await;
    desk.moves().to_actor(S).await?;
    let mut old = view(&desk.host);
    old.providers.push("claude-code".into());
    assert!(old.offer(&desk.state()).is_none());
    set(
        &desk,
        "UPDATE core_session_fixture_binding SET provider='claude-code'",
    )
    .await?;
    assert!(change(&mut desk, reload()).await.is_err());
    set(
        &desk,
        "UPDATE core_session_fixture_binding SET provider='codex'",
    )
    .await?;
    let stale = Request {
        generation: 1,
        part: 1,
        revision: 0,
        action: reload(),
    };
    desk.moves().to_hub(S).await?;
    desk.moves().to_actor(S).await?;
    assert!(desk.turn(Command::Release(Box::new(stale))).await.is_err());
    assert_eq!(view(&desk.host).stored.revision, 0);
    assert_eq!(desk.host.scalar("SELECT count(*) FROM effects"), 0);
    desk.end().await;
    Ok(())
}

#[tokio::test]
async fn owner_stop_survives_stop_over_until_explicit_undo() -> Result<()> {
    let mut desk = fixture().await;
    let before = desk.main().await;
    desk.moves().to_actor(S).await?;
    change(&mut desk, reload()).await?;
    assert_eq!(desk.state().status, RuleStatus::Starting);
    let op = operation(&desk.host);
    desk.give(Rule::AskStop { by: Origin::Owner }, None).await?;
    desk.give(Rule::StopOver, None).await?;
    assert!(attempt(&mut desk, &op).await.is_err());
    assert!(change(&mut desk, reload()).await.is_err());
    assert!(desk.moves().to_hub(S).await.is_err());
    assert_eq!(desk.host.scalar("SELECT count(*) FROM effects"), 0);
    undo(&mut desk, &op).await?;
    assert_eq!(desk.state().status, RuleStatus::Running);
    desk.moves().to_hub(S).await?;
    assert_eq!(desk.main().await, before);
    desk.end().await;
    Ok(())
}

#[tokio::test]
async fn exact_refusal_only_and_no_second_attempt_or_restart() -> Result<()> {
    let mut desk = fixture().await;
    desk.moves().to_actor(S).await?;
    let before = view(&desk.host);
    change(&mut desk, reload()).await?;
    let first = operation(&desk.host);
    attempt(&mut desk, &first).await?;
    assert!(attempt(&mut desk, &first).await.is_err());
    assert!(undo(&mut desk, &first).await.is_err());
    report(&desk.host, &first, true)?;
    desk.host.deliver_due().await?;
    undo(&mut desk, &first).await?;
    assert_eq!(view(&desk.host).stored.binding, before.stored.binding);

    change(&mut desk, reload()).await?;
    let second = operation(&desk.host);
    assert_ne!(first, second);
    assert!(undo(&mut desk, &first).await.is_err());
    attempt(&mut desk, &second).await?;
    let current = view(&desk.host);
    let stale = format!("{first}/stop");
    assert!(!current.may_stop(1, &stale));
    // A duplicate refusal of the first attempt arrives at the actor after
    // another attempt at the same release. It must propose no write at all.
    use crate::actor_runtime::{ActorCall, ActorInput, Delivered, RustActor};
    let input = ActorInput::Delivered(Delivered::Effect {
        payload: json!({
            "effectId":stale,"outcome":"not_applied","result":{"refusedStop":stale}
        }),
    });
    let call = ActorCall {
        actor: "session:sess-1",
        owner_scope: SCOPE,
        op_id: "late",
        now_ms: 0,
    };
    let actor = SessionActor::new(desk.host.cas().clone()).with_releases(Arc::new(Fixture));
    let known = desk
        .host
        .ledger()
        .read(|db| actor.facts(db, call, &input))?;
    let ignored = actor.apply(
        call,
        desk.host.actor_state(call.actor, SCOPE)?,
        input,
        known,
    )?;
    assert!(ignored.rows.is_none() && ignored.effects.is_empty() && ignored.state.is_none());
    assert!(current.may_stop(1, &format!("{second}/stop")));
    report(&desk.host, &second, false)?;
    desk.host.deliver_due().await?;
    assert!(undo(&mut desk, &second).await.is_err());
    let accept = Action::Accept { operation: second };
    assert!(change(&mut desk, accept.clone()).await.is_err());
    set(
        &desk,
        "UPDATE core_session_fixture_binding SET worker='new'",
    )
    .await?;
    change(&mut desk, accept).await?;
    let final_view = view(&desk.host);
    assert_eq!(final_view.stored.binding.release, candidate());
    assert!(final_view.stored.binding.reload_rollback.is_none());
    assert_eq!(desk.host.scalar("SELECT count(*) FROM effects"), 2);
    desk.end().await;
    Ok(())
}

#[tokio::test]
async fn an_older_main_store_cannot_supply_a_second_owner() -> Result<()> {
    let mut desk = fixture().await;
    let old = tempfile::tempdir()?;
    let path = old
        .path()
        .join("main.sqlite")
        .display()
        .to_string()
        .replace('\'', "''");
    desk.sql(&format!("VACUUM INTO '{path}'")).await;
    desk.moves().to_actor(S).await?;
    change(&mut desk, reload()).await?;
    let copy = store(old.path()).await;
    copy.settle_session_marks(Some(desk.directory().join("home")), None)
        .await?;
    assert!(matches!(
        copy.left_out_sessions().await?.get(S),
        Some(LeftOut::Unavailable(_))
    ));
    assert_eq!(view(&desk.host).stored.revision, 1);
    desk.end().await;
    Ok(())
}
