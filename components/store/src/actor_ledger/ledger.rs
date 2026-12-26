use std::fs::File;
use std::path::Path;

use anyhow::{Result, ensure};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Savepoint, Transaction, TransactionBehavior, params,
};
use semver::Version;

pub use crate::file_origin::SNAPSHOT_ID;
use crate::file_origin::{DataFile, Origins, has_table};

use super::{
    Checkpoint, CheckpointController, EffectIntent, LocalCas, ObjectRef, TurnMeta, core_rows,
    delivery, guard, history,
};

pub(super) const DAY: i64 = 86_400_000;
const RETENTION: i64 = 30 * DAY;

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Authenticated by the host. owner_scope includes the parent session.
#[derive(Clone, Copy)]
pub struct Authority<'a> {
    pub owner_scope: &'a str,
    pub device: &'a str,
    pub generation: i64,
}

/// Current, validated Machine evidence from outside the backup. The caller
/// must withhold startup if the journal or revocation map is unavailable.
pub struct RecoveryEvidence<'a> {
    pub deleted: &'a [&'a str],
    pub revoked: &'a [(&'a str, i64)],
}

pub enum Startup {
    Live,
    /// Highest epoch issued by the original Home, including after snapshot.
    Restore {
        epoch_floor: i64,
    },
}

/// Background work waits for a backup once the WAL holds 256 MiB. That is
/// about a minute of peak load, and a backup's copy takes seconds.
pub const DEFAULT_WAL_CAP_FRAMES: u64 = 65_536;

/// Where a ledger file came from. Read it before opening the writer.
#[derive(Debug, PartialEq, Eq)]
pub struct LedgerOrigin {
    pub epoch: i64,
    pub snapshot: bool,
}

impl LedgerOrigin {
    pub fn read(home: &Path) -> Result<Option<Self>> {
        let path = home.join("home.sqlite3");
        if !path.try_exists()? {
            return Ok(None);
        }
        // Writable: a crash while switching to WAL leaves a rollback journal
        // that a read-only connection cannot recover.
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        // A crash during the very first open leaves a file without tables.
        let initialized: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='home')",
            [],
            |row| row.get(0),
        )?;
        Ok(Some(Self {
            epoch: if initialized {
                db.query_row("SELECT epoch FROM home", [], |row| row.get(0))?
            } else {
                0
            },
            snapshot: application_id(&db)? == SNAPSHOT_ID,
        }))
    }
}

fn application_id(db: &Connection) -> Result<i64> {
    Ok(db.pragma_query_value(None, "application_id", |row| row.get(0))?)
}

pub struct Message<'a> {
    pub recipient: &'a str,
    pub payload: &'a [u8],
}

pub struct Wake<'a> {
    pub at_ms: i64,
    pub payload: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionPriority {
    Foreground,
    Background,
}

pub struct Transition<'a> {
    pub priority: TransitionPriority,
    pub authority: Authority<'a>,
    pub actor: &'a str,
    pub home_epoch: i64,
    pub expected_revision: i64,
    pub op_id: &'a str,
    /// Digest of the canonical request, computed by trusted ingress.
    pub request_digest: [u8; 32],
    pub created_at_ms: i64,
    pub state: &'a [u8],
    pub messages: &'a [Message<'a>],
    pub wakes: &'a [Wake<'a>],
    pub effects: &'a [EffectIntent<'a>],
    pub objects: &'a [ObjectRef],
}

#[derive(Debug, PartialEq, Eq)]
pub struct Receipt {
    pub id: i64,
    pub revision: i64,
    pub replay: bool,
}

// A concurrent fork can briefly inherit the open file description until
// exec. Release the lease explicitly, including on failed startup, so that
// a Home can be reopened as soon as its own writer has closed.
struct WriterLease(File);

