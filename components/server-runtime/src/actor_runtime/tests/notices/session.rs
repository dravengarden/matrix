//! The notices of a session and the session itself, both as they are.
use super::*;
use crate::{
    matrix_session_rules::{
        Status,
        queue::Drain,
        session::{
            Command as Rule, Context, Identity, Kind, New, Origin, Release, Session, State as Held,
            Text as Given,
        },
        snapshot,
    },
    server::session_actor::{self, SessionActor, Text, sought},
    session_rows::{self, SessionTables},
};

pub(crate) async fn both(path: &Path) -> Result<Host> {
    let host = open(path).await?;
    let session = SessionActor::new(host.cas().clone());
    let host = host.with_rust_actor(NoticeActor).with_rust_actor(session);
    host.ledger().install_core::<NoticeTables>()?;
    host.ledger().install_core::<WatchTables>()?;
    host.ledger().install_core::<SessionTables>()?;
    Ok(host)
}

pub(crate) async fn begun(path: &Path) -> Result<Host> {
    let host = both(path).await?;
    let begin = session_actor::Command::Begin {
        identity: Identity::default(),
        status: Status::Running,
        settings: Default::default(),
    };
    ask(&host, "begin", &begin).await?;
    Ok(host)
}

async fn ask(
    host: &Host,
    op: &str,
    command: &session_actor::Command,
) -> Result<Option<session_actor::Reply>> {
    let op = format!("session/s/{op}");
    let turn = Turn {
        component: Some("session"),
        input: json!(command),
        ..request(host.ledger().epoch(), SESSION, &op, 0)
    };
    let reply = host.turn_reply(&turn, None).await?.reply;
    Ok(reply.map(serde_json::from_value).transpose()?)
}

/// Whether the session took it.
pub(crate) async fn does(host: &Host, op: &str, rule: Rule, text: Option<&str>) -> Result<bool> {
    let command = session_actor::Command::Decide {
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
    };
    match ask(host, op, &command).await {
        Ok(_) => Ok(true),
        Err(error) if error.is::<session_actor::Refused>() => Ok(false),
        Err(error) => Err(error),
    }
}

pub(crate) fn held(host: &Host) -> Held {
    let state = host
        .actor_state(SESSION, AUTH.owner_scope)
        .unwrap()
        .unwrap();
    snapshot::decode::<Session>(state.to_string().as_bytes()).unwrap()
}

pub(crate) fn drain() -> Rule {
    Rule::Drain {
        by: Drain::Automatic,
        row: None,
        revive: true,
    }
}

pub(crate) fn row(host: &Host, n: usize) -> Option<session_rows::Notice> {
    let id = id(n);
    let read = |db: &_| session_rows::notice(db, "s", &id);
    host.ledger().read(read).unwrap()
}

/// How often each prompt left, and how many of those came back for certain.
fn left(host: &Host, id: &str) -> (usize, usize) {
    let read = |db: &Connection| {
        let sql = "SELECT count(*), count(*) FILTER(WHERE stage='returned')
                   FROM core_session_prompts WHERE cmid=?";
        Ok(db.query_row(sql, [id], |row| Ok((row.get(0)?, row.get(1)?)))?)
    };
    host.ledger().read(read).unwrap()
}

fn prompt(step: usize) -> Rule {
    Rule::Submit {
        new: New {
            id: format!("p{step}"),
            cmid: Some(format!("p{step}")),
            kind: Kind::Prompt,
            text: Given::Given,
        },
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    }
}

/// What the worker, the Machine and a person do to the prompts of a session.
fn happens(session: &Held, n: usize, generation: &mut u64) -> Rule {
    let epoch = session.sent.as_ref().map_or(0, |sent| sent.epoch);
    let first = session.queue.first().map(|item| item.id.clone());
    match n {
        0..=2 => Rule::Delivered {
            epoch,
            from_seq: None,
        },
        3..=5 => Rule::Over { epoch: Some(epoch) },
        6..=7 => Rule::Returned {
            epoch,
            keeps_request: true,
            passes: true,
            reason: None,
        },
        8 => Rule::Unconfirmed { epoch },
        9 => {
            let sent = session.sent.as_ref();
            let absent = sent.map(|sent| sought("s", 1, sent)).unwrap_or_default();
            Rule::NoTrace {
                epoch,
                own: absent.clone(),
                absent,
            }
        }
        10 => {
            *generation += 1;
            let generation = *generation;
            Rule::Cleared { generation }
        }
        11 => Rule::RemoveQueued {
            id: first.unwrap_or_default(),
        },
        12 => Rule::Steer {
            id: Some(first.unwrap_or_default()),
            operation: "steer".into(),
        },
        13..=14 => Rule::Steered {
            operation: "steer".into(),
            delivered: n == 13,
        },
        15 => Rule::Reserve {
            operation: "op".into(),
            changing: false,
            orchestrated: false,
            system: false,
            background: false,
        },
        16 => Rule::Release {
            operation: "op".into(),
            to: Release::GiveUp,
        },
        17..=18 => Rule::Shown {
            cmid: (session.sent.as_ref())
                .and_then(|sent| sent.item.cmid.clone())
                .unwrap_or_default(),
            origin: None,
        },
        _ => drain(),
    }
}

