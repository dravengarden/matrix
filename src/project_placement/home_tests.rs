//! The placement in both places, and every point at which a move can end.
use std::{path::Path, sync::mpsc};

use anyhow::{Result, bail};
use matrix_store::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup, WriteClass},
    placement_record::{self, Record, import_for_test},
};

use super::{
    Configuration, Policy, Store,
    decision_tests::{Numbers, answers},
    home::Places,
};

const REFUSED: &str = "rollback_release_unverified";

struct Host(tempfile::TempDir);

impl Host {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("data")).unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
        let host = Self(dir);
        host.set_floor(matrix_store::ledger_format::PLACEMENT);
        host
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.0.path().join(name)
    }

    fn file(&self) -> std::path::PathBuf {
        self.path("data/project-placement.json")
    }

    fn mark(&self) -> Option<String> {
        std::fs::read_to_string(self.path("data/project-placement.place")).ok()
    }

    fn set_mark(&self, mark: &str) {
        std::fs::write(
            self.path("data/project-placement.place"),
            format!("\"{mark}\""),
        )
        .unwrap();
    }

    fn set_floor(&self, reader: u32) {
        let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
        std::fs::write(self.path("floor"), text).unwrap();
    }

    fn places(&self) -> Places {
        Places {
            directory: self.path("data"),
            home: Some(self.path("home")),
        }
    }

    fn ledger(&self) -> Ledger {
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let home = self.path("home");
        Ledger::start(HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap())
    }

    /// A start as a later release makes it.
    fn start(&self) -> Store {
        let source = self.places().locate().unwrap();
        Store::open(source, Some("ovh".into())).unwrap()
    }

    fn move_with(
        &self,
        store: &Store,
        ledger: &Ledger,
        import: fn(&Ledger, &Path, Record) -> Result<()>,
    ) -> Result<()> {
        store.move_as(&self.places(), ledger, &self.path("floor"), import)
    }
}

fn edit(store: &Store, machine: &str) -> Result<Configuration> {
    let revision = store.snapshot().revision;
    let policy = Policy {
        hosts_projects: false,
        ..Policy::default()
    };
    store.update(&revision, machine.into(), policy, false)
}

fn text(value: &Configuration) -> Vec<u8> {
    serde_json::to_vec_pretty(value).unwrap()
}

/// The same edits give the same answers in the file, in the ledger, after a
/// restart in each, and back in the file.
#[test]
fn both_places_give_the_same_answers() {
    let mut numbers = Numbers(11);
    for case in 0..40 {
        let (moved, stays) = (Host::new(), Host::new());
        let mut stores = [moved.start(), stays.start()];
        let mut ledger = moved.ledger();
        let change = |stores: &[Store; 2], numbers: &mut Numbers| {
            for _ in 0..numbers.below(4) {
                let machine = ["ovh", "hawk", "falcon"][numbers.below(3)];
                let (policy, preferred) = (numbers.policy(), numbers.percent(30));
                let stale = numbers.percent(20);
                let results = stores.each_ref().map(|store| {
                    let known = store.snapshot().revision;
                    let expected = if stale { "stale" } else { &known };
                    let saved = store.update(expected, machine.into(), policy.clone(), preferred);
                    saved.map(|_| ()).map_err(|error| error.to_string())
                });
                assert_eq!(results[0], results[1]);
                assert_eq!(results[0].is_err(), stale);
            }
            let [a, b] = stores.each_ref().map(|store| answers(&store.snapshot()));
            assert_eq!(a, b, "case {case}");
        };
        change(&stores, &mut numbers);

        let before = stores[0].snapshot();
        let file = std::fs::read(moved.file()).ok();
        moved
            .move_with(&stores[0], &ledger, import_for_test)
            .unwrap();
        // Same text and revision, so the egress evidence stays valid.
        assert_eq!(text(&stores[0].snapshot()), text(&before));
        let record = ledger.read(placement_record::read).unwrap().unwrap();
        assert_eq!((record.revision, record.text), (before.revision, file));
        change(&stores, &mut numbers);

        let known = text(&stores[0].snapshot());
        drop(ledger);
        let [_, stayed] = stores;
        stores = [moved.start(), stayed];
        assert_eq!(text(&stores[0].snapshot()), known);
        // Before the Home is open the placement answers, and is not edited.
        let error = edit(&stores[0], "ovh").unwrap_err().to_string();
        assert_eq!(error, "the Home is not open");
        ledger = moved.ledger();
        stores[0].connect(&moved.places(), &ledger).unwrap();
        change(&stores, &mut numbers);

        let known = stores[0].snapshot();
        stores[0].move_to_file(&moved.places(), &ledger).unwrap();
        assert_eq!(moved.mark(), None);
        assert_eq!(ledger.read(placement_record::read).unwrap(), None);
        if known.revision == "bootstrap" {
            assert!(!moved.file().exists());
        } else {
            assert_eq!(std::fs::read(moved.file()).unwrap(), text(&known));
        }
        change(&stores, &mut numbers);
        let [last, stayed] = stores;
        let known = text(&last.snapshot());
        stores = [moved.start(), stayed];
        assert_eq!(text(&stores[0].snapshot()), known);
        // And it can go there again.
        moved
            .move_with(&stores[0], &ledger, import_for_test)
            .unwrap();
        change(&stores, &mut numbers);
    }
}

