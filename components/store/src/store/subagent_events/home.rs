//! Offline transfer with a single parent. No provider, Hub or live startup calls
//! this module. The caller must stop the parent's writers for the whole move.
//! The ledger owner changes with the rows. A pending target pairs a transient
//! main mark with exactly one transfer, even when both sets of rows are empty.
//! After a restart the reader releases the fence to the committed owner.
use std::path::Path;

use anyhow::{Result, bail, ensure};
use rusqlite::{OptionalExtension as _, params};

use crate::{
    actor_ledger::{Connection, CoreTables, Ledger, WriteClass},
    ledger_format::{self, OBSERVATIONS},
    store::{
        StorageBackend, Store,
        ledger_place::{MARKS, PUT_MARK},
        observed_sql as sql,
    },
};

#[cfg(test)]
mod tests;

struct Observations;

impl CoreTables for Observations {
    const NAME: &'static str = "observations";
    const STEPS: &'static [&'static str] = &[
        "
        CREATE TABLE core_observations_moved(
            session_id TEXT PRIMARY KEY, mark TEXT NOT NULL
        ) STRICT;
        CREATE TABLE core_observations_events(
            session_id TEXT NOT NULL, child_id TEXT NOT NULL, seq INTEGER NOT NULL,
            ts_ms INTEGER NOT NULL, worker_epoch TEXT NOT NULL, runtime_seq INTEGER NOT NULL,
            payload TEXT NOT NULL CHECK(json_valid(payload)), agent_no INTEGER NOT NULL,
            PRIMARY KEY(session_id,child_id,seq)
        ) STRICT, WITHOUT ROWID;
        CREATE INDEX core_observations_replay ON core_observations_events(
            session_id,worker_epoch,runtime_seq
        );
        CREATE INDEX core_observations_child ON core_observations_events(
            session_id,agent_no,child_id,seq
        );
        CREATE TABLE core_observations_tasks(
            session_id TEXT NOT NULL, worker_incarnation TEXT NOT NULL,
            source_kind TEXT NOT NULL, owner_acp_session_id TEXT NOT NULL,
            source_rev INTEGER NOT NULL, clear_generation INTEGER NOT NULL,
            observations_json TEXT NOT NULL, worker_exited INTEGER NOT NULL,
            PRIMARY KEY(session_id,worker_incarnation,source_kind,owner_acp_session_id)
        ) STRICT, WITHOUT ROWID;
    ",
        "
        CREATE TABLE core_observations_pending(
            session_id TEXT PRIMARY KEY, target TEXT NOT NULL
        ) STRICT;
    ",
    ];
}

// Keep the original JSON text, including fields this release does not know.
// Exited and superseded workers still fence late reports.
type Event = (String, i64, i64, String, i64, String, i64);
type Task = (String, String, String, i64, i64, String, i64);

#[derive(Debug, Default, PartialEq)]
pub struct Rows {
    pub events: Vec<Event>,
    pub tasks: Vec<Task>,
}

const EVENTS: &str = "SELECT child_id,seq,ts_ms,worker_epoch,runtime_seq,payload,agent_no
    FROM subagent_events WHERE session_id=$1 ORDER BY child_id,seq";
const TASKS: &str = "SELECT worker_incarnation,source_kind,owner_acp_session_id,source_rev,
    clear_generation,observations_json,worker_exited FROM session_worker_task_observations
    WHERE session_id=$1 ORDER BY worker_incarnation,source_kind,owner_acp_session_id";

impl Rows {
    async fn main(db: &mut sqlx::SqliteConnection, id: &str) -> Result<Self> {
        Ok(Self {
            events: sql::query_as(EVENTS).bind(id).fetch_all(&mut *db).await?,
            tasks: sql::query_as(TASKS).bind(id).fetch_all(db).await?,
        })
    }