impl Drop for WriterLease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// A transaction of its own, or a part of the one that is open.
pub(super) enum WriteTx<'a> {
    Own(Transaction<'a>),
    Part(Savepoint<'a>),
}

impl std::ops::Deref for WriteTx<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        match self {
            Self::Own(tx) => tx,
            Self::Part(part) => part,
        }
    }
}

impl WriteTx<'_> {
    pub(super) fn commit(self) -> rusqlite::Result<()> {
        match self {
            Self::Own(tx) => tx.commit(),
            Self::Part(part) => part.commit(),
        }
    }
}

pub struct HomeWriter {
    pub(super) db: Connection,
    pub(super) epoch: i64,
    /// Objects a transaction refers to, pinned until it is durable.
    pins: Vec<ObjectRef>,
    /// Whether the open or last commit queued input or an effect.
    pub(super) work_queued: bool,
    cas: LocalCas,
    checkpoints: CheckpointController,
    _lease: WriterLease,
}

/// An open transaction of several writes. However it ends, also by a panic,
/// nothing stays open: a later write would join it and never become durable.
struct Batch<'a>(&'a mut HomeWriter);

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        self.0.end_batch();
    }
}

pub(super) fn configure(db: &Connection, writer: bool) -> Result<()> {
    if writer {
        db.pragma_update(None, "journal_mode", "WAL")?;
    }
    db.execute_batch(
        "PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA wal_autocheckpoint=0;
         PRAGMA journal_size_limit=67108864;",
    )?;
    // Match store/sqlite/durability.rs on the actual rusqlite handle.
    verify(db)
}

pub(super) fn verify(db: &Connection) -> Result<()> {
    let version: String = db.query_row("SELECT sqlite_version()", [], |row| row.get(0))?;
    let journal: String = db.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    let setting = |name| db.pragma_query_value(None, name, |row| row.get::<_, i64>(0));
    ensure!(
        Version::parse(&version)? >= Version::new(3, 54, 1)
            && journal.eq_ignore_ascii_case("wal")
            && setting("synchronous")? == 2
            && setting("foreign_keys")? == 1
            && setting("wal_autocheckpoint")? == 0,
        "Home requires SQLite >=3.54.1, WAL, FULL, foreign keys and manual checkpoints"
    );
    Ok(())
}

pub(super) fn authorize(db: &Connection, auth: Authority<'_>) -> Result<()> {
    ensure!(
        !auth.owner_scope.is_empty() && !auth.device.is_empty() && auth.generation > 0,
        "invalid authority"
    );
    ensure!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM revoked WHERE device=? AND generation>=?)",
            params![auth.device, auth.generation],
            |r| r.get::<_, bool>(0)
        )?,
        "revoked device"
    );
    Ok(())
}

pub(super) fn check_epoch(db: &Connection, epoch: i64) -> Result<()> {
    ensure!(
        epoch == db.query_row("SELECT epoch FROM home", [], |r| r.get::<_, i64>(0))?,
        "stale Home epoch"
    );
    Ok(())
}

// Live databases and VACUUM snapshots may predate per-attempt dispatch
// tracking. Preserve uncertain sends when upgrading the original schema.
fn upgrade_schema(tx: &Connection) -> Result<()> {
    let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(version <= 1, "unsupported Home schema");
    if version == 0 {
        tx.execute_batch(include_str!("upgrade_v1.sql"))?;
    }
    Ok(())
}

fn apply_evidence(tx: &Connection, evidence: RecoveryEvidence<'_>) -> Result<()> {
    for &(device, generation) in evidence.revoked {
        ensure!(!device.is_empty() && generation > 0, "invalid revocation");
        tx.execute(
            "INSERT INTO revoked VALUES(?,?) ON CONFLICT(device) DO UPDATE SET
            generation=max(generation,excluded.generation)",
            params![device, generation],
        )?;
    }
    for &actor in evidence.deleted {
        ensure!(!actor.is_empty(), "invalid tombstone");
        tx.execute("INSERT OR IGNORE INTO deleted VALUES(?)", [actor])?;
        tx.execute(
            "UPDATE bindings SET expires_at_ms=min(expires_at_ms,?) WHERE owner_actor=?",
            params![now_ms(), actor],
        )?;
    }
    delivery::drop_deleted(tx)
}

