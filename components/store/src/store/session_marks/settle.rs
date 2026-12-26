//! A person settles a session that neither side may have, because the main Store
//! and the ledger contradict each other. Nothing is deleted on either side, unless
//! the ledger has already deleted the session for good, and nothing is sent: the queue that stays waits until a person resumes it, and
//! what may have been sent is left as unknown. The session comes back at the
//! next start.
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{
    LeftOut, MARK, Mark, Owner, Store, ask, begin, compare, has_owners, hold::now_ms, sql,
    write_mark,
};
use crate::{
    actor_ledger::{Ledger, WriteClass},
    model::settings_keys::{
        SESSION_HELD_SENDS_PREFIX, SESSION_PAUSE_REASON_PREFIX, SESSION_QUEUE_PAUSED_PREFIX,
        SESSION_RESOURCE_WAIT_PREFIX,
    },
    session_rows::{self, SessionTables},
    store::{
        session_lineage::moved_purge::purged,
        transcripts::{Find, Order},
    },
};

/// The key in `settings` of what a person decided; the session ID and the time
/// follow.
pub(in crate::store) const DECISION: &str = "session_ledger:decision:";

/// The key in `settings` of a session that a person left to its actor. The
/// session ID follows, and the value is the time of the decision. The actor
/// pauses before it does anything else.
const PAUSE: &str = "session_ledger:pause_actor:";

/// Whose rows are the right ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// The main Store.
    Hub,
    /// The ledger.
    Actor,
    /// Neither: one of them has deleted the session for good, and it stays deleted.
    Deleted,
}

/// The IDs of prompts that may have been sent, and nobody knows.
type Uncertain = Vec<String>;