/// As with the made-up session: commands and mail in any order, and a Home that
/// stops between any two commits. A notice leaves again only after it certainly
/// did not arrive, and both sides agree in the end.
#[tokio::test]
async fn the_session_and_its_notices_agree_in_any_order() -> Result<()> {
    let mut reached = BTreeSet::new();
    for seed in 0..=40 {
        let mut rng = StdRng::seed_from_u64(seed);
        let dir = tempdir()?;
        let mut host = begun(dir.path()).await?;
        let mut generation = 0;
        // The last one ends with a notice on its way, which the dice seldom do.
        let directed = seed == 40;
        if directed {
            give(&host, "tell", &tell(0, 0)).await?;
            settle(&host).await?;
            does(&host, "leaves", drain(), None).await?;
            assert_eq!(row(&host, 0).unwrap().state, "sending");
        }
        for step in 0..if directed { 0 } else { 80 } {
            let n = rng.gen_range(0..4);
            match rng.gen_range(0..20) {
                0..=3 => {
                    give(&host, &format!("tell/{n}/{step}"), &tell(n, generation)).await?;
                }
                4 => {
                    give(&host, &format!("untell/{n}/{step}"), &untell(n)).await?;
                }
                5 => {
                    host.shutdown().await?;
                    drop(host);
                    host = both(dir.path()).await?;
                }
                6 => {
                    does(&host, &format!("p/{step}"), prompt(step), Some("hi")).await?;
                }
                7 => host.ledger().write(WriteClass::Control, |home| {
                    let mix = "UPDATE deliveries SET due_at_ms=(id*7)%5 WHERE kind='message'";
                    home.db().execute(mix, [])?;
                    Ok(())
                })?,
                8..=15 => {
                    let before = held(&host);
                    let rule = happens(&before, rng.gen_range(0..22), &mut generation);
                    // The Clear counts also if the actor hears of it later.
                    does(&host, &format!("s/{step}"), rule, None).await?;
                }
                _ => {
                    host.deliver_due().await?;
                }
            }
        }
        for (op, delivered) in [("steer", false), ("over", true)] {
            let release = Rule::Release {
                operation: "op".into(),
                to: Release::GiveUp,
            };
            let steered = Rule::Steered {
                operation: "steer".into(),
                delivered,
            };
            does(&host, &format!("end/{op}/1"), release, None).await?;
            does(&host, &format!("end/{op}/2"), steered, None).await?;
        }
        settle(&host).await?;
        let case = format!("seed {seed}");
        assert!(host.parked_deliveries(10)?.is_empty(), "{case}");
        assert!(!held(&host).has_leases(), "{case}");
        for n in 0..4 {
            let case = format!("seed {seed} n{n}");
            let (sent, returned) = left(&host, &id(n));
            assert!(
                sent <= returned + 1,
                "{case}: {sent} sent, {returned} came back"
            );
            let Some(entry) = entry(&host, n) else {
                assert_eq!(row(&host, n), None, "{case}");
                continue;
            };
            let Some(row) = row(&host, n) else {
                assert_eq!(entry.withdraw, None, "{case}: nobody told it");
                continue;
            };
            let state = NoticeState::of_row(&row.state).unwrap();
            reached.insert(row.state.clone());
            assert_eq!(entry.revision, row.revision, "{case}: {row:?} {entry:?}");
            // Once unconfirmed, the entry waits for the transcript alone.
            let reason = entry.notice.reason.as_deref();
            let unconfirmed = [Some("dispatch_unconfirmed"), Some("result_read")];
            let later = unconfirmed.contains(&reason) && sent > 0;
            // A person took it out of the queue, and nobody had asked for that.
            let removed = state == NoticeState::Withdrawn && reason == Some("withdrawn");
            if removed {
                assert_eq!(entry.notice.state, State::Unknown, "{case}");
            } else if !later {
                agree(&entry, state, &case);
            }
        }
        host.shutdown().await?;
    }
    assert_eq!(reached.len(), 7, "{reached:?}");
    Ok(())
}