    fn home(db: &Connection, id: &str) -> Result<Self> {
        let mut events =
            db.prepare(&EVENTS.replace("subagent_events", "core_observations_events"))?;
        let mut tasks = db.prepare(&TASKS.replace(
            "session_worker_task_observations",
            "core_observations_tasks",
        ))?;
        Ok(Self {
            events: events
                .query_map([id], |row| row.try_into())?
                .collect::<Result<_, _>>()?,
            tasks: tasks
                .query_map([id], |row| row.try_into())?
                .collect::<Result<_, _>>()?,
        })
    }

    fn import(&self, db: &Connection, id: &str) -> Result<()> {
        let mut events =
            db.prepare("INSERT INTO core_observations_events VALUES(?,?,?,?,?,?,?,?)")?;
        for (child, seq, ts, epoch, runtime, payload, agent) in &self.events {
            events.execute(params![id, child, seq, ts, epoch, runtime, payload, agent])?;
        }
        let mut tasks =
            db.prepare("INSERT INTO core_observations_tasks VALUES(?,?,?,?,?,?,?,?)")?;
        for (worker, kind, owner, rev, clear, json, exited) in &self.tasks {
            tasks.execute(params![id, worker, kind, owner, rev, clear, json, exited])?;
        }
        ensure!(Self::home(db, id)? == *self, "observation import differs");
        Ok(())
    }

    async fn restore(&self, db: &mut sqlx::SqliteConnection, id: &str) -> Result<()> {
        for table in TABLES {
            sql::query(&format!("DELETE FROM {table} WHERE session_id=$1"))
                .bind(id)
                .execute(&mut *db)
                .await?;
        }
        for (child, seq, ts, epoch, runtime, payload, agent) in &self.events {
            sql::query(
                "INSERT INTO subagent_events
                (session_id,child_id,seq,ts_ms,worker_epoch,runtime_seq,payload,agent_no)
                VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
            )
            .bind(id)
            .bind(child)
            .bind(seq)
            .bind(ts)
            .bind(epoch)
            .bind(runtime)
            .bind(payload)
            .bind(agent)
            .execute(&mut *db)
            .await?;
        }
        for (worker, kind, owner, rev, clear, json, exited) in &self.tasks {
            sql::query(
                "INSERT INTO session_worker_task_observations
                (session_id,worker_incarnation,source_kind,owner_acp_session_id,source_rev,
                 clear_generation,observations_json,worker_exited)
                VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
            )
            .bind(id)
            .bind(worker)
            .bind(kind)
            .bind(owner)
            .bind(rev)
            .bind(clear)
            .bind(json)
            .bind(exited)
            .execute(&mut *db)
            .await?;
        }
        ensure!(
            Self::main(db, id).await? == *self,
            "observation return differs"
        );
        Ok(())
    }
}

const TABLES: [&str; 2] = ["subagent_events", "session_worker_task_observations"];

fn key(id: &str) -> String {
    format!("observations:{id}")
}

