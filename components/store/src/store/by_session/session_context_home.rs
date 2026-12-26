//! The fork receipt and context of one session. The shared session domain
//! owns placement, transfer, restore decisions and the lifetime of the guard.
use super::*;
use rusqlite::params;
use serde_json::json;

#[cfg(test)]
mod tests;

pub struct ContextTables;

impl CoreTables for ContextTables {
    const NAME: &'static str = "session_context";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_session_context_rows(
            session TEXT PRIMARY KEY, fork TEXT, context TEXT
        ) STRICT;
        CREATE UNIQUE INDEX core_session_context_operations ON core_session_context_rows(
            json_extract(fork,'$.source_session_id'),json_extract(fork,'$.operation')
        ) WHERE fork IS NOT NULL;
    "];
}

/// Raw JSON keeps unknown fields and the difference between absent and null.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Stored {
    pub fork: Option<String>,
    pub context: Option<String>,
}

impl Stored {
    /// The same two-key replacement for return and for clearing both keys.
    async fn to_main(&self, db: &mut sqlx::SqliteConnection, session: &str) -> Result<()> {
        ContextTables::write_main(db, session, self).await
    }
}

fn value(raw: Option<&str>) -> Result<Value> {
    Ok(raw
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or(Value::Null))
}

fn uncertain(delivery: &Value) -> bool {
    matches!(delivery["state"].as_str(), Some("unknown" | "preparing"))
}

// Returned words are read-only history. They must never become the payload
// of a different operation or a candidate for dispatch.
fn returned_handoff(context: &Value) -> Option<Value> {
    let delivery = &context["delivery"];
    let returned = delivery.get("returned").filter(|item| !item.is_null())?;
    Some(json!({"operation":delivery["operation"], "returned":returned}))
}

fn recovered_handoffs(active: &Value, displaced: &Value) -> Vec<Value> {
    let mut recovered = Vec::new();
    for side in [active, displaced] {
        let previous = side["recovered_handoffs"].as_array().into_iter().flatten();
        for item in previous {
            if !recovered.contains(item) {
                recovered.push(item.clone());
            }
        }
    }
    if let Some(item) = returned_handoff(displaced)
        && returned_handoff(active).as_ref() != Some(&item)
        && !recovered.contains(&item)
    {
        recovered.push(item);
    }
    recovered
}

