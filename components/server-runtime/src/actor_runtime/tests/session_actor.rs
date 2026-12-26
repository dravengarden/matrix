//! The Session actor over a real ledger. No prompt leaves here: its effects
//! have no handler.
mod leases;
mod reports;
mod widgets;

use super::*;
use crate::{
    actor_ledger::EffectClass,
    core::Hub,
    matrix_session_rules::{
        Status,
        queue::Drain,
        session::{
            Command as Rule, Context, Delivery, Event, Identity, Kind, New, Origin, Refusal,
            Session, Settings, State, Text as Given,
        },
        snapshot,
    },
    server::session_actor::{Command, Refused, Reply, SessionActor, Text, sought},
    session_rows::{self as rows, SessionTables},
};
use rand::{Rng as _, SeedableRng as _, rngs::StdRng};

const S: &str = "s1";
const ACTOR: &str = "session:s1";

async fn sessions(path: &Path) -> Result<Arc<Host>> {
    let host = open(path).await?;
    let actor = SessionActor::new(host.cas().clone());
    let host = host.with_rust_actor(actor);
    host.ledger().install_core::<SessionTables>()?;
    Ok(Arc::new(host))
}

async fn give(host: &Host, op: &str, command: &Command) -> Result<Option<Reply>> {
    give_to(host, S, op, command).await
}

async fn give_to(host: &Host, id: &str, op: &str, command: &Command) -> Result<Option<Reply>> {
    let (actor, op) = (format!("session:{id}"), format!("session/{id}/{op}"));
    let turn = Turn {
        component: Some("session"),
        input: serde_json::to_value(command)?,
        ..request(host.ledger().epoch(), &actor, &op, 0)
    };
    let reply = host.turn_reply(&turn, None).await?.reply;
    Ok(reply.map(serde_json::from_value).transpose()?)
}

/// A session that runs and has no prompts.
async fn begun(path: &Path) -> Result<Arc<Host>> {
    let host = sessions(path).await?;
    let begin = Command::Begin {
        identity: Identity::default(),
        status: Status::Running,
        settings: Settings::default(),
    };
    give(&host, "request/begin", &begin).await?;
    Ok(host)
}

fn command(rule: Rule, text: Option<&str>) -> Command {
    Command::Decide {
        rule,
        open: true,
        unread: false,
        context: Context::Open,
        text: text.map(|text| Text {
            text: text.into(),
            content: Vec::new(),
        }),
        request: None,
        again: false,
    }
}

fn new(id: &str, cmid: Option<&str>) -> New {
    New {
        id: id.into(),
        cmid: cmid.map(Into::into),
        kind: Kind::Prompt,
        text: Given::Given,
    }
}

fn submit(id: &str, cmid: &str, text: &str) -> Command {
    let rule = Rule::Submit {
        new: new(id, Some(cmid)),
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    };
    command(rule, Some(text))
}

fn returned(epoch: u64) -> Rule {
    Rule::Returned {
        epoch,
        keeps_request: true,
        passes: true,
        reason: None,
    }
}

/// The message IDs that a search for the prompt on its way needs.
fn absent(state: &State) -> Vec<String> {
    let sent = state.sent.as_ref();
    sent.map(|sent| sought(S, 1, sent)).unwrap_or_default()
}

fn state(host: &Host) -> State {
    let state = host.actor_state(ACTOR, AUTH.owner_scope).unwrap().unwrap();
    snapshot::decode::<Session>(state.to_string().as_bytes()).unwrap()
}

fn stored(host: &Host, item: &str) -> Option<Value> {
    let cas = host.cas().clone();
    let json = host.ledger().read(|db| rows::item(db, &cas, S, item));
    json.unwrap()
        .map(|json| serde_json::from_str(&json).unwrap())
}