fn home_mark(db: &Connection, id: &str) -> Result<Option<String>> {
    if !ledger_format::has_table(db, "core_observations_moved")? {
        return Ok(None);
    }
    Ok(db
        .query_row(
            "SELECT mark FROM core_observations_moved WHERE session_id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

// Offline moves and recovery of the same two databases must not interleave.
// Cross-process exclusion is provided by the exclusive Home startup.
static OFFLINE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn generation(mark: &str) -> Result<&str> {
    let Some((place, generation)) = mark.split_once(':') else {
        bail!("missing observation generation")
    };
    ensure!(
        matches!(place, "home" | "main") && uuid::Uuid::parse_str(generation).is_ok(),
        "invalid observation generation"
    );
    Ok(generation)
}

fn in_home(mark: Option<&str>) -> bool {
    mark.is_some_and(|m| m.starts_with("home:"))
}

fn transient(target: &str) -> Result<String> {
    let phase = if in_home(Some(target)) {
        "moving"
    } else {
        "returning"
    };
    Ok(format!("{phase}:{}", generation(target)?))
}

#[derive(Debug, PartialEq)]
struct Witness {
    owner: Option<String>,
    pending: Option<String>,
}

impl Witness {
    fn read(db: &Connection, id: &str) -> Result<Self> {
        let owner = home_mark(db, id)?;
        if let Some(mark) = &owner {
            generation(mark)?;
        }
        let pending = if ledger_format::has_table(db, "core_observations_pending")? {
            db.query_row(
                "SELECT target FROM core_observations_pending WHERE session_id=?",
                [id],
                |r| r.get(0),
            )
            .optional()?
        } else {
            None
        };
        Ok(Self { owner, pending })
    }

    fn check(&self, main: Option<&str>) -> Result<()> {
        let stable = main == self.owner.as_deref();
        if let Some(target) = &self.pending {
            let changing = transient(target)?;
            // Prior to the commit the other side still owns the rows. A
            // completed transfer has the target mark, down to its generation.
            ensure!(
                self.owner.as_deref() == Some(target)
                    || (in_home(self.owner.as_deref()) != in_home(Some(target))),
                "unexpected observation owner"
            );
            ensure!(
                stable || main == Some(&changing),
                "observation generations disagree"
            );
        } else {
            ensure!(stable, "observation generations disagree");
        }
        Ok(())
    }
}

async fn witness(ledger: &Ledger, id: &str) -> Result<Witness> {
    let (ledger, id) = (ledger.clone(), id.to_owned());
    tokio::task::spawn_blocking(move || {
        ledger.read(|db| {
            let tx = db.unchecked_transaction()?;
            Witness::read(&tx, &id)
        })
    })
    .await?
}

fn clear_rows(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM core_observations_events WHERE session_id=?",
        [id],
    )?;
    db.execute(
        "DELETE FROM core_observations_tasks WHERE session_id=?",
        [id],
    )?;
    Ok(())
}

async fn finish(ledger: &Ledger, id: &str, expected: Witness) -> Result<()> {
    let session = id.to_owned();
    ledger
        .core::<Observations, _>(WriteClass::Control, move |tx| {
            ensure!(
                Witness::read(tx, &session)? == expected,
                "observation witness changed"
            );
            tx.execute(
                "DELETE FROM core_observations_pending WHERE session_id=?",
                [&session],
            )?;
            Ok(())
        })
        .await
}

fn step(_point: &str) -> Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    crate::store::preferences::faults::hit(_point)?;
    Ok(())
}

impl Store {
    fn observation_pool(&self) -> Result<&sqlx::SqlitePool> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("observations require SQLite")
        };
        Ok(&db.pool)
    }

    /// Recover at an exclusive start and read the authoritative offline snapshot.
    /// None means the main Store owns it.
    ///
    /// # Errors
    /// Refuses an unpaired generation or a restored older Store.
    pub async fn observation_snapshot(&self, ledger: &Ledger, id: &str) -> Result<Option<Rows>> {
        let _guard = OFFLINE.lock().await;
        self.observation_source(ledger, id)
            .await
            .map(|(_, rows)| rows)
    }

    async fn observation_source(
        &self,
        ledger: &Ledger,
        id: &str,
    ) -> Result<(Option<String>, Option<Rows>)> {
        let exists: bool = sql::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)")
            .bind(id)
            .fetch_one(self.observation_pool()?)
            .await?;
        ensure!(exists, "missing observation parent");
        let main = self.mark(&key(id)).await?;
        let mut seen = witness(ledger, id).await?;
        if seen.pending.is_some() {
            // Serialize with any commit submitted by a cancelled caller.
            let session = id.to_owned();
            seen = ledger
                .core::<Observations, _>(WriteClass::Control, move |tx| Witness::read(tx, &session))
                .await?;
        }
        if seen.main_choice().is_some() {
            let tx = sql::immediate(self.observation_pool()?, "observations::resume").await?;
            let owner = self.finish_main_choice(ledger, id, seen, tx).await?;
            return Ok((Some(owner), None));
        }
        seen.check(main.as_deref())?;
        let owner = seen.owner.clone();
        if seen.pending.is_some() {
            if main != owner {
                self.mark_observations(id, main.as_deref(), owner.as_deref(), None)
                    .await?;
            }
            finish(ledger, id, seen).await?;
        }
        if !in_home(owner.as_deref()) {
            return Ok((owner, None));
        }
        let (ledger, id) = (ledger.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || {
            ledger.read(|db| {
                let tx = db.unchecked_transaction()?;
                ensure!(home_mark(&tx, &id)? == owner, "observation owner changed");
                Ok((owner, Some(Rows::home(&tx, &id)?)))
            })
        })
        .await?
    }

    /// Install all six guards before publishing any mark. An UPDATE can
    /// change the parent, so guard both sides of it.
    async fn fence_observations(&self) -> Result<()> {
        let pool = self.observation_pool()?;
        let mut tx = sql::immediate(pool, "observations::fence").await?;
        // A parent can have no old observations to cascade through.
        sql::query(&format!(
            "CREATE TRIGGER IF NOT EXISTS sessions_observations_delete
            BEFORE DELETE ON sessions WHEN EXISTS(SELECT 1 FROM agent_api_operations
            WHERE owner_user_id='{MARKS}' AND parent_session_id=''
            AND operation_id='observations:'||OLD.id
            AND (request_hash GLOB 'moving:*' OR request_hash GLOB 'returning:*'))
            BEGIN SELECT RAISE(ABORT,'observations are moving'); END"
        ))
        .execute(&mut *tx)
        .await?;
        for table in TABLES {
            // Replace the original unconditional DELETE guard in the same transaction.
            sql::query(&format!(
                "DROP TRIGGER IF EXISTS {table}_observations_DELETE"
            ))
            .execute(&mut *tx)
            .await?;
            for (change, parents) in [
                ("INSERT", "'observations:'||NEW.session_id"),
                ("DELETE", "'observations:'||OLD.session_id"),
                (
                    "UPDATE",
                    "'observations:'||OLD.session_id,'observations:'||NEW.session_id",
                ),
            ] {
                let guard = if change == "DELETE" {
                    "(request_hash GLOB 'moving:*' OR request_hash GLOB 'returning:*')"
                } else {
                    "substr(request_hash,1,5)<>'main:'"
                };
                sql::query(&format!(
                    "CREATE TRIGGER IF NOT EXISTS {table}_observations_{change}
                     BEFORE {change} ON {table}
                     WHEN EXISTS(SELECT 1 FROM agent_api_operations
                         WHERE owner_user_id='{MARKS}' AND parent_session_id=''
                         AND operation_id IN ({parents}) AND {guard})
                     BEGIN SELECT RAISE(ABORT,'observations have moved'); END"
                ))
                .execute(&mut *tx)
                .await?;
            }
        }
        sql::commit(tx).await?;
        Ok(())
    }
}

