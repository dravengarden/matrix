//! Assignment history moves independently of definitions. No draw, enrollment
//! or exposure takes place during a move or after a restore.
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    actor_ledger::{CoreTables, CoreTx},
    store::{by_session::SessionDomain, ledger_place::Table, observed_sql as sql},
};

pub(in crate::store) struct Assignments;

impl CoreTables for Assignments {
    const NAME: &'static str = "assignments";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_assignments_rows(
            session_id TEXT NOT NULL,
            created INTEGER NOT NULL,
            experiment TEXT NOT NULL,
            body TEXT NOT NULL CHECK(json_valid(body)),
            PRIMARY KEY(session_id,created,experiment)
        ) STRICT, WITHOUT ROWID;
    "];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub(in crate::store) struct Assignment {
    session_id: String,
    session_created_at_ms: i64,
    experiment_id: String,
    experiment_revision: i64,
    layer: String,
    arm_id: Option<String>,
    assignment_prob_bps: Option<i64>,
    assignment_source: String,
    exposure_state: String,
    ineligible_reason: Option<String>,
    resolved_target_json: String,
    assigned_at_ms: i64,
    agent_no: i64,
}

impl Assignment {
    fn fact(&self) -> Value {
        json!({"session_id": self.session_id, "session_created_at_ms":self.session_created_at_ms,
            "experiment_id":self.experiment_id,"experiment_revision":self.experiment_revision,
            "agent_no":self.agent_no,"exposure_state":self.exposure_state})
    }
}

impl SessionDomain for Assignments {
    const FORMAT: u32 = super::FORMAT;
    const COMMAND: &'static str = "matrix operator home-domains";
    const AFTER: &'static str =
        "Disputed or pending assignments are fenced. No assignment is drawn again.";
    const MAIN: &'static [(&'static str, &'static str)] =
        &[("session_experiment_assignments", "{}.session_id")];
    type Rows = Vec<Assignment>;
    type With = ();

    async fn read_main(db: &mut sqlx::SqliteConnection, session: &str) -> Result<Self::Rows> {
        let rows = "SELECT * FROM session_experiment_assignments WHERE session_id=$1
            ORDER BY session_created_at_ms,experiment_id";
        Ok(sql::query_as(rows).bind(session).fetch_all(db).await?)
    }

    async fn write_main(
        db: &mut sqlx::SqliteConnection,
        session: &str,
        rows: &Self::Rows,
    ) -> Result<()> {
        ensure!(
            rows.iter().all(|row| row.session_id == session),
            "assignment of another session"
        );
        sql::query("DELETE FROM session_experiment_assignments WHERE session_id=$1")
            .bind(session)
            .execute(&mut *db)
            .await?;
        Table {
            name: "session_experiment_assignments",
            key: &["session_id", "session_created_at_ms", "experiment_id"],
            kept: &[],
            rows: rows
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<_, _>>()?,
        }
        .put_rows(db)
        .await
    }

    fn read(db: &Connection, session: &str) -> Result<Self::Rows> {
        let mut query = db.prepare(
            "SELECT created,experiment,body FROM core_assignments_rows
            WHERE session_id=? ORDER BY created,experiment",
        )?;
        let mut result = Vec::new();
        let mut rows = query.query([session])?;
        while let Some(raw) = rows.next()? {
            let row: Assignment = serde_json::from_str(&raw.get::<_, String>(2)?)?;
            ensure!(
                row.session_id == session
                    && row.session_created_at_ms == raw.get::<_, i64>(0)?
                    && row.experiment_id == raw.get::<_, String>(1)?,
                "assignment identity differs"
            );
            result.push(row);
        }
        Ok(result)
    }

    fn write(tx: &CoreTx<'_, Self>, session: &str, rows: &Self::Rows) -> Result<()> {
        for row in rows {
            ensure!(row.session_id == session, "assignment of another session");
            tx.execute(
                "INSERT INTO core_assignments_rows VALUES(?,?,?,?)",
                params![
                    session,
                    row.session_created_at_ms,
                    row.experiment_id,
                    serde_json::to_string(row)?
                ],
            )?;
        }
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        tx.execute(
            "DELETE FROM core_assignments_rows WHERE session_id=?",
            [session],
        )?;
        Ok(())
    }

    fn is_over(rows: &Self::Rows) -> Result<()> {
        ensure!(
            !rows.iter().any(|r| r.exposure_state == "assigned_pending"),
            "assignment exposure is pending"
        );
        Ok(())
    }

    fn join(mut kept: Self::Rows, other: Option<&Self::Rows>, _with: &()) -> Result<Self::Rows> {
        for row in &mut kept {
            if row.exposure_state == "assigned_pending"
                || !other.is_some_and(|rows| rows.contains(row))
            {
                "fenced".clone_into(&mut row.exposure_state);
            }
        }
        Ok(kept)
    }

    fn facts(rows: &Self::Rows) -> Value {
        Value::Array(rows.iter().map(Assignment::fact).collect())
    }

    fn copy(rows: &Self::Rows) -> Result<Value> {
        Ok(Self::facts(rows))
    }

    fn loses(joined: &Self::Rows, sides: &[&Self::Rows]) -> Value {
        let gone = sides
            .iter()
            .flat_map(|side| side.iter())
            .filter(|row| !joined.contains(row));
        Value::Array(gone.map(Assignment::fact).collect())
    }
}