/// A file that a person wrote keeps its spaces and its order of fields.
#[test]
fn the_text_goes_there_and_back_byte_for_byte() {
    let host = Host::new();
    let written = br#"{ "revision":"by-hand",  "schema":1,
        "machines":{}, "default_runtime_machine_id":null }"#;
    std::fs::write(host.file(), written).unwrap();
    let (store, ledger) = (host.start(), host.ledger());
    host.move_with(&store, &ledger, import_for_test).unwrap();
    let stored = ledger.read(placement_record::read).unwrap().unwrap();
    assert_eq!(stored.text.unwrap(), written);
    // The old file is still there: without it an old release allows all.
    assert_eq!(std::fs::read(host.file()).unwrap(), written);
    std::fs::write(host.file(), "damaged").unwrap();
    store.move_to_file(&host.places(), &ledger).unwrap();
    assert_eq!(std::fs::read(host.file()).unwrap(), written);
}

/// This release does not write the format, and a host that could go back to an
/// older release refuses.
#[test]
fn nothing_moves_before_the_release_and_the_host_allow_it() {
    let host = Host::new();
    let (store, ledger) = (host.start(), host.ledger());
    edit(&store, "ovh").unwrap();
    let floor = host.path("floor");
    let refused = store.move_to_home(&host.places(), &ledger, &floor);
    assert_eq!(refused.unwrap_err().to_string(), REFUSED);
    host.set_floor(matrix_store::ledger_format::PLACEMENT - 1);
    let refused = host.move_with(&store, &ledger, import_for_test);
    assert_eq!(refused.unwrap_err().to_string(), REFUSED);
    assert_eq!(host.mark(), None);
    // Edits go on in the file.
    let saved = edit(&store, "hawk").unwrap();
    assert_eq!(std::fs::read(host.file()).unwrap(), text(&saved));
}

#[test]
fn a_move_that_fails_leaves_one_place() {
    let host = Host::new();
    let (store, ledger) = (host.start(), host.ledger());
    let known = edit(&store, "ovh").unwrap();
    let failed = host.move_with(&store, &ledger, |_, _, _| bail!("before the commit"));
    assert_eq!(failed.unwrap_err().to_string(), "before the commit");
    assert_eq!(host.mark(), None);
    let known_in_file = edit(&store, "hawk").unwrap();
    assert_ne!(known.revision, known_in_file.revision);

    // The answer of the commit is lost: the ledger has it, and gets the edits.
    host.move_with(&store, &ledger, |ledger, floor, record| {
        import_for_test(ledger, floor, record)?;
        bail!("the answer was lost")
    })
    .unwrap();
    let saved = edit(&store, "falcon").unwrap();
    let stored = ledger.read(placement_record::read).unwrap().unwrap();
    assert_eq!(stored.text.unwrap(), text(&saved));
    assert_eq!(std::fs::read(host.file()).unwrap(), text(&known_in_file));
    // It does not move twice.
    assert!(host.move_with(&store, &ledger, import_for_test).is_err());
    drop((store, ledger));
    assert_eq!(text(&host.start().snapshot()), text(&saved));
}

/// The process ends between two steps, there or back.
#[test]
fn a_start_after_a_crash_finds_the_one_place() {
    // Before the commit there, or after the commit back.
    let host = Host::new();
    let known = edit(&host.start(), "ovh").unwrap();
    host.set_mark("moving");
    drop(host.ledger());
    let store = host.start();
    assert_eq!(text(&store.snapshot()), text(&known));
    assert_eq!(host.mark(), None);
    // After the commit there, or before the commit back.
    let ledger = host.ledger();
    host.move_with(&store, &ledger, import_for_test).unwrap();
    let saved = edit(&store, "hawk").unwrap();
    host.set_mark("moving");
    assert_eq!(text(&host.start().snapshot()), text(&saved));
    assert_eq!(host.mark().unwrap(), "\"moved\"");
    // The mark alone is gone: the ledger still decides.
    std::fs::remove_file(host.path("data/project-placement.place")).unwrap();
    assert_eq!(text(&host.start().snapshot()), text(&saved));
    assert_eq!(host.mark().unwrap(), "\"moved\"");
}

