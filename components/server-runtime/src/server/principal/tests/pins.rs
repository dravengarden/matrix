//! Pinned documents in the ledger, served by the Store like the tables.
use super::{open, rows, state, store};
use crate::{
    ledger_format,
    model::short_id,
    server::{home_admission_http::startup::OpenedHomeAdmission, principal::pin_commands},
    store::{
        DomainPlace, LedgerUnavailable, Store, fixtures,
        session_pinned_docs::{
            MAX_ACTIVE_PINS_PER_SESSION, PinnedDocError, PinnedDocInput, PinnedDocPlacementUpdate,
            rules::Command,
            sequence::{self, ANSWERS, OWNERS, Sequence},
        },
    },
};
use serde_json::json;
use std::path::Path;

/// As a start does it: look, open the Home, connect.
async fn started(dir: &Path) -> (Store, OpenedHomeAdmission) {
    let store = store(dir).await;
    store.locate_pins(Some(state(dir))).await.unwrap();
    let home = open(dir).await;
    connect(&store, &home).await;
    (store, home)
}

async fn connect(store: &Store, home: &OpenedHomeAdmission) {
    let ledger = home.service.ledger().await.unwrap();
    store
        .connect_pins(&ledger, pin_commands(&home.service))
        .await
        .unwrap();
}

async fn move_to_home(dir: &Path, store: &Store, home: &OpenedHomeAdmission) {
    let floor = dir.join("floor.json");
    let text = json!({"schema": 1, "readerSchema": ledger_format::PINS});
    std::fs::write(&floor, text.to_string()).unwrap();
    let ledger = home.service.ledger().await.unwrap();
    store
        .move_pins_for_test(&state(dir), &ledger, &floor)
        .await
        .unwrap();
    assert_eq!(store.pins_place().await, DomainPlace::Home);
}

/// Each snapshot holds its text, and nothing else is held.
fn check_objects(dir: &Path) -> usize {
    let ledger = state(dir).join("home.sqlite3");
    let held = rows(
        &ledger,
        "SELECT holder, digest FROM core_objects WHERE domain='pins' ORDER BY 1,2",
    );
    let snapshots = rows(
        &ledger,
        "SELECT owner||'/'||sha256, sha256 FROM core_pins_snapshots ORDER BY 1,2",
    );
    assert_eq!(held, snapshots);
    held.len()
}

/// Every answer, refusal and stored row is what the tables gave when it was
/// recorded.
#[tokio::test(flavor = "multi_thread")]
async fn the_recorded_answers_of_the_pinned_documents_come_from_the_ledger_too() {
    for (seed, large, digest) in ANSWERS {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let (store, home) = started(dir).await;
        move_to_home(dir, &store, &home).await;
        let lines = short_id::seeded(seed, sequence::run(&store, seed, large)).await;
        let lines = lines.unwrap();
        if let Some(dir) = std::env::var_os("PIN_ANSWERS") {
            let name = Path::new(&dir).join(format!("{seed}-ledger.txt"));
            std::fs::write(name, lines.join("\n")).unwrap();
        }
        let main = rows(
            &dir.join("main.sqlite"),
            "SELECT id FROM session_pinned_docs",
        );
        assert!(main.is_empty(), "a change reached the tables");
        assert!(check_objects(dir) > 0);
        let found = crate::digest::hex_sha256(lines.join("\n").as_bytes());
        assert_eq!(found, digest, "seed {seed}");
    }
}

/// One run over two restarts. With `moves` the documents are in the ledger
/// for its middle part.
async fn path(moves: bool) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (first, home) = started(dir).await;
    let mut run = Sequence::start(&first, 70, false).await.unwrap();
    run.steps(300).await.unwrap();
    if moves {
        let before = sequence::rows(&first).await.unwrap();
        move_to_home(dir, &first, &home).await;
        assert_eq!(sequence::rows(&first).await.unwrap(), before);
        assert!(check_objects(dir) > 0);
    }
    run.steps(300).await.unwrap();
    let before = sequence::rows(&first).await.unwrap();
    // The next start has to find the place by itself.
    let next = store(dir).await;
    let mut run = run.on(&next);
    drop((first, home));
    next.locate_pins(Some(state(dir))).await.unwrap();
    assert_eq!(sequence::rows(&next).await.unwrap(), before);
    let home = open(dir).await;
    connect(&next, &home).await;
    run.steps(300).await.unwrap();
    if moves {
        assert_eq!(next.pins_place().await, DomainPlace::Home);
        let before = sequence::rows(&next).await.unwrap();
        let ledger = home.service.ledger().await.unwrap();
        next.return_pins(&ledger).await.unwrap();
        assert_eq!(sequence::rows(&next).await.unwrap(), before);
        assert_eq!(check_objects(dir), 0);
    }
    assert_eq!(next.pins_place().await, DomainPlace::Main);
    run.steps(100).await.unwrap();
    let mut lines = run.lines;
    lines.extend(sequence::rows(&next).await.unwrap());
    lines
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_and_the_way_back_change_no_answer_about_pinned_documents() {
    let expected = short_id::seeded(7, Box::pin(path(false))).await;
    let found = short_id::seeded(7, Box::pin(path(true))).await;
    for (expected, found) in expected.iter().zip(&found) {
        assert_eq!(expected, found);
    }
    assert_eq!(expected.len(), found.len());
}

fn input(title: &str) -> PinnedDocInput {
    serde_json::from_value(json!({
        "presented_by": "human", "source_kind": "workspace_file", "title": title,
        "title_source": "controller", "request_feedback": false,
        "revision": {"revision_label": "Current"}
    }))
    .unwrap()
}

async fn add_session(store: &Store, id: &str) {
    let mut session = fixtures::session(id);
    session.owner_user_id = Some(OWNERS[0].into());
    store.insert_session(&session).await.unwrap();
}