impl SessionDomain for ContextTables {
    const FORMAT: u32 = ledger_format::SESSION_CONTEXT;
    const COMMAND: &'static str = "matrix operator home-domains";
    const AFTER: &'static str = "An unfinished delivery on either side stays held. Returned handoff text stays in the session context for inspection. An unfinished native fork is refused. Nothing starts or sends automatically.";
    const MAIN: &'static [(&'static str, &'static str)] = &[(
        "settings",
        "CASE WHEN substr({}.key,1,13)='session_fork:' THEN substr({}.key,14) \
              WHEN substr({}.key,1,16)='session_context:' THEN substr({}.key,17) END",
    )];
    type Rows = Stored;
    type With = ();

    async fn read_main(db: &mut sqlx::SqliteConnection, session: &str) -> Result<Stored> {
        let query = "SELECT (SELECT value FROM settings WHERE key='session_fork:'||$1), \
                            (SELECT value FROM settings WHERE key='session_context:'||$1)";
        let (fork, context) = sql::query_as(query).bind(session).fetch_one(db).await?;
        Ok(Stored { fork, context })
    }

    async fn write_main(
        db: &mut sqlx::SqliteConnection,
        session: &str,
        rows: &Stored,
    ) -> Result<()> {
        for (prefix, raw) in [
            ("session_fork:", &rows.fork),
            ("session_context:", &rows.context),
        ] {
            let key = format!("{prefix}{session}");
            sql::query("DELETE FROM settings WHERE key=$1")
                .bind(&key)
                .execute(&mut *db)
                .await?;
            if let Some(raw) = raw {
                sql::query("INSERT INTO settings(key,value) VALUES($1,$2)")
                    .bind(key)
                    .bind(raw)
                    .execute(&mut *db)
                    .await?;
            }
        }
        Ok(())
    }

    async fn purge_main(db: &mut sqlx::SqliteConnection, session: &str) -> Result<()> {
        Stored::default().to_main(db, session).await?;
        #[cfg(test)]
        faults::hit("inside context cleanup")?;
        Ok(())
    }

    fn read(db: &Connection, session: &str) -> Result<Stored> {
        Ok(db.query_row(
            "SELECT fork,context FROM core_session_context_rows WHERE session=?",
            [session],
            |row| {
                Ok(Stored {
                    fork: row.get(0)?,
                    context: row.get(1)?,
                })
            },
        )?)
    }

    fn write(tx: &CoreTx<'_, Self>, session: &str, rows: &Stored) -> Result<()> {
        tx.execute(
            "INSERT INTO core_session_context_rows VALUES(?,?,?)",
            params![session, rows.fork, rows.context],
        )?;
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        tx.execute(
            "DELETE FROM core_session_context_rows WHERE session=?",
            [session],
        )?;
        Ok(())
    }

    fn is_over(rows: &Stored) -> Result<()> {
        let fork = value(rows.fork.as_deref())?;
        ensure!(
            fork.is_null()
                || (matches!(
                    fork["state"].as_str(),
                    Some("forked" | "discarded" | "refused")
                ) && ["operation", "source_session_id", "source_agent_session_id"]
                    .iter()
                    .all(|key| fork[*key].as_str().is_some_and(|s| !s.is_empty()))),
            "the native fork is open or invalid"
        );
        let context = value(rows.context.as_deref())?;
        if !context.is_null() {
            let revision = context["revision"]
                .as_u64()
                .context("invalid context revision")?;
            let applied = context
                .get("applied_revision")
                .map_or(Some(0), Value::as_u64);
            let delivery = &context["delivery"];
            ensure!(
                Some(revision) == applied
                    && (delivery.is_null()
                        || matches!(
                            delivery["state"].as_str(),
                            Some("accepted" | "failed" | "cancelled")
                        )),
                "the context is open"
            );
        }
        Ok(())
    }

    fn join(mut kept: Stored, other: Option<&Stored>, _with: &()) -> Result<Stored> {
        let mut context = value(kept.context.as_deref())?;
        let alternate = other
            .map(|rows| value(rows.context.as_deref()))
            .transpose()?
            .unwrap_or_default();
        let replace = !uncertain(&context["delivery"]) && uncertain(&alternate["delivery"]);
        let recovered = if replace {
            recovered_handoffs(&alternate, &context)
        } else {
            recovered_handoffs(&context, &alternate)
        };
        // Even when the chosen copy predates the send, keep its dispatch
        // fence. The shared copy retains both original receipts.
        let hold = replace || uncertain(&context["delivery"]);
        if (hold || !recovered.is_empty()) && !context.is_object() {
            context = json!({"revision":0});
        }
        if replace {
            context["delivery"] = alternate["delivery"].clone();
        }
        if hold {
            context["delivery"]["state"] = json!("unknown");
            // Main allows the bootstrap cmid of an injection through its
            // dispatch fence. Retain the evidence without that exception.
            if let Some(fields) = context.as_object_mut()
                && let Some(injection) = fields.remove("injection")
                && !injection.is_null()
            {
                fields.insert("held_injection".into(), injection);
            }
        }
        if hold || !recovered.is_empty() {
            if !recovered.is_empty() {
                context["recovered_handoffs"] = Value::Array(recovered);
            }
            kept.context = Some(context.to_string());
        }
        let mut fork = value(kept.fork.as_deref())?;
        let other_fork = other
            .map(|rows| value(rows.fork.as_deref()))
            .transpose()?
            .unwrap_or_default();
        if fork.is_null() && other_fork.is_object() {
            fork = other_fork;
            fork["state"] = json!("refused");
            kept.fork = Some(fork.to_string());
        } else if matches!(fork["state"].as_str(), Some("staging" | "pending")) {
            fork["state"] = json!("refused");
            kept.fork = Some(fork.to_string());
        }
        Ok(kept)
    }

    fn facts(rows: &Stored) -> Value {
        let fork = value(rows.fork.as_deref()).unwrap_or_default();
        let context = value(rows.context.as_deref()).unwrap_or_default();
        let returned = returned_handoff(&context).map(|item| {
            let message = &item["returned"];
            json!({"operation":item["operation"], "source_session_id":message["source_session_id"],
                "text_bytes":message["text"].as_str().map(str::len),
                "content_blocks":message["content"].as_array().map(Vec::len)})
        });
        json!({"returned_handoff":returned,"fork":fork["state"],"operation":fork["operation"],"revision":context["revision"],
            "applied":context["applied_revision"],"delivery":context["delivery"]["state"],
            "delivery_operation":context["delivery"]["operation"],"rollover":context["rollover"]["before"]})
    }

    fn loses(joined: &Stored, sides: &[&Stored]) -> Value {
        let active = value(joined.context.as_deref()).unwrap_or_default();
        let mut lost = Vec::new();
        for (index, side) in sides.iter().enumerate() {
            let facts = Self::facts(side);
            if side.fork.is_some() && side.fork != joined.fork {
                lost.push(
                    json!({"side":index,"row":"session_fork","operation":facts["operation"]}),
                );
            }
            if side.context.is_some() && side.context != joined.context {
                let mut entry = json!({"side":index,"row":"session_context","revision":facts["revision"],"delivery":facts["delivery_operation"]});
                if !facts["returned_handoff"].is_null()
                    && returned_handoff(&value(side.context.as_deref()).unwrap_or_default())
                        != returned_handoff(&active)
                {
                    entry["returned_handoff"] = facts["returned_handoff"].clone();
                    entry["preserved_as"] = json!("recovered_handoffs");
                }
                lost.push(entry);
            }
        }
        Value::Array(lost)
    }
}