/// The way of one notice through both actors, with its lease.
#[tokio::test]
async fn a_notice_reaches_the_agent_and_ends_its_lease() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let lease = |command| session_actor::Command::Work {
        command,
        open: true,
        unread: false,
        context: Context::Open,
    };
    let work = Work {
        kind: WorkKind::Call,
        id: "c0".into(),
    };
    let grant = lease(ToSession::Lease {
        work: work.clone(),
        role: crate::matrix_session_rules::work::Role::Owner,
        deadline_ms: chrono::Utc::now().timestamp_millis() + 60_000,
    });
    let granted = ask(&host, "lease", &grant).await?;
    let answer = Some(Answer::Granted {
        born_at_ms: 0,
        clear_generation: 0,
    });
    assert_eq!(granted, Some(session_actor::Reply::Worked { answer }));
    ask(&host, "keep", &lease(ToSession::Keep { work })).await?;
    assert!(held(&host).has_leases());

    give(&host, "tell", &tell(0, 0)).await?;
    settle(&host).await?;
    let session = held(&host);
    assert!(!session.has_leases());
    assert_eq!(session.queue.len(), 1, "a message sends nothing itself");
    does(&host, "drain", drain(), None).await?;
    for rule in [
        Rule::Delivered {
            epoch: 1,
            from_seq: None,
        },
        Rule::Shown {
            cmid: id(0),
            origin: None,
        },
        Rule::Over { epoch: Some(1) },
    ] {
        does(&host, &format!("{rule:?}"), rule, None).await?;
    }
    settle(&host).await?;
    let entry = entry(&host, 0).unwrap();
    assert!(
        entry.turn_over,
        "only the transcript is asked now: {entry:?}"
    );
    assert_eq!(left(&host, &id(0)), (1, 0));
    // Nobody else can use its name.
    let mut taken = prompt(0);
    if let Rule::Submit { new, .. } = &mut taken {
        new.cmid = Some(id(9));
    }
    assert!(!does(&host, "name", taken, Some("hi")).await?);
    Ok(())
}

/// A full session takes no notice, says so, and gets it when there is room.
#[tokio::test]
async fn a_full_session_gets_a_notice_later() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    does(&host, "pause", Rule::Pause { on: true }, None).await?;
    let mut full = 0;
    while ask_submit(&host, full).await? {
        full += 1;
    }
    give(&host, "tell", &tell(0, 0)).await?;
    host.deliver_due().await?;
    host.deliver_due().await?;
    assert_eq!(row(&host, 0), None);
    let open = entry(&host, 0).unwrap();
    assert_eq!(open.notice.state, State::Enqueued);
    does(&host, "empty", Rule::ClearQueue, None).await?;
    settle(&host).await?;
    assert_eq!(row(&host, 0).unwrap().state, "waiting");
    assert!(host.parked_deliveries(10)?.is_empty());
    Ok(())
}

async fn ask_submit(host: &Host, n: usize) -> Result<bool> {
    match does(host, &format!("fill/{n}"), prompt(n), Some("hi")).await {
        Err(error) if error.to_string().contains("too many prompts") => Ok(false),
        other => other,
    }
}

/// Whoever is not the actor of these notices cannot speak of them.
#[tokio::test]
async fn a_session_in_the_hub_takes_no_notice_and_loses_none() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    host.ledger().write(WriteClass::Control, |home| {
        home.core::<SessionTables, _>(|tx| session_rows::give_back(tx, "s"))
    })?;
    give(&host, "tell", &tell(0, 0)).await?;
    host.deliver_due().await?;
    host.deliver_due().await?;
    assert_eq!(row(&host, 0), None);
    let open = entry(&host, 0).unwrap();
    assert_eq!(open.notice.state, State::Enqueued);
    host.ledger().write(WriteClass::Control, |home| {
        home.core::<SessionTables, _>(|tx| session_rows::take(tx, "s"))
    })?;
    settle(&host).await?;
    assert_eq!(row(&host, 0).unwrap().state, "waiting");
    Ok(())
}