impl HomeWriter {
    /// One local directory and one static budget for all actors on a host.
    pub fn open(
        home: &Path,
        daily_limit: i64,
        wal_cap_frames: u64,
        startup: Startup,
        evidence: RecoveryEvidence<'_>,
    ) -> Result<Self> {
        Self::open_observed(home, daily_limit, wal_cap_frames, startup, evidence, None)
    }

    /// [`Self::open`], and record in the same transaction whether the ledger
    /// was restored.
    pub fn open_observed(
        home: &Path,
        daily_limit: i64,
        wal_cap_frames: u64,
        startup: Startup,
        evidence: RecoveryEvidence<'_>,
        origins: Option<&Origins>,
    ) -> Result<Self> {
        ensure!(
            wal_cap_frames > 0 && daily_limit >= 0,
            "invalid Home limits"
        );
        let home = home.canonicalize()?;
        let lease = File::open(&home)?;
        lease.try_lock()?;
        let lease = WriterLease(lease);
        let path = home.join("home.sqlite3");
        let restore = matches!(startup, Startup::Restore { .. });
        if restore {
            ensure!(path.is_file(), "missing snapshot");
        }
        let cas = LocalCas::open(&home)?;
        let mut db = Connection::open(&path)?;
        configure(&db, true)?;
        let checkpoints = CheckpointController::new(path, wal_cap_frames, cas.clone());
        checkpoints.observe_commits(&mut db)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let marked = application_id(&tx)? == SNAPSHOT_ID;
        let empty = !has_table(&tx, "home")?;
        if restore {
            let ok: String = tx.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
            ensure!(ok == "ok", "invalid snapshot");
            let mut objects = tx.prepare("SELECT digest FROM objects")?;
            for digest in objects.query_map([], |r| r.get::<_, String>(0))? {
                cas.read(&digest?)?;
            }
            tx.pragma_update(None, "application_id", 0)?;
        } else {
            ensure!(
                application_id(&tx)? != SNAPSHOT_ID,
                "snapshot needs restore"
            );
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.execute("INSERT OR IGNORE INTO home VALUES(1,0,?)", [daily_limit])?;
        }
        let floor = match startup {
            Startup::Live => 0,
            Startup::Restore { epoch_floor } => {
                ensure!(epoch_floor > 0, "missing restore epoch floor");
                epoch_floor
            }
        };
        ensure!(
            tx.execute(
                "UPDATE home SET epoch=max(epoch,?)+1 WHERE daily_limit=?",
                params![floor, daily_limit]
            )? == 1,
            "static Home limit mismatch"
        );
        upgrade_schema(&tx)?;
        delivery::install(&tx)?;
        history::install(&tx)?;
        guard::install(&tx)?;
        // A restored intent is not proof of non-dispatch. Mark uncertainty
        // before any tombstone can release its reservation.
        super::effects::recover(&tx, restore)?;
        apply_evidence(&tx, evidence)?;
        tx.execute(
            "UPDATE bindings SET expires_at_ms=?1 WHERE expires_at_ms>?1",
            [now_ms()],
        )?;
        let observed = origins.and_then(|it| Some((it, it.observe_ledger(&tx, marked, empty)?)));
        tx.commit()?;
        if let Some((origins, observed)) = observed {
            origins.committed(DataFile::Ledger, observed);
        }
        lease.0.sync_all()?;
        let epoch = db.query_row("SELECT epoch FROM home", [], |row| row.get(0))?;
        Ok(Self {
            db,
            epoch,
            pins: Vec::new(),
            work_queued: false,
            cas,
            checkpoints,
            _lease: lease,
        })
    }

