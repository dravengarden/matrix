use std::collections::{BTreeMap, BTreeSet};

use rusqlite::types::Value as Sql;
use serde_json::json;

use super::*;
use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};
use crate::agent_model::{Event, Status};
use crate::session_binding::rows::{Native, Part, Place};
use crate::session_binding::{
    Binding, Release,
    workers::{Epoch, Fit},
};
use crate::transcript::{
    position::Position,
    projection::ProjectionState,
    record::{RowWrite, SessionCommit},
};

const S: &str = "sess-1";
const OTHER: &str = "sess-2";
const WRITER: Writer = Writer {
    part: 1,
    owner: 1,
    tracks_natives: true,
};
const AT_HOME: Part = Part {
    place: Place::Actor,
    generation: 1,
};

fn binding() -> Binding {
    Binding {
        agent_no: 1,
        release: Release {
            version: Some("1".into()),
            digest: Some("digest".into()),
            behavior: Some(json!({"a": 1})),
        },
        auth_generation: Some(4),
        execution: Some(json!({"runtime": "r"})),
        cwd: "/work".into(),
        native_id: None,
        colocated_failure: Some(json!("failed")),
        colocated_request: Some("request".into()),
        cleared_natives: Some(json!(["old"])),
        reload_rollback: Some(json!({"b": 2})),
        auth_recovery: Some(json!({"c": 3})),
        update_when_idle: Some(json!(true)),
        mcp: Some(json!([1])),
    }
}

fn native(id: &str, agent_no: i64) -> Native {
    Native {
        id: id.into(),
        agent_no,
        created_at_ms: 1,
        released_at_ms: None,
        cleared_at_ms: None,
    }
}

fn launch() -> Launch {
    Launch {
        agent_no: 1,
        version: Some("1".into()),
        digest: Some("digest".into()),
        login: Login::Generation(Some(4)),
        cwd: "/work".into(),
    }
}

fn report(epoch: &str) -> Report {
    Report {
        writer: WRITER,
        epoch: epoch.into(),
        launch: Some(launch()),
        native: None,
    }
}

/// Row `seq` of a session, which is event `seq` of the worker.
fn row(session: &str, epoch: &str, seq: u64) -> SessionCommit {
    let started = Event::Lifecycle {
        status: Status::Running,
        detail: Some(seq.to_string()),
    };
    SessionCommit {
        session_id: session.into(),
        cleared_before: None,
        continues: (seq > 1).then_some(seq),
        next_seq: seq + 1,
        freeze_floor: seq + 1,
        projection: ProjectionState::default(),
        forks: Vec::new(),
        rows: vec![RowWrite {
            seq,
            payload: Some(serde_json::to_value(started).unwrap()),
            open: None,
            anchor_key: None,
            consumed: None,
        }],
        positions: vec![Position {
            worker_epoch: epoch.into(),
            durable: seq,
        }],
        skipped: Vec::new(),
        decisions: Vec::new(),
        ops: Vec::new(),
    }
}

struct Home {
    home: HomeWriter,
    dir: tempfile::TempDir,
}

fn open(dir: &tempfile::TempDir) -> HomeWriter {
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let mut home = HomeWriter::open(dir.path(), 10, 1_000, Startup::Live, evidence).unwrap();
    home.install_core::<SessionTables>().unwrap();
    home.install_core::<TranscriptTables>().unwrap();
    home
}

