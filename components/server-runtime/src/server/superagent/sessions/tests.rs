//! The fixture installs the session actor without its optional Hub.
use super::{intake::Intake, *};
use crate::{
    actor_ledger::{Authority, EffectOutcome},
    actor_runtime::{
        CrashPoint, DispatchReceipt,
        tests::{Host, open, request},
    },
    matrix_session_rules::{
        Status,
        session::{Context, Identity, Kind, New, Settings, Text as Given},
        stop,
    },
    server::session_actor::SessionActor,
    session_rows::SessionTables,
};
use serde_json::json;
use std::path::Path;

const AUTH: Authority<'static> = Authority {
    owner_scope: "owner/session",
    device: "matrix.local-loopback",
    generation: 1,
};

fn meta(id: &str) -> SessionMeta {
    let mut meta: SessionMeta = serde_json::from_value(json!({
        "id":id, "provider":"codex","cwd":"/tmp","title":"test","status":"running","origin":"web",
    }))
    .unwrap();
    meta.owner_user_id = Some("owner".into());
    meta.trigger = Some(crate::core::TriggerSessionMeta {
        kind: "incident".into(),
        source: "test".into(),
        correlation_key: Some("incident".into()),
        outcome: "running".into(),
        settled_at_ms: None,
        auto_trash_at_ms: None,
    });
    meta
}

fn member(meta: &SessionMeta) -> Member<'_> {
    Member {
        meta,
        generation: 1,
        facts: ActorFacts {
            open: true,
            unread: false,
            context: Context::Open,
        },
    }
}

async fn host_at(path: &Path) -> Result<Host> {
    let host = open(path).await?;
    let actor = SessionActor::new(host.cas().clone());
    host.ledger().install_core::<SessionTables>()?;
    Ok(host.with_rust_actor(actor))
}

async fn command(host: &Host, id: &str, op: &str, cmd: Command) -> Result<()> {
    let actor = format!("session:{id}");
    let op = format!("session/{id}/{op}");
    let turn = Turn {
        component: Some("session"),
        source: session_actor::source(&cmd),
        input: serde_json::to_value(cmd)?,
        ..request(host.ledger().epoch(), &actor, &op, 0)
    };
    host.turn_reply(&turn, None).await?;
    Ok(())
}

async fn setup(path: &Path) -> Result<Host> {
    let host = host_at(path).await?;
    for id in ["a", "b"] {
        command(
            &host,
            id,
            "begin",
            Command::Begin {
                identity: Identity::default(),
                status: Status::Running,
                settings: Settings::default(),
            },
        )
        .await?;
    }
    Ok(host)
}

fn decide(rule: Rule) -> Command {
    Command::Decide {
        rule,
        open: false,
        unread: false,
        context: Context::Open,
        text: None,
        request: None,
        again: false,
    }
}

fn api(
    host: &Host,
) -> Sessions<'_, crate::actor_runtime::tests::Backend, crate::actor_runtime::tests::Executor> {
    Sessions {
        host,
        scope: AUTH.owner_scope,
    }
}