/// Never the old file, and never the default that allows everything.
#[test]
fn a_placement_that_moved_and_is_not_readable_is_lost() {
    type Damage = fn(&Host) -> Places;
    let damages: [Damage; 3] = [
        |host| {
            std::fs::remove_file(host.path("home/home.sqlite3")).unwrap();
            host.places()
        },
        |host| {
            std::fs::remove_file(host.path("home/home.sqlite3")).unwrap();
            host.set_mark("something else");
            host.places()
        },
        |host| Places {
            home: None,
            ..host.places()
        },
    ];
    for damage in damages {
        let host = Host::new();
        let (store, ledger) = (host.start(), host.ledger());
        edit(&store, "hawk").unwrap();
        host.move_with(&store, &ledger, import_for_test).unwrap();
        drop((store, ledger));
        for name in ["home.sqlite3-wal", "home.sqlite3-shm"] {
            let _ = std::fs::remove_file(host.path("home").join(name));
        }
        let places = damage(&host);
        let lost = Store::open(places.locate().unwrap(), Some("ovh".into())).unwrap();
        assert!(lost.snapshot().lost);
        assert!(!lost.snapshot().allows("ovh", "ovh"));
        let error = edit(&lost, "ovh").unwrap_err().to_string();
        assert_eq!(error, "the project placement is lost");
        assert!(host.mark().is_some());
    }
}

/// An unreadable ledger allows nothing and is not lost: the same process goes on
/// once it can be read, before and after its Home is open.
#[test]
fn a_ledger_that_can_be_read_again_needs_no_restart() {
    const HOME: &str = "home/home.sqlite3";
    let host = Host::new();
    let (store, ledger) = (host.start(), host.ledger());
    host.move_with(&store, &ledger, import_for_test).unwrap();
    let saved = edit(&store, "hawk").unwrap();
    drop((store, ledger));
    // The log would still answer, so all of it goes into the file first.
    let folded = rusqlite::Connection::open(host.path(HOME)).unwrap();
    folded
        .pragma_update(None, "journal_mode", "DELETE")
        .unwrap();
    drop(folded);
    let file = std::fs::read(host.path(HOME)).unwrap();
    std::fs::write(host.path(HOME), "not a database, not at all").unwrap();

    let store = host.start();
    let closed = store.snapshot();
    assert!(closed.unavailable && !closed.lost);
    assert!(!closed.allows("ovh", "ovh"));
    let error = edit(&store, "ovh").unwrap_err().to_string();
    assert_eq!(error, "the project placement is unavailable, try again");

    std::fs::write(host.path(HOME), file).unwrap();
    // A reader starts the look and does not wait for it.
    while store.snapshot().unavailable {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(text(&store.snapshot()), text(&saved));
    let error = edit(&store, "ovh").unwrap_err().to_string();
    assert_eq!(error, "the Home is not open");
    let ledger = host.ledger();
    store.connect(&host.places(), &ledger).unwrap();
    edit(&store, "ovh").unwrap();
}

/// After a move whose end is not known, an edit first looks where the placement is.
#[test]
fn an_edit_finds_the_placement_after_a_move_without_an_answer() {
    for arrives in [true, false] {
        let host = Host::new();
        let (store, ledger) = (host.start(), host.ledger());
        edit(&store, "hawk").unwrap();
        if arrives {
            host.move_with(&store, &ledger, import_for_test).unwrap();
        }
        host.set_mark("moving");
        *store.source.lock() = Box::new(super::home::Unreadable::new(&host.places(), "x".into()));
        let _ = store.ledger.set(ledger.clone());
        let saved = edit(&store, "ovh").unwrap();
        let in_ledger = ledger.read(placement_record::read).unwrap();
        assert_eq!(in_ledger.is_some(), arrives);
        let stored = in_ledger.map_or_else(
            || std::fs::read(host.file()).unwrap(),
            |record| record.text.unwrap(),
        );
        assert_eq!(stored, text(&saved));
    }
}

/// An edit waits for the ledger. Admission, which reads the snapshot, does not.
#[test]
fn readers_do_not_wait_for_an_edit() {
    let host = Host::new();
    let (store, ledger) = (host.start(), host.ledger());
    host.move_with(&store, &ledger, import_for_test).unwrap();
    let (started, wait_started) = mpsc::channel();
    let (release, wait_release) = mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            ledger.write(WriteClass::Control, move |_| {
                started.send(())?;
                Ok(wait_release.recv()?)
            })
        });
        wait_started.recv().unwrap();
        let editing = scope.spawn(|| edit(&store, "ovh"));
        while store.source.try_lock().is_some() {
            std::thread::yield_now();
        }
        assert_eq!(store.snapshot().revision, "bootstrap");
        release.send(()).unwrap();
        let saved = editing.join().unwrap().unwrap();
        assert_eq!(store.snapshot().revision, saved.revision);
    });
}