/// Destination of an offline transfer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Main,
    Home,
}

impl Store {
    /// Transfer one stopped parent's observations with its transcript.
    ///
    /// # Errors
    /// Refuses until a writer release and its rollback floor permit this format.
    /// Recovery accepts only a transfer witnessed by this ledger.
    pub async fn move_observations(
        &self,
        ledger: &Ledger,
        floor: &Path,
        id: &str,
        to: Destination,
    ) -> Result<()> {
        self.transfer_observations(ledger, floor, id, to, ledger_format::WRITES)
            .await
    }

    async fn transfer_observations(
        &self,
        ledger: &Ledger,
        floor: &Path,
        id: &str,
        to: Destination,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&OBSERVATIONS) && ledger_format::reader_floor(floor) >= OBSERVATIONS,
            "rollback_release_unverified"
        );
        let pool = self.observation_pool()?;
        let _guard = OFFLINE.lock().await;
        let (previous, snapshot) = self.observation_source(ledger, id).await?;
        let forward = to == Destination::Home;
        if snapshot.is_some() == forward {
            return Ok(());
        }
        let install = ledger.clone();
        tokio::task::spawn_blocking(move || install.install_core::<Observations>()).await??;
        self.fence_observations().await?;
        step("after fences")?;
        let place = if forward { "home" } else { "main" };
        let target = format!("{place}:{}", uuid::Uuid::new_v4().simple());
        let mark = transient(&target)?;
        let (session, path) = (id.to_owned(), floor.to_owned());
        let prepare = Witness {
            owner: previous.clone(),
            pending: None,
        };
        let next = target.clone();
        ledger
            .core::<Observations, _>(WriteClass::Control, move |tx| {
                ensure!(
                    Witness::read(tx, &session)? == prepare,
                    "observation generation changed"
                );
                ledger_format::mark_as(tx, &path, OBSERVATIONS, writes)?;
                tx.execute(
                    "INSERT INTO core_observations_pending VALUES(?,?)",
                    params![session, next],
                )?;
                step("inside preparation")
            })
            .await?;
        step("before the mark")?;
        self.mark_observations(id, previous.as_deref(), Some(&mark), snapshot.as_ref())
            .await?;
        step("after the mark")?;
        let rows = match snapshot {
            None => Rows::main(&mut *sql::acquire(pool).await?, id).await?,
            Some(rows) => rows,
        };
        step("before the ledger commit")?;
        let (session, floor) = (id.to_owned(), floor.to_owned());
        let expected = Witness {
            owner: previous,
            pending: Some(target.clone()),
        };
        let committed = target.clone();
        ledger
            .core::<Observations, _>(WriteClass::Control, move |tx| {
                ensure!(
                    Witness::read(tx, &session)? == expected,
                    "observation generation changed"
                );
                ledger_format::mark_as(tx, &floor, OBSERVATIONS, writes)?;
                if forward {
                    rows.import(tx, &session)?;
                } else {
                    ensure!(
                        Rows::home(tx, &session)? == rows,
                        "observations changed during return"
                    );
                    clear_rows(tx, &session)?;
                }
                step("between ledger rows and mark")?;
                tx.execute(
                    "INSERT INTO core_observations_moved VALUES(?,?)
                ON CONFLICT(session_id) DO UPDATE SET mark=excluded.mark",
                    params![session, committed],
                )?;
                Ok(())
            })
            .await?;
        step("after the ledger commit")?;
        self.mark_observations(id, Some(&mark), Some(&target), None)
            .await?;
        step("after releasing the fence")?;
        finish(
            ledger,
            id,
            Witness {
                owner: Some(target.clone()),
                pending: Some(target),
            },
        )
        .await?;
        step("after clearing preparation")
    }

    async fn mark_observations(
        &self,
        id: &str,
        expected: Option<&str>,
        mark: Option<&str>,
        restore: Option<&Rows>,
    ) -> Result<()> {
        let mut tx = sql::immediate(self.observation_pool()?, "observations::mark").await?;
        let name = key(id);
        let old = read_mark(&mut tx, &name).await?;
        ensure!(old.as_deref() == expected, "observation mark changed");
        let exists: bool = sql::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        ensure!(exists, "missing observation parent");
        if restore.is_some() || mark.is_none() {
            // Only this transaction sees the fence open.
            sql::query(
                "DELETE FROM agent_api_operations
                WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2",
            )
            .bind(MARKS)
            .bind(&name)
            .execute(&mut *tx)
            .await?;
        }
        if let Some(rows) = restore {
            rows.restore(&mut tx, id).await?;
            step("after restoring rows")?;
        }
        if let Some(mark) = mark {
            sql::query(PUT_MARK)
                .bind(MARKS)
                .bind(name)
                .bind(mark)
                .execute(&mut *tx)
                .await?;
        }
        step("inside main commit")?;
        sql::commit(tx).await?;
        Ok(())
    }
}