fn stages(host: &Host) -> Vec<(String, String)> {
    host.ledger()
        .read(|db| {
            let sql =
                "SELECT coalesce(cmid,item_id),stage FROM core_session_prompts ORDER BY epoch";
            let mut query = db.prepare(sql)?;
            let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .unwrap()
}

fn sent(reply: Option<Reply>) -> Option<u64> {
    match reply {
        Some(Reply::Done { sent, .. }) => sent,
        other => panic!("no decision: {other:?}"),
    }
}

/// The state, the texts and the records of prompts tell the same story.
fn check(host: &Host) {
    let state = state(host);
    let mut items: Vec<_> = (state.queue.iter())
        .chain(&state.drafts)
        .chain(state.sent.as_ref().map(|sent| &sent.item))
        .map(|item| item.id.clone())
        .collect();
    items.sort();
    let texts = host.ledger().read(|db| rows::item_ids(db, S)).unwrap();
    assert_eq!(texts, items);
    let open = "SELECT count(*) FROM core_session_prompts
        WHERE stage IN ('leaving','delivered','unconfirmed')";
    assert_eq!(host.scalar(open), i64::from(state.sent.is_some()));
    let effects = "SELECT count(*) FROM core_session_prompts WHERE effect_id NOT IN
        (SELECT effect_id FROM effects)";
    assert_eq!(host.scalar(effects), 0);
}

/// The agent shows the prompt that has arrived.
fn shown(item: &str) -> Command {
    let (cmid, origin) = (item.to_owned(), None);
    command(Rule::Shown { cmid, origin }, None)
}

#[tokio::test]
async fn a_prompt_its_text_and_its_effect_are_one_commit() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let epoch = sent(give(&host, "client/a", &submit("a", "a", "hello")).await?).unwrap();
    assert_eq!(
        sent(give(&host, "client/b", &submit("b", "b", "next")).await?),
        None
    );
    check(&host);
    let class = host.scalar("SELECT class FROM effects");
    assert_eq!(class, EffectClass::Unverifiable as i64);
    let payload = host.ledger().read(|db| {
        let sql = "SELECT CAST(payload AS TEXT) FROM effects";
        Ok(db.query_row(sql, [], |row| row.get::<_, String>(0))?)
    })?;
    assert!(!payload.contains("hello"), "{payload}");
    let before = state(&host);
    host.shutdown().await?;
    drop(host);

    let host = sessions(dir.path()).await?;
    assert_eq!(state(&host), before);
    assert_eq!(stored(&host, "a").unwrap()["text"], "hello");
    // The same operation again answers nothing and sends nothing.
    assert_eq!(
        give(&host, "client/a", &submit("a", "a", "hello")).await?,
        None
    );
    give(
        &host,
        "worker/1",
        &command(
            Rule::Delivered {
                epoch,
                from_seq: None,
            },
            None,
        ),
    )
    .await?;
    let ended = command(
        Rule::TurnEnded {
            turn: None,
            normal: false,
        },
        None,
    );
    // Until the agent has shown it, its text stays and nothing else leaves.
    assert_eq!(sent(give(&host, "worker/2", &ended).await?), None);
    assert_eq!(stored(&host, "a").unwrap()["text"], "hello");
    let next = sent(give(&host, "worker/echo", &shown("a")).await?);
    assert!(next.is_some());
    assert_eq!(stored(&host, "a"), None);
    let expected = [("a", "ended"), ("b", "leaving")];
    assert_eq!(stages(&host), expected.map(|(a, b)| (a.into(), b.into())));
    check(&host);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_refusal_names_its_reason_and_writes_nothing() -> Result<()> {
    let dir = tempdir()?;
    let host = sessions(dir.path()).await?;
    let hub = give(&host, "client/a", &submit("a", "a", "x")).await;
    assert_eq!(hub.unwrap_err().to_string(), "the Hub has this session");
    drop(host);

    let host = begun(dir.path()).await?;
    let before = host.scalar("SELECT count(*) FROM log");
    let remove = command(Rule::RemoveQueued { id: "no".into() }, None);
    let error = give(&host, "client/r", &remove).await.unwrap_err();
    assert_eq!(error.downcast_ref(), Some(&Refused(Refusal::Missing)));
    let turn = Turn {
        component: Some("session"),
        input: serde_json::to_value(submit("a", "a", "x"))?,
        ..request(host.ledger().epoch(), ACTOR, "session/s10/client/a", 0)
    };
    assert!(host.turn_reply(&turn, None).await.is_err());
    assert_eq!(host.scalar("SELECT count(*) FROM log"), before);
    check(&host);
    host.shutdown().await?;
    Ok(())
}

/// The ledger has forgotten the operation, so it arrives under a new one here.
#[tokio::test]
async fn a_very_old_repeat_is_seen_and_a_returned_prompt_is_not_a_repeat() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let epoch = sent(give(&host, "client/a", &submit("a", "a", "x")).await?).unwrap();
    let repeated = |reply| {
        matches!(reply, Some(Reply::Done { events, sent: None })
        if events == [Event::Duplicate { cmid: "a".into() }])
    };
    assert!(repeated(
        give(&host, "old/1", &submit("a2", "a", "x")).await?
    ));

    // It never arrived: it waits as a draft and leaves under its own ID.
    let hold = command(Rule::Pause { on: true }, None);
    give(&host, "client/pause", &hold).await?;
    give(&host, "worker/1", &command(returned(epoch), None)).await?;
    let by = Origin::Owner;
    let to_draft = Rule::QueuedToDraft { id: "a".into(), by };
    give(&host, "client/d", &command(to_draft, None)).await?;
    give(
        &host,
        "client/go",
        &command(Rule::Pause { on: false }, None),
    )
    .await?;
    let send = |cmid| {
        let id = "a".into();
        let by = Origin::Owner;
        command(
            Rule::SendDraft {
                id,
                cmid,
                front: false,
                by,
            },
            None,
        )
    };
    let epoch = sent(give(&host, "client/s", &send(None)).await?).unwrap();

    // Nobody knows about this one, so its ID is spent.
    give(
        &host,
        "worker/2",
        &command(Rule::Unconfirmed { epoch }, None),
    )
    .await?;
    let absent = absent(&state(&host));
    assert_eq!(absent.len(), 2, "its own, and that of the attempt");
    let no_trace = Rule::NoTrace {
        epoch,
        own: absent.clone(),
        absent,
    };
    give(&host, "worker/3", &command(no_trace, None)).await?;
    for cmid in [None, Some("a".to_owned())] {
        let error = give(&host, "client/s2", &send(cmid)).await.unwrap_err();
        assert_eq!(error.downcast_ref(), Some(&Refused(Refusal::IdInUse)));
    }
    assert!(repeated(
        give(&host, "old/2", &submit("a3", "a", "x")).await?
    ));
    check(&host);
    assert!(sent(give(&host, "client/s3", &send(Some("b".into()))).await?).is_some());
    let expected = [("a", "returned"), ("a", "parked"), ("b", "leaving")];
    assert_eq!(stages(&host), expected.map(|(a, b)| (a.into(), b.into())));
    check(&host);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn an_id_the_controller_makes_again_is_refused_only_while_it_is_open() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let retry = |id: &str| {
        let Command::Decide {
            rule,
            open,
            unread,
            context,
            text,
            request,
            ..
        } = submit(id, "retry", "x")
        else {
            unreachable!()
        };
        let again = true;
        Command::Decide {
            rule,
            open,
            unread,
            context,
            text,
            request,
            again,
        }
    };
    let epoch = sent(give(&host, "request/1", &retry("a")).await?).unwrap();
    for (op, stage) in [
        ("worker/1", None),
        ("worker/2", Some(Rule::Unconfirmed { epoch })),
    ] {
        if let Some(rule) = stage {
            give(&host, op, &command(rule, None)).await?;
        }
        let again = give(&host, &format!("request/{op}"), &retry(op)).await?;
        assert_eq!(sent(again), None);
        assert_eq!(state(&host).queue, []);
    }
    give(
        &host,
        "worker/3",
        &command(
            Rule::Delivered {
                epoch,
                from_seq: None,
            },
            None,
        ),
    )
    .await?;
    give(&host, "worker/echo", &shown("a")).await?;
    give(
        &host,
        "worker/4",
        &command(
            Rule::TurnEnded {
                turn: None,
                normal: false,
            },
            None,
        ),
    )
    .await?;
    let next = sent(give(&host, "request/3", &retry("c")).await?);
    assert!(next.is_some_and(|next| next != epoch));
    check(&host);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_large_text_is_an_object_that_ends_with_its_item() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let held = "SELECT count(*) FROM core_objects WHERE domain='session'";
    let text = "long ".repeat(4_000);
    let add = Rule::AddDraft {
        new: new("d", None),
        by: Origin::Owner,
    };
    give(&host, "client/1", &command(add, Some(&text))).await?;
    assert_eq!(
        (
            stored(&host, "d").unwrap()["text"] == text,
            host.scalar(held)
        ),
        (true, 1)
    );
    let edit = |text: &str| {
        let rule = Rule::EditDraft {
            id: "d".into(),
            text: Given::Given,
            by: Origin::Owner,
        };
        command(rule, Some(text))
    };
    give(&host, "client/2", &edit(&format!("{text}!"))).await?;
    assert_eq!(host.scalar(held), 1);
    give(&host, "client/3", &edit("short")).await?;
    assert_eq!(
        (
            stored(&host, "d").unwrap()["text"] == "short",
            host.scalar(held)
        ),
        (true, 0)
    );
    give(&host, "client/4", &edit(&text)).await?;
    give(
        &host,
        "client/5",
        &command(Rule::RemoveDraft { id: "d".into() }, None),
    )
    .await?;
    assert_eq!((stored(&host, "d"), host.scalar(held)), (None, 0));
    check(&host);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_repeated_request_is_answered_and_not_done_again() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let mut clear = command(Rule::ClearDrafts, None);
    if let Command::Decide { request, .. } = &mut clear {
        *request = Some("r1".into());
    }
    give(&host, "client/r1", &clear).await?;
    let add = Rule::AddDraft {
        new: new("d", None),
        by: Origin::Owner,
    };
    give(&host, "client/d", &command(add, Some("kept"))).await?;
    let again = give(&host, "old/r1", &clear).await?;
    assert_eq!(again, Some(Reply::Repeated { waiting: false }));
    assert_eq!(state(&host).drafts.len(), 1);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn a_due_draft_joins_the_queue_and_leaves_with_the_next_drain() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let schedule = |at_ms| {
        let rule = Rule::ScheduleDraft {
            id: Some("d".into()),
            new: new("d", None),
            at_ms,
            delivery: Delivery::Queue,
            by: Origin::Owner,
        };
        command(rule, Some("later"))
    };
    give(&host, "client/1", &schedule(now_ms() + 3_600_000)).await?;
    give(&host, "client/2", &schedule(now_ms())).await?;
    host.deliver_all().await?;
    assert_eq!(
        (state(&host).drafts.len(), state(&host).queue.len()),
        (0, 1)
    );
    assert_eq!(stages(&host), []);
    let drain = Rule::Drain {
        row: None,
        by: Drain::Automatic,
        revive: false,
    };
    assert!(sent(give(&host, "drain/1/1", &command(drain, None)).await?).is_some());
    check(&host);
    // The wake of the first schedule finds nothing and does no harm.
    host.ledger().write(WriteClass::Control, |home| {
        home.db().execute("UPDATE deliveries SET due_at_ms=0", [])?;
        Ok(())
    })?;
    host.deliver_all().await?;
    assert_eq!(host.diagnostics()?.deliveries.parked, 0);
    assert_eq!(stages(&host).len(), 1);
    check(&host);
    host.shutdown().await?;
    Ok(())
}

/// The owner is told that the queue is full. Reports on a prompt still fit.
#[tokio::test]
async fn a_full_session_still_hears_what_became_of_its_prompt() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let epoch = sent(give(&host, "client/p", &submit("p", "p", "x")).await?).unwrap();
    let filler = "i".repeat(1_500);
    let mut taken = 0;
    let error = loop {
        let id = format!("{filler}{taken}");
        match give(&host, &format!("client/{taken}"), &submit(&id, &id, "x")).await {
            Ok(_) => taken += 1,
            Err(error) => break error.to_string(),
        }
    };
    assert_eq!(error, "the session has too many prompts and drafts");
    assert!(taken > 10);
    for rule in [
        Rule::Delivered {
            epoch,
            from_seq: None,
        },
        Rule::TurnStarted {
            turn: "t".repeat(64),
        },
        Rule::Drain {
            row: None,
            by: Drain::Retry,
            revive: false,
        },
    ] {
        let op = format!("worker/{rule:?}");
        give(&host, &op, &command(rule, None)).await?;
    }
    check(&host);
    host.shutdown().await?;
    Ok(())
}

