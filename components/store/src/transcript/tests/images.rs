//! The collector of images, once transcripts live in the ledger.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::bail;
use serde_json::{Value, json};

use super::{directory, open_home};
use crate::actor_ledger::Ledger;
use crate::agent_model::Event;
use crate::artifacts::ArtifactStore;
use crate::model::Envelope;
use crate::store::Store;
use crate::store::fixtures::session;
use crate::transcript::images;
use crate::transcript::position::Arrival;
use crate::transcript::record::{DecisionKind, StoredSession};
use crate::transcript::sqlite;
use crate::transcript::writer::{Observed, TranscriptWriter, WriterPolicy};

struct Fixture {
    store: Store,
    images: ArtifactStore,
    dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let dir = directory();
        let root = dir.path().join("images");
        let store = Store::connect("sqlite::memory:", root.clone())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        Self {
            store,
            images: ArtifactStore::new(root).unwrap(),
            dir,
        }
    }

    /// An image that nobody has touched for two days.
    fn old_image(&self, byte: u8) -> String {
        let url = self.images.put_bytes(&[byte; 8], "image/png").unwrap();
        self.age(&url);
        url
    }

    fn file(&self, url: &str) -> std::path::PathBuf {
        let name = Path::new(url).file_name().unwrap();
        self.dir.path().join("images").join(name)
    }

    fn age(&self, url: &str) {
        let file = std::fs::File::options().write(true).open(self.file(url));
        let old = SystemTime::now() - Duration::from_hours(48);
        file.unwrap().set_modified(old).unwrap();
    }

    fn exists(&self, url: &str) -> bool {
        self.file(url).exists()
    }

    async fn sweep(&self) {
        self.store.purge_deleted(30).await.unwrap();
    }

    fn ledger(&self) -> Ledger {
        let home = self.dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        Ledger::start(open_home(&home))
    }
}

fn naming(url: &str) -> Event {
    Event::Update {
        update: json!({"sessionUpdate": "agent_message_chunk",
            "content": {"type": "image", "url": url}}),
    }
}

/// Store something in a session of its own, as a host does.
fn store(ledger: &Ledger, session: &str, item: Observed) {
    let mut writer = TranscriptWriter::new(WriterPolicy::default());
    writer.open(session, StoredSession::default()).unwrap();
    writer
        .machine(session, ("e", 1), Arrival::First, 0, || {
            Ok(vec![item].into())
        })
        .unwrap();
    writer.flush();
    let report = writer.write_due(&mut ledger.clone(), 0);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
}

fn read(ledger: &Ledger) -> impl Fn() -> anyhow::Result<std::collections::HashSet<String>> + use<> {
    let ledger = ledger.clone();
    move || ledger.read(sqlite::images)
}

#[tokio::test]
async fn without_a_ledger_only_the_store_decides() {
    let fixture = Fixture::new().await;
    let (unnamed, named) = (fixture.old_image(1), fixture.old_image(2));
    fixture.store.insert_session(&session("s")).await.unwrap();
    let row = Envelope {
        session_id: "s".to_owned(),
        seq: 0,
        event: naming(&named),
        cmid: None,
    };
    let next = std::collections::HashMap::from([("s".to_owned(), 1)]);
    fixture
        .store
        .upsert_event_batch(&[row], &next)
        .await
        .unwrap();
    fixture.age(&named);
    let fresh = fixture.images.put_bytes(&[3; 8], "image/png").unwrap();
    fixture.sweep().await;
    assert!(!fixture.exists(&unnamed));
    assert!(fixture.exists(&named) && fixture.exists(&fresh));
}