impl Store {
    /// Forget one parent's observations after the main purge commits, before
    /// retiring its transcript notes. Repeat on restart until both stores agree.
    ///
    /// # Errors
    /// Absence without the durable session purge receipt never permits deletion.
    pub async fn forget_purged_observations(&self, ledger: &Ledger, id: &str) -> Result<()> {
        let _guard = OFFLINE.lock().await;
        let mut seen = witness(ledger, id).await?;
        if seen.main_choice().is_some() {
            let tx = sql::immediate(self.observation_pool()?, "observations::resume").await?;
            self.finish_main_choice(ledger, id, seen, tx).await?;
            seen = witness(ledger, id).await?;
        }
        let mut tx = sql::immediate(self.observation_pool()?, "observations::purge").await?;
        let presence: (bool, bool) = sql::query_as(crate::store::session_presence::LOOK)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        ensure!(
            presence == (false, true),
            "no confirmed observation parent purge"
        );
        let name = key(id);
        let main = read_mark(&mut tx, &name).await?;
        if main.is_none() && seen.owner.is_none() && seen.pending.is_none() {
            return Ok(());
        }
        let pending = if let Some(prior) = seen
            .pending
            .as_deref()
            .and_then(|s| s.strip_prefix("purged:"))
        {
            ensure!(
                seen.owner.is_none() && main.as_deref().is_none_or(|m| m == prior),
                "observation purge generations disagree"
            );
            seen
        } else {
            seen.check(main.as_deref())?;
            ensure!(main == seen.owner, "observation transfer still in progress");
            let session = id.to_owned();
            let receipt = format!("purged:{}", main.as_deref().unwrap_or(""));
            ledger
                .core::<Observations, _>(WriteClass::Control, move |db| {
                    ensure!(
                        Witness::read(db, &session)? == seen,
                        "observation witness changed"
                    );
                    clear_rows(db, &session)?;
                    db.execute(
                        "DELETE FROM core_observations_moved WHERE session_id=?",
                        [&session],
                    )?;
                    // Until main drops its mark, a different empty ledger is not proof.
                    db.execute(
                        "INSERT OR REPLACE INTO core_observations_pending VALUES(?,?)",
                        params![session, receipt],
                    )?;
                    Ok(Witness {
                        owner: None,
                        pending: Some(receipt),
                    })
                })
                .await?
        };
        step("after observation purge")?;
        sql::query(
            "DELETE FROM agent_api_operations
            WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id IN ($2,$3)",
        )
        .bind(MARKS)
        .bind(name)
        .bind(decision_key(id))
        .execute(&mut *tx)
        .await?;
        sql::commit(tx).await?;
        step("after purge mark removal")?;
        finish(ledger, id, pending).await
    }
}