/// The rules have their own random comparison with the Hub. This one is about
/// the rows: after each command, and after a restart, they fit the state.
#[tokio::test]
async fn rows_and_state_agree_after_any_commands() -> Result<()> {
    for seed in 0..12 {
        let dir = tempdir()?;
        let mut host = begun(dir.path()).await?;
        let mut dice = StdRng::seed_from_u64(seed);
        for n in 0..60 {
            let (rule, text) = random(&state(&host), n, &mut dice);
            let text = text.then(|| "x".repeat(dice.gen_range(1..9_000)));
            let given = give(
                &host,
                &format!("client/{n}"),
                &command(rule, text.as_deref()),
            )
            .await;
            if let Err(error) = given {
                assert!(error.is::<Refused>(), "seed {seed}, step {n}: {error:#}");
            }
            check(&host);
            if n == 30 {
                host.shutdown().await?;
                drop(host);
                host = sessions(dir.path()).await?;
                check(&host);
            }
        }
        host.shutdown().await?;
    }
    Ok(())
}

fn random(state: &State, n: usize, dice: &mut StdRng) -> (Rule, bool) {
    let mut any = |items: &[crate::matrix_session_rules::session::Item]| {
        let at = dice.gen_range(0..items.len().max(1));
        items.get(at).map_or("none".into(), |item| item.id.clone())
    };
    let (queued, draft) = (any(&state.queue), any(&state.drafts));
    let by = Origin::Owner;
    let id = format!("i{n}");
    let epoch = state.sent.as_ref().map_or(0, |sent| sent.epoch);
    let fresh = new(&id, Some(&id));
    match dice.gen_range(0..16) {
        0..=3 => {
            let rule = Rule::Submit {
                new: fresh,
                origin: Some(Origin::Owner),
                by,
                front: false,
                managed: false,
            };
            (rule, true)
        }
        4 => (Rule::AddDraft { new: fresh, by }, true),
        5 => (Rule::RemoveQueued { id: queued }, false),
        6 => (Rule::QueuedToDraft { id: queued, by }, false),
        7 => {
            let text = Given::Given;
            (
                Rule::EditQueued {
                    id: queued,
                    text,
                    by,
                },
                true,
            )
        }
        8 => {
            let (cmid, front) = (Some(id), false);
            (
                Rule::SendDraft {
                    id: draft,
                    cmid,
                    front,
                    by,
                },
                false,
            )
        }
        9 => (Rule::SendAllDrafts { by }, false),
        10 => (
            Rule::Delivered {
                epoch,
                from_seq: None,
            },
            false,
        ),
        11 => (
            Rule::TurnEnded {
                turn: None,
                normal: false,
            },
            false,
        ),
        12 => (returned(epoch), false),
        13 => (Rule::Unconfirmed { epoch }, false),
        14 => (
            Rule::NoTrace {
                epoch,
                own: absent(state),
                absent: absent(state),
            },
            false,
        ),
        _ => (Rule::ClearQueue, false),
    }
}

