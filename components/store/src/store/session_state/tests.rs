use super::{test_support::Pair, *};

fn subject() -> Subject {
    Subject {
        session: "sample".into(),
        incarnation: 10,
        owner_generation: 1,
        origins: Origins {
            main: Some(4),
            home: None,
        },
    }
}

fn at(generation: u64) -> Witness {
    Witness {
        subject: subject(),
        generation,
        transfer: format!("move-{generation}"),
    }
}

fn marked(mark: Mark) -> Main {
    Main {
        mark: Some(mark),
        returned: None,
    }
}

#[test]
fn state_recovery_matches_every_transfer_boundary() {
    use LedgerState::{Actor, Leaving, Prepared, Returned, Unreadable, Unused};
    use Recovery::{FinishMove, FinishReturn, Hold, UndoMove, UndoReturn};
    let first = Intent {
        previous: None,
        next: at(1),
    };
    let back = Intent {
        previous: Some(at(1)),
        next: at(2),
    };
    let again = Intent {
        previous: Some(at(2)),
        next: at(3),
    };
    let main = Main::default();
    let moving = marked(Mark::Moving(first.clone()));
    let moved = marked(Mark::Moved(at(1)));
    let returning = marked(Mark::Returning(back.clone()));
    let returned = Main {
        mark: None,
        returned: Some(at(2)),
    };
    let removing = Main {
        mark: Some(Mark::Moving(again.clone())),
        returned: Some(at(2)),
    };
    let columns = [
        Unused,
        Prepared(first),
        Actor(at(1)),
        Leaving(back),
        Returned(at(2)),
        Prepared(again),
        Actor(at(3)),
    ];
    for (row, expected) in [
        (
            main,
            [Recovery::Main, UndoMove, Hold, Hold, Hold, Hold, Hold],
        ),
        (moving, [Hold, UndoMove, FinishMove, Hold, Hold, Hold, Hold]),
        (
            moved,
            [Hold, Hold, Recovery::Home, UndoReturn, Hold, Hold, Hold],
        ),
        (
            returning,
            [Hold, Hold, Hold, UndoReturn, FinishReturn, Hold, Hold],
        ),
        (
            returned,
            [Hold, Hold, Hold, Hold, Recovery::Main, UndoMove, Hold],
        ),
        (
            removing,
            [Hold, Hold, Hold, Hold, Hold, UndoMove, FinishMove],
        ),
        (marked(Mark::Held), [Hold; 7]),
    ] {
        for (ledger, want) in columns.iter().zip(expected) {
            assert_eq!(
                recover(&subject(), &row, ledger),
                want,
                "{row:?} {ledger:?}"
            );
        }
        assert_eq!(
            recover(&subject(), &row, &Unreadable),
            if row.mark.is_some() {
                Hold
            } else {
                Recovery::DisplayOnly
            }
        );
        assert_eq!(
            recover(&subject(), &row, &LedgerState::Purged),
            Recovery::FinishPurge
        );
    }
}

#[test]
fn state_recovery_checks_identity_and_both_epochs() {
    let moved = marked(Mark::Moved(at(1)));
    let home = LedgerState::Actor(at(1));
    for change in 0..6 {
        let mut now = subject();
        match change {
            0 => now.session = "other".into(),
            1 => now.incarnation += 1,
            2 => now.owner_generation += 1,
            3 => now.origins.main = Some(5),
            4 => now.origins.home = Some(1),
            _ => {
                now.origins = Origins {
                    main: Some(5),
                    home: Some(1),
                }
            }
        }
        assert_eq!(recover(&now, &moved, &home), Recovery::Hold);
    }
    let mut fork = at(1);
    fork.transfer = "other".into();
    assert_eq!(
        recover(&subject(), &moved, &LedgerState::Actor(fork)),
        Recovery::Hold
    );
    for previous in [at(1), at(3), at(u64::MAX)] {
        let bad = Intent {
            previous: Some(previous),
            next: at(1),
        };
        let row = Main {
            mark: Some(Mark::Moving(bad.clone())),
            returned: bad.previous.clone(),
        };
        assert_eq!(
            recover(&subject(), &row, &LedgerState::Prepared(bad)),
            Recovery::Hold
        );
    }
}

#[tokio::test]
async fn state_fixture_reopens_two_files_without_side_effects() -> Result<()> {
    let mut pair = Pair::new().await?;
    assert!(pair.dir.path().join("main.sqlite").is_file());
    assert!(pair.dir.path().join("home/home.sqlite3").is_file());
    pair.worker.start(pair.clock_ms);
    pair.worker.send(pair.clock_ms, "original");
    pair.claim = Some("outstanding".into());
    pair.clock_ms += 1;
    let pair = pair.restart().await;
    assert_eq!(
        pair.store.load_restore_index().await?[0].meta.title,
        "stale"
    );
    assert_eq!(pair.clock_ms, 101);
    assert_eq!(pair.claim.as_deref(), Some("outstanding"));
    assert_eq!(pair.worker.starts, [100]);
    assert_eq!(pair.worker.frames, [(100, "original".to_owned())]);
    assert_eq!(pair.worker.position, 1);
    Ok(())
}