#[tokio::test]
async fn trigger_actor_pair_is_rechecked_in_the_effect_commit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    let sessions = api(&host);
    let (a, b) = (meta("a"), meta("b"));
    let context = DispatchContext {
        owner: "owner".into(),
        coordinator: "a".into(),
        worker: "b".into(),
        revision: 1,
        evidence: "turn".into(),
        follow_up: false,
    };
    let mut wrong = b.clone();
    wrong.owner_user_id = Some("other".into());
    assert!(sessions.pair(member(&a), member(&wrong), &context).is_err());
    wrong = b.clone();
    wrong.provider = "claude-code".into();
    assert!(sessions.read(member(&wrong)).is_err());
    assert!(sessions.pair(member(&a), member(&wrong), &context).is_err());
    let (target, peer) = sessions.pair(member(&a), member(&b), &context)?;
    command(&host, "b", "pause", decide(Rule::Pause { on: true })).await?;
    let result = sessions
        .supervise(target, peer, context.clone(), "op", "hello".into())
        .await;
    assert!(result.is_err());
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 0);
    assert!(sessions.pair(member(&a), member(&b), &context).is_err());
    command(&host, "b", "resume", decide(Rule::Pause { on: false })).await?;
    let (target, peer) = sessions.pair(member(&a), member(&b), &context)?;
    let sent = sessions
        .supervise(target, peer, context.clone(), "op", "hello".into())
        .await?;
    let Some(Reply::Done {
        sent: Some(epoch), ..
    }) = sent
    else {
        panic!("expected send")
    };
    let cmid = format!("{PROMPT_PREFIX}op");
    assert!(sessions.current(member(&a), epoch, Some(&cmid), Some((member(&b), &context)))?);
    command(&host, "b", "pause-again", decide(Rule::Pause { on: true })).await?;
    assert!(!sessions.current(member(&a), epoch, Some(&cmid), Some((member(&b), &context)))?);
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 1);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn trigger_actor_stop_invalidates_intake_and_a_reserved_drain() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    let sessions = api(&host);
    let a = meta("a");
    let before = sessions.read(member(&a))?;
    let mut queued = decide(Rule::Submit {
        new: New {
            id: "head".into(),
            cmid: Some("queued".into()),
            kind: Kind::Prompt,
            text: Given::Given,
        },
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    });
    if let Command::Decide { text, .. } = &mut queued {
        *text = Some(Text {
            text: "queued".into(),
            content: vec![],
        });
    }
    command(&host, "a", "queue", queued).await?;
    let ready = sessions.read(member(&a))?;
    let head = ready.head().unwrap();
    assert!(rules::maintenance(&ready, &head, false).is_some());
    let mut stale = head.clone();
    stale.requested = true;
    assert!(rules::maintenance(&ready, &stale, true).is_none());
    let change = |to| {
        decide(Rule::StatusChanged {
            to,
            reason: stop::Reason::Other,
            by_restart: false,
        })
    };
    command(&host, "a", "busy", change(Status::Busy)).await?;
    command(
        &host,
        "a",
        "stop",
        decide(Rule::AskStop { by: Origin::Owner }),
    )
    .await?;
    command(&host, "a", "idle", change(Status::Running)).await?;
    assert!(sessions.resume(ready, &head, false).await.is_err());
    let current = sessions.read(member(&a))?;
    assert!(current.head().unwrap().stop_asked);
    assert!(sessions.resume(current, &head, false).await.is_err());
    assert_eq!(
        sessions
            .intake(before, "incident", "key", "test".into())
            .await,
        Intake::Refused
    );
    assert_eq!(fire(&host, "a").await?, Intake::Refused);
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 0);
    command(&host, "a", "manual", decide(Rule::StopOver)).await?;
    let result = sessions
        .resume(sessions.read(member(&a))?, &head, false)
        .await?;
    assert!(matches!(result, Some(Reply::Done { sent: Some(_), .. })));
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn trigger_actor_settlement_correlation_expiry_and_promotion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    let sessions = api(&host);
    let mut a = meta("a");
    assert!(sessions.read(member(&a))?.active(" incident "));
    trigger_rules::settle(
        a.trigger.as_mut().unwrap(),
        "completed",
        "resolved_by_ai",
        1,
    );
    let view = sessions.read(member(&a))?;
    assert!(!view.active("incident"));
    let due = 1 + 3 * 86_400_000;
    assert!(!view.expired(Some(0), due - 1));
    assert!(!view.expired(None, due));
    assert!(view.expired(Some(0), due));
    a.trigger = None;
    let view = sessions.read(member(&a))?;
    assert!(!view.active("incident") && !view.expired(Some(0), due));
    host.shutdown().await?;
    Ok(())
}

async fn fire(host: &Host, id: &str) -> Result<Intake> {
    let sessions = api(host);
    let a = meta(id);
    let view = sessions.read(member(&a))?;
    Ok(sessions
        .intake(view, "incident", "same key", "test".into())
        .await)
}

