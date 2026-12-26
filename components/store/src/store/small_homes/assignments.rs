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
pub(in crate::store) struct ExperimentAssignment {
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

impl ExperimentAssignment {
    fn key(&self) -> (i64, &str) {
        (self.session_created_at_ms, &self.experiment_id)
    }

    // A session can have only one effective arm per layer, even if the
    // two copies assigned it to different experiments.
    fn same_slot(&self, other: &Self) -> bool {
        self.session_created_at_ms == other.session_created_at_ms
            && (self.experiment_id == other.experiment_id
                || (self.layer == other.layer && self.arm_id.is_some() && other.arm_id.is_some()))
    }

    fn same_target(&self, other: &Self) -> bool {
        self.resolved_target_json == other.resolved_target_json
            || matches!(
                (serde_json::from_str::<Value>(&self.resolved_target_json),
                 serde_json::from_str::<Value>(&other.resolved_target_json)),
                (Ok(a), Ok(b)) if a == b
            )
    }

    fn reconcile(&mut self, other: &Self) {
        if self.arm_id.is_none() || self.exposure_state == "fenced" {
            return;
        }
        if self.experiment_id != other.experiment_id
            || self.experiment_revision != other.experiment_revision
            || self.arm_id != other.arm_id
            || !self.same_target(other)
            || other.exposure_state == "fenced"
        {
            "fenced".clone_into(&mut self.exposure_state);
        } else if other.exposure_state == "exposed" {
            "exposed".clone_into(&mut self.exposure_state);
        }
    }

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
        "Matching assignments retain exposure and safety fences. Conflicting arms are fenced.";
    const MAIN: &'static [(&'static str, &'static str)] =
        &[("session_experiment_assignments", "{}.session_id")];
    type Rows = Vec<ExperimentAssignment>;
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
            let row: ExperimentAssignment = serde_json::from_str(&raw.get::<_, String>(2)?)?;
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

    fn is_over(_rows: &Self::Rows) -> Result<()> {
        // Pending describes exposure history. It can last for the entire session.
        Ok(())
    }

    fn join(mut kept: Self::Rows, other: Option<&Self::Rows>, _with: &()) -> Result<Self::Rows> {
        for row in other.into_iter().flatten() {
            if let Some(own) = kept
                .iter_mut()
                .find(|own| own.arm_id.is_some() && own.same_slot(row))
            {
                own.reconcile(row);
            } else if row.arm_id.is_some() && row.exposure_state == "fenced" {
                // A choice cannot lift an existing safety stop, even if the
                // chosen snapshot predates enrollment.
                if let Some(unarmed) = kept.iter_mut().find(|own| own.key() == row.key()) {
                    // Keep the original armed stop, never fence an ineligible row.
                    unarmed.clone_from(row);
                } else {
                    kept.push(row.clone());
                }
            }
        }
        kept.sort_by(|a, b| a.key().cmp(&b.key()));
        Ok(kept)
    }

    fn facts(rows: &Self::Rows) -> Value {
        Value::Array(rows.iter().map(ExperimentAssignment::fact).collect())
    }

    fn copy(rows: &Self::Rows) -> Result<Value> {
        Ok(Self::facts(rows))
    }

    fn loses(joined: &Self::Rows, sides: &[&Self::Rows]) -> Value {
        let gone = sides
            .iter()
            .flat_map(|side| side.iter())
            .filter(|row| !joined.contains(row));
        Value::Array(gone.map(ExperimentAssignment::fact).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(state: &str) -> ExperimentAssignment {
        ExperimentAssignment {
            session_id: "s".into(),
            session_created_at_ms: 1,
            experiment_id: "exp".into(),
            experiment_revision: 2,
            layer: "matrix_mcp".into(),
            arm_id: Some("b".into()),
            assignment_prob_bps: Some(5000),
            assignment_source: "randomized".into(),
            exposure_state: state.into(),
            ineligible_reason: None,
            resolved_target_json: r#"{"a":1,"b":2}"#.into(),
            assigned_at_ms: 4,
            agent_no: 1,
        }
    }

    fn joined(own: &ExperimentAssignment, other: &ExperimentAssignment) -> ExperimentAssignment {
        let rows = Assignments::join(vec![own.clone()], Some(&vec![other.clone()]), &()).unwrap();
        assert_eq!(rows.len(), 1);
        rows.into_iter().next().unwrap()
    }

    #[test]
    fn a_choice_keeps_the_stronger_exposure_without_changing_the_arm() {
        let pending = row("assigned_pending");
        let mut exposed = row("exposed");
        exposed.assigned_at_ms += 1;
        exposed.resolved_target_json = r#"{"b":2, "a":1}"#.into();
        let fenced = row("fenced");
        assert_eq!(joined(&pending, &pending), pending);
        assert_eq!(joined(&pending, &exposed).exposure_state, "exposed");
        assert_eq!(joined(&exposed, &pending), exposed);
        assert_eq!(joined(&exposed, &fenced).exposure_state, "fenced");
        assert_eq!(joined(&fenced, &exposed), fenced);
        assert_eq!(
            Assignments::join(vec![], Some(&vec![fenced.clone()]), &()).unwrap(),
            vec![fenced]
        );
    }

    #[test]
    fn only_disputed_armed_targets_are_fenced() {
        let own = row("assigned_unexposed");
        let mut unarmed = own.clone();
        unarmed.arm_id = None;
        unarmed.assignment_source = "ineligible".into();
        assert_eq!(joined(&unarmed, &own), unarmed);
        let stop = row("fenced");
        assert_eq!(joined(&unarmed, &stop), stop);
        assert_eq!(joined(&own, &own), own);
        for other in [
            ExperimentAssignment {
                experiment_id: "other".into(),
                ..own.clone()
            },
            ExperimentAssignment {
                experiment_revision: 3,
                ..own.clone()
            },
            ExperimentAssignment {
                arm_id: Some("c".into()),
                ..own.clone()
            },
            ExperimentAssignment {
                resolved_target_json: "{}".into(),
                ..own.clone()
            },
        ] {
            assert_eq!(joined(&own, &other).exposure_state, "fenced");
        }
    }
}