/// Maintenance asks for all heads every two seconds.
#[tokio::test]
async fn the_heads_of_many_sessions_are_read_quickly() -> Result<()> {
    use crate::server::{
        session_actor::queue::Queues, session_maintenance::actor_queues::ActorQueues as _,
    };
    use std::time::Instant;
    const OWNED: usize = 1_500;
    let tmp = tempfile::tempdir()?;
    let host = sessions(tmp.path()).await?;
    let give_to = async |session: &str, op: &str, command: &Command| {
        let (actor, op) = (
            format!("session:{session}"),
            format!("session/{session}/{op}"),
        );
        let turn = Turn {
            component: Some("session"),
            input: serde_json::to_value(command)?,
            ..request(host.ledger().epoch(), &actor, &op, 0)
        };
        host.turn_reply(&turn, None).await.map(drop)
    };
    let begin = Command::Begin {
        identity: Identity::default(),
        status: Status::Running,
        settings: Settings::default(),
    };
    for n in 0..OWNED {
        give_to(&format!("s{n}"), "begin", &begin).await?;
    }
    let pause = command(Rule::Pause { on: true }, None);
    for session in ["s7", "s8"] {
        give_to(session, "pause", &pause).await?;
        give_to(session, "submit", &submit("i", "c", "text")).await?;
    }
    let queues = Queues::new(host.clone(), AUTH.owner_scope.to_owned(), Hub::new());
    queues.heads().await?;
    let began = Instant::now();
    let heads = queues.heads().await?;
    let took = began.elapsed();
    eprintln!("the heads of {OWNED} sessions took {took:?}");
    assert_eq!(heads.len(), OWNED);
    let mut queued: Vec<_> = (heads.iter())
        .filter(|(_, head)| head.is_some())
        .map(|(session, _)| session.as_str())
        .collect();
    queued.sort_unstable();
    assert_eq!(queued, ["s7", "s8"]);
    // Far above what it takes, and far below a round.
    assert!(took < Duration::from_millis(500), "{took:?}");
    Ok(())
}

#[tokio::test]
async fn a_session_remembers_its_transfers_and_an_ended_one_never_opens_again() -> Result<()> {
    let dir = tempdir()?;
    let host = sessions(dir.path()).await?;
    let set = |session: &'static str, id: &'static str, record: &'static str, ended: bool| {
        host.ledger()
            .core::<SessionTables, _>(crate::actor_ledger::WriteClass::Control, move |tx| {
                rows::set_transfer(tx, session, id, record, ended)
            })
    };
    set(S, "t2", "two", false).await?;
    set(S, "t1", "one", false).await?;
    set("another", "t1", "other", false).await?;
    let open = || host.ledger().read(|db| rows::open_transfers(db, S));
    let row = |id: &str, record: &str| (id.to_owned(), record.to_owned());
    assert_eq!(open()?, [row("t1", "one"), row("t2", "two")]);
    set(S, "t1", "one, ended", true).await?;
    assert_eq!(open()?, [row("t2", "two")]);
    assert!(set(S, "t1", "open again", false).await.is_err());
    let known = |id: &'static str| host.ledger().read(move |db| rows::transfer(db, S, id));
    assert_eq!(known("t1")?.as_deref(), Some("one, ended"));
    assert_eq!(known("t3")?, None);
    Ok(())
}