fn decision_key(id: &str) -> String {
    format!("observation_decision:{id}")
}

impl Store {
    /// Inspect the generation a person can choose for this parent. Does not
    /// authorize a read from a restored Store or change either database.
    ///
    /// # Errors
    /// When Home does not have a committed generation for this parent.
    pub async fn observation_home_generation(&self, ledger: &Ledger, id: &str) -> Result<String> {
        self.observation_pool()?;
        let seen = witness(ledger, id).await?;
        let Some(owner) = seen.owner.as_deref().and_then(|m| m.strip_prefix("home:")) else {
            bail!("no Home observation generation")
        };
        Ok(owner.to_owned())
    }

    /// Explicit offline decision after restoring an older Store. The person
    /// choosing Home must supply the exact generation they inspected. Record
    /// the old mark and choice in the transaction that fences the restored rows.
    ///
    /// # Errors
    /// Refuses a different generation, a missing parent or unreadable Home rows.
    pub async fn accept_observation_home(
        &self,
        ledger: &Ledger,
        id: &str,
        chosen: &str,
    ) -> Result<()> {
        let _guard = OFFLINE.lock().await;
        let pool = self.observation_pool()?;
        let target = format!("home:{chosen}");
        generation(&target)?;
        let (session, look, expected) = (id.to_owned(), ledger.clone(), target.clone());
        tokio::task::spawn_blocking(move || {
            look.read(|db| {
                let tx = db.unchecked_transaction()?;
                let seen = Witness::read(&tx, &session)?;
                ensure!(
                    seen.owner.as_deref() == Some(expected.as_str()),
                    "different Home observation generation"
                );
                seen.check(Some(&expected))?;
                Rows::home(&tx, &session)?;
                Ok(())
            })
        })
        .await??;
        self.fence_observations().await?;
        let mut tx = sql::immediate(pool, "observations::accept_home").await?;
        let presence: (bool, bool) = sql::query_as(crate::store::session_presence::LOOK)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        ensure!(
            presence == (true, false),
            "missing or purged observation parent"
        );
        let name = key(id);
        let prior = read_mark(&mut tx, &name).await?;
        if prior.as_deref() != Some(&target) {
            let decision = serde_json::json!({"chosen":target,"previous":prior,
                "at_ms":chrono::Utc::now().timestamp_millis()});
            sql::query(PUT_MARK)
                .bind(MARKS)
                .bind(decision_key(id))
                .bind(decision.to_string())
                .execute(&mut *tx)
                .await?;
            step("after recording observation decision")?;
            sql::query(PUT_MARK)
                .bind(MARKS)
                .bind(name)
                .bind(target)
                .execute(&mut *tx)
                .await?;
        }
        sql::commit(tx).await?;
        Ok(())
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct MainChoice {
    previous: String,
    ledger: Option<String>,
    chosen: String,
    at_ms: i64,
}

impl Witness {
    fn main_choice(&self) -> Option<&str> {
        self.pending.as_deref()?.strip_prefix("keep:")
    }
}

async fn read_mark(db: &mut sqlx::SqliteConnection, name: &str) -> Result<Option<String>> {
    Ok(sql::query_scalar(
        "SELECT request_hash FROM agent_api_operations
         WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2",
    )
    .bind(MARKS)
    .bind(name)
    .fetch_optional(db)
    .await?)
}

impl Store {
    /// Inspect the exact mark required to keep the main Store's rows.
    ///
    /// # Errors
    /// When the SQLite Store cannot be read.
    pub async fn observation_main_mark(&self, id: &str) -> Result<Option<String>> {
        self.observation_pool()?;
        self.mark(&key(id)).await
    }

    /// Explicit offline choice after restoring or losing the ledger. Discards
    /// this parent's Home observations, including any newer reports. A purged
    /// parent stays deleted and can finish normal purge cleanup.
    ///
    /// # Errors
    /// Refuses a stale mark, an unconfirmed absence or an unverified writer.
    pub async fn accept_observation_main(
        &self,
        ledger: &Ledger,
        floor: &Path,
        id: &str,
        expected: &str,
    ) -> Result<()> {
        self.keep_observation_main(ledger, floor, id, expected, ledger_format::WRITES)
            .await
    }

    async fn keep_observation_main(
        &self,
        ledger: &Ledger,
        floor: &Path,
        id: &str,
        expected: &str,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&OBSERVATIONS) && ledger_format::reader_floor(floor) >= OBSERVATIONS,
            "rollback_release_unverified"
        );
        generation(expected)?;
        let _guard = OFFLINE.lock().await;
        let mut tx = sql::immediate(self.observation_pool()?, "observations::keep_main").await?;
        let main = read_mark(&mut tx, &key(id)).await?;
        let seen = witness(ledger, id).await?;
        // Retry the recorded decision only for the Store it names. A ledger
        // backup can itself contain an unfinished choice for an older Store.
        if let Some(record) = seen.main_choice()
            && serde_json::from_str::<MainChoice>(record)?.previous == expected
        {
            self.finish_main_choice(ledger, id, seen, tx).await?;
            return Ok(());
        }
        if main == seen.owner {
            if let Some(record) = read_mark(&mut tx, &decision_key(id)).await?
                && let Ok(choice) = serde_json::from_str::<MainChoice>(&record)
                && choice.previous == expected
                && main.as_deref() == Some(&choice.chosen)
                && choice.chosen.starts_with("main:")
            {
                return Ok(());
            }
            bail!("observation owners already agree");
        }
        ensure!(
            main.as_deref() == Some(expected),
            "observation mark changed"
        );
        check_parent(&mut tx, id).await?;
        let install = ledger.clone();
        tokio::task::spawn_blocking(move || install.install_core::<Observations>()).await??;
        let choice = MainChoice {
            previous: expected.to_owned(),
            ledger: seen.owner.clone(),
            chosen: format!("main:{}", uuid::Uuid::new_v4().simple()),
            at_ms: chrono::Utc::now().timestamp_millis(),
        };
        let (session, path) = (id.to_owned(), floor.to_owned());
        // Keep the Store locked from the exact-mark check until it records
        // the choice. The ledger commit is the irreversible decision.
        let committed = ledger
            .core::<Observations, _>(WriteClass::Control, move |db| {
                ensure!(
                    Witness::read(db, &session)? == seen,
                    "observation witness changed"
                );
                ledger_format::mark_as(db, &path, OBSERVATIONS, writes)?;
                let pending = format!("keep:{}", serde_json::to_string(&choice)?);
                clear_rows(db, &session)?;
                db.execute(
                    "INSERT OR REPLACE INTO core_observations_moved VALUES(?,?)",
                    params![session, choice.chosen],
                )?;
                db.execute(
                    "INSERT OR REPLACE INTO core_observations_pending VALUES(?,?)",
                    params![session, pending],
                )?;
                Ok(Witness {
                    owner: Some(choice.chosen),
                    pending: Some(pending),
                })
            })
            .await?;
        step("after keeping Main in ledger")?;
        self.finish_main_choice(ledger, id, committed, tx).await?;
        Ok(())
    }

