//! A main Store that was restored alone can lack marks of sessions that moved
//! since, all of them or the newest ones. The ledger shows it, see
//! [`super::compare`]. When the ledger is gone too, only the host still knows: its
//! reader floor says that a release ran that moves sessions. Any session here may
//! then have an actor somewhere, so none of them sends anything until a start finds
//! the ledger again, or a person says that the rows here are the right ones.
use std::path::Path;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Store, sql};
use crate::{ledger_format, store::StorageBackend};

/// The key in `settings`.
const HOLD: &str = "session_ledger:hold";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
enum Hold {
    Held {
        reason: String,
        since_ms: i64,
        /// There was no file. The Home can make an empty ledger then, and that
        /// one does not say who has the sessions.
        ledger_was_gone: bool,
    },
    /// By a person, until the next session moves or a start finds a ledger with
    /// sessions.
    Released {
        reason: String,
        since_ms: i64,
        at_ms: i64,
        by: Value,
    },
}

/// What this start sees of the ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Look {
    Readable {
        /// Sessions have moved to it.
        has_sessions: bool,
    },
    Unreadable {
        reason: String,
        gone: bool,
    },
}

/// The hold from now on. `suspected`: the host knows a release that moves
/// sessions. The marks that are here do not show whether others are missing.
fn decide(stored: Option<Hold>, ledger: &Look, suspected: bool, now_ms: i64) -> Option<Hold> {
    match (stored, ledger) {
        // The ledger tells everything again, so the next accident is a new one.
        (Some(Hold::Released { .. }), Look::Readable { has_sessions: true }) => None,
        (Some(released @ Hold::Released { .. }), _) => Some(released),
        (
            Some(Hold::Held {
                ledger_was_gone, ..
            }),
            Look::Readable { has_sessions },
        ) if !ledger_was_gone || *has_sessions => None,
        (held, Look::Readable { .. }) => held,
        (
            Some(Hold::Held {
                since_ms,
                ledger_was_gone,
                ..
            }),
            Look::Unreadable { reason, gone },
        ) => Some(Hold::Held {
            reason: reason.clone(),
            since_ms,
            ledger_was_gone: ledger_was_gone || *gone,
        }),
        (None, Look::Unreadable { reason, gone }) if suspected => Some(Hold::Held {
            reason: reason.clone(),
            since_ms: now_ms,
            ledger_was_gone: *gone,
        }),
        (None, Look::Unreadable { .. }) => None,
    }
}

/// For the log and for every session: what is held and why, what that means, and
/// what a person can do.
fn explain(reason: &str, floor: u32) -> String {
    let floor = match floor {
        0 => "the ledger floor of this host cannot be read".to_owned(),
        floor => format!("the ledger floor of this host is {floor}"),
    };
    format!(
        "all sessions are held, because {reason} ({floor}, so sessions may have moved there). \
         Nothing is sent, and nothing is lost by the hold: messages, queues, drafts and timers \
         stay as they are. Bring the ledger back, or look with `matrix operator session-hold` \
         and release the sessions there. Then restart the Controller"
    )
}