impl Home {
    /// A session of an actor whose state is here.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut home = Self {
            home: open(&dir),
            dir,
        };
        home.rows(|tx| {
            tx.execute_batch(rows::STEP)?;
            session_rows::take(tx, S)?;
            let before = rows::part(tx, S)?;
            rows::change_part(tx, S, before, AT_HOME)?;
            rows::put(tx, S, &binding(), &[native("before", 0)])
        });
        home
    }

    /// The Controller is killed and starts again.
    fn restart(self) -> Self {
        let Self { home, dir } = self;
        drop(home);
        let home = open(&dir);
        Self { home, dir }
    }

    fn rows<T>(&mut self, act: impl FnOnce(&Tx<'_>) -> Result<T>) -> T {
        self.home.core::<SessionTables, _>(act).unwrap()
    }

    fn store(&mut self, of: Vec<SessionCommit>, reports: &[Report]) -> BTreeMap<String, Fence> {
        let commit = Commit {
            at_ms: 9,
            bytes: 0,
            sessions: of,
            incidents: Vec::new(),
        };
        let reports = reports
            .iter()
            .map(|it| (S.to_owned(), it.clone()))
            .collect();
        let act =
            |tx: &CoreTx<'_, TranscriptTables>| store(tx, &commit, Staged::default(), &reports);
        self.home.core::<TranscriptTables, _>(act).unwrap().1
    }

    /// The fence of a commit with one row of [`S`].
    fn one(&mut self, seq: u64, report: &Report) -> Option<Fence> {
        let of = vec![row(S, &report.epoch, seq)];
        self.store(of, std::slice::from_ref(report)).remove(S)
    }

    fn operate(&mut self, writer: Writer, id: &str, read: i64, change: Change<'_>) -> Operated {
        let operation = Operation { id, read, change };
        self.rows(|tx| operate(tx, S, writer, operation, 9))
    }

    fn stored(&mut self) -> Stored {
        self.rows(|tx| Ok(rows::read(tx, S)?.unwrap().0))
    }

    /// Every row that these commits can change.
    fn dump(&mut self) -> Vec<Vec<Sql>> {
        self.rows(|tx| {
            let mut all = Vec::new();
            for table in [
                "session_parts",
                "session_bindings",
                "session_natives",
                "session_workers",
                "transcript_rows",
                "transcript_positions",
            ] {
                let mut query = tx.prepare(&format!("SELECT * FROM core_{table} ORDER BY 1,2"))?;
                let columns = query.column_count();
                let found =
                    query.query_map([], |row| (0..columns).map(|at| row.get(at)).collect())?;
                for row in found {
                    all.push(row?);
                }
            }
            Ok(all)
        })
    }
}

fn clear() -> Change<'static> {
    Change::Clear {
        discarded: json!(["old", "native"]),
    }
}

#[test]
fn a_binding_comes_back_as_it_was_stored() {
    let mut home = Home::new();
    let stored = home.stored();
    assert_eq!((stored.revision, stored.binding), (1, binding()));
    // A second one does not replace it.
    let again = |tx: &Tx<'_>| rows::put(tx, S, &binding(), &[]);
    assert!(home.home.core::<SessionTables, _>(again).is_err());
}

#[test]
fn an_operation_that_is_repeated_changes_nothing_more() {
    let mut home = Home::new();
    let change = || Change::Native(Some("native".into()));
    let Operated::Done(done) = home.operate(WRITER, "op", 1, change()) else {
        panic!("it read the current revision");
    };
    assert_eq!(done.revision, 2);
    let after = home.dump();
    assert_eq!(
        home.operate(WRITER, "op", 1, change()),
        Operated::Done(done)
    );
    assert_eq!(home.operate(WRITER, "other", 1, change()), Operated::Stale);
    assert_eq!(home.dump(), after);
}

#[test]
fn a_writer_of_another_time_writes_nothing() {
    let mut home = Home::new();
    let after = home.dump();
    let writers = [Writer { part: 2, ..WRITER }, Writer { owner: 2, ..WRITER }];
    let refused = |home: &mut Home, writer| {
        let change = Change::Native(Some("native".into()));
        let fenced = home.operate(writer, "op", 1, change);
        assert_eq!(fenced, Operated::Fenced(Fence::Moved));
        let report = Report {
            writer,
            ..report("one")
        };
        assert_eq!(home.one(1, &report), Some(Fence::Moved));
    };
    for writer in writers {
        refused(&mut home, writer);
    }
    assert_eq!(home.dump(), after);

    // On its way back, and when it is back: the generation is still the same.
    for place in [Place::Leaving, Place::Main] {
        home.rows(|tx| {
            let to = Part { place, ..AT_HOME };
            rows::change_part(tx, S, rows::part(tx, S)?, to)?;
            assert!(rows::check(tx, S, 1).is_err());
            Ok(())
        });
        let after = home.dump();
        refused(&mut home, WRITER);
        assert_eq!(home.dump(), after);
    }
}

#[test]
fn a_part_changes_only_from_what_it_is_and_never_goes_back() {
    let mut home = Home::new();
    let after = home.dump();
    let leaving = Part {
        place: Place::Leaving,
        generation: 1,
    };
    let older = Part {
        generation: 0,
        ..leaving
    };
    for (from, to) in [(leaving, AT_HOME), (AT_HOME, older)] {
        let act = |tx: &Tx<'_>| rows::change_part(tx, S, from, to);
        assert!(home.home.core::<SessionTables, _>(act).is_err());
    }
    assert_eq!(home.dump(), after);
}

