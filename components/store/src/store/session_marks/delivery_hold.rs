//! Whether the waiting work of this start may come from a restored copy.
//!
//! A copy does not know what was sent since, so its queues and its timers can hold a
//! prompt that the agent already has. The owner of a session does not show it: the same
//! move can be in both. Only the restore epochs of the two files do, so every start
//! compares them with the pair that it has dealt with, see [`Work`].
//!
//! After a restore every session comes back with its queue, and holds it: with a
//! delivery hold that begins with [`PREFIX`], which nobody passes, and with the pause
//! that only a person ends. A person ends the hold, for one session or for all, after
//! looking. That sends nothing, because the pause is still there.
//!
//! When nobody can tell whether a file was restored, all sessions are held as in
//! [`super::hold`], in this process alone. The next start looks again.
//!
//! Not seen: a copy without a mark that is put back before the next start, see
//! [`crate::file_origin`].
use std::collections::BTreeMap;

use anyhow::{Context as _, Result, ensure};
use rusqlite::OpenFlags;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{
    Mark, StorageBackend, Store, begin,
    hold::now_ms,
    settle::{PAUSE, end_requests, forget_pause, put},
    sql,
};
use crate::{
    file_origin::{DataFile, had_ledger, ledger_restored_since, recorded_restore},
    managed_calls::lifecycle::Record,
    model::settings_keys::{
        SESSION_DELIVERY_HOLD_PREFIX, SESSION_PAUSE_REASON_PREFIX, SESSION_QUEUE_PAUSED_PREFIX,
    },
};

/// Whether a restore holds anything in this build. This one line switches all of it.
const HOLDS: bool = cfg!(any(test, feature = "test-support"));

/// Before the time of the hold, in the delivery hold of a session.
pub const PREFIX: &str = "restore:";

/// Whether this delivery hold is one of a restore. [`Store::release_restored`] alone ends
/// it.
#[must_use]
pub fn is_restore_hold(hold: &str) -> bool {
    hold.starts_with(PREFIX)
}

/// A setting is JSON, so the pause request of a held actor has its hold as a string. The
/// other requests are the times of decisions.
#[must_use]
pub fn hold_of_request(request: &str) -> Option<String> {
    let hold = serde_json::from_str::<String>(request).ok()?;
    is_restore_hold(&hold).then_some(hold)
}

/// The key of [`Work`] in `settings`. `matrix operator` reads it from the file as well.
pub const WORK: &str = "session_ledger:restored_work";

const LEDGER_RESTORED: &str = "the ledger was put back from a copy";

/// The last restore, and which sessions still wait for a person because of it. This
/// says whether a session is released, also when an earlier release has changed its
/// delivery hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Work {
    /// The restore epochs. No epoch: the file knew of no restore.
    main: Option<i64>,
    ledger: Option<i64>,
    /// The Home gives a restored ledger its epoch when it opens, after this was written.
    /// The first release adds it. Until then no session is released, and the next start
    /// may hold all of them again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    ledger_unknown: bool,
    /// Also the name of the hold. Work that was accepted before never starts by itself.
    at_ms: i64,
    held: BTreeMap<String, Held>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Held {
    /// The delivery hold that the session had before, of a message that ended a turn. It
    /// comes back with the release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<String>,
    /// Its actor has the hold, and nothing else in the main Store says so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    actor: bool,
}

impl Work {
    fn name(&self) -> String {
        format!("{PREFIX}{}", self.at_ms)
    }
}

/// What this process knows since its start.
#[derive(Clone, Debug, Default)]
pub(super) struct Known {
    /// Nobody can tell what was restored, for this reason.
    unclear: Option<String>,
    work: Option<Work>,
}

/// Why nothing that was restored may leave by itself, and which copies that is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeliveryHold {
    pub reason: String,
    /// What a release has to name. None: nobody can tell what was restored, and no
    /// person can release that. The next start looks again.
    pub hold: Option<String>,
    /// The restore epochs of the two files.
    pub main: Option<i64>,
    pub ledger: Option<i64>,
    /// The sessions that are still held.
    pub sessions: Vec<String>,
}

enum Found {
    Nothing,
    Unclear(String),
    Restored(Work),
}

fn unclear(why: &[String]) -> String {
    format!(
        "all sessions are held, because {}. What waits there may have been sent already. \
         Nothing is sent: queues, drafts and timers stay as they are, and new messages are \
         refused. `matrix operator session-hold` shows the state. Bring the file back in \
         order, then restart the Controller",
        why.join(", and ")
    )
}

const RESTORED: &str = "the data of this Controller was put back from a copy. What waits here may \
     have been sent already, so nothing is sent before a person has looked at it and released \
     it with `matrix operator session-hold`";

impl Store {
    async fn restored_work(&self) -> Result<Option<Work>> {
        let work: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(WORK)
            .fetch_optional(&self.marks_in()?.pool)
            .await
            .context("read which restore was dealt with")?;
        let work = work.map(|work| serde_json::from_str(&work));
        work.transpose()
            .context("read which restore was dealt with")
    }