async fn with_session(dir: &Path) -> (Store, OpenedHomeAdmission) {
    let (store, home) = started(dir).await;
    sequence::add_owners(&store).await.unwrap();
    add_session(&store, "one").await;
    move_to_home(dir, &store, &home).await;
    (store, home)
}

/// Each of them has seen a free slot, and the actor decides.
#[tokio::test(flavor = "multi_thread")]
async fn pins_at_the_same_time_do_not_pass_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _home) = with_session(dir.path()).await;
    let pins = (0..MAX_ACTIVE_PINS_PER_SESSION + 9).map(|number| {
        let store = store.clone();
        async move {
            let text = format!("text {number}");
            let input = input(&text);
            store
                .create_or_update_pinned_doc(OWNERS[0], "one", None, &input, &text, number)
                .await
        }
    });
    let pins = futures::future::join_all(pins).await;
    let refused: Vec<_> = pins.into_iter().filter_map(Result::err).collect();
    assert_eq!(refused.len(), 9);
    for error in refused {
        assert_eq!(error.downcast_ref(), Some(&PinnedDocError::ActiveLimit));
    }
    let docs = store.list_session_pinned_docs(OWNERS[0], "one").await;
    assert_eq!(docs.unwrap().len(), 24);
    assert_eq!(check_objects(dir.path()), 24);
}

/// Its caller has gone, and the documents are back in the main Store.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_command_does_not_write_to_a_ledger_without_the_documents() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, home) = with_session(dir).await;
    let doc = store
        .create_or_update_pinned_doc(OWNERS[0], "one", None, &input("A"), "text", 1)
        .await
        .unwrap();
    let ledger = home.service.ledger().await.unwrap();
    store.return_pins(&ledger).await.unwrap();
    let delete = Command::PinDelete { id: doc.id.clone() };
    let late = pin_commands(&home.service).pin(OWNERS[0], delete).await;
    let error = format!("{:#}", late.unwrap_err());
    assert!(error.contains("not in this ledger"), "{error}");
    let found = store.get_pinned_doc(OWNERS[0], &doc.id).await.unwrap();
    assert_eq!(found, Some(doc));
}

/// What every method answers: true if the ledger could not be asked.
async fn unavailable(store: &Store, id: &str, sha256: &str) -> Vec<bool> {
    let (owner, input) = (OWNERS[0], input("B"));
    let update = PinnedDocPlacementUpdate {
        promoted_to_sidebar: Some(true),
        ..PinnedDocPlacementUpdate::default()
    };
    let reads = [
        store.get_pinned_doc(owner, id).await.err(),
        store.get_pinned_doc_snapshot(owner, sha256).await.err(),
        store.list_session_pinned_docs(owner, "one").await.err(),
        store
            .list_session_pending_feedback_docs(owner, "one")
            .await
            .err(),
        store.list_sidebar_pinned_docs(owner).await.err(),
    ];
    let writes = [
        store
            .create_or_update_pinned_doc(owner, "one", None, &input, "new", 2)
            .await
            .err(),
        store
            .refresh_pinned_doc_snapshot(owner, id, &input.revision, "newer", 3)
            .await
            .err(),
        store
            .update_pinned_doc_placement(owner, id, &update, 4)
            .await
            .err(),
        store
            .clear_sidebar_folder_for_pinned_docs(owner, "folder", 5)
            .await
            .err(),
        store.purge_expired_unpinned_docs(6).await.err(),
        store.delete_pinned_doc(owner, id).await.err(),
    ];
    reads
        .into_iter()
        .chain(writes)
        .map(|error| {
            error.is_some_and(|error| {
                assert!(error.is::<LedgerUnavailable>(), "{error:#}");
                true
            })
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_ledger_no_old_pinned_document_answers() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (first, home) = started(dir).await;
    sequence::add_owners(&first).await.unwrap();
    add_session(&first, "one").await;
    // The row that the move leaves behind.
    let doc = first
        .create_or_update_pinned_doc(OWNERS[0], "one", None, &input("A"), "text", 1)
        .await
        .unwrap();
    move_to_home(dir, &first, &home).await;
    drop((first, home));

    // Before the Home is open the ledger can be read, and not written. What
    // changes nothing needs no writing.
    let store = store(dir).await;
    store.locate_pins(Some(state(dir))).await.unwrap();
    let found = unavailable(&store, &doc.id, &doc.snapshot_sha).await;
    let nothing_to_write = [8, 9];
    for (at, unavailable) in found.into_iter().enumerate() {
        let expected = at > 4 && !nothing_to_write.contains(&at);
        assert_eq!(unavailable, expected, "method {at}");
    }

    let ledger = state(dir).join("home.sqlite3");
    for name in ["home.sqlite3-wal", "home.sqlite3-shm"] {
        let _ = std::fs::remove_file(state(dir).join(name));
    }
    std::fs::write(&ledger, b"damaged".repeat(1_000)).unwrap();
    let store = super::store(dir).await;
    store.locate_pins(Some(state(dir))).await.unwrap();
    assert_eq!(store.pins_place().await, DomainPlace::Unreadable);
    let found = unavailable(&store, &doc.id, &doc.snapshot_sha).await;
    assert_eq!(found, [true; 11]);

    // Nor when it is not there at all: that needs a person.
    std::fs::remove_file(&ledger).unwrap();
    let store = super::store(dir).await;
    store.locate_pins(Some(state(dir))).await.unwrap();
    assert_eq!(store.pins_place().await, DomainPlace::Lost);
    let lost = store.get_pinned_doc(OWNERS[0], &doc.id).await;
    assert!(lost.unwrap_err().to_string().contains("lost"));
}