async fn deliver(host: &Host, path: &Path) -> Result<()> {
    let id: String = host
        .ledger()
        .read(|db| Ok(db.query_row("SELECT effect_id FROM effects", [], |row| row.get(0))?))?;
    let effect = host.effect(AUTH, &id)?;
    host.dispatch(AUTH, &effect.attempt, |_| async {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path.join("deliveries"))?;
        file.write_all(&[1])?;
        Ok(DispatchReceipt {
            outcome: EffectOutcome::Applied,
            actual_minor: 0,
        })
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn trigger_actor_crash_child() -> Result<()> {
    let Some(path) = std::env::var_os("MATRIX_TRIGGER_TEST_HOME") else {
        return Ok(());
    };
    let path = Path::new(&path);
    let host = host_at(path).await?;
    fire(&host, "a").await?;
    deliver(&host, path).await?;
    panic!("missed crash point")
}

#[tokio::test]
async fn trigger_actor_one_effect_across_process_loss_and_rerouting() -> Result<()> {
    use CrashPoint::{AfterCommit, AfterSend, AfterSettle, BeforeCommit, BeforeSend, BeforeSettle};
    for point in [
        BeforeCommit,
        AfterCommit,
        BeforeSend,
        AfterSend,
        BeforeSettle,
        AfterSettle,
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let host = setup(path).await?;
        host.shutdown().await?;
        drop(host);
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "server::superagent::sessions::tests::trigger_actor_crash_child",
            ])
            .env("MATRIX_TRIGGER_TEST_HOME", path)
            .env("MATRIX_ACTOR_TEST_POINT", format!("{point:?}"))
            .status()?;
        assert_eq!(status.code(), Some(73), "{point:?}");
        let host = host_at(path).await?;
        let count = || host.scalar("SELECT count(*) FROM effects");
        if point == BeforeCommit {
            assert_eq!(count(), 0);
            assert_eq!(host.scalar("SELECT count(*) FROM core_session_commands"), 0);
            fire(&host, "a").await?;
        }
        assert_eq!(count(), 1);
        // The first target is still occupied. Even another eligible session
        // must not accept a repeat of the same incident after losing the reply.
        assert_eq!(fire(&host, "a").await?, Intake::Repeated);
        assert_eq!(fire(&host, "b").await?, Intake::HandledElsewhere);
        assert_eq!(count(), 1);
        assert_eq!(
            host.scalar("SELECT count(*) FROM core_session_commands WHERE session_id='b'"),
            0
        );
        let result = deliver(&host, path).await;
        if matches!(point, BeforeSend | AfterSend | BeforeSettle) {
            assert!(result.is_err());
        } else {
            result?;
        }
        // At BeforeSend the durable claim is uncertain. Do not try again.
        let deliveries = path.join("deliveries");
        if point == BeforeSend {
            assert!(!deliveries.exists());
        } else {
            assert_eq!(std::fs::read(deliveries)?, [1], "{point:?}");
        }
        host.shutdown().await?;
    }
    Ok(())
}

fn status(to: Status) -> Command {
    decide(Rule::StatusChanged {
        to,
        reason: if to == Status::Exited {
            stop::Reason::Hibernated
        } else {
            stop::Reason::Other
        },
        by_restart: false,
    })
}

