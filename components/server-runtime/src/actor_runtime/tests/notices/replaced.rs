//! Sessions that take over from each other, beside made-up sessions that keep the
//! contract: a replaced one starts no turn for a notice, and gives back what it has.
use super::*;
use crate::store::notices::ledger::Moving;

const ALL: [&str; 4] = ["a", "b", "c", "d"];

fn row(host: &Host, session: &str, notice: &str) -> Option<Entry> {
    host.ledger()
        .read(|db| rows::one(db, session, notice))
        .unwrap()
}

fn peer(host: &Host, session: &str) -> Sessions {
    super::session(host, &format!("session:{session}"))
}

/// One seed. Returns how often a notice went on, was held, and stayed where it was.
async fn run(seed: u64) -> Result<[usize; 3]> {
    let mut rng = StdRng::seed_from_u64(seed);
    let dir = tempdir()?;
    let mut host = home(dir.path()).await?;
    let mut told = BTreeSet::new();
    let mut by: BTreeMap<&str, (Option<String>, u64)> = BTreeMap::new();
    for step in 0..70 {
        let of = ALL[rng.gen_range(0..ALL.len())];
        let (notices, session) = (format!("notices:{of}"), format!("session:{of}"));
        let op = format!("s/{step}");
        match rng.gen_range(0..14) {
            0..=3 => {
                let n = rng.gen_range(0..8);
                // The notices of a session are its own, in the beginning.
                if n % ALL.len() == ALL.iter().position(|one| *one == of).unwrap() {
                    give_to(&host, &notices, &op, &tell(n, 0)).await?;
                    told.insert(n);
                }
            }
            4..=6 => {
                let how = [How::On, How::On, How::Lost, How::Back][rng.gen_range(0..4)];
                let does = Does::Advance { how, nth: 0 };
                session_does_as(&host, &session, &op, does).await?;
            }
            7..=8 => {
                let next = ALL[rng.gen_range(0..ALL.len())];
                let next = (next != of && rng.gen_bool(0.85)).then(|| next.to_owned());
                let (last, revision) = by.entry(of).or_default();
                *revision += 1;
                last.clone_from(&next);
                let (by, revision) = (next, *revision);
                session_does_as(&host, &session, &op, Does::Replace { by, revision }).await?;
            }
            9 => {
                let refused = [None, Some(Refusal::Reserved)][rng.gen_range(0..2)];
                session_does_as(&host, &session, &op, Does::Refuse(refused)).await?;
            }
            10 => {
                host.shutdown().await?;
                drop(host);
                host = home(dir.path()).await?;
            }
            // A delivery that failed is overtaken by later ones.
            11 => host.ledger().write(WriteClass::Control, |home| {
                let mix = "UPDATE deliveries SET due_at_ms=(id*7)%5 WHERE kind='message'";
                home.db().execute(mix, [])?;
                Ok(())
            })?,
            _ => {
                host.deliver_due().await?;
            }
        }
    }
    for of in ALL {
        let session = format!("session:{of}");
        session_does_as(&host, &session, &format!("end/{of}"), Does::Refuse(None)).await?;
    }
    settle(&host).await?;
    for of in ALL {
        session_does_as(
            &host,
            &format!("session:{of}"),
            &format!("drain/{of}"),
            Does::Drain(1),
        )
        .await?;
    }
    settle(&host).await?;
    assert!(host.parked_deliveries(10)?.is_empty(), "seed {seed}");
    let sessions: Vec<_> = ALL.iter().map(|of| (*of, peer(&host, of))).collect();
    for (of, all) in &sessions {
        if let Some((_, revision)) = by.get(of) {
            let last = HandoffAnswer::Following {
                revision: *revision,
            };
            assert!(all.answers.contains(&last), "seed {seed} {of}");
        }
        let drained = HandoffAnswer::Drained { revision: 1 };
        // It may have been asked for one that is with the agent.
        let turn = |held: &Held| {
            use NoticeState::{Sending, Sent};
            matches!(held.state, Sending | Sent { turn_over: false })
        };
        if !all.notices.values().any(turn) {
            assert!(all.answers.contains(&drained), "seed {seed} {of}");
        }
    }
    let mut seen = [0; 3];
    for n in told {
        let case = format!("seed {seed} n{n}");
        let id = id(n);
        let (mut places, mut lease) = (0, false);
        for (of, all) in &sessions {
            lease |= all.ended.contains(&format!("c{n}"));
            places += all.sent.iter().filter(|sent| **sent == id).count();
            let Some(entry) = row(&host, of, &id) else {
                assert!(!all.notices.contains_key(&id), "{case} {of}");
                continue;
            };
            let state = all.notices.get(&id).map(|held| held.state);
            let open = matches!(state, Some(NoticeState::Waiting | NoticeState::Sending));
            places += usize::from(open);
            match &entry.moving {
                Some(Moving::To(to)) => {
                    assert_eq!(state, Some(NoticeState::Withdrawn), "{case} {of}");
                    assert_eq!(entry.notice.reason.as_deref(), Some("handed_off"), "{case}");
                    assert!(row(&host, to, &id).is_some(), "{case} {of} {to}");
                    seen[0] += 1;
                }
                Some(Moving::Held) => {
                    assert_eq!(state, Some(NoticeState::Withdrawn), "{case} {of}");
                    assert_eq!(entry.notice.state, State::Enqueued, "{case} {of}");
                    places += 1;
                    seen[1] += 1;
                }
                None => {
                    seen[2] += 1;
                    // Nobody who may have it was forgotten.
                    let next = by.get(of).and_then(|(next, _)| next.as_ref());
                    if let (Some(NoticeState::Waiting), Some(next)) = (state, next) {
                        let had = &entry.kept.as_ref().unwrap().had;
                        assert!(had.contains(next), "{case} {of}");
                    }
                }
                Some(Moving::Asked) => assert_ne!(state, Some(NoticeState::Withdrawn), "{case}"),
            }
        }
        assert_eq!(places, 1, "{case}: it is in one place, or was sent once");
        assert!(lease, "{case}: its lease");
    }
    host.shutdown().await?;
    Ok(seen)
}

