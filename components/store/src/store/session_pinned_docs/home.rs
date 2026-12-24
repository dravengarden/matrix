//! Pinned documents in the main Store, or in the Home ledger, where the user's
//! actor writes them and each snapshot is an Object.
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, PoisonError, RwLock, atomic::AtomicBool},
};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Params, params};

use super::{
    SessionDocSnapshot, SessionPinnedDoc,
    queries::SnapshotRow,
    rules::{Command, Pins, Reply, Snapshot, SnapshotMeta, decide, expired},
};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, ObjectRef},
    ledger_format,
    store::{
        StorageBackend, Store,
        ledger_place::{Domain, DomainPlace, Home, LedgerUnavailable, Place, Return, has, main},
    },
};

pub struct PinTables;

impl CoreTables for PinTables {
    const NAME: &'static str = "pins";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_pins_documents(
            id TEXT PRIMARY KEY,
            owner TEXT NOT NULL,
            -- NULL once the session was purged.
            session TEXT,
            document TEXT NOT NULL CHECK(json_valid(document))
        ) STRICT;
        CREATE INDEX core_pins_owner ON core_pins_documents(owner, session);
        -- The text is an Object that `owner/sha256` holds.
        CREATE TABLE core_pins_snapshots(
            owner TEXT NOT NULL,
            sha256 TEXT NOT NULL,
            byte_len INTEGER NOT NULL,
            truncated INTEGER NOT NULL CHECK(truncated IN (0,1)),
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY(owner, sha256)
        ) STRICT;
        -- Present once this ledger, and not the main Store, has them.
        CREATE TABLE core_pins_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            documents INTEGER NOT NULL,
            snapshots INTEGER NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

/// The users' actors in the open Home.
pub trait PinCommands: Send + Sync {
    fn pin(
        &self,
        owner: &str,
        command: Command,
    ) -> Pin<Box<dyn Future<Output = Result<Reply>> + Send>>;
}

#[derive(Default)]
pub(in crate::store) struct PinPlace {
    place: Place<PinTables>,
    /// Set at each opening of a Home.
    commands: RwLock<Option<Arc<dyn PinCommands>>>,
    /// The main Store knows, or has purged, every session of the documents.
    pub(super) checked: AtomicBool,
    /// It does not, and a person has to choose.
    pub(super) differ: AtomicBool,
    /// Held during that check, and while a choice is carried out.
    pub(super) turn: tokio::sync::Mutex<()>,
}

impl PinPlace {
    pub(super) async fn command(&self, owner: &str, command: Command) -> Result<Reply> {
        let commands = self.commands.read();
        let commands = commands.unwrap_or_else(PoisonError::into_inner).clone();
        let commands =
            commands.ok_or_else(|| LedgerUnavailable::new::<PinTables>("the Home is not open"))?;
        commands.pin(owner, command).await
    }
}

fn holder(owner: &str, sha256: &str) -> String {
    format!("{owner}/{sha256}")
}

pub(super) fn documents(
    db: &Connection,
    rest: &str,
    bind: impl Params,
) -> Result<Vec<SessionPinnedDoc>> {
    let mut query =
        db.prepare_cached(&format!("SELECT document FROM core_pins_documents {rest}"))?;
    let rows = query.query_map(bind, |row| row.get::<_, String>(0))?;
    rows.map(|document| Ok(serde_json::from_str(&document?)?))
        .collect()
}