#[tokio::test]
async fn trigger_actor_review_follow_up_from_a_busy_coordinator() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    let sessions = api(&host);
    let (mut a, b) = (meta("a"), meta("b"));
    fire(&host, "a").await?;
    command(&host, "a", "busy", status(Status::Busy)).await?;
    a.status = crate::core::Status::Busy;
    let context = DispatchContext {
        owner: "owner".into(),
        coordinator: "a".into(),
        worker: "b".into(),
        revision: 1,
        evidence: "turn".into(),
        follow_up: true,
    };
    let mut coordinator = member(&a);
    coordinator.facts.open = false;
    let (target, peer) = sessions.pair(member(&b), coordinator, &context)?;
    assert!(!peer.state.flight.free());
    let Some(Reply::Done {
        sent: Some(epoch), ..
    }) = sessions
        .supervise(target, peer, context.clone(), "follow", "continue".into())
        .await?
    else {
        panic!("expected follow-up")
    };
    let cmid = format!("{PROMPT_PREFIX}follow");
    assert!(sessions.current(member(&b), epoch, Some(&cmid), Some((member(&a), &context)))?);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn trigger_actor_review_busy_and_paused_queue_alerts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    let sessions = api(&host);
    command(&host, "a", "busy", status(Status::Busy)).await?;
    command(&host, "b", "pause", decide(Rule::Pause { on: true })).await?;
    for id in ["a", "b"] {
        let row = meta(id);
        for key in [id.to_owned(), format!("{id}-second")] {
            for expected in [Intake::Accepted { sent: None }, Intake::Repeated] {
                let mut input = member(&row);
                input.facts.open = false;
                let answer = sessions
                    .intake(sessions.read(input)?, "incident", &key, "alert".into())
                    .await;
                assert_eq!(answer, expected);
            }
        }
        assert_eq!(sessions.read(member(&row))?.state.queue.len(), 2);
    }
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 0);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn trigger_actor_review_hibernated_session_takes_alert() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    command(&host, "a", "sleep", status(Status::Exited)).await?;
    let answer = fire(&host, "a").await?;
    assert!(matches!(answer, Intake::Accepted { sent: Some(_) }));
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 1);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn trigger_actor_review_lost_answer_while_running() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    fire(&host, "a").await?;
    let answer = fire(&host, "a").await?;
    assert_eq!(answer, Intake::Repeated);
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 1);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn trigger_actor_review_interrupted_explicit_and_machine_retries() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    let sessions = api(&host);
    for id in ["a", "b"] {
        let row = meta(id);
        let submit = sessions.read(member(&row))?.decide(
            Rule::Submit {
                new: New {
                    id: "item".into(),
                    cmid: Some("queued".into()),
                    kind: Kind::Prompt,
                    text: Given::Given,
                },
                by: Origin::Owner,
                origin: Some(Origin::Owner),
                front: false,
                managed: false,
            },
            Some("queued".into()),
            None,
        );
        command(&host, id, "submit", submit).await?;
        let epoch = sessions.read(member(&row))?.state.sent.unwrap().epoch;
        let explicit = id == "a";
        command(
            &host,
            id,
            "back",
            decide(Rule::Returned {
                epoch,
                keeps_request: explicit,
                passes: true,
                reason: (!explicit)
                    .then(|| crate::matrix_session_rules::request::TARGET_REASON.to_owned()),
            }),
        )
        .await?;
        command(&host, id, "interrupt", status(Status::Interrupted)).await?;
        let view = sessions.read(member(&row))?;
        let head = view.head().unwrap();
        assert_eq!(
            (head.requested, head.awaits_target, head.cut_off),
            (explicit, !explicit, false)
        );
        let sent = sessions.resume(view, &head, true).await?;
        assert!(matches!(sent, Some(Reply::Done { sent: Some(_), .. })));
    }
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn trigger_actor_review_elsewhere_lookup_uses_index() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    let plan: String = host.ledger().read(|db| {
        Ok(db.query_row(
            &format!("EXPLAIN QUERY PLAN {}", intake::ELSEWHERE),
            ("intake/key", "a"),
            |row| row.get(3),
        )?)
    })?;
    assert!(
        plan.contains("SEARCH") && plan.contains("core_session_requests_by_id"),
        "{plan}"
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn trigger_actor_review_two_targets_race_for_one_request() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    let (a, b) = tokio::join!(fire(&host, "a"), fire(&host, "b"));
    use Intake::{Accepted, HandledElsewhere};
    assert!(matches!(
        (a?, b?),
        (Accepted { sent: Some(_) }, HandledElsewhere)
            | (HandledElsewhere, Accepted { sent: Some(_) })
    ));
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 1);
    assert_eq!(
        host.scalar("SELECT count(*) FROM core_session_commands WHERE kind='request'"),
        1
    );
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn trigger_actor_review_message_without_an_intake_operation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = setup(dir.path()).await?;
    let row = meta("a");
    let sessions = api(&host);
    // Only the original message is known. Neither a request ID nor the
    // short-lived intake operation is available to answer the repeat.
    let cmid = format!(
        "intake:{}",
        crate::server::external_intake::dispatch_id_for("same key", "a")
    );
    let submit = sessions.read(member(&row))?.decide(
        Rule::Submit {
            new: New {
                id: "alert".into(),
                cmid: Some(cmid),
                kind: Kind::Prompt,
                text: Given::Given,
            },
            by: Origin::Automation,
            origin: Some(Origin::Automation),
            front: false,
            managed: false,
        },
        Some("test".into()),
        None,
    );
    command(&host, "a", "original", submit).await?;
    assert_eq!(fire(&host, "a").await?, Intake::Repeated);
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 1);
    assert_eq!(
        host.scalar("SELECT count(*) FROM seen_ops WHERE op_id LIKE 'session/a/client/submit/%'"),
        0
    );
    host.shutdown().await?;
    Ok(())
}