    /// Without a Home nobody observes the files, and PostgreSQL has no such file.
    async fn find_restore(&self) -> Result<Found> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Found::Nothing);
        };
        if !HOLDS {
            return Ok(Found::Nothing);
        }
        let Some(home) = self.origins.directory().map(ToOwned::to_owned) else {
            return Ok(Found::Nothing);
        };
        let earlier = self.restored_work().await?;
        let dealt_with = earlier
            .as_ref()
            .map_or((None, None), |it| (it.main, it.ledger));
        let mut why = Vec::new();
        // One in memory has no copy.
        let main = if let Some(path) = db.durable_database_path() {
            let main = self.origins.last_restore(DataFile::Main);
            if main.is_none() {
                why.push(format!(
                    "nobody could tell whether the main Store {} was put back from a copy",
                    path.display()
                ));
            }
            main.flatten()
        } else {
            None
        };
        let known = self.origins.last_restore(DataFile::Ledger);
        let file = home.join("home.sqlite3");
        let named = file.display().to_string();
        let looked = spawn_blocking(move || -> Result<_> {
            if !file.try_exists()? {
                return Ok(if had_ledger(&home)? {
                    None
                } else {
                    Some((None, false))
                });
            }
            // The Home may not have opened it yet.
            let db = rusqlite::Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            db.busy_timeout(std::time::Duration::from_secs(5))?;
            if let Some(epoch) = known {
                return Ok(Some((epoch, false)));
            }
            let epoch = recorded_restore(&db)?;
            Ok(Some((epoch, ledger_restored_since(&db, &home, epoch)?)))
        })
        .await?;
        let ledger = match looked {
            Ok(Some(found)) => found,
            Ok(None) => {
                why.push(format!("the ledger {named} is gone"));
                (None, false)
            }
            Err(error) => {
                tracing::error!(error = %format_args!("{error:#}"), "nobody could tell whether the ledger was restored");
                why.push(format!(
                    "nobody could tell whether the ledger {named} was put back from a copy"
                ));
                (None, false)
            }
        };
        if !why.is_empty() {
            return Ok(Found::Unclear(unclear(&why)));
        }
        let (ledger, ledger_unknown) = ledger;
        if !ledger_unknown && (main, ledger) == dealt_with {
            return Ok(earlier.map_or(Found::Nothing, Found::Restored));
        }
        tracing::error!(
            ?main,
            ?ledger,
            ledger_unknown,
            "{}",
            if ledger == dealt_with.1 && !ledger_unknown {
                "the main Store was put back from a copy"
            } else {
                LEDGER_RESTORED
            }
        );
        // No session of the last start was released: that adds the epoch. So this can be
        // the same restore, and what was accepted since is not older than it.
        let same = earlier
            .as_ref()
            .filter(|it| it.ledger_unknown && it.main == main);
        Ok(Found::Restored(Work {
            main,
            ledger,
            ledger_unknown,
            at_ms: same.map_or_else(now_ms, |it| it.at_ms),
            held: earlier.map_or_default(|it| it.held),
        }))
    }

    /// Hold every session because of `work`, or again those that it still names. In one
    /// commit, so a crash leaves all of it to the next start.
    async fn hold_restored(&self, mut work: Work) -> Result<Work> {
        let earlier = self.restored_work().await?;
        let again = earlier.is_some_and(|it| {
            (it.main, it.ledger, it.ledger_unknown, it.at_ms)
                == (work.main, work.ledger, work.ledger_unknown, work.at_ms)
        });
        if again && work.held.is_empty() {
            return Ok(work);
        }
        let marks = self.session_marks().await?;
        let name = work.name();
        let mut tx = begin(self.marks_in()?).await?;
        // Also those in the Trash: a restore from there can start a timer.
        let ids: Vec<String> =
            sql::query_scalar("SELECT id FROM sessions WHERE deleted_at_ms IS NULL ORDER BY id")
                .fetch_all(&mut *tx)
                .await?;
        let holds: Vec<(String, String)> = sql::query_as(
            "SELECT substr(key, length($1) + 1), value FROM settings \
             WHERE substr(key, 1, length($1)) = $1",
        )
        .bind(SESSION_DELIVERY_HOLD_PREFIX)
        .fetch_all(&mut *tx)
        .await?;
        let mut holds: BTreeMap<_, _> = holds.into_iter().collect();
        let mut held = BTreeMap::new();
        for id in ids {
            let earlier = work.held.remove(&id);
            if again && earlier.is_none() {
                continue;
            }
            let now = holds
                .remove(&id)
                .map(|now| serde_json::from_str::<Value>(&now));
            let now = now.transpose().context("read a delivery hold")?;
            let now = now.as_ref().and_then(Value::as_str);
            let before = match now {
                Some(other) if !is_restore_hold(other) => Some(other.to_owned()),
                _ => earlier.and_then(|it| it.before),
            };
            let mark = marks.get(&id);
            let actor = matches!(mark, Some(Mark::Moved { .. }));
            // Either side can turn out to have one that is on its way or held.
            if mark.is_some() {
                put(&mut tx, &format!("{PAUSE}{id}"), &json!(name).to_string()).await?;
            }
            if !actor && now != Some(name.as_str()) {
                put(
                    &mut tx,
                    &format!("{SESSION_DELIVERY_HOLD_PREFIX}{id}"),
                    &json!(name).to_string(),
                )
                .await?;
                pause(&mut tx, &id, now_ms()).await?;
            }
            held.insert(id, Held { before, actor });
        }
        work.held = held;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("inside the hold of a restore")?;
        put(&mut tx, WORK, &serde_json::to_string(&work)?).await?;
        sql::commit(tx).await?;
        tracing::error!(hold = name, sessions = work.held.len(), "{RESTORED}");
        Ok(work)
    }

    /// At a start, after the files were observed and before anything reads a queue.
    pub(super) async fn settle_delivery_hold(&self) {
        let found = match self.find_restore().await {
            Ok(Found::Restored(work)) => self.hold_restored(work).await.map(|work| Known {
                unclear: None,
                work: Some(work),
            }),
            Ok(Found::Nothing) => Ok(Known::default()),
            Ok(Found::Unclear(reason)) => Ok(Known {
                unclear: Some(reason),
                work: None,
            }),
            Err(error) => Err(error),
        };
        let known = found.unwrap_or_else(|error| {
            tracing::error!(error = %format_args!("{error:#}"), "restored work could not be held one by one");
            let why = format!("nobody can read or note which restore was dealt with ({error:#})");
            Known {
                unclear: Some(unclear(&[why])),
                work: None,
            }
        });
        if let Some(reason) = &known.unclear {
            tracing::error!("{reason}");
            // The other hold ends on its own terms. Neither ends the other, so both say
            // what a person can do.
            let mut every = self.moved.sessions.hold.write();
            *every = Some(match every.take() {
                Some(other) => format!("{other}. And {reason}"),
                None => reason.clone(),
            });
        }
        *self.moved.sessions.delivery.write() = Some(known);
    }

    fn known_restore(&self) -> Known {
        self.moved
            .sessions
            .delivery
            .read()
            .clone()
            .unwrap_or_default()
    }

    /// None: nothing is held any more. What this start found counts for its process, and
    /// a release for that session at once.
    ///
    /// # Errors
    /// When it cannot be told. The caller then lets nothing leave.
    #[allow(clippy::unused_async)]
    pub async fn delivery_hold(&self) -> Result<Option<DeliveryHold>> {
        let known = self.known_restore();
        if let Some(reason) = known.unclear {
            return Ok(Some(DeliveryHold {
                reason,
                hold: None,
                main: None,
                ledger: None,
                sessions: Vec::new(),
            }));
        }
        let work = known.work.filter(|work| !work.held.is_empty());
        Ok(work.map(|work| DeliveryHold {
            reason: RESTORED.to_owned(),
            hold: Some(work.name()),
            main: work.main,
            ledger: match self.origins.last_restore(DataFile::Ledger) {
                Some(ledger) if work.ledger_unknown => ledger,
                _ => work.ledger,
            },
            sessions: work.held.into_keys().collect(),
        }))
    }

    /// As if this start had found a restore and held these sessions.
    #[cfg(any(test, feature = "test-support"))]
    pub fn suppose_restored(&self, sessions: &[&str]) {
        let held = (sessions.iter()).map(|id| ((*id).to_owned(), Held::default()));
        *self.moved.sessions.delivery.write() = Some(Known {
            unclear: None,
            work: Some(Work {
                main: Some(1),
                ledger: None,
                ledger_unknown: false,
                at_ms: now_ms(),
                held: held.collect(),
            }),
        });
    }

    /// Whether something of a restored copy still waits for a person. While it does,
    /// nothing starts, ends or removes work by itself.
    #[must_use]
    pub fn restored_work_waits(&self) -> bool {
        let known = self.moved.sessions.delivery.read();
        known.as_ref().is_some_and(|known| {
            known.unclear.is_some() || known.work.as_ref().is_some_and(|it| !it.held.is_empty())
        })
    }

    /// Whether work that was accepted at this time may have run before a restore. It
    /// never starts by itself again, also when every session is released.
    #[must_use]
    pub fn accepted_before_a_restore(&self, accepted_ms: i64) -> bool {
        // Without a real time nobody knows, so it was before.
        let known = self.moved.sessions.delivery.read();
        known.as_ref().is_some_and(|known| {
            known.unclear.is_some()
                || known
                    .work
                    .as_ref()
                    .is_some_and(|it| accepted_ms <= it.at_ms)
        })
    }

    /// Whether both files were observed and no restore of either was ever recorded. A
    /// trial that ended because of one stays ended, whatever a person has released.
    #[must_use]
    pub fn was_never_restored(&self) -> bool {
        [DataFile::Main, DataFile::Ledger]
            .into_iter()
            .all(|file| self.origins.last_restore(file) == Some(None))
    }

    /// The calls that no runner takes because of a restore, until a person cancels them.
    ///
    /// # Errors
    /// When the calls cannot be read.
    pub async fn calls_before_a_restore(&self) -> Result<Vec<Record>> {
        let mut calls = self.active_managed_calls().await?;
        calls.retain(|call| self.accepted_before_a_restore(call.created_at_ms));
        Ok(calls)
    }

    /// A person, `by`, has looked at this session and ends the `hold` that they saw. The
    /// session stays paused, and a request to send at once that had to wait is over.
    /// Returns the delivery hold that it has now. Whoever has the session in memory must
    /// have paused it before, and learns the result afterwards.
    ///
    /// # Errors
    /// Nothing has changed then. When it is not held, or by another restore.
    pub async fn release_restored(
        &self,
        session: &str,
        hold: &str,
        by: &Value,
    ) -> Result<Option<String>> {
        // One after the other: each writes all that is left.
        let _one = self.moved.sessions.releasing.lock().await;
        let mut work = self
            .restored_work()
            .await?
            .context("nothing was restored")?;
        ensure!(
            work.name() == hold,
            "another restore than the one that was looked at"
        );
        ensure!(
            self.known_restore().unclear.is_none(),
            "nobody can tell what was restored"
        );
        if work.ledger_unknown {
            let ledger = self.origins.last_restore(DataFile::Ledger);
            work.ledger = ledger.context("this start could not observe the ledger")?;
            work.ledger_unknown = false;
        }
        let one = work
            .held
            .remove(session)
            .context("this session is not held")?;
        let mut tx = begin(self.marks_in()?).await?;
        let there: Option<i64> =
            sql::query_scalar("SELECT 1 FROM sessions WHERE id = $1 AND deleted_at_ms IS NULL")
                .bind(session)
                .fetch_optional(&mut *tx)
                .await?;
        // One that was deleted meanwhile only leaves the list.
        if there.is_some() && !one.actor {
            let key = format!("{SESSION_DELIVERY_HOLD_PREFIX}{session}");
            put(&mut tx, &key, &json!(one.before).to_string()).await?;
            pause(&mut tx, session, now_ms()).await?;
        }
        let asked: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(format!("{PAUSE}{session}"))
            .fetch_optional(&mut *tx)
            .await?;
        if asked.and_then(|it| hold_of_request(&it)).as_deref() == Some(hold) {
            forget_pause(&mut tx, session).await?;
        }
        put(&mut tx, WORK, &serde_json::to_string(&work)?).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("inside the release of a restored session")?;
        sql::commit(tx).await?;
        tracing::warn!(session, hold, %by, left = work.held.len(), "a person released a restored session");
        *self.moved.sessions.delivery.write() = Some(Known {
            unclear: None,
            work: Some(work),
        });
        Ok(one.before)
    }
}