#[test]
fn output_of_the_worker_is_stored_with_its_epoch_and_conversation() {
    let mut home = Home::new();
    let first = Report {
        native: Some("native".into()),
        ..report("one")
    };
    assert_eq!(home.one(1, &first), None);
    let stored = home.stored();
    assert_eq!(stored.revision, 2);
    assert_eq!(stored.binding.native_id.as_deref(), Some("native"));
    let after = home.dump();
    // Whoever did not hear of the commit repeats it.
    assert_eq!(home.one(1, &first), None);
    assert_eq!(home.dump(), after);

    // Another epoch that fits ends it. What it still says is not stored.
    assert_eq!(home.one(2, &report("two")), None);
    let workers = home.rows(|tx| rows::workers(tx, S));
    assert_eq!(workers.get("one"), Some(Epoch::Ended));
    assert_eq!(workers.current(), Some("two"));
    let after = home.dump();
    assert_eq!(home.one(3, &first), Some(Fence::Worker(Seen::Held)));
    assert_eq!(home.dump(), after);
}

#[test]
fn output_of_a_worker_that_does_not_fit_is_not_stored() {
    let mut home = Home::new();
    let after = home.dump();
    let mut wrong = vec![None];
    for change in [
        |it: &mut Launch| it.agent_no = 2,
        |it: &mut Launch| it.version = None,
        |it: &mut Launch| it.digest = Some("other".into()),
        |it: &mut Launch| it.login = Login::Generation(Some(3)),
        |it: &mut Launch| it.cwd = "/other".into(),
    ] {
        let mut launch = launch();
        change(&mut launch);
        wrong.push(Some(launch));
    }
    for launch in wrong {
        let report = Report {
            launch,
            ..report("one")
        };
        let fence = home.one(1, &report);
        assert_eq!(fence, Some(Fence::Worker(Seen::Unknown)), "{report:?}");
    }
    // Rows of two epochs under one report, and rows without a report.
    let mixed = home.store(vec![row(S, "two", 1)], &[report("one")]);
    assert_eq!(mixed.get(S), Some(&Fence::OtherWorker));
    let unchecked = home.store(vec![row(S, "one", 1)], &[]);
    assert_eq!(unchecked.get(S), Some(&Fence::Moved));
    assert_eq!(home.dump(), after);

    // The default account has no generation of its login.
    let default = Report {
        launch: Some(Launch {
            login: Login::Default,
            ..launch()
        }),
        ..report("one")
    };
    assert_eq!(home.one(1, &default), None);
}

/// Killed after the reload was stored and before the old worker was stopped.
#[test]
fn a_worker_of_before_a_reload_gets_no_prompt_after_a_restart() {
    let release = |version: &str| Release {
        version: Some(version.into()),
        ..binding().release
    };
    let mut home = Home::new();
    assert_eq!(home.one(1, &report("one")), None);
    let reload = Change::Reload {
        release: release("2"),
        login: Login::Generation(Some(4)),
        rollback: None,
    };
    let done = home.operate(WRITER, "reload", 1, reload);
    assert!(matches!(done, Operated::Done(_)));

    let mut home = home.restart();
    let after = home.dump();
    let mut workers = home.rows(|tx| rows::workers(tx, S));
    assert_eq!(workers.current(), None);
    // Whatever its Machine says of it, and also if it says nothing.
    for fit in [Fit::Untold, Fit::No, Fit::Yes] {
        assert!(!workers.connected("one", fit).takes_prompts(), "{fit:?}");
    }
    let silent = Report {
        launch: None,
        ..report("one")
    };
    for said in [report("one"), silent] {
        let fence = home.one(2, &said);
        assert_eq!(fence, Some(Fence::Worker(Seen::Outdated)));
    }
    assert_eq!(home.dump(), after);

    // If the reload is undone, it is the worker again.
    let undo = Change::Undo {
        release: release("1"),
        target: crate::session_binding::Target {
            version: "2",
            digest: "digest",
        },
        login: Login::Generation(Some(4)),
    };
    let done = home.operate(WRITER, "undo", 2, undo);
    assert!(matches!(done, Operated::Done(_)));
    let workers = home.rows(|tx| rows::workers(tx, S));
    assert_eq!(workers.current(), Some("one"));
    assert_eq!(home.one(2, &report("one")), None);

    // Else the worker of the new release takes its place, and it is over.
    let reload = Change::Reload {
        release: release("2"),
        login: Login::Generation(Some(4)),
        rollback: None,
    };
    let done = home.operate(WRITER, "again", 3, reload);
    assert!(matches!(done, Operated::Done(_)));
    let mut next = report("two");
    next.launch.as_mut().unwrap().version = Some("2".into());
    assert_eq!(home.one(3, &next), None);
    let workers = home.rows(|tx| rows::workers(tx, S));
    assert_eq!(workers.current(), Some("two"));
    assert_eq!(workers.get("one"), Some(Epoch::Ended));
}