    /// For a move at a start, before [`Self::open`] opens the Home. It takes the
    /// same lease, but it is no start of the Home: the epoch, open effects,
    /// revocations and what tells a restored file stay for the real one.
    ///
    /// # Errors
    /// When there is no ledger that an earlier start has opened, or when it was
    /// put back from a backup and no start has admitted it yet.
    pub fn open_before_start(home: &Path, wal_cap_frames: u64) -> Result<Self> {
        let home = home.canonicalize()?;
        let lease = File::open(&home)?;
        lease.try_lock()?;
        let lease = WriterLease(lease);
        let path = home.join("home.sqlite3");
        ensure!(path.is_file(), "no start has opened the Home ledger yet");
        let cas = LocalCas::open(&home)?;
        let mut db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        ensure!(
            application_id(&db)? != SNAPSHOT_ID,
            "the Home ledger was put back from a backup; a start has to admit it first"
        );
        let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(
            version == 1 && has_table(&db, "home")? && has_table(&db, "core_domains")?,
            "this release has not opened the Home ledger yet"
        );
        configure(&db, true)?;
        let checkpoints = CheckpointController::new(path, wal_cap_frames, cas.clone());
        checkpoints.observe_commits(&mut db)?;
        let epoch = db.query_row("SELECT epoch FROM home", [], |row| row.get(0))?;
        Ok(Self {
            db,
            epoch,
            pins: Vec::new(),
            work_queued: false,
            cas,
            checkpoints,
            _lease: lease,
        })
    }

    pub fn replay_journal(&mut self, evidence: RecoveryEvidence<'_>) -> Result<()> {
        let tx = self.immediate()?;
        apply_evidence(&tx, evidence)?;
        tx.commit()?;
        Ok(())
    }

    pub fn epoch(&self) -> Result<i64> {
        Ok(self.epoch)
    }

    pub fn cas(&self) -> &LocalCas {
        &self.cas
    }
    pub fn collect_orphans(&self) -> Result<usize> {
        self.cas.collect(&self.db)
    }
    pub fn checkpoints(&self) -> &CheckpointController {
        &self.checkpoints
    }
    pub fn checkpoint(&self) -> Result<Checkpoint> {
        self.checkpoints.passive(&self.db)
    }