/// Created only by asking the operation's single Stay guard for this part.
/// Keep the guard until the session turn finishes.
pub struct Here(super::Here<ContextTables>);

impl Stay<'_> {
    /// None means the main Store owns these two settings.
    pub async fn session_context(&self, session: &str) -> Result<Option<Here>> {
        Ok(self.side_of::<ContextTables>(session).await?.map(Here))
    }

    /// A restored destination may have different fork keys in Main and
    /// Home. Only a match on either side can put this lookup in doubt.
    ///
    /// A move leaves a copy of the fork receipt in Main. Do not write a
    /// fork receipt first in Home, including at session birth, until retries
    /// after a restore are safe. An older Home could lose the only receipt
    /// and a retry after `None` could fork a second time.
    pub async fn moved_fork(
        &self,
        source: &str,
        operation: &str,
    ) -> Result<Option<(String, Stored)>> {
        let (_, pool) = self.store.by_session::<ContextTables>()?;
        let main = "SELECT substr(key,14) FROM settings WHERE key GLOB 'session_fork:*'
            AND CASE WHEN json_valid(value) THEN
                json_extract(value,'$.source_session_id')=$1 AND json_extract(value,'$.operation')=$2
            END";
        let candidates: Vec<String> = sql::query_scalar(main)
            .bind(source)
            .bind(operation)
            .fetch_all(pool)
            .await?;
        let query = "SELECT session FROM core_session_context_rows
            INDEXED BY core_session_context_operations WHERE fork IS NOT NULL
            AND json_extract(fork,'$.source_session_id')=?
            AND json_extract(fork,'$.operation')=?";
        let home = self
            .indexed_session::<ContextTables>(
                "core_session_context_rows",
                query,
                [source.to_owned(), operation.to_owned()],
            )
            .await?;

        // Resolve all matching Main copies before returning a Home hit.
        // Main-owned receipts are read by the Main caller.
        for id in candidates {
            if home.as_ref() != Some(&id) {
                ensure!(
                    self.session_context(&id).await?.is_none() && home.is_none(),
                    "fork destinations disagree"
                );
            }
        }
        let Some(id) = home else { return Ok(None) };
        let here = self
            .session_context(&id)
            .await?
            .context("fork destination is not here")?;
        let rows = here.rows().await?;
        let receipt = value(rows.fork.as_deref())?;
        ensure!(
            receipt["source_session_id"] == source && receipt["operation"] == operation,
            "fork changed"
        );
        Ok(Some((id, rows)))
    }
}