/// A sign-in is no change of its own yet, so the rows say it here.
#[test]
fn a_worker_of_an_earlier_login_gets_no_prompt() {
    let mut home = Home::new();
    assert_eq!(home.one(1, &report("one")), None);
    home.rows(|tx| {
        tx.execute(
            "UPDATE core_session_bindings SET provider_auth_generation=5",
            [],
        )?;
        Ok(())
    });
    let mut home = home.restart();
    let mut workers = home.rows(|tx| rows::workers(tx, S));
    assert_eq!(workers.connected("one", Fit::Untold), Seen::Outdated);
}

/// The default account has no generation that counts, but a directory all the same.
#[test]
fn a_sign_in_of_the_default_account_leaves_its_worker_and_another_directory_does_not() {
    let mut home = Home::new();
    let default = Launch {
        login: Login::Default,
        ..launch()
    };
    let report = Report {
        launch: Some(default),
        ..report("one")
    };
    assert_eq!(home.one(1, &report), None);
    for (change, expected) in [
        ("provider_auth_generation=5", Seen::Current),
        ("cwd='/elsewhere'", Seen::Outdated),
    ] {
        home.rows(|tx| {
            tx.execute(&format!("UPDATE core_session_bindings SET {change}"), [])?;
            Ok(())
        });
        home = home.restart();
        let mut workers = home.rows(|tx| rows::workers(tx, S));
        assert_eq!(workers.connected("one", Fit::Untold), expected, "{change}");
    }
}

/// The Clear is stored while an event of the worker it ends is gathered.
#[test]
fn a_gathered_event_of_a_worker_that_a_clear_ends_is_not_stored() {
    let mut home = Home::new();
    let mut gathered = report("one");
    gathered.native = Some("native".into());
    assert_eq!(home.one(1, &gathered), None);
    let read = home.stored().revision;
    let Operated::Done(cleared) = home.operate(WRITER, "clear", read, clear()) else {
        panic!("it read the current revision");
    };
    assert_eq!(cleared.binding.native_id, None);

    let after = home.dump();
    // The session beside it, which is not here, is stored all the same.
    let of = vec![row(S, "one", 2), row(OTHER, "its", 1)];
    let fenced = home.store(of, &[gathered.clone()]);
    let expected = Fence::Worker(Seen::Replaceable);
    assert_eq!(fenced, BTreeMap::from([(S.to_owned(), expected)]));
    let now = home.dump();
    assert!(after.iter().all(|row| now.contains(row)));
    assert_eq!(now.len(), after.len() + 2);

    // Nor does the next worker bring the discarded conversation back.
    gathered.epoch = "two".into();
    assert_eq!(home.one(2, &gathered), Some(Fence::Discarded));
    assert_eq!(home.dump(), now);
    let natives = home.rows(|tx| rows::natives(tx, S));
    assert!(natives.iter().all(|native| native.cleared_at_ms == Some(9)));
}

#[test]
fn a_purge_hears_of_every_conversation_and_the_worktree() {
    let mut home = Home::new();
    // A Provider whose conversations nobody lists: the binding has the only trace.
    let unlisted = Writer {
        tracks_natives: false,
        ..WRITER
    };
    for (writer, id, read) in [(WRITER, "a", 1), (WRITER, "b", 2), (unlisted, "c", 3)] {
        let done = home.operate(writer, id, read, Change::Native(Some(id.into())));
        assert!(matches!(done, Operated::Done(_)));
    }
    let found = home.rows(|tx| rows::for_purge(tx, S));
    let ids = |ids: &[&str]| {
        ids.iter()
            .map(|id| (*id).to_owned())
            .collect::<BTreeSet<_>>()
    };
    let natives = BTreeMap::from([(0, ids(&["before"])), (1, ids(&["a", "b", "c"]))]);
    assert_eq!(found.natives, natives);
    assert_eq!(found.execution, binding().execution);
    assert_eq!(found.cwd, "/work");

    // A conversation of another agent is not taken over.
    let taken = |tx: &Tx<'_>| {
        let change = Change::Native(Some("before".into()));
        let operation = Operation {
            id: "taken",
            read: 4,
            change,
        };
        operate(tx, S, WRITER, operation, 9)
    };
    assert!(home.home.core::<SessionTables, _>(taken).is_err());

    home.rows(|tx| rows::forget(tx, S));
    let gone = home
        .home
        .core::<SessionTables, _>(|tx| rows::for_purge(tx, S));
    assert!(gone.is_err(), "nobody knows what would stay behind");
}
