//! Open notices and watches in the ledger, for a test. No move takes one, so a test
//! takes them out of the main Store before it, and gives them to the ledger as if their
//! actors had begun them there.
use anyhow::{Context as _, Result};
use rusqlite::params;

use super::{
    ledger::{MOVES, NoticeTables},
    start::NoticeHold,
    watches::{self, Reminders, Watch, WatchTables, work_id},
};
use crate::{
    actor_ledger::{Ledger, WriteClass},
    store::{
        StorageBackend, Store, agent_api_operations::peer_watches::PeerWatch,
        managed_calls::kind_table, observed_sql as sql,
    },
};

/// Its result waits since the watch began.
fn begun(old: PeerWatch) -> Result<(String, Watch)> {
    let given: Vec<serde_json::Value> = serde_json::from_str(&old.reminders)?;
    let ended = old.terminal.as_deref().map(serde_json::from_str);
    let ended: Option<serde_json::Value> = ended.transpose()?;
    let text = ended.map(|ended| Some(ended["text"].as_str()?.to_owned()));
    let watch = Watch {
        work: work_id(&old.sender, &old.target, &old.prompt),
        target: old.target,
        prompt: old.prompt,
        owner: old.owner,
        kind: old.kind,
        started_at_ms: old.started_at_ms,
        sender_born_ms: old.sender_created_at_ms,
        target_born_ms: old.target_created_at_ms,
        offered: false,
        result: match text {
            Some(text) => Some((text.context("it has no text")?, old.started_at_ms)),
            None => None,
        },
        reminders: Reminders {
            sent: given.len(),
            idle: !given.is_empty(),
            standing: Vec::new(),
        },
    };
    Ok((old.sender, watch))
}

impl Store {
    /// Like `move_notices_for_test`, and open notices and watches go on in the ledger.
    ///
    /// # Errors
    /// Like `move_notices_for_test`. Those that were open are gone then.
    pub async fn move_with_open_for_test(
        &self,
        hold: &NoticeHold,
        home: &std::path::Path,
        ledger: &Ledger,
        floor: &std::path::Path,
    ) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            anyhow::bail!("only a SQLite Store has a ledger")
        };
        let watches = self.peer_watches().await?.into_iter().map(begun);
        let watches: Vec<_> = watches.collect::<Result<_>>()?;
        self.execute_for_test("DELETE FROM peer_watches").await?;
        let mut notices: Vec<(String, String, String)> = Vec::new();
        for (kind, _) in MOVES {
            let table = kind_table(kind);
            let open = "state IN ('enqueued','accepted')";
            let all =
                format!("SELECT parent_session_id,completion_id,state FROM {table} WHERE {open}");
            notices.extend(sql::query_as(&all).fetch_all(&db.pool).await?);
            let over = format!("UPDATE {table} SET state='consumed' WHERE {open}");
            self.execute_for_test(&over).await?;
        }
        self.move_notices_for_test(hold, home, ledger, floor)
            .await?;
        ledger
            .core::<NoticeTables, _>(WriteClass::Control, move |tx| {
                for (session, notice, state) in notices {
                    tx.execute(
                        "UPDATE core_notices_rows SET state=? WHERE session=? AND notice=?",
                        params![state, session, notice],
                    )?;
                }
                Ok(())
            })
            .await?;
        ledger
            .core::<WatchTables, _>(WriteClass::Control, move |tx| {
                watches
                    .iter()
                    .try_for_each(|(sender, watch)| watches::put(tx, sender, watch))
            })
            .await
    }
}