impl Here {
    pub fn session(&self) -> &str {
        &self.0.at.session
    }

    pub async fn rows(&self) -> Result<Stored> {
        self.0.rows(ContextTables::read).await
    }

    /// Read or replace context only in the binding's own transaction.
    pub fn within(&self, tx: &crate::session_rows::Tx<'_>) -> Result<Stored> {
        let own = self.0.within(tx)?;
        ContextTables::read(&own, self.session())
    }

    pub fn replace_context(
        &self,
        tx: &crate::session_rows::Tx<'_>,
        before: &Stored,
        context: &str,
    ) -> Result<()> {
        let own = self.0.within(tx)?;
        let changed=own.execute(
            "UPDATE core_session_context_rows SET context=? WHERE session=? AND fork IS ? AND context IS ?",
            params![context, self.session(), before.fork, before.context],
        )?;
        ensure!(changed == 1, "the context changed");
        Ok(())
    }
}

#[cfg(feature = "test-support")]
pub mod test_support;

/// The state mover calls this under its transfer guard. No standalone
/// context generation or format use is created by a joined transfer.
#[allow(dead_code)]
pub(in crate::store) mod transfer {
    use super::{ContextTables, Result, SessionDomain, Stored, ensure, with_state};
    use crate::session_rows::Tx;

    #[derive(Debug, PartialEq, Eq)]
    pub(in crate::store) struct Settled {
        session: String,
        owner: u64,
        rows: Stored,
    }

    /// Only the exact pair verified on Main may leave in the return commit.
    pub(in crate::store) struct CopiedBack(Settled);

    impl Settled {
        pub(in crate::store) async fn capture(
            db: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
            session: &str,
            owner: u64,
        ) -> Result<Self> {
            for key in [
                super::name::<ContextTables>(session),
                super::choice::<ContextTables>(session),
            ] {
                ensure!(
                    super::read_mark(db, &key).await?.is_none(),
                    "independent context mark"
                );
            }
            let rows = ContextTables::read_main(db, session).await?;
            ContextTables::is_over(&rows)?;
            Ok(Self {
                session: session.to_owned(),
                owner,
                rows,
            })
        }

        pub(in crate::store) fn take(&self, tx: &Tx<'_>) -> Result<()> {
            let own = with_state::<ContextTables>(tx, &self.session, self.owner)?;
            ContextTables::write(&own, &self.session, &self.rows)?;
            ensure!(
                ContextTables::read(&own, &self.session)? == self.rows,
                "receipt copy differs"
            );
            Ok(())
        }

        pub(in crate::store) fn export(tx: &Tx<'_>, session: &str, owner: u64) -> Result<Self> {
            let own = with_state::<ContextTables>(tx, session, owner)?;
            let rows = ContextTables::read(&own, session)?;
            ContextTables::is_over(&rows)?;
            Ok(Self {
                session: session.to_owned(),
                owner,
                rows,
            })
        }

        /// Stage in the Main transaction that also returns the binding and mark.
        pub(in crate::store) async fn stage(
            &self,
            db: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        ) -> Result<()> {
            self.rows.to_main(db, &self.session).await
        }

        /// Re-read after the Main commit, while the return fence still holds.
        pub(in crate::store) async fn confirm(
            self,
            db: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        ) -> Result<CopiedBack> {
            ensure!(
                Self::capture(db, &self.session, self.owner).await? == self,
                "returned receipts differ"
            );
            Ok(CopiedBack(self))
        }
    }
    impl CopiedBack {
        pub(in crate::store) fn leave(self, tx: &Tx<'_>) -> Result<()> {
            let saved = self.0;
            let own = with_state::<ContextTables>(tx, &saved.session, saved.owner)?;
            ensure!(
                ContextTables::read(&own, &saved.session)? == saved.rows,
                "receipts changed during return"
            );
            ContextTables::clear(&own, &saved.session)
        }
    }
}