impl Store {
    async fn stored_hold(&self) -> Result<Option<Hold>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(None);
        };
        let value: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(HOLD)
            .fetch_optional(&db.pool)
            .await?;
        value
            .map(|value| Ok(serde_json::from_str(&value)?))
            .transpose()
    }

    async fn store_hold(&self, hold: Option<&Hold>) -> Result<()> {
        let db = self.marks_in()?;
        let query = match hold {
            Some(hold) => sql::query(
                "INSERT INTO settings (key, value) VALUES ($1, $2) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            )
            .bind(HOLD)
            .bind(serde_json::to_string(hold)?),
            None => sql::query("DELETE FROM settings WHERE key = $1").bind(HOLD),
        };
        query.execute(&db.pool).await?;
        Ok(())
    }

    /// At a start, see [`decide`].
    pub(super) async fn settle_hold(&self, ledger: &Look, host: Option<&Path>) -> Result<()> {
        let stored = self.stored_hold().await?;
        let suspected = host.is_some_and(ledger_format::moved_sessions);
        let hold = decide(stored.clone(), ledger, suspected, now_ms());
        if hold != stored {
            self.store_hold(hold.as_ref()).await?;
        }
        let reason = match hold {
            Some(Hold::Held { reason, .. }) => {
                let floor = host.map_or(0, ledger_format::reader_floor);
                Some(explain(&reason, floor))
            }
            _ => None,
        };
        if let Some(reason) = &reason {
            tracing::error!("{reason}");
        }
        *self.moved.sessions.hold.write() = reason;
        Ok(())
    }

    /// Why no session of this Store may send anything in this process.
    #[must_use]
    pub fn every_session_held(&self) -> Option<String> {
        self.moved.sessions.hold.read().clone()
    }

    /// Before a session moves. What a person said about the time before is over
    /// with its mark.
    pub(super) async fn end_release(&self) -> Result<()> {
        ensure!(
            self.every_session_held().is_none(),
            "every session is held since the start"
        );
        self.store_hold(None).await
    }

    /// What a person has to know before they release the sessions: counts, times
    /// and IDs, and no text.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn show_hold(&self) -> Result<Value> {
        let db = self.marks_in()?;
        let (sessions, queued): (i64, i64) = sql::query_as(
            "SELECT count(*), coalesce(sum(queue <> '[]'), 0) \
             FROM sessions WHERE deleted_at_ms IS NULL",
        )
        .fetch_one(&db.pool)
        .await?;
        let last: Option<(String, String, i64)> = sql::query_as(
            "SELECT session_id, cmid, dispatched_at_ms FROM prompt_dispatches \
             ORDER BY dispatched_at_ms DESC LIMIT 1",
        )
        .fetch_optional(&db.pool)
        .await?;
        let marked = self.session_marks().await?.len();
        Ok(json!({
            "held": self.every_session_held(),
            "stored": self.stored_hold().await?,
            "hub": {
                "sessions": sessions,
                "sessions_with_a_queue": queued,
                // They stay with their actors, also after a release.
                "marked_as_moved": marked,
                "last_sent": last.map(|(session, id, at_ms)| json!({
                    "session_id": session, "id": id, "at_ms": at_ms,
                })),
            },
        }))
    }

    /// A person says that the rows here are the right ones of every session. It
    /// counts from the next start on, and until the next session moves.
    ///
    /// # Errors
    /// When nothing is held.
    pub async fn release_every_session(&self, by: &Value) -> Result<()> {
        let Some(Hold::Held {
            reason, since_ms, ..
        }) = self.stored_hold().await?
        else {
            anyhow::bail!("the sessions are not held");
        };
        let released = Hold::Released {
            reason,
            since_ms,
            at_ms: now_ms(),
            by: by.clone(),
        };
        self.store_hold(Some(&released)).await
    }
}

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hold_ends_only_with_a_ledger_that_knows_or_by_a_person() {
        let gone = Look::Unreadable {
            reason: "gone".to_owned(),
            gone: true,
        };
        let damaged = Look::Unreadable {
            reason: "damaged".to_owned(),
            gone: false,
        };
        let readable = |has_sessions| Look::Readable { has_sessions };
        let held = |reason: &str, ledger_was_gone| {
            Some(Hold::Held {
                reason: reason.to_owned(),
                since_ms: 1,
                ledger_was_gone,
            })
        };
        // Without the floor nothing is held, and never with a ledger.
        assert_eq!(decide(None, &gone, false, 1), None);
        assert_eq!(decide(None, &readable(false), true, 1), None);
        assert_eq!(decide(None, &gone, true, 1), held("gone", true));
        assert_eq!(decide(None, &damaged, true, 1), held("damaged", false));
        // A start that knows less than the one before releases nothing.
        let again = decide(held("gone", true), &damaged, false, 9);
        assert_eq!(again, held("damaged", true));
        // The Home may have made this one.
        let made = readable(false);
        assert_eq!(
            decide(held("gone", true), &made, true, 9),
            held("gone", true)
        );
        assert_eq!(decide(held("gone", true), &readable(true), true, 9), None);
        assert_eq!(decide(held("damaged", false), &made, true, 9), None);
        let released = Some(Hold::Released {
            reason: "gone".to_owned(),
            since_ms: 1,
            at_ms: 2,
            by: json!("a person"),
        });
        assert_eq!(decide(released.clone(), &gone, true, 9), released);
        assert_eq!(decide(released.clone(), &made, true, 9), released);
        assert_eq!(decide(released, &readable(true), true, 9), None);
    }
}
