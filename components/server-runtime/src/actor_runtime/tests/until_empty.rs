//! Deliver until nothing is left, but not for ever. A test that needs more turns has
//! found a circle of messages, and hears who runs in it.
use std::collections::BTreeSet;

use super::*;

/// More than any test needs.
const MOST_TURNS: usize = 2_000;

/// The entries that a helper has brought forward. Each comes early once only, as an
/// actor may ask for the next one again and again.
#[derive(Default)]
pub(crate) struct Forward(BTreeSet<i64>);

impl Forward {
    /// Make what waits and fits `which` due, except what was made due before.
    pub(crate) fn bring<B, E>(&mut self, host: &ActorRuntimeHost<B, E>, which: &str) -> Result<()> {
        let sql = format!("SELECT id FROM deliveries WHERE parked=0 AND due_at_ms>0 AND ({which})");
        let waits = host.ledger.read(|db| {
            let mut query = db.prepare(&sql)?;
            let all = query.query_map([], |row| row.get(0))?;
            Ok(all.collect::<Result<Vec<i64>, _>>()?)
        })?;
        let new: Vec<_> = waits.into_iter().filter(|id| self.0.insert(*id)).collect();
        if new.is_empty() {
            return Ok(());
        }
        host.ledger.write(WriteClass::Control, move |home| {
            for id in new {
                let due = "UPDATE deliveries SET due_at_ms=0 WHERE id=?";
                home.db().execute(due, [id])?;
            }
            Ok(())
        })
    }
}

/// Who was heard most since the receipt `from`: recipient, sender and how often.
fn busiest<B, E>(host: &ActorRuntimeHost<B, E>, from: i64) -> Result<Vec<String>> {
    host.ledger.read(|db| {
        let mut query = db.prepare(
            "SELECT recipient,sender,count(*) FROM (
                SELECT m.recipient,l.actor AS sender FROM messages m JOIN log l USING(receipt)
                    WHERE receipt>?1
                UNION ALL
                SELECT l.actor,l.actor||' (wake)' FROM wakes JOIN log l USING(receipt)
                    WHERE receipt>?1
                UNION ALL
                SELECT d.recipient,l.actor||' (waits)' FROM deliveries d JOIN log l USING(receipt)
             ) GROUP BY 1,2 ORDER BY 3 DESC,1,2 LIMIT 5",
        )?;
        let rows = query.query_map([from], |row| {
            let (to, by, times): (String, String, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
            Ok(format!("{to} <- {by}: {times}"))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
}

impl<B: PoolBackend, E: ActorPackExecutor + 'static> ActorRuntimeHost<B, E> {
    /// Deliver until nothing is due. `before` runs ahead of each pass.
    ///
    /// # Errors
    /// After [`MOST_TURNS`], with the busiest pairs of actors.
    pub(crate) async fn until_empty(&self, mut before: impl FnMut() -> Result<()>) -> Result<()> {
        let from = self.ledger.read(|db| {
            let last = "SELECT coalesce(max(receipt),0) FROM log";
            Ok(db.query_row(last, [], |row| row.get(0))?)
        })?;
        let mut turns = 0;
        loop {
            before()?;
            match self.deliver_due().await? {
                0 => return Ok(()),
                more => turns += more,
            }
            anyhow::ensure!(
                turns <= MOST_TURNS,
                "no end after {turns} turns: {}",
                busiest(self, from)?.join("; ")
            );
        }
    }

    pub(crate) async fn deliver_all(&self) -> Result<()> {
        self.until_empty(|| Ok(())).await
    }
}

/// Two actors that answer each other for ever stop the test, and are named.
#[tokio::test]
async fn a_circle_of_messages_ends_the_test_and_names_itself() -> Result<()> {
    let dir = tempdir()?;
    let host = super::rust_actor::tally(dir.path()).await?;
    super::rust_actor::echoes(&host, "tally:a", "tally:b").await?;
    let error = host.deliver_all().await.unwrap_err().to_string();
    assert!(error.starts_with("no end after 2001 turns"), "{error}");
    for pair in ["tally:a <- tally:b: ", "tally:b <- tally:a: "] {
        assert!(error.contains(pair), "{error}");
    }
    host.shutdown().await?;
    Ok(())
}