/// The Hub may keep a session for ever. Its notices ask less and less often, and the
/// notice still arrives once as soon as the actor has the session.
#[tokio::test]
async fn a_notice_that_nobody_takes_asks_less_and_less_often() -> Result<()> {
    const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
    const AGAIN: &str = "kind='wake' AND CAST(payload AS TEXT) LIKE '%\"again\"%'";
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    host.ledger().write(WriteClass::Control, |home| {
        home.core::<SessionTables, _>(|tx| session_rows::give_back(tx, "s"))
    })?;
    // Time passes until the next question comes.
    let pass = |by_ms: i64| {
        host.ledger().write(WriteClass::Control, move |home| {
            home.db().execute(
                "UPDATE core_notices_rows SET updated_at_ms=updated_at_ms-?",
                [by_ms],
            )?;
            let due = format!("UPDATE deliveries SET due_at_ms=0 WHERE {AGAIN}");
            home.db().execute(&due, [])?;
            Ok(())
        })
    };
    give(&host, "tell", &tell(0, 0)).await?;
    let (mut waits, mut turns) = (Vec::new(), 0);
    while waits.iter().sum::<i64>() < DAY_MS {
        loop {
            let done = host.deliver_due().await?;
            turns += done;
            if done == 0 {
                break;
            }
        }
        assert!(turns < 1_000, "after {} ms", waits.iter().sum::<i64>());
        let next = format!("SELECT at_ms FROM deliveries WHERE {AGAIN}");
        let wait = host.scalar(&next) - now_ms();
        pass(wait)?;
        waits.push(wait);
    }
    assert!(waits[0] <= 2_000, "a short hold ends soon: {}", waits[0]);
    assert!(waits.iter().all(|wait| *wait <= 300_000));
    assert!(host.parked_deliveries(10)?.is_empty());
    assert_eq!(row(&host, 0), None);

    host.ledger().write(WriteClass::Control, |home| {
        home.core::<SessionTables, _>(|tx| session_rows::take(tx, "s"))
    })?;
    settle(&host).await?;
    settle(&host).await?;
    assert_eq!(row(&host, 0).unwrap().state, "waiting");
    let session = held(&host);
    assert_eq!(session.queue.len() + usize::from(session.sent.is_some()), 1);
    assert_eq!(host.scalar("SELECT count(*) FROM deliveries"), 0);
    Ok(())
}

/// The one prompt of a call, given and read as the Controller does it.
#[tokio::test]
async fn a_call_gives_its_prompt_once_and_finds_its_turn() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let ask_for = |command| session_actor::Command::Work {
        command,
        open: true,
        unread: false,
        context: Context::Open,
    };
    let round = |text: &str| {
        ask_for(ToSession::Round {
            call: "c0".into(),
            text: text.into(),
        })
    };
    let refused = ask(&host, "round", &round("do it")).await.unwrap_err();
    assert!(refused.is::<session_actor::Refused>(), "{refused:#}");
    let work = Work {
        kind: WorkKind::Call,
        id: "c0".into(),
    };
    let lease = ask_for(ToSession::Lease {
        work,
        role: crate::matrix_session_rules::work::Role::Participant,
        deadline_ms: chrono::Utc::now().timestamp_millis() + 60_000,
    });
    ask(&host, "lease", &lease).await?;
    let taken = Some(session_actor::Reply::Worked {
        answer: Some(Answer::Taken),
    });
    assert_eq!(ask(&host, "round", &round("do it")).await?, taken);
    // Under another operation it is known by its row.
    let again = Some(session_actor::Reply::Worked { answer: None });
    assert_eq!(ask(&host, "again", &round("do it")).await?, again);
    let id = "managed-call:c0";
    assert_eq!(left(&host, id), (1, 0));
    let from_seq = Some(3);
    does(&host, "sent", Rule::Delivered { epoch: 1, from_seq }, None).await?;
    let read = |db: &_| session_rows::notice(db, "s", id);
    let row = host.ledger().read(read)?.unwrap();
    assert_eq!((&*row.state, row.from_seq), ("sent", Some(3)));
    let drop = ask_for(ToSession::Drop { call: "c0".into() });
    let late = Some(session_actor::Reply::Worked {
        answer: Some(Answer::Late),
    });
    assert_eq!(ask(&host, "drop", &drop).await?, late);
    Ok(())
}
