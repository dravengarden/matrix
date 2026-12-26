//! Offline transfer with a single parent. No provider, Hub or live startup calls
//! this module. The caller must stop the parent's writers for the whole move.
//! A different generation in either database requires operator reconciliation.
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
    const STEPS: &'static [&'static str] = &["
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
    "];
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

fn at_home(mark: Option<&str>) -> Result<bool> {
    let Some(mark) = mark else { return Ok(false) };
    let Some((place, generation)) = mark.split_once(':') else {
        bail!("missing observation generation")
    };
    ensure!(
        uuid::Uuid::parse_str(generation).is_ok(),
        "invalid observation generation"
    );
    match place {
        "home" => Ok(true),
        "main" => Ok(false),
        _ => bail!("unfinished observation move"),
    }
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

    /// Read the whole offline snapshot. None means the main Store still owns it.
    ///
    /// # Errors
    /// Refuses a partial move, a missing witness or a restored older Store.
    pub async fn observation_snapshot(&self, ledger: &Ledger, id: &str) -> Result<Option<Rows>> {
        self.observation_pool()?;
        let mark = self.mark(&key(id)).await?;
        let (ledger, id) = (ledger.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || {
            ledger.read(|db| {
                let tx = db.unchecked_transaction()?;
                ensure!(
                    home_mark(&tx, &id)? == mark,
                    "observation generations disagree"
                );
                if at_home(mark.as_deref())? {
                    return Ok(Some(Rows::home(&tx, &id)?));
                }
                Ok(None)
            })
        })
        .await?
    }

    /// Install all six guards before publishing any mark. An UPDATE can
    /// change the parent, so guard both sides of it.
    async fn fence_observations(&self) -> Result<()> {
        let pool = self.observation_pool()?;
        let mut tx = sql::immediate(pool, "observations::fence").await?;
        for table in TABLES {
            for (change, parents) in [
                ("INSERT", "'observations:'||NEW.session_id"),
                ("DELETE", "'observations:'||OLD.session_id"),
                (
                    "UPDATE",
                    "'observations:'||OLD.session_id,'observations:'||NEW.session_id",
                ),
            ] {
                sql::query(&format!(
                    "CREATE TRIGGER IF NOT EXISTS {table}_observations_{change}
                     BEFORE {change} ON {table}
                     WHEN EXISTS(SELECT 1 FROM agent_api_operations
                         WHERE owner_user_id='{MARKS}' AND parent_session_id=''
                         AND operation_id IN ({parents}) AND substr(request_hash,1,5)<>'main:')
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
    /// An interrupted transfer with unmatched marks needs operator inspection.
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
        let previous = self.mark(&key(id)).await?;
        let snapshot = self.observation_snapshot(ledger, id).await?;
        let forward = to == Destination::Home;
        if snapshot.is_some() == forward {
            return Ok(());
        }
        let install = ledger.clone();
        tokio::task::spawn_blocking(move || install.install_core::<Observations>()).await??;
        self.fence_observations().await?;
        step("before the mark")?;
        let generation = uuid::Uuid::new_v4().simple().to_string();
        let home = format!("home:{generation}");
        let returning = format!("returning:{generation}");
        let main = format!("main:{generation}");
        let mark = if forward { &home } else { &returning };
        self.mark_observations(id, previous.as_deref(), mark, snapshot.as_ref())
            .await?;
        step("after the mark")?;
        let rows = match snapshot {
            None => Rows::main(&mut *sql::acquire(pool).await?, id).await?,
            Some(rows) => rows,
        };
        step("before the ledger commit")?;
        let (session, floor) = (id.to_owned(), floor.to_owned());
        let target = if forward { home } else { main.clone() };
        ledger
            .core::<Observations, _>(WriteClass::Control, move |tx| {
                ensure!(
                    home_mark(tx, &session)? == previous,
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
                    tx.execute(
                        "DELETE FROM core_observations_events WHERE session_id=?",
                        [&session],
                    )?;
                    tx.execute(
                        "DELETE FROM core_observations_tasks WHERE session_id=?",
                        [&session],
                    )?;
                }
                step("between ledger rows and mark")?;
                tx.execute(
                    "INSERT INTO core_observations_moved VALUES(?,?)
                ON CONFLICT(session_id) DO UPDATE SET mark=excluded.mark",
                    params![session, target],
                )?;
                Ok(())
            })
            .await?;
        step("after the ledger commit")?;
        if !forward {
            // Do not admit main writers until the ledger has relinquished its rows.
            self.mark_observations(id, Some(&returning), &main, None)
                .await?;
            step("after releasing the fence")?;
        }
        Ok(())
    }

    async fn mark_observations(
        &self,
        id: &str,
        expected: Option<&str>,
        mark: &str,
        restore: Option<&Rows>,
    ) -> Result<()> {
        let mut tx = sql::immediate(self.observation_pool()?, "observations::mark").await?;
        let name = key(id);
        let old: Option<String> = sql::query_scalar(
            "SELECT request_hash FROM agent_api_operations
            WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2",
        )
        .bind(MARKS)
        .bind(&name)
        .fetch_optional(&mut *tx)
        .await?;
        ensure!(old.as_deref() == expected, "observation mark changed");
        let exists: bool = sql::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        ensure!(exists, "missing observation parent");
        if let Some(rows) = restore {
            // Only this transaction sees the fence open.
            sql::query(
                "DELETE FROM agent_api_operations
                WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2",
            )
            .bind(MARKS)
            .bind(&name)
            .execute(&mut *tx)
            .await?;
            rows.restore(&mut tx, id).await?;
            step("after restoring rows")?;
        }
        sql::query(PUT_MARK)
            .bind(MARKS)
            .bind(name)
            .bind(mark)
            .execute(&mut *tx)
            .await?;
        sql::commit(tx).await?;
        Ok(())
    }
}
