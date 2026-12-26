//! Which transitions and logouts go on after a restore left nobody certain about them. A
//! stop, a commit and an end that either side has recorded stay recorded, and a logout
//! that a Machine may have got is never taken for one that it has not.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::{Result, Rows, SignInTables, Store, Tx, json, sql};
use crate::store::ledger_place::{Keep, Settle};

fn revision(record: &Value) -> i64 {
    record["revision"].as_i64().unwrap_or_default()
}

/// The later logout of an account, with the note of each request that may have reached a
/// Machine. If both sides have the same one, the parts of the kept side go on: a Machine
/// repeats its answer to one that is asked again.
fn logout(kept: &str, other: &str) -> Result<String> {
    let (mut kept_record, other_record): (Value, Value) =
        (serde_json::from_str(kept)?, serde_json::from_str(other)?);
    if revision(&other_record) > revision(&kept_record) {
        return Ok(other.to_owned());
    }
    if other_record["operation_id"] != kept_record["operation_id"] {
        return Ok(kept.to_owned());
    }
    let sent = |target: &Value| target["dispatched"] == true;
    let sent: Vec<_> = other_record["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|target| sent(target))
        .collect();
    let mut changed = false;
    for target in kept_record["targets"].as_array_mut().into_iter().flatten() {
        let same = |other: &&&Value| {
            other["machine_id"] == target["machine_id"]
                && other["generation"] == target["generation"]
        };
        if target["dispatched"] != true && sent.iter().find(same).is_some() {
            target["dispatched"] = true.into();
            changed = true;
        }
    }
    Ok(if changed {
        kept_record.to_string()
    } else {
        kept.to_owned()
    })
}

fn joined(mut kept: Rows, other: &Rows) -> Result<Rows> {
    let mut transitions: BTreeMap<_, _> = kept
        .transitions
        .into_iter()
        .map(|row| ((row.0.clone(), row.1.clone()), row))
        .collect();
    for row in &other.transitions {
        let key = (row.0.clone(), row.1.clone());
        if let Some(own) = transitions.get_mut(&key) {
            own.4 |= row.4;
        }
    }
    let active: BTreeSet<_> = transitions
        .values()
        .filter(|row| !row.4)
        .map(|row| row.2.clone())
        .collect();
    for row in &other.transitions {
        // A Session has one that is not finished.
        if row.4 || !active.contains(&row.2) {
            let key = (row.0.clone(), row.1.clone());
            transitions.entry(key).or_insert_with(|| row.clone());
        }
    }
    for (own, other) in [
        (&mut kept.stops, &other.stops),
        (&mut kept.commits, &other.commits),
    ] {
        for row in other {
            let known = own.iter().any(|own| (&own.0, &own.1) == (&row.0, &row.1));
            if !known && transitions.contains_key(&(row.0.clone(), row.1.clone())) {
                own.push(row.clone());
            }
        }
        own.sort();
    }
    let mut logouts: BTreeMap<_, _> = kept
        .logouts
        .into_iter()
        .map(|row| (row.0.clone(), row))
        .collect();
    for row in &other.logouts {
        let Some(own) = logouts.get_mut(&row.0) else {
            logouts.insert(row.0.clone(), row.clone());
            continue;
        };
        own.1 = logout(&own.1, &row.1)?;
        own.2 = own.2.max(row.2);
        own.3 = own.3.max(row.3);
    }
    Ok(Rows {
        transitions: transitions.into_values().collect(),
        logouts: logouts.into_values().collect(),
        ..kept
    })
}

fn shown_logout(row: &super::Logout) -> Value {
    let record: Value = serde_json::from_str(&row.1).unwrap_or_default();
    let targets = record["targets"].as_array().into_iter().flatten();
    let machines = targets.map(|target| {
        json!({"machine": target["machine_id"], "state": target["state"],
            "dispatched": target["dispatched"]})
    });
    json!({"key": row.0, "operation": record["operation_id"],
        "machines": machines.collect::<Vec<_>>()})
}

impl Settle for SignInTables {
    type With = ();

    const AFTER: &'static str = "A stop, a commit and an end of a transition that either side \
         has recorded stay recorded. Of two logouts of one account the later one goes on.";

    fn join(kept: Rows, other: Option<&Rows>, (): &()) -> Result<Rows> {
        match other {
            Some(other) => joined(kept, other),
            None => Ok(kept),
        }
    }

    fn facts(rows: &Rows) -> Value {
        let has = |steps: &[super::Step], row: &super::Transition| {
            steps.iter().any(|one| (&one.0, &one.1) == (&row.0, &row.1))
        };
        let transitions = rows.transitions.iter().map(|row| {
            json!({"operation": row.1, "session": row.2, "stopped": has(&rows.stops, row),
                "committed": has(&rows.commits, row), "finished": row.4})
        });
        json!({
            "transitions": transitions.collect::<Vec<_>>(),
            "logouts": rows.logouts.iter().map(shown_logout).collect::<Vec<_>>(),
        })
    }

    fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
        let own: BTreeSet<_> = joined
            .transitions
            .iter()
            .map(|row| (&row.0, &row.1))
            .collect();
        let gone = sides.iter().flat_map(|side| &side.transitions);
        let gone = gone.filter(|row| !own.contains(&(&row.0, &row.1)));
        let goes_on: Vec<_> = joined.logouts.iter().map(shown_logout).collect();
        let replaced = sides
            .iter()
            .flat_map(|side| &side.logouts)
            .map(shown_logout);
        let replaced = replaced.filter(|one| {
            let same =
                |own: &&Value| own["key"] == one["key"] && own["operation"] == one["operation"];
            goes_on.iter().find(same).is_none()
        });
        json!({
            "transitions": gone.map(|row| &row.1).collect::<BTreeSet<_>>(),
            "logouts": replaced.collect::<Vec<_>>(),
        })
    }

    /// No row is ever removed.
    async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        // The finished ones first: a Session has one that is not.
        let (finished, active): (Vec<_>, Vec<_>) = rows.transitions.iter().partition(|row| row.4);
        for row in finished.into_iter().chain(active) {
            let put = "INSERT INTO provider_session_transitions \
                 (owner_user_id,operation_id,session_id,value,finished) VALUES($1,$2,$3,$4,$5) \
                 ON CONFLICT(owner_user_id,operation_id) DO UPDATE SET finished=excluded.finished";
            let put = sql::query(put).bind(&row.0).bind(&row.1).bind(&row.2);
            put.bind(&row.3).bind(row.4).execute(&mut *db).await?;
        }
        for (table, steps) in [
            (super::GUARDED[1], &rows.stops),
            (super::GUARDED[2], &rows.commits),
        ] {
            let put = format!(
                "INSERT INTO {table}(owner_user_id,operation_id,value) VALUES($1,$2,$3) \
                 ON CONFLICT(owner_user_id,operation_id) DO NOTHING"
            );
            for row in steps {
                let put = sql::query(&put).bind(&row.0).bind(&row.1).bind(&row.2);
                put.execute(&mut *db).await?;
            }
        }
        for row in &rows.logouts {
            let put = "INSERT INTO settings(key,value,revision,updated_at_ms) \
                 VALUES($1,$2,$3,$4) ON CONFLICT(key) DO UPDATE SET value=excluded.value, \
                 revision=excluded.revision,updated_at_ms=excluded.updated_at_ms";
            let put = sql::query(put).bind(&row.0).bind(&row.1).bind(row.2);
            put.bind(row.3).execute(&mut *db).await?;
        }
        Ok(())
    }

    fn clear(tx: &Tx<'_>) -> Result<()> {
        for table in <SignInTables as crate::store::ledger_place::Back>::TABLES {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Store {
    /// What a person has to choose about them, `None` while nothing is in doubt.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn sign_ins_doubt(&self) -> Result<Option<Value>> {
        self.doubt::<SignInTables>(&()).await
    }

    /// Go on with those of one side. `accept` is what `sign_ins_doubt` said.
    ///
    /// # Errors
    /// When nothing is in doubt, or they are not those any more.
    pub async fn settle_sign_ins(&self, keep: Keep, accept: &str) -> Result<()> {
        self.settle::<SignInTables>(keep, accept, &()).await
    }
}