    /// Every write goes through here, so that it can join an open commit.
    pub(super) fn immediate(&mut self) -> Result<WriteTx<'_>> {
        Ok(if self.db.is_autocommit() {
            let behavior = TransactionBehavior::Immediate;
            WriteTx::Own(self.db.transaction_with_behavior(behavior)?)
        } else {
            WriteTx::Part(self.db.savepoint()?)
        })
    }

    /// Keep `objects` pinned until the open transaction is durable.
    pub fn keep(&mut self, objects: Vec<ObjectRef>) {
        if !self.db.is_autocommit() {
            self.pins.extend(objects);
        }
    }

    /// After the commit, or instead of it.
    pub(super) fn end_batch(&mut self) {
        if !self.db.is_autocommit()
            && let Err(error) = self.db.execute_batch("ROLLBACK")
        {
            tracing::error!(%error, "could not roll the ledger back");
        }
        self.pins.clear();
    }

    /// Run several writes as one commit. An error leaves none of them.
    pub fn atomically<T>(&mut self, write: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        ensure!(self.db.is_autocommit(), "nested commit");
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        let batch = Batch(self);
        let value = write(batch.0)?;
        batch.0.db.execute_batch("COMMIT")?;
        Ok(value)
    }

    pub fn commit(&mut self, t: &Transition<'_>) -> Result<Receipt> {
        self.commit_turn(t, TurnMeta::default())
    }

    /// Commit a turn the host ran, together with the input it took.
    pub fn commit_turn(&mut self, t: &Transition<'_>, meta: TurnMeta<'_>) -> Result<Receipt> {
        if t.priority == TransitionPriority::Background
            && self.checkpoints.status().background_writes_paused
        {
            return Err(super::BackgroundWritesPaused.into());
        }
        for object in t.objects {
            self.cas.check_home(object)?;
        }
        let tx = self.immediate()?;
        let now = now_ms();
        let cutoff = now - RETENTION;
        ensure!(
            (cutoff..=now).contains(&t.created_at_ms),
            "expired or future envelope"
        );
        ensure!(
            !t.op_id.is_empty() && !t.actor.is_empty(),
            "missing identity"
        );
        check_epoch(&tx, t.home_epoch)?;
        authorize(&tx, t.authority)?;
        let scope = t.authority.owner_scope;
        ensure!(!core_rows::is_reserved(t.actor), "actor unavailable");
        ensure!(
            !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM deleted WHERE actor=?1)
            OR EXISTS(SELECT 1 FROM actors WHERE actor=?1 AND owner_scope<>?2)",
                params![t.actor, scope],
                |r| r.get::<_, bool>(0)
            )?,
            "actor unavailable"
        );
        tx.execute(
            "DELETE FROM seen_ops WHERE created_at_ms<? AND NOT EXISTS
            (SELECT 1 FROM effects e WHERE e.receipt=seen_ops.receipt AND charged IS NULL)",
            [cutoff],
        )?;
        let previous = tx
            .query_row(
                "SELECT receipt,revision,actor,request_digest FROM seen_ops JOIN log
            USING(receipt) WHERE owner_scope=? AND op_id=?",
                params![scope, t.op_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Vec<u8>>(3)?,
                    ))
                },
            )
            .optional()?;
        if let Some((id, revision, actor, digest)) = previous {
            ensure!(
                actor == t.actor && digest == t.request_digest,
                "operation conflict"
            );
            return Ok(Receipt {
                id,
                revision,
                replay: true,
            });
        }
        let current = tx
            .query_row(
                "SELECT revision FROM actors WHERE actor=?",
                [t.actor],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0);
        ensure!(current == t.expected_revision, "stale revision");
        let paying = guard::enter(&tx, t.actor, &meta, current == 0, now)?;
        let revision = current
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("revision exhausted"))?;
        tx.execute(
            "INSERT INTO actors VALUES(?,?,?,?) ON CONFLICT(actor) DO UPDATE SET
            revision=excluded.revision,state=excluded.state",
            params![t.actor, scope, revision, t.state],
        )?;
        let id = tx.query_row(
            "INSERT INTO log(actor,revision,state) VALUES(?,?,x'') RETURNING receipt",
            params![t.actor, revision],
            |r| r.get::<_, i64>(0),
        )?;
        history::append(&tx, id, t.actor, revision, meta.record, t.state)?;
        tx.execute(
            "INSERT INTO seen_ops VALUES(?,?,?,?,?)",
            params![scope, t.op_id, t.request_digest, now, id],
        )?;
        delivery::record_turn(&tx, t.actor, &meta)?;
        for m in t.messages {
            delivery::send(&tx, id, t.actor, m.recipient, m.payload)?;
        }
        for w in t.wakes {
            tx.execute(
                "INSERT INTO wakes VALUES(?,?,?)",
                params![id, w.at_ms, w.payload],
            )?;
        }
        for object in t.objects {
            history::refer(&tx, object.digest())?;
            tx.execute(
                "INSERT INTO log_objects VALUES(?,?)",
                params![id, object.digest()],
            )?;
        }
        for effect in t.effects {
            effect.prepare(&tx, id, now / DAY)?;
        }
        paying.pay_turn(&tx, t, now)?;
        #[cfg(test)]
        super::tests::crash_at("before-intent");
        tx.commit()?;
        #[cfg(test)]
        super::tests::crash_at("after-intent");
        self.work_queued = true;
        Ok(Receipt {
            id,
            revision,
            replay: false,
        })
    }
}