/// Only a person ends it. A request that had to wait would pass it, so that is over.
async fn pause(db: &mut sqlx::SqliteConnection, session: &str, at_ms: i64) -> Result<()> {
    let paused = format!("{SESSION_QUEUE_PAUSED_PREFIX}{session}");
    put(db, &paused, "true").await?;
    let key = format!("{SESSION_PAUSE_REASON_PREFIX}{session}");
    let reason = json!(crate::model::PAUSE_MAY_HAVE_BEEN_SENT).to_string();
    put(db, &key, &reason).await?;
    end_requests(db, session, at_ms).await
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::{
        actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup, WriteClass},
        session_rows::{self, SessionTables},
    };

    const HUB: &str = "sess-hub";
    const ACTOR: &str = "sess-actor";
    const QUEUE: &str =
        r#"[{"id":"q1","text":"sent once","cmid":"c1","explicit":{"command":"now"}}]"#;

    fn main(dir: &Path) -> PathBuf {
        dir.join("main.sqlite")
    }

    fn home(dir: &Path) -> PathBuf {
        dir.join("home")
    }

    fn ledger(dir: &Path) -> PathBuf {
        home(dir).join("home.sqlite3")
    }

    /// The part of a start before any queue is read.
    async fn looks(dir: &Path) -> Store {
        looks_with(dir, None).await
    }

    async fn looks_with(dir: &Path, floor: Option<&Path>) -> Store {
        std::fs::create_dir_all(home(dir)).unwrap();
        let url = format!("sqlite://{}?mode=rwc", main(dir).display());
        let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
        store.observe_origin(home(dir)).await.unwrap();
        store.migrate().await.unwrap();
        store
            .settle_session_marks(Some(home(dir)), floor)
            .await
            .unwrap();
        store
    }

    /// The Home opens later, and records what it finds.
    async fn opens(store: &Store, dir: &Path) -> HomeWriter {
        let evidence = || RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let mut last = String::new();
        for _ in 0..200 {
            let (home, origins) = (home(dir), Some(&*store.origins));
            let opened =
                HomeWriter::open_observed(&home, 10, 1024, Startup::Live, evidence(), origins);
            match opened {
                Ok(writer) => return writer,
                Err(error) => last = format!("{error:#}"),
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the ledger does not open: {last}");
    }

    async fn ends(store: Store) {
        store.marks_in().unwrap().pool.close().await;
    }

    async fn start(dir: &Path) -> Store {
        let store = looks(dir).await;
        let early = store.delivery_hold().await.unwrap();
        drop(opens(&store, dir).await);
        let held = store.delivery_hold().await.unwrap();
        // Opening the Home adds an epoch, and decides nothing.
        assert_eq!(early.map(|it| it.hold), held.map(|it| it.hold));
        assert_eq!(
            store.every_session_held(),
            None,
            "each session is held for itself"
        );
        store
    }

    /// Two sessions with waiting work, one of them with an actor.
    async fn seed(dir: &Path) {
        let store = looks(dir).await;
        let writer = opens(&store, dir).await;
        let ledger = Ledger::start(writer);
        ledger.install_core::<SessionTables>().unwrap();
        for id in [HUB, ACTOR] {
            let session = crate::store::fixtures::session(id);
            store.insert_session(&session).await.unwrap();
        }
        store
            .execute_for_test(&format!(
                "UPDATE sessions SET queue='{QUEUE}' WHERE id='{HUB}'"
            ))
            .await
            .unwrap();
        let commit = |_| async {
            let take = |tx: &session_rows::Tx<'_>| session_rows::take(tx, ACTOR);
            ledger
                .core::<SessionTables, _>(WriteClass::Control, take)
                .await
        };
        store.move_session(&ledger, ACTOR, commit).await.unwrap();
        ends(store).await;
    }

    fn copy(from: &Path, to: &Path) {
        let _ = std::fs::remove_file(to);
        let db = rusqlite::Connection::open(from).unwrap();
        db.execute("VACUUM INTO ?", [to.to_str().unwrap()]).unwrap();
    }

    fn put_back(copy: &Path, file: &Path) {
        for end in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{end}", file.display()));
        }
        std::fs::copy(copy, file).unwrap();
    }

    async fn setting(store: &Store, key: &str) -> Option<String> {
        sql::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(key)
            .fetch_optional(&store.marks_in().unwrap().pool)
            .await
            .unwrap()
    }

    async fn queue(store: &Store) -> Value {
        let queue: String = sql::query_scalar("SELECT queue FROM sessions WHERE id = $1")
            .bind(HUB)
            .fetch_one(&store.marks_in().unwrap().pool)
            .await
            .unwrap();
        serde_json::from_str(&queue).unwrap()
    }

    async fn hub(store: &Store, prefix: &str) -> Option<Value> {
        let value = setting(store, &format!("{prefix}{HUB}")).await?;
        Some(serde_json::from_str(&value).unwrap())
    }

    /// The queue waits, whole and readable, and nobody passes.
    async fn is_held(store: &Store, hold: &str) {
        assert_eq!(
            hub(store, SESSION_DELIVERY_HOLD_PREFIX).await,
            Some(json!(hold))
        );
        assert_eq!(
            hub(store, SESSION_QUEUE_PAUSED_PREFIX).await,
            Some(json!(true))
        );
        let reason = hub(store, SESSION_PAUSE_REASON_PREFIX).await;
        assert_eq!(reason, Some(json!(crate::model::PAUSE_MAY_HAVE_BEEN_SENT)));
        let left = json!([{"id": "q1", "text": "sent once", "cmid": "c1"}]);
        assert_eq!(queue(store).await, left);
        let asked = store.actors_to_pause().await.unwrap();
        assert_eq!(asked, [(ACTOR.to_owned(), json!(hold).to_string())]);
        assert_eq!(hold_of_request(&asked[0].1).as_deref(), Some(hold));
    }

    /// Backups of both files, taken before the prompt left.
    async fn copies(dir: &Path) -> [PathBuf; 2] {
        ends(start(dir).await).await;
        let copies = [dir.join("main.copy"), dir.join("ledger.copy")];
        copy(&main(dir), &copies[0]);
        copy(&ledger(dir), &copies[1]);
        ends(start(dir).await).await;
        copies
    }

    async fn nothing_is_held(store: &Store) {
        assert_eq!(store.delivery_hold().await.unwrap(), None);
        assert!(!store.restored_work_waits());
        assert_eq!(store.every_session_held(), None);
        assert_eq!(setting(store, WORK).await, None);
        assert_eq!(hub(store, SESSION_DELIVERY_HOLD_PREFIX).await, None);
        assert_eq!(hub(store, SESSION_QUEUE_PAUSED_PREFIX).await, None);
        assert_eq!(
            queue(store).await,
            serde_json::from_str::<Value>(QUEUE).unwrap()
        );
        assert!(!store.accepted_before_a_restore(0));
        assert!(store.actors_to_pause().await.unwrap().is_empty());
    }

    /// Whichever file comes back, with the same move in both, each session is held until
    /// a person releases it, by the name of exactly this hold.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_a_restore_of_either_file_holds_each_session() {
        let by = json!("person");
        for (one, other) in [(true, false), (false, true), (true, true)] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            seed(dir).await;
            let copies = copies(dir).await;
            let restore = || {
                if one {
                    put_back(&copies[0], &main(dir));
                }
                if other {
                    put_back(&copies[1], &ledger(dir));
                }
            };
            restore();

            let mut names = Vec::new();
            for _ in 0..3 {
                let store = start(dir).await;
                let held = store.delivery_hold().await.unwrap();
                let held = held.expect("a restart is no release");
                assert_eq!((held.main.is_some(), held.ledger.is_some()), (one, other));
                assert_eq!(held.sessions, [ACTOR, HUB]);
                let name = held.hold.unwrap();
                is_held(&store, &name).await;
                assert!(store.restored_work_waits() && !store.was_never_restored());
                assert!(store.accepted_before_a_restore(1));
                assert!(!store.accepted_before_a_restore(i64::MAX));
                names.push(name);
                ends(store).await;
            }
            names.dedup();
            let [name] = &names[..] else {
                panic!("the same restore: {names:?}")
            };

            let store = start(dir).await;
            for (id, name) in [(HUB, "restore:1"), ("sess-other", name)] {
                assert!(store.release_restored(id, name, &by).await.is_err());
            }
            let release = store.release_restored(HUB, name, &by);
            let failing = faults::failing_at("inside the release of a restored session", release);
            assert!(failing.await.is_err());
            is_held(&store, name).await;
            assert_eq!(store.release_restored(HUB, name, &by).await.unwrap(), None);
            assert!(
                store.release_restored(HUB, name, &by).await.is_err(),
                "once"
            );
            ends(store).await;

            // Only the other one is held now, also after a restart.
            let store = start(dir).await;
            let held = store.delivery_hold().await.unwrap().unwrap();
            assert_eq!(held.hold.as_ref(), Some(name));
            assert_eq!(held.sessions, [ACTOR]);
            assert_eq!(
                hub(&store, SESSION_DELIVERY_HOLD_PREFIX).await,
                Some(Value::Null)
            );
            assert_eq!(
                hub(&store, SESSION_QUEUE_PAUSED_PREFIX).await,
                Some(json!(true))
            );
            assert_eq!(
                store.release_restored(ACTOR, name, &by).await.unwrap(),
                None
            );
            assert!(store.actors_to_pause().await.unwrap().is_empty());
            assert_eq!(store.delivery_hold().await.unwrap(), None);
            ends(store).await;

            let store = start(dir).await;
            assert_eq!(store.delivery_hold().await.unwrap(), None);
            assert!(!store.restored_work_waits());
            assert!(
                store.accepted_before_a_restore(1),
                "old calls stay where they are"
            );
            assert!(
                !store.was_never_restored(),
                "a trial that ended stays ended"
            );
            ends(store).await;

            // The same copies once more are another restore.
            restore();
            let store = start(dir).await;
            let held = store
                .delivery_hold()
                .await
                .unwrap()
                .expect("another restore");
            assert_eq!(held.sessions, [ACTOR, HUB]);
            assert_ne!(held.hold.as_ref(), Some(name));
            assert!(store.release_restored(HUB, name, &by).await.is_err());
            ends(store).await;
        }
    }

    /// A crash inside the hold holds nothing by halves: this process then holds every
    /// session, and the next start does it again.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_a_hold_is_written_whole_or_not_at_all() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        seed(dir).await;
        let copies = copies(dir).await;
        put_back(&copies[0], &main(dir));
        let store = faults::failing_at("inside the hold of a restore", looks(dir)).await;
        assert!(store.every_session_held().is_some() && store.restored_work_waits());
        assert_eq!(setting(&store, WORK).await, None);
        assert_eq!(hub(&store, SESSION_DELIVERY_HOLD_PREFIX).await, None);
        ends(store).await;
        let store = start(dir).await;
        let held = store.delivery_hold().await.unwrap().unwrap();
        is_held(&store, &held.hold.unwrap()).await;
        ends(store).await;
    }

    /// The hold of a message that ended a turn makes room, and comes back. A value that
    /// something else took away is written again: the list says who is released.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_an_earlier_delivery_hold_comes_back_with_the_release() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        seed(dir).await;
        let store = start(dir).await;
        let key = format!("{SESSION_DELIVERY_HOLD_PREFIX}{HUB}");
        let mut db = store.marks_in().unwrap().pool.acquire().await.unwrap();
        put(&mut db, &key, "\"interrupt-1\"").await.unwrap();
        drop(db);
        ends(store).await;
        let copies = copies(dir).await;
        put_back(&copies[0], &main(dir));
        let store = start(dir).await;
        let name = store.delivery_hold().await.unwrap().unwrap().hold.unwrap();
        is_held(&store, &name).await;
        let mut db = store.marks_in().unwrap().pool.acquire().await.unwrap();
        put(&mut db, &key, "null").await.unwrap();
        drop(db);
        ends(store).await;
        let store = start(dir).await;
        is_held(&store, &name).await;
        let before = store.release_restored(HUB, &name, &json!("person")).await;
        assert_eq!(before.unwrap().as_deref(), Some("interrupt-1"));
        let now = hub(&store, SESSION_DELIVERY_HOLD_PREFIX).await;
        assert_eq!(now, Some(json!("interrupt-1")));
        ends(store).await;
    }

    /// A second restore while the first one still holds, from a Main that has the list of
    /// the first one. The list then lacks a released session, and names one that is gone.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_a_second_restore_holds_all_whatever_the_old_list_says() {
        let by = json!("person");
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        seed(dir).await;
        let store = start(dir).await;
        for id in ["sess-gone", "sess-late"] {
            let session = crate::store::fixtures::session(id);
            store.insert_session(&session).await.unwrap();
        }
        let key = format!("{SESSION_DELIVERY_HOLD_PREFIX}{HUB}");
        let mut db = store.marks_in().unwrap().pool.acquire().await.unwrap();
        put(&mut db, &key, "\"interrupt-1\"").await.unwrap();
        drop(db);
        ends(store).await;
        let first = copies(dir).await;
        put_back(&first[0], &main(dir));
        let store = start(dir).await;
        let held = store.delivery_hold().await.unwrap().unwrap();
        assert_eq!(held.sessions, [ACTOR, "sess-gone", HUB, "sess-late"]);
        let old = held.hold.unwrap();
        store.release_restored(ACTOR, &old, &by).await.unwrap();
        ends(store).await;
        // This copy has the hold of the first restore, with three sessions in its list.
        let second = dir.join("second.copy");
        copy(&main(dir), &second);
        let db = rusqlite::Connection::open(&second).unwrap();
        db.execute("DELETE FROM sessions WHERE id='sess-gone'", [])
            .unwrap();
        drop(db);
        ends(start(dir).await).await;
        put_back(&second, &main(dir));

        let store = start(dir).await;
        let held = store.delivery_hold().await.unwrap().unwrap();
        assert_eq!(held.sessions, [ACTOR, HUB, "sess-late"]);
        let name = held.hold.unwrap();
        assert_ne!(name, old);
        is_held(&store, &name).await;
        assert!(store.release_restored(HUB, &old, &by).await.is_err());
        // Never the name of an older restore: nobody could release that one.
        let before = store.release_restored(HUB, &name, &by).await.unwrap();
        assert_eq!(before.as_deref(), Some("interrupt-1"));
        store.release_restored(ACTOR, &name, &by).await.unwrap();
        // One that a person deletes meanwhile does not stay in the list for ever.
        store
            .execute_for_test("DELETE FROM sessions WHERE id='sess-late'")
            .await
            .unwrap();
        ends(store).await;
        let store = start(dir).await;
        assert_eq!(store.delivery_hold().await.unwrap(), None);
        ends(store).await;
    }

    /// The Home gives a restored ledger its epoch only after the hold was written.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_one_restore_of_the_ledger_is_one_hold() {
        let by = json!("person");
        // How many starts there are before the first release, with and without a Home
        // that got as far as opening.
        for starts in [&[][..], &[false], &[true], &[false, true, true]] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            seed(dir).await;
            let copies = copies(dir).await;
            put_back(&copies[1], &ledger(dir));
            let mut names = Vec::new();
            for opened in starts {
                let store = if *opened {
                    start(dir).await
                } else {
                    looks(dir).await
                };
                names.push(store.delivery_hold().await.unwrap().unwrap().hold.unwrap());
                ends(store).await;
            }
            let store = looks(dir).await;
            let name = store.delivery_hold().await.unwrap().unwrap().hold.unwrap();
            if starts.is_empty() {
                // Nobody knows its epoch yet, so nobody can say which restore it is.
                assert!(store.release_restored(HUB, &name, &by).await.is_err());
            }
            drop(opens(&store, dir).await);
            for id in [HUB, ACTOR] {
                store.release_restored(id, &name, &by).await.unwrap();
            }
            ends(store).await;
            assert!(names.iter().all(|it| *it == name), "{names:?} {name}");
            for _ in 0..2 {
                let store = start(dir).await;
                assert_eq!(store.delivery_hold().await.unwrap(), None, "{starts:?}");
                ends(store).await;
            }
        }
    }

    /// What is missing or cannot be read is no proof. Everything is held then, in this
    /// process, and nobody can release it. It is no restore either.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_a_file_that_nobody_can_tell_about_holds_all() {
        type Damage = fn(&Path);
        let gone: Damage = |dir| std::fs::remove_file(ledger(dir)).unwrap();
        let unreadable: Damage = |dir| std::fs::write(ledger(dir), "no database").unwrap();
        for (damage, why) in [
            (gone, "home.sqlite3 is gone"),
            (unreadable, "nobody could tell whether the ledger"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            seed(dir).await;
            ends(start(dir).await).await;
            let aside = dir.join("aside");
            copy(&ledger(dir), &aside);
            for end in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{end}", ledger(dir).display()));
            }
            damage(dir);
            let store = looks(dir).await;
            let held = store.delivery_hold().await.unwrap().expect(why);
            assert!(held.reason.contains(why), "{}", held.reason);
            assert_eq!((held.hold, held.sessions.len()), (None, 0));
            assert!(store.every_session_held().unwrap().contains(why));
            assert!(store.restored_work_waits());
            assert_eq!(setting(&store, WORK).await, None);
            let by = json!("person");
            let release = store.release_restored(HUB, "restore:0", &by);
            assert!(release.await.is_err());
            ends(store).await;
            // The file is back as it was: then nothing was restored.
            put_back(&aside, &ledger(dir));
            let store = start(dir).await;
            nothing_is_held(&store).await;
            ends(store).await;
        }
    }

    /// Both ways to hold everything stay apart, and say both ways out.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_neither_hold_of_all_ends_the_other() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        seed(dir).await;
        ends(start(dir).await).await;
        std::fs::remove_file(ledger(dir)).unwrap();
        let floor = dir.join("floor");
        std::fs::write(&floor, crate::ledger_format::SESSIONS.to_string()).unwrap();
        let both = async || {
            let store = looks_with(dir, Some(&floor)).await;
            let held = store.every_session_held().unwrap();
            assert!(held.contains("release the sessions there"), "{held}");
            assert!(held.contains("home.sqlite3 is gone"), "{held}");
            store
        };
        let store = both().await;
        store.release_every_session(&json!("person")).await.unwrap();
        ends(store).await;
        // A person ended the other one, and this one is still there.
        let store = looks_with(dir, Some(&floor)).await;
        let held = store.every_session_held().unwrap();
        assert!(held.contains("home.sqlite3 is gone"), "{held}");
        assert!(!held.contains("release the sessions there"), "{held}");
        ends(store).await;
    }

    /// The files of a host that knows nothing of any of this, and what happens to it
    /// every day.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_without_a_restore_nothing_is_held() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        seed(dir).await;
        // The first start with this, restarts, and a process that just ended.
        for _ in 0..2 {
            let store = start(dir).await;
            nothing_is_held(&store).await;
            assert!(store.was_never_restored());
            ends(store).await;
        }
        let store = looks(dir).await;
        nothing_is_held(&store).await;
        ends(store).await;
        // A start that ended before the Home opened.
        let store = start(dir).await;
        nothing_is_held(&store).await;
        ends(store).await;
    }

    /// The restore epochs of the two files, and what the witness beside them has.
    fn records(dir: &Path) -> ([Option<i64>; 2], Value) {
        let of = |file: PathBuf| {
            let db = rusqlite::Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY);
            recorded_restore(&db.unwrap()).unwrap()
        };
        let witness = std::fs::read(home(dir).join(crate::file_origin::WITNESS)).unwrap();
        let witness = serde_json::from_slice(&witness).unwrap();
        ([of(main(dir)), of(ledger(dir))], witness)
    }

    /// A backup is taken while the Controller runs, and restored somewhere else. That
    /// one holds. The live files hear nothing of it, and their next start is a normal one.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_a_rehearsal_on_a_copy_does_not_touch_the_live_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        seed(dir).await;
        ends(start(dir).await).await;
        let live = start(dir).await;
        let before = records(dir);
        assert_eq!(before.0, [None, None]);
        let elsewhere = dir.join("rehearsal");
        std::fs::create_dir_all(home(&elsewhere)).unwrap();
        let copies = [dir.join("main.copy"), dir.join("ledger.copy")];
        for (file, to) in [main(dir), ledger(dir)].iter().zip(&copies) {
            copy(file, to);
        }
        // The Home opens no ledger with this mark.
        let db = rusqlite::Connection::open(&copies[0]).unwrap();
        db.pragma_update(None, "application_id", crate::file_origin::SNAPSHOT_ID)
            .unwrap();
        drop(db);
        assert_eq!(records(dir), before, "a backup writes nothing there");
        let target = elsewhere.as_path();
        put_back(&copies[0], &main(target));
        put_back(&copies[1], &ledger(target));
        let rehearsal = start(target).await;
        let held = rehearsal.delivery_hold().await.unwrap().unwrap();
        assert_eq!(held.sessions, [ACTOR, HUB]);
        is_held(&rehearsal, &held.hold.unwrap()).await;
        assert!(records(target).0.iter().all(Option::is_some));
        ends(rehearsal).await;

        assert_eq!(records(dir), before, "a rehearsal writes nothing there");
        nothing_is_held(&live).await;
        ends(live).await;
        let store = start(dir).await;
        nothing_is_held(&store).await;
        assert!(store.was_never_restored());
        assert_eq!(records(dir).0, [None, None]);
        ends(store).await;
    }

    /// A start on files whose Home may have no directory.
    async fn begins(dir: &Path) -> Store {
        let url = format!("sqlite://{}?mode=rwc", main(dir).display());
        let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
        store.observe_origin(home(dir)).await.unwrap();
        store.migrate().await.unwrap();
        store
            .settle_session_marks(Some(home(dir)), None)
            .await
            .unwrap();
        store
    }

    async fn is_normal(store: &Store) {
        assert_eq!(store.every_session_held(), None);
        assert_eq!(store.delivery_hold().await.unwrap(), None);
        assert!(!store.restored_work_waits());
    }

    fn main_status(store: &Store) -> Value {
        store.origins().report()["main"]["status"].clone()
    }

    /// The first start with a Home finds no directory. It is counted all the same, so the
    /// ordinary starts after it are not taken for a restore.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_the_first_start_with_a_home_is_a_normal_one() {
        // Where a process ends before the one that opens the Home.
        for ended in ["nowhere", "before", "directory", "witness", "count"] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            if ended != "nowhere" {
                // The main Store was in use without a Home.
                let url = format!("sqlite://{}?mode=rwc", main(dir).display());
                let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
                store.migrate().await.unwrap();
                for id in [HUB, ACTOR] {
                    let session = crate::store::fixtures::session(id);
                    store.insert_session(&session).await.unwrap();
                }
                ends(store).await;
            }
            if ended == "directory" {
                std::fs::create_dir(home(dir)).unwrap();
            }
            if matches!(ended, "witness" | "count") {
                let before = dir.join("before");
                copy(&main(dir), &before);
                let store = begins(dir).await;
                assert_eq!(main_status(&store), "introduced", "{ended}");
                is_normal(&store).await;
                ends(store).await;
                if ended == "witness" {
                    // The witness knows of the start, and the file does not yet.
                    put_back(&before, &main(dir));
                    let file = home(dir).join(crate::file_origin::WITNESS);
                    let witness = std::fs::read(&file).unwrap();
                    let mut witness: Value = serde_json::from_slice(&witness).unwrap();
                    let entry = &mut witness["files"]["main"];
                    let last = entry["last"].take();
                    assert!(last.is_object(), "{witness}");
                    witness["files"]["main"]["pending"] = last;
                    std::fs::write(&file, witness.to_string()).unwrap();
                }
            }
            for _ in 0..4 {
                // As `serve`: nothing makes the directory before the main Store is observed.
                let store = begins(dir).await;
                is_normal(&store).await;
                drop(opens(&store, dir).await);
                is_normal(&store).await;
                assert!(store.was_never_restored(), "{ended}");
                ends(store).await;
            }
        }
    }

    /// Without the directory nobody can tell what happened to a file that was used with one,
    /// or that is a backup.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_a_home_that_is_gone_holds_all() {
        for counted in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            if counted {
                ends(start(dir).await).await;
                std::fs::rename(home(dir), dir.join("not mounted")).unwrap();
            } else {
                ends(begins(dir).await).await;
                std::fs::remove_dir_all(home(dir)).unwrap();
                let db = rusqlite::Connection::open(main(dir)).unwrap();
                db.execute_batch("DROP TABLE file_start; DROP TABLE file_restores")
                    .unwrap();
                db.pragma_update(None, "application_id", crate::file_origin::SNAPSHOT_ID)
                    .unwrap();
            }
            for _ in 0..2 {
                let store = begins(dir).await;
                let reason = store.every_session_held().expect("it is held");
                assert!(reason.contains(main(dir).to_str().unwrap()), "{reason}");
                assert!(reason.contains("matrix operator session-hold"), "{reason}");
                assert!(store.restored_work_waits());
                assert!(!home(dir).exists(), "the next start has to see it as well");
                ends(store).await;
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_without_a_home_nothing_is_held() {
        let root = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}?mode=rwc", main(root.path()).display());
        for _ in 0..2 {
            let artifacts = root.path().join("artifacts");
            let store = Store::connect(&url, artifacts).await.unwrap();
            store.migrate().await.unwrap();
            store.settle_session_marks(None, None).await.unwrap();
            assert_eq!(store.delivery_hold().await.unwrap(), None);
            assert!(!store.restored_work_waits());
            assert!(!store.was_never_restored(), "nobody has looked");
            ends(store).await;
        }
    }
}