#[tokio::test]
async fn an_image_that_only_the_ledger_names_is_kept() {
    let fixture = Fixture::new().await;
    let ledger = fixture.ledger();
    fixture.store.expect_ledger_images().await.unwrap();
    fixture.store.read_ledger_images_with(read(&ledger));
    let [row, returned, unnamed] = [1, 2, 3].map(|byte| fixture.old_image(byte));
    store(&ledger, "row", naming(&row).into());
    let content: Vec<Value> = vec![json!({"type": "image", "url": returned})];
    let prompt = DecisionKind::PromptUndelivered {
        command_id: "c".to_owned(),
        cmid: None,
        content,
        error: "not sent".to_owned(),
    };
    store(&ledger, "returned", Observed::Decision(prompt));
    fixture.sweep().await;
    assert!(fixture.exists(&row) && fixture.exists(&returned));
    assert!(!fixture.exists(&unnamed), "named by neither");
}

/// As a started Controller has it: it only knows where the ledger is.
#[tokio::test]
async fn a_located_ledger_is_asked_once_it_is_in_use() {
    let fixture = Fixture::new().await;
    let home = fixture.dir.path().join("home");
    fixture.store.locate_transcripts(home).await.unwrap();
    // There is no ledger yet, and nobody has to ask it.
    let unnamed = fixture.old_image(3);
    fixture.sweep().await;
    assert!(!fixture.exists(&unnamed));

    let (named, unnamed) = (fixture.old_image(1), fixture.old_image(2));
    fixture.store.expect_ledger_images().await.unwrap();
    fixture.sweep().await;
    assert!(fixture.exists(&unnamed), "the ledger is missing");
    store(&fixture.ledger(), "row", naming(&named).into());
    fixture.sweep().await;
    assert!(fixture.exists(&named) && !fixture.exists(&unnamed));
}

#[tokio::test]
async fn an_unreadable_ledger_deletes_nothing() {
    let fixture = Fixture::new().await;
    let unnamed = fixture.old_image(1);
    fixture.store.expect_ledger_images().await.unwrap();
    fixture.sweep().await;
    assert!(fixture.exists(&unnamed), "the ledger is not open");
    fixture
        .store
        .read_ledger_images_with(|| bail!("the ledger is closed"));
    fixture.sweep().await;
    assert!(fixture.exists(&unnamed), "it cannot be read");
    // It fails only the second time, after the Store was read.
    let ledger = fixture.ledger();
    let (calls, answer) = (AtomicU32::new(0), read(&ledger));
    fixture.store.read_ledger_images_with(move || {
        if calls.fetch_add(1, Ordering::SeqCst) == 1 {
            bail!("a read error");
        }
        answer()
    });
    fixture.sweep().await;
    assert!(fixture.exists(&unnamed), "half an answer is none");
    fixture.sweep().await;
    assert!(!fixture.exists(&unnamed), "the next sweep collects it");
}

/// A commit that lands between the last read and the deletion.
#[tokio::test]
async fn an_image_named_right_after_the_read_is_kept() {
    let fixture = Fixture::new().await;
    fixture.store.expect_ledger_images().await.unwrap();
    let ledger = fixture.ledger();
    // The first event waited two days for the ledger, with its pin. The second
    // comes during the sweep and names an image of two days ago.
    let [waiting, late, unnamed] = [1, 2, 3].map(|byte| fixture.old_image(byte));
    let (event, pins) = images::prepare(&fixture.images, naming(&waiting)).unwrap();
    fixture.age(&waiting);
    let first = parking_lot::Mutex::new(Some((event, pins)));
    let (artifacts, second) = (fixture.images.clone(), naming(&late));
    let (calls, answer) = (Arc::new(AtomicU32::new(0)), read(&ledger));
    let (seen, writer) = (calls.clone(), ledger.clone());
    fixture.store.read_ledger_images_with(move || {
        let answer = answer()?;
        if calls.fetch_add(1, Ordering::SeqCst) == 1 {
            let (event, pins) = first.lock().take().unwrap();
            store(&writer, "waiting", event.into());
            drop(pins);
            let (event, pins) = images::prepare(&artifacts, second.clone())?;
            store(&writer, "late", event.into());
            drop(pins);
        }
        Ok(answer)
    });
    fixture.sweep().await;
    assert_eq!(seen.load(Ordering::SeqCst), 2);
    assert!(fixture.exists(&waiting) && fixture.exists(&late));
    assert!(!fixture.exists(&unnamed));
}