/// Handoffs in any order, forth and back, with mail that overtakes other mail, sessions
/// that refuse, and a Home that stops in between: a notice is sent once at most, and
/// none is lost.
#[tokio::test]
async fn a_replaced_session_passes_on_what_it_never_sent() -> Result<()> {
    let mut seen = [0; 3];
    for seed in 0..60 {
        for (all, new) in seen.iter_mut().zip(run(seed).await?) {
            *all += new;
        }
    }
    assert!(seen.iter().all(|count| *count > 10), "{seen:?}");
    Ok(())
}

/// The host says it for a session of the Hub, and asks again until nothing is on its
/// way. What was sent stays, and so does a result that was read.
#[tokio::test]
async fn the_host_may_say_that_a_session_was_replaced() -> Result<()> {
    let dir = tempdir()?;
    let host = home(dir.path()).await?;
    for n in 0..3 {
        give(&host, &format!("t{n}"), &tell(n, 0)).await?;
    }
    settle(&host).await?;
    let on = || Does::Advance {
        how: How::On,
        nth: 0,
    };
    // The last one is sent.
    session_does(&host, "on", on()).await?;
    session_does(&host, "sent", on()).await?;
    settle(&host).await?;
    give(&host, "read", &untell(1)).await?;
    let replaced = |by: Option<&str>, revision| Command::Replaced {
        by: by.map(Into::into),
        revision,
    };
    give(&host, "r2", &replaced(Some("n"), 2)).await?;
    // An older handoff says nothing any more.
    give(&host, "r1", &replaced(None, 1)).await?;
    let drain = Command::Drain { revision: 3 };
    assert_eq!(give(&host, "d1", &drain).await?, Reply::Waiting);
    settle(&host).await?;
    assert_eq!(
        give(&host, "r2 again", &replaced(Some("n"), 2)).await?,
        Reply::Done
    );
    let all = super::session(&host, "session:n");
    assert_eq!(all.told.len(), 1);
    let (notice, text) = &all.told[0];
    assert_eq!(*notice, id(0));
    assert!(text.starts_with("[Matrix] For the session you took over (s)"));
    assert!(text.ends_with("\n\ndone"));
    assert_eq!(entry(&host, 1).unwrap().notice.state, State::Consumed);
    let sent = entry(&host, 2).unwrap();
    assert_eq!(sent.notice.state, State::Enqueued);
    assert_eq!(
        sessions(&host).answers,
        [],
        "the host asked, not the session"
    );
    host.shutdown().await?;
    Ok(())
}
