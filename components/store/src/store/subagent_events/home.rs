//! Offline observations of one parent. The shared session move owns the marks,
//! fences, recovery and settlement. The caller stops the parent's writers first.
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    ledger_format::{self, OBSERVATIONS},
    store::{
        Keep, Store,
        by_session::{self, SessionDomain},
        observed_sql as sql,
    },
};
use anyhow::{Result, ensure};
use rusqlite::params;
use serde_json::{Value, json};
use std::path::Path;

#[cfg(test)]
mod tests;

pub(in crate::store) struct Observations;

impl CoreTables for Observations {
    const NAME: &'static str = "observations";
    const STEPS: &'static [&'static str] = &["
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

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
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

        Ok(())
    }

    async fn restore(&self, db: &mut sqlx::SqliteConnection, id: &str) -> Result<()> {
        for (table, _) in Observations::MAIN {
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

        Ok(())
    }
}

impl SessionDomain for Observations {
    const FORMAT: u32 = OBSERVATIONS;
    const COMMAND: &'static str = "matrix operator home-domains";
    const AFTER: &'static str = "The selected timelines and task reports remain. A worker already retired on either side stays retired. No worker starts or receives a request.";
    const MAIN: &'static [(&'static str, &'static str)] = &[
        ("subagent_events", "{}.session_id"),
        ("session_worker_task_observations", "{}.session_id"),
    ];
    const CASCADE_ONLY: bool = true;
    type Rows = Rows;
    type With = ();

    async fn read_main(db: &mut sqlx::SqliteConnection, session: &str) -> Result<Rows> {
        Rows::main(db, session).await
    }

    async fn write_main(db: &mut sqlx::SqliteConnection, session: &str, rows: &Rows) -> Result<()> {
        rows.restore(db, session).await
    }

    fn read(db: &Connection, session: &str) -> Result<Rows> {
        Rows::home(db, session)
    }

    fn write(tx: &CoreTx<'_, Self>, session: &str, rows: &Rows) -> Result<()> {
        rows.import(tx, session)
    }

    fn clear(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        tx.execute(
            "DELETE FROM core_observations_events WHERE session_id=?",
            [session],
        )?;
        tx.execute(
            "DELETE FROM core_observations_tasks WHERE session_id=?",
            [session],
        )?;
        Ok(())
    }

    fn is_over(_: &Rows) -> Result<()> {
        // These are reports, never instructions to run or resume work.
        Ok(())
    }

    fn join(mut kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
        if let Some(other) = other {
            for (worker, kind, owner, _, _, _, exited) in &mut kept.tasks {
                let key = (&*worker, &*kind, &*owner);
                if let Ok(i) = other
                    .tasks
                    .binary_search_by(|t| (&t.0, &t.1, &t.2).cmp(&key))
                    && other.tasks[i].6 != 0
                {
                    *exited = 1;
                }
            }
        }
        Ok(kept)
    }

    fn facts(rows: &Rows) -> Value {
        json!({"events":rows.events.len(),"task_reports":rows.tasks.len()})
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        // Both tables are ordered by their primary key, the leading tuple fields.
        let events = sides
            .iter()
            .flat_map(|r| &r.events)
            .filter(|e| joined.events.binary_search(e).is_err())
            .count();
        let tasks = sides
            .iter()
            .flat_map(|r| &r.tasks)
            .filter(|t| joined.tasks.binary_search(t).is_err())
            .count();
        json!({"events":events,"task_reports":tasks})
    }
}

/// Destination of an offline transfer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Main,
    Home,
}

impl Store {
    /// Attach the offline Home and return the sessions that need a decision.
    ///
    /// # Errors
    /// When the SQLite Store or ledger cannot be read.
    pub async fn recover_observations(
        &self,
        ledger: &Ledger,
        home: &Path,
    ) -> Result<Vec<(String, String)>> {
        self.connect_by_session(ledger, home);
        self.recover_sessions::<Observations>().await
    }

    /// Read the authoritative snapshot after recovery. None means Main owns it.
    ///
    /// # Errors
    /// Refuses a missing parent or an unpaired generation.
    pub async fn observation_snapshot(&self, id: &str) -> Result<Option<Rows>> {
        let (ledger, pool) = self.by_session::<Observations>()?;
        let stay = self.sessions_stay().await;
        let parent: (bool, bool) = sql::query_as(crate::store::session_presence::LOOK)
            .bind(id)
            .fetch_one(pool)
            .await?;
        ensure!(parent == (true, false), "missing observation parent");
        let Some(generation) = stay.side_of::<Observations>(id).await? else {
            return Ok(None);
        };
        let (ledger, id) = (ledger.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || {
            ledger.read(|db| {
                let tx = db.unchecked_transaction()?;
                by_session::check::<Observations>(&tx, &id, &generation)?;
                Ok(Some(Rows::home(&tx, &id)?))
            })
        })
        .await?
    }

    /// Transfer the observations of one stopped parent.
    ///
    /// # Errors
    /// Refuses until both the release and rollback floor allow this format.
    pub async fn move_observations(&self, floor: &Path, id: &str, to: Destination) -> Result<()> {
        self.move_one_session::<Observations>(
            id,
            to == Destination::Home,
            floor,
            ledger_format::WRITES,
        )
        .await
    }

    /// Show losses and the token for this session's shared restore decision.
    ///
    /// # Errors
    /// When either file cannot be read.
    pub async fn observation_difference(&self, id: &str) -> Result<Option<Value>> {
        self.session_doubt::<Observations>(id, &()).await
    }

    /// Apply the shared restore decision for one parent.
    ///
    /// # Errors
    /// Refuses a stale token or a side that is unavailable.
    pub async fn settle_observations(&self, id: &str, keep: Keep, accept: &str) -> Result<()> {
        self.choose_session::<Observations>(id, keep, accept, &())
            .await
    }
}