fn snapshots(
    db: &Connection,
    rest: &str,
    bind: impl Params,
) -> Result<Vec<(String, SnapshotMeta)>> {
    let mut query = db.prepare_cached(&format!(
        "SELECT owner,sha256,byte_len,truncated,created_at_ms FROM core_pins_snapshots {rest}"
    ))?;
    let rows = query.query_map(bind, |row| {
        let meta = SnapshotMeta {
            sha256: row.get(1)?,
            byte_len: row.get(2)?,
            truncated: row.get(3)?,
            created_at_ms: row.get(4)?,
        };
        Ok((row.get(0)?, meta))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn insert_document(tx: &CoreTx<'_, PinTables>, doc: &SessionPinnedDoc) -> Result<()> {
    tx.prepare_cached("INSERT INTO core_pins_documents VALUES(?,?,?,?)")?
        .execute(params![
            doc.id,
            doc.owner_user_id,
            doc.session_id,
            serde_json::to_string(doc)?
        ])?;
    Ok(())
}

fn insert_snapshot(tx: &CoreTx<'_, PinTables>, owner: &str, meta: &SnapshotMeta) -> Result<()> {
    tx.prepare_cached("INSERT INTO core_pins_snapshots VALUES(?,?,?,?,?)")?
        .execute(params![
            owner,
            meta.sha256,
            meta.byte_len,
            meta.truncated,
            meta.created_at_ms
        ])?;
    tx.hold_staged(&holder(owner, &meta.sha256), &meta.sha256)
}

impl Pins {
    /// All committed rows of `owner`.
    ///
    /// # Errors
    /// When the ledger does not have the pinned documents, or cannot be read.
    pub fn read(db: &Connection, owner: &str) -> Result<Self> {
        ensure!(
            has::<PinTables>(db)?,
            "the pinned documents are not in this ledger"
        );
        let snapshots = snapshots(db, "WHERE owner=? ORDER BY sha256", [owner])?;
        Ok(Self {
            docs: documents(db, "WHERE owner=? ORDER BY id", [owner])?,
            snapshots: snapshots.into_iter().map(|(_, meta)| meta).collect(),
        })
    }

    /// Store what differs from `before`, and hold and release the Objects.
    ///
    /// # Errors
    /// When the documents have moved back meanwhile, or a text is missing.
    pub fn store(&self, before: &Self, tx: &CoreTx<'_, PinTables>, owner: &str) -> Result<()> {
        // A command whose caller has gone can arrive after the way back.
        ensure!(
            has::<PinTables>(tx)?,
            "the pinned documents are not in this ledger"
        );
        for new in &self.snapshots {
            let old = before.snapshots.iter().find(|old| old.sha256 == new.sha256);
            if old.is_none() {
                insert_snapshot(tx, owner, new)?;
            } else if old != Some(new) {
                tx.execute(
                    "UPDATE core_pins_snapshots SET truncated=? WHERE owner=? AND sha256=?",
                    params![new.truncated, owner, new.sha256],
                )?;
            }
        }
        for old in &before.snapshots {
            if self.snapshots.iter().all(|new| new.sha256 != old.sha256) {
                tx.execute(
                    "DELETE FROM core_pins_snapshots WHERE owner=? AND sha256=?",
                    [owner, &old.sha256],
                )?;
                tx.release(&holder(owner, &old.sha256))?;
            }
        }
        for new in &self.docs {
            let old = before.docs.iter().find(|old| old.id == new.id);
            if old.is_none() {
                insert_document(tx, new)?;
            } else if old != Some(new) {
                tx.execute(
                    "UPDATE core_pins_documents SET session=?,document=? WHERE id=? AND owner=?",
                    params![new.session_id, serde_json::to_string(new)?, new.id, owner],
                )?;
            }
        }
        for old in &before.docs {
            if self.docs.iter().all(|new| new.id != old.id) {
                tx.execute(
                    "DELETE FROM core_pins_documents WHERE id=? AND owner=?",
                    [&old.id, owner],
                )?;
            }
        }
        Ok(())
    }
}

/// Everything that moves.
#[derive(Clone)]
pub(in crate::store) struct PinRows {
    pub(super) docs: Vec<SessionPinnedDoc>,
    pub(super) snapshots: Vec<(String, SnapshotMeta)>,
    /// The texts, staged for the import. They stay until its commit.
    staged: Arc<Vec<ObjectRef>>,
}

impl PartialEq for PinRows {
    fn eq(&self, other: &Self) -> bool {
        self.docs == other.docs && self.snapshots == other.snapshots
    }
}

impl PinRows {
    fn sorted(mut docs: Vec<SessionPinnedDoc>, mut snapshots: Vec<(String, SnapshotMeta)>) -> Self {
        docs.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        snapshots.sort_unstable();
        Self {
            docs,
            snapshots,
            staged: Arc::default(),
        }
    }

    pub(super) async fn text(store: &Store, sha256: &str) -> Result<Vec<u8>> {
        store.moved.pins.place.object(sha256).await
    }

    /// Before the commit of the way back.
    pub(super) async fn check_returned(&self, store: &Store, stored: &Self) -> Result<()> {
        ensure!(stored == self, "the returned pinned documents differ");
        let sessions: BTreeSet<_> = self
            .docs
            .iter()
            .filter_map(|doc| doc.session_id.clone())
            .collect();
        // Its purge has passed, and would never come again.
        let missing = store
            .missing_sessions(sessions.into_iter().collect())
            .await?;
        ensure!(
            missing.purged.is_empty() && missing.unknown.is_empty(),
            "a session was purged; try again"
        );
        Ok(())
    }

    pub(super) fn of_main((docs, snapshots): (Vec<SessionPinnedDoc>, Vec<SnapshotRow>)) -> Self {
        let meta = |(owner, sha256, byte_len, truncated, created_at_ms)| {
            let meta = SnapshotMeta {
                sha256,
                byte_len: i64::from(byte_len),
                truncated,
                created_at_ms,
            };
            (owner, meta)
        };
        Self::sorted(docs, snapshots.into_iter().map(meta).collect())
    }

    /// A purge during the reading can leave a document without its text.
    fn check(&self) -> Result<()> {
        let there: BTreeSet<_> = self.snapshots.iter().map(|(o, s)| (o, &s.sha256)).collect();
        for doc in &self.docs {
            for sha256 in [Some(&doc.snapshot_sha), doc.previous_snapshot_sha.as_ref()] {
                ensure!(
                    sha256.is_none_or(|sha256| there.contains(&(&doc.owner_user_id, sha256))),
                    "a pinned document has no snapshot; try again"
                );
            }
        }
        Ok(())
    }
}

impl Domain for PinTables {
    const FORMAT: u32 = ledger_format::PINS;
    type Rows = PinRows;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.pins.place
    }

    async fn read_main(store: &Store) -> Result<PinRows> {
        let mut rows = PinRows::of_main(main!(store, db, db.all_pins().await?));
        rows.check()?;
        let sessions = rows.docs.iter().filter_map(|doc| doc.session_id.clone());
        let missing = store.missing_sessions(sessions.collect()).await?;
        ensure!(
            missing.unknown.is_empty(),
            "pinned documents belong to sessions that this Store does not know"
        );
        let mut staged = Vec::new();
        for (owner, meta) in &rows.snapshots {
            let snapshot = main!(
                store,
                db,
                db.get_pinned_doc_snapshot(owner, &meta.sha256).await?
            );
            let snapshot = snapshot.context("a snapshot was purged meanwhile; try again")?;
            let object = Self::place(store).stage(snapshot.content_bytes).await?;
            ensure!(
                object.digest() == meta.sha256,
                "the text of a snapshot is not the one of its digest"
            );
            staged.push(object);
        }
        rows.staged = Arc::new(staged);
        Ok(rows)
    }

    fn read(db: &Connection) -> Result<PinRows> {
        Ok(PinRows::sorted(
            documents(db, "", [])?,
            snapshots(db, "", [])?,
        ))
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &PinRows, at_ms: i64) -> Result<()> {
        for (owner, meta) in &rows.snapshots {
            insert_snapshot(tx, owner, meta)?;
        }
        for doc in &rows.docs {
            insert_document(tx, doc)?;
        }
        tx.execute(
            "INSERT INTO core_pins_moved VALUES(1,?,?,?)",
            params![rows.docs.len(), rows.snapshots.len(), at_ms],
        )?;
        Ok(())
    }
}

impl Return for PinTables {
    async fn write_main(store: &Store, rows: PinRows) -> Result<()> {
        main!(store, db, db.put_all_pins(store, &rows).await)
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        for (owner, meta) in snapshots(tx, "", [])? {
            tx.release(&holder(&owner, &meta.sha256))?;
        }
        tx.execute_batch(
            "DELETE FROM core_pins_documents;
             DELETE FROM core_pins_snapshots;
             DELETE FROM core_pins_moved;",
        )?;
        Ok(())
    }
}

pub(super) async fn document(
    home: &Arc<Home>,
    owner: &str,
    id: &str,
) -> Result<Option<SessionPinnedDoc>> {
    let key = [owner.to_owned(), id.to_owned()];
    let found = home.read::<PinTables, _>(move |db| documents(db, "WHERE owner=? AND id=?", key));
    Ok(found.await?.pop())
}

pub(super) async fn snapshot(
    home: &Arc<Home>,
    owner: &str,
    sha256: &str,
) -> Result<Option<SessionDocSnapshot>> {
    let key = [owner.to_owned(), sha256.to_owned()];
    let found = home
        .read::<PinTables, _>(move |db| snapshots(db, "WHERE owner=? AND sha256=?", key))
        .await?
        .pop();
    let Some((owner_user_id, meta)) = found else {
        return Ok(None);
    };
    Ok(Some(SessionDocSnapshot {
        owner_user_id,
        content_bytes: home.object(meta.sha256.clone()).await?,
        sha256: meta.sha256,
        byte_len: i32::try_from(meta.byte_len)?,
        truncated: meta.truncated,
        created_at_ms: meta.created_at_ms,
    }))
}

/// The newest first, of one session or of all.
pub(super) async fn list(
    home: &Arc<Home>,
    owner: &str,
    session: Option<&str>,
    wanted: fn(&SessionPinnedDoc) -> bool,
) -> Result<Vec<SessionPinnedDoc>> {
    let key = (owner.to_owned(), session.map(str::to_owned));
    let mut docs = home
        .read::<PinTables, _>(move |db| {
            documents(db, "WHERE owner=?1 AND (?2 IS NULL OR session=?2)", key)
        })
        .await?;
    docs.retain(wanted);
    docs.sort_by(|a, b| {
        let newest = b.updated_at_ms.cmp(&a.updated_at_ms);
        newest.then_with(|| a.id.cmp(&b.id))
    });
    Ok(docs)
}

pub(super) fn doc_of(reply: Reply) -> Result<SessionPinnedDoc> {
    match reply {
        Reply::Doc(doc) => Ok(*doc),
        Reply::Refused(error) => Err(error.into()),
        Reply::Count(_) => bail!("the actor gave another answer"),
    }
}

pub(super) fn count_of(reply: &Reply) -> Result<u64> {
    match reply {
        Reply::Count(count) => Ok(*count),
        Reply::Refused(error) => Err((*error).into()),
        Reply::Doc(_) => bail!("the actor gave another answer"),
    }
}

impl Store {
    /// Let the user's actor do it. What the committed rows already refuse, and
    /// what changes nothing, never reaches the ledger.
    pub(super) async fn change_pins(
        &self,
        home: &Arc<Home>,
        owner: &str,
        text: Option<&Snapshot<'_>>,
        command: impl FnOnce(&Pins) -> Result<Command> + Send,
    ) -> Result<Reply> {
        let of = owner.to_owned();
        let pins = home
            .read::<PinTables, _>(move |db| Pins::read(db, &of))
            .await?;
        let command = command(&pins)?;
        let (reply, after) = decide(owner, &pins, &command)?;
        if after.is_none() {
            return Ok(reply);
        }
        // It lives until the actor's commit, which holds the Object.
        let mut _staged = None;
        if let Some(text) = text
            && pins.snapshots.iter().all(|old| old.sha256 != text.sha256)
        {
            _staged = Some(self.moved.pins.place.stage(text.bytes.to_vec()).await?);
        }
        self.moved.pins.command(owner, command).await
    }

    pub(super) async fn expire_pins(&self, home: &Arc<Home>, cutoff_ms: i64) -> Result<u64> {
        let owners = home
            .read::<PinTables, _>(move |db| {
                let docs = documents(db, "", [])?;
                let docs = docs.into_iter().filter(|doc| expired(doc, cutoff_ms));
                Ok(docs.map(|doc| doc.owner_user_id).collect::<BTreeSet<_>>())
            })
            .await?;
        let mut count = 0;
        for owner in owners {
            let command = Command::PinExpire { cutoff_ms };
            count += count_of(&self.moved.pins.command(&owner, command).await?)?;
        }
        Ok(count)
    }

    /// What the purge of a session does in its own transaction while the
    /// documents are in the main Store: they go, and those in the sidebar stay
    /// without a session. After each purge, and at each start. A session that is
    /// missing without a note of its purge changes nothing (`restored.rs`).
    ///
    /// # Errors
    /// When either place cannot be read, or an actor cannot write.
    pub async fn forget_pins_of_purged_sessions(&self) -> Result<()> {
        let place = self.stay_with_pins().await?;
        let Some(home) = place.home() else {
            return Ok(());
        };
        let mut owners = BTreeMap::<String, Vec<String>>::new();
        let found: Vec<(String, String)> = home
            .read::<PinTables, _>(|db| {
                let mut query = db.prepare(
                    "SELECT DISTINCT owner,session FROM core_pins_documents
                     WHERE session IS NOT NULL",
                )?;
                let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await?;
        for (owner, session) in found {
            owners.entry(owner).or_default().push(session);
        }
        for (owner, sessions) in owners {
            let sessions = self.missing_sessions(sessions).await?.purged;
            if !sessions.is_empty() {
                let now_ms = chrono::Utc::now().timestamp_millis();
                let command = Command::PinForget { sessions, now_ms };
                count_of(&self.moved.pins.command(&owner, command).await?)?;
            }
        }
        Ok(())
    }

    /// Find out where the pinned documents are, before anything reads them.
    /// `home` is the state directory of the configured Home.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn locate_pins(&self, home: Option<PathBuf>) -> Result<()> {
        self.locate_domain::<PinTables>(home).await
    }

    pub async fn pins_place(&self) -> DomainPlace {
        self.place_of::<PinTables>().await
    }

    /// Give them the open Home, whose actors write them once they have moved.
    ///
    /// # Errors
    /// When they are lost, or either place cannot be read.
    pub async fn connect_pins(
        &self,
        ledger: &Ledger,
        commands: Arc<dyn PinCommands>,
    ) -> Result<()> {
        *self
            .moved
            .pins
            .commands
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(commands);
        self.connect_domain::<PinTables>(ledger).await?;
        self.forget_pins_of_purged_sessions().await
    }

    /// Move them into the ledger, after `connect_pins`.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow
    /// it. A failure leaves them in the main Store.
    pub async fn move_pins(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.move_domain::<PinTables>(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_pins`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_pins_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        self.move_domain::<PinTables>(home, ledger, floor, &[ledger_format::PINS])
            .await
    }

    /// Move them back into the main Store, with all changes since.
    ///
    /// # Errors
    /// A failure leaves them where the next start finds them.
    pub async fn return_pins(&self, ledger: &Ledger) -> Result<()> {
        self.forget_pins_of_purged_sessions().await?;
        self.return_domain::<PinTables>(ledger).await
    }

    /// Every row, from where the documents are.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) async fn all_pin_rows(&self) -> Result<PinRows> {
        let place = self.stay::<PinTables>().await?;
        match place.home() {
            Some(home) => home.read::<PinTables, _>(<PinTables as Domain>::read).await,
            None => Ok(PinRows::of_main(main!(self, db, db.all_pins().await?))),
        }
    }
}