    async fn finish_main_choice(
        &self,
        ledger: &Ledger,
        id: &str,
        seen: Witness,
        mut tx: sqlx::Transaction<'static, sqlx::Sqlite>,
    ) -> Result<String> {
        let record = seen
            .main_choice()
            .ok_or_else(|| anyhow::anyhow!("missing Main choice"))?;
        let choice: MainChoice = serde_json::from_str(record)?;
        generation(&choice.previous)?;
        generation(&choice.chosen)?;
        if let Some(old) = &choice.ledger {
            generation(old)?;
        }
        ensure!(
            choice.chosen.starts_with("main:")
                && choice.previous != choice.chosen
                && seen.owner.as_deref() == Some(&choice.chosen),
            "wrong observation decision generation"
        );
        check_parent(&mut tx, id).await?;
        let main = read_mark(&mut tx, &key(id)).await?;
        if main.as_deref() == Some(&choice.previous) {
            for (name, value) in [
                (decision_key(id), record),
                (key(id), choice.chosen.as_str()),
            ] {
                sql::query(PUT_MARK)
                    .bind(MARKS)
                    .bind(name)
                    .bind(value)
                    .execute(&mut *tx)
                    .await?;
            }
        } else {
            ensure!(
                main.as_deref() == Some(&choice.chosen)
                    && read_mark(&mut tx, &decision_key(id)).await?.as_deref() == Some(record),
                "observation generations disagree"
            );
        }
        sql::commit(tx).await?;
        step("after keeping Main in Store")?;
        finish(ledger, id, seen).await?;
        Ok(choice.chosen)
    }
}

async fn check_parent(db: &mut sqlx::SqliteConnection, id: &str) -> Result<()> {
    let (present, purged): (bool, bool) = sql::query_as(crate::store::session_presence::LOOK)
        .bind(id)
        .fetch_one(db)
        .await?;
    ensure!(
        present != purged,
        "observation parent missing without a confirmed purge or ambiguous"
    );
    Ok(())
}