/// What the ledger has of the session. Counts, times and IDs, and no text.
fn in_ledger(db: &Connection, session: &str) -> Result<(Value, Uncertain)> {
    if !has_owners(db)? {
        return Ok((Value::Null, Vec::new()));
    }
    let query = "SELECT owner, generation FROM core_session_owners WHERE session_id=?";
    let owner: Option<(String, u64)> = db
        .query_row(query, [session], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((owner, generation)) = owner else {
        return Ok((Value::Null, Vec::new()));
    };
    let count = |table: &str| {
        let query = format!("SELECT count(*) FROM {table} WHERE session_id=?");
        db.query_row(&query, [session], |row| row.get::<_, i64>(0))
    };
    let last: Option<(String, i64)> = db
        .query_row(
            "SELECT coalesce(cmid, item_id), left_at_ms FROM core_session_prompts \
             WHERE session_id=? ORDER BY generation DESC, epoch DESC LIMIT 1",
            [session],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let mut uncertain = db.prepare(
        "SELECT coalesce(cmid, item_id) FROM core_session_prompts WHERE session_id=? \
         AND stage IN ('leaving','unconfirmed','parked') ORDER BY generation, epoch",
    )?;
    let uncertain: Uncertain = uncertain
        .query_map([session], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let shown = json!({
        "owner": owner,
        "move": generation,
        "queued_and_drafts": count("core_session_items")?,
        "sent": count("core_session_prompts")?,
        "last_sent": last.map(|(id, at_ms)| json!({"id": id, "at_ms": at_ms})),
        "unknown_whether_sent": uncertain,
    });
    Ok((shown, uncertain))
}

/// The Hub has the session again, and nothing that its actor sent is open.
async fn give_to_hub(ledger: &Ledger, session: &str) -> Result<()> {
    let id = session.to_owned();
    ledger
        .core::<SessionTables, _>(WriteClass::Control, move |tx| {
            tx.execute(
                "UPDATE core_session_prompts SET stage='parked', changed_at_ms=?2 \
                 WHERE session_id=?1 AND stage IN ('leaving','unconfirmed')",
                params![id, now_ms()],
            )?;
            session_rows::give_back(tx, &id)
        })
        .await
        .context("make the Hub the owner of the session")
}

/// The Hub has the session again, or it is purged, so a later move does not start
/// paused. A return that fails keeps the request: the actor may have the session
/// after all.
pub(super) async fn forget_pause(db: &mut sqlx::SqliteConnection, session: &str) -> Result<()> {
    sql::query("DELETE FROM settings WHERE key = $1")
        .bind(format!("{PAUSE}{session}"))
        .execute(db)
        .await?;
    Ok(())
}

/// A prompt that a person asked to send and that had to wait passes a pause. The
/// person asked before anybody knew what the actor has sent, so it only waits in
/// the queue now, like the others. A client that repeats its command hears that
/// it has ended, and sends nothing.
async fn end_requests(db: &mut sqlx::SqliteConnection, session: &str, at_ms: i64) -> Result<()> {
    let read = |key: String| sql::query_scalar("SELECT value FROM settings WHERE key=$1").bind(key);
    let wait_key = format!("{SESSION_RESOURCE_WAIT_PREFIX}{session}");
    let ended_key = format!("{SESSION_HELD_SENDS_PREFIX}{session}");
    let queue: String = sql::query_scalar("SELECT queue FROM sessions WHERE id=$1")
        .bind(session)
        .fetch_one(&mut *db)
        .await?;
    let mut queue: Vec<Value> = serde_json::from_str(&queue).context("read the queue")?;
    let held: Vec<Value> = queue
        .iter_mut()
        .filter_map(|row| row.as_object_mut()?.remove("explicit"))
        .collect();
    if !held.is_empty() {
        sql::query("UPDATE sessions SET queue=$2 WHERE id=$1")
            .bind(session)
            .bind(serde_json::to_string(&queue)?)
            .execute(&mut *db)
            .await?;
    }
    let command = |mut request: Value| Some(request.get_mut("command")?.take());
    let mut requests: Vec<Value> = held.into_iter().filter_map(command).collect();
    // Before a row had its request, the wait of the session named it.
    let wait: Option<String> = read(wait_key.clone()).fetch_optional(&mut *db).await?;
    let mut wait: Value = wait.map_or(Ok(Value::Null), |wait| serde_json::from_str(&wait))?;
    if let Some(wait) = wait.as_object_mut()
        && wait.remove("explicit").is_some()
    {
        wait.remove("row");
        requests.extend(wait.remove("cmid"));
        put(db, &wait_key, &json!(wait).to_string()).await?;
    }
    requests.retain(Value::is_string);
    if requests.is_empty() {
        return Ok(());
    }
    let ended: Option<String> = read(ended_key.clone()).fetch_optional(&mut *db).await?;
    let ended: Value = ended.map_or(Ok(Value::Null), |ended| serde_json::from_str(&ended))?;
    let mut ended = ended.as_array().cloned().unwrap_or_default();
    ended.extend((requests.iter()).map(|command| json!({"cmid": command, "at_ms": at_ms})));
    put(db, &ended_key, &json!(ended).to_string()).await
}

async fn put(db: &mut sqlx::SqliteConnection, key: &str, value: &str) -> Result<()> {
    let query = "INSERT INTO settings (key, value) VALUES ($1, $2) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value";
    sql::query(query).bind(key).bind(value).execute(db).await?;
    Ok(())
}

impl Store {
    async fn in_main_store(&self, session: &str) -> Result<Value> {
        let db = &self.marks_in()?.pool;
        let row: Option<(i64, i64, String)> = sql::query_as(
            "SELECT json_array_length(queue), json_array_length(drafts), status \
             FROM sessions WHERE id=$1 AND deleted_at_ms IS NULL",
        )
        .bind(session)
        .fetch_optional(db)
        .await?;
        let Some((queued, drafts, status)) = row else {
            return Ok(Value::Null);
        };
        let sent: i64 =
            sql::query_scalar("SELECT count(*) FROM prompt_dispatches WHERE session_id=$1")
                .bind(session)
                .fetch_one(db)
                .await?;
        let last: Option<(String, i64)> = sql::query_as(
            "SELECT cmid, dispatched_at_ms FROM prompt_dispatches WHERE session_id=$1 \
             ORDER BY dispatched_at_ms DESC LIMIT 1",
        )
        .bind(session)
        .fetch_optional(db)
        .await?;
        // The transcript may be in the ledger. What cannot be read there does not
        // stop the person.
        let (last_event, unreadable) = match self.last_event(session).await {
            Ok(at_ms) => (at_ms, None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        Ok(json!({
            "status": status,
            "queued": queued,
            "drafts": drafts,
            "sent": sent,
            "last_sent": last.map(|(id, at_ms)| json!({"id": id, "at_ms": at_ms})),
            "last_event_at_ms": last_event,
            "transcript_error": unreadable,
        }))
    }

    /// The sessions whose actors must pause before they do anything else, because
    /// a person has just left them to their actors. With each session comes its
    /// request, for [`Self::actor_has_paused`].
    ///
    /// # Errors
    /// When the main Store cannot be read. Then no actor may act.
    pub async fn actors_to_pause(&self) -> Result<Vec<(String, String)>> {
        let db = self.sqlite();
        let query = "SELECT substr(key, length($1) + 1), value FROM settings \
                     WHERE substr(key, 1, length($1)) = $1 ORDER BY key";
        let ids = sql::query_as(query).bind(PAUSE).fetch_all(&db.pool);
        Ok(ids.await?)
    }

    /// The ledger has the pause of this request now. From here on a person may
    /// resume. To say it again changes nothing, and a newer request stays.
    ///
    /// # Errors
    /// When the main Store cannot be written. The next start pauses it again.
    pub async fn actor_has_paused(&self, session: &str, request: &str) -> Result<()> {
        sql::query("DELETE FROM settings WHERE key = $1 AND value = $2")
            .bind(format!("{PAUSE}{session}"))
            .bind(request)
            .execute(&self.marks_in()?.pool)
            .await?;
        Ok(())
    }

    async fn last_event(&self, session: &str) -> Result<Option<i64>> {
        let newest = Find {
            order: Order::Newest,
            limit: 1,
            ..Find::default()
        };
        let mut transcript = self.transcript(session).await?;
        Ok(transcript
            .outline(&newest)
            .await?
            .pop()
            .map(|row| row.at_ms))
    }

    async fn is_purged_in(&self, ledger: &Ledger, session: &str) -> Result<bool> {
        let (ledger, id) = (ledger.clone(), session.to_owned());
        let purged = spawn_blocking(move || ledger.read(purged)).await??;
        Ok(purged.contains_key(&id))
    }

    /// What each side has of a session that was left out at the start.
    ///
    /// # Errors
    /// When one of them cannot be read.
    pub async fn show_held_session(&self, ledger: &Ledger, session: &str) -> Result<Value> {
        let deleted =
            self.is_purged_in(ledger, session).await? || self.purged_here(session).await?.is_some();
        let (reads, id) = (ledger.clone(), session.to_owned());
        let actor = spawn_blocking(move || reads.read(|db| in_ledger(db, &id)));
        let (actor, _) = actor.await?.context("read the session in the ledger")?;
        let left_out = self.left_out_sessions().await?.remove(session);
        // What the person who says "deleted" has to know of, and can copy.
        let unread = match deleted {
            true => self.unread_at_purge(ledger, session).await?,
            false => Value::Null,
        };
        Ok(json!({
            "session_id": session,
            "held": match left_out {
                Some(LeftOut::Unavailable(reason)) => Some(reason),
                _ => None,
            },
            "mark": self.session_marks().await?.get(session),
            "deleted_for_good": deleted,
            "hub": self.in_main_store(session).await?,
            "actor": actor,
            "unread": unread,
        }))
    }

    /// A person says which side is right. `by` is who said it.
    ///
    /// # Errors
    /// When nothing contradicts, or the side that is to stay does not have the
    /// session. After any other error the session is still held, and the same
    /// call may be repeated.
    pub async fn settle_held_session(
        &self,
        ledger: &Ledger,
        session: &str,
        keep: Side,
        by: &Value,
    ) -> Result<()> {
        let left_out = self.left_out_sessions().await?;
        ensure!(
            matches!(left_out.get(session), Some(LeftOut::Unavailable(_))),
            "this session is not held"
        );
        let noted = self.is_purged_in(ledger, session).await?;
        // This ledger can be older than the purge, and then it still has the actor.
        let receipt = self.purged_here(session).await?.filter(|_| !noted);
        let purged = noted || receipt.is_some();
        if purged != (keep == Side::Deleted) {
            bail!(if purged {
                "this session was deleted for good, so it can only stay deleted"
            } else {
                "this session was not deleted for good"
            });
        }
        if purged {
            let mut seen = self.show_held_session(ledger, session).await?;
            // They stand in the note once, so that they can go again.
            seen["unread"].take();
            if let Some(decision) = receipt {
                self.purge_again(ledger, session, decision).await?;
                #[cfg(any(test, feature = "test-support"))]
                faults::hit("after a purge was noted again")?;
            }
            let at_ms = now_ms();
            let unread = self.unread_at_purge(ledger, session).await?;
            let decision =
                json!({"at_ms": at_ms, "by": by, "kept": keep, "seen": seen, "unread": unread});
            let key = format!("{DECISION}{session}:{at_ms}");
            self.stay_deleted(ledger, session, (&key, &decision))
                .await?;
            tracing::warn!(session, %by, "a person says that a session stays deleted");
            return Ok(());
        }
        let mark = self.session_marks().await?.remove(session);
        let mark = mark.context("this session is settled, and comes back at the next start")?;
        let (owner, _) = ask(ledger, session).await?;
        ensure!(
            matches!(
                compare(Some(&mark), Some(owner)).left_out,
                Some(LeftOut::Unavailable(_))
            ),
            "the two databases agree about this session; the next start brings it back"
        );
        let seen = self.show_held_session(ledger, session).await?;
        let mark = match (keep, owner) {
            (Side::Deleted, _) => bail!("the ledger has not deleted this session for good"),
            (Side::Actor, Owner::Actor(generation)) => Some(Mark::Moved { generation }),
            (Side::Actor, Owner::Hub) => bail!("the ledger does not give this session to an actor"),
            (Side::Hub, owner) => {
                ensure!(
                    !seen["hub"].is_null(),
                    "the main Store does not have this session"
                );
                if owner != Owner::Hub {
                    give_to_hub(ledger, session).await?;
                }
                None
            }
        };
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the settled owner")?;
        let at_ms = now_ms();
        let decision = json!({"at_ms": at_ms, "by": by, "kept": keep, "seen": seen});
        let mut tx = begin(self.marks_in()?).await?;
        write_mark(&mut tx, session, mark.as_ref()).await?;
        let mut settings = vec![(format!("{DECISION}{session}:{at_ms}"), decision.to_string())];
        if keep == Side::Hub {
            // The actor may have sent what waits here, so a person looks first.
            let paused = format!("{SESSION_QUEUE_PAUSED_PREFIX}{session}");
            settings.push((paused, "true".to_owned()));
            let reason = format!("{SESSION_PAUSE_REASON_PREFIX}{session}");
            settings.push((
                reason,
                json!(crate::model::PAUSE_MAY_HAVE_BEEN_SENT).to_string(),
            ));
            end_requests(&mut tx, session, at_ms).await?;
        } else {
            settings.push((format!("{PAUSE}{session}"), at_ms.to_string()));
        }
        for (key, value) in settings {
            debug_assert!(!key.starts_with(MARK));
            put(&mut tx, &key, &value).await?;
        }
        sql::commit(tx).await?;
        tracing::warn!(session, ?keep, %by, "a person settled a held session");
        Ok(())
    }
}
