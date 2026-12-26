//! Whether the waiting work of this start may come from a restored copy.
//!
//! A copy does not know what was sent since, so its queues and its timers can hold a
//! prompt that the agent already has. The owner of a session does not show it: the same
//! move can be in both. Only the restore epochs of the two files do, so every start
//! compares them with the pair that a person has reviewed, and nothing else ends this.
//!
//! While it lasts, every session is held as in [`super::hold`]: the Hub restores no
//! queue, no actor runs, and all of it is shown. The review sends nothing either. It
//! leaves each session with a pause that only a person passes, one prompt at a time.
//!
//! Not seen: a copy without a mark that is put back before the next start, see
//! [`crate::file_origin`].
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
    settle::{PAUSE, end_requests, put},
    sql,
};
use crate::{
    file_origin::{DataFile, had_ledger, ledger_restored_since, recorded_restore},
    model::settings_keys::{SESSION_PAUSE_REASON_PREFIX, SESSION_QUEUE_PAUSED_PREFIX},
};

/// Whether a restore holds anything in this build. This one line switches all of it.
const HOLDS: bool = cfg!(any(test, feature = "test-support"));

/// The key in `settings` of the last review.
const REVIEW: &str = "session_ledger:delivery_review";

/// The restore epochs that a person has looked at. No epoch: the file knew of no restore.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reviewed {
    main: Option<i64>,
    ledger: Option<i64>,
    at_ms: i64,
    by: Value,
}

/// Why nothing that was restored may leave by itself, and which copies that is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeliveryHold {
    pub reason: String,
    /// The restore epochs of the two files, as this start observed them. That of the
    /// ledger is known once the Home is open.
    pub main: Option<i64>,
    pub ledger: Option<i64>,
}

fn explain(why: &[&str]) -> String {
    format!(
        "all sessions are held, because {}. What waits there may have been sent already. \
         Nothing is sent, and nothing is lost by the hold: messages, queues, drafts and timers \
         stay as they are until a person has looked at this restore with \
         `matrix operator session-hold` and reviewed it there",
        why.join(", and ")
    )
}

impl Store {
    async fn delivery_review(&self) -> Result<Option<Reviewed>> {
        let review: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(REVIEW)
            .fetch_optional(&self.marks_in()?.pool)
            .await
            .context("read the last review of a restore")?;
        let review = review.map(|review| serde_json::from_str(&review));
        review
            .transpose()
            .context("read the last review of a restore")
    }

    /// Without a Home nobody observes the files, and PostgreSQL has no such file.
    async fn find_delivery_hold(&self) -> Result<Option<DeliveryHold>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(None);
        };
        if !HOLDS {
            return Ok(None);
        }
        let Some(home) = self.origins.directory().map(ToOwned::to_owned) else {
            return Ok(None);
        };
        let reviewed = self.delivery_review().await?.unwrap_or_default();
        let mut why = Vec::new();
        // One in memory has no copy.
        let main = if db.durable_database_path().is_none() {
            None
        } else {
            let main = self.origins.last_restore(DataFile::Main);
            if main.is_none() {
                why.push("nobody could tell whether the main Store was put back from a copy");
            } else if main != Some(reviewed.main) {
                why.push("the main Store was put back from a copy");
            }
            main.flatten()
        };
        let known = self.origins.last_restore(DataFile::Ledger);
        let (ledger, wrong) = spawn_blocking(move || -> Result<_> {
            let path = home.join("home.sqlite3");
            if !path.try_exists()? {
                let gone = had_ledger(&home)?.then_some("the ledger is gone");
                return Ok((None, gone));
            }
            // The Home may not have opened it yet.
            let db = rusqlite::Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            db.busy_timeout(std::time::Duration::from_secs(5))?;
            let (epoch, restored) = match known {
                Some(epoch) => (epoch, epoch != reviewed.ledger),
                None => (
                    recorded_restore(&db)?,
                    ledger_restored_since(&db, &home, reviewed.ledger)?,
                ),
            };
            Ok((epoch, restored.then_some("the ledger was put back from a copy")))
        })
        .await?
        .unwrap_or_else(|error| {
            tracing::error!(error = %format_args!("{error:#}"), "nobody could tell whether the ledger was restored");
            let unread = "nobody could tell whether the ledger was put back from a copy";
            (None, Some(unread))
        });
        why.extend(wrong);
        Ok((!why.is_empty()).then(|| DeliveryHold {
            reason: explain(&why),
            main,
            ledger,
        }))
    }

    /// At a start, after the files were observed and before anything reads a queue.
    pub(super) async fn settle_delivery_hold(&self) {
        let found = self.find_delivery_hold().await.unwrap_or_else(|error| {
            tracing::error!(error = %format_args!("{error:#}"), "nobody knows which restore was reviewed");
            let reason = explain(&["nobody can read which restore a person has reviewed"]);
            Some(DeliveryHold {
                reason,
                main: None,
                ledger: None,
            })
        });
        if let Some(held) = &found {
            tracing::error!("{}", held.reason);
            // The other hold ends on its own terms, and this one with a review. Neither
            // ends the other, so both say what a person can do.
            let mut every = self.moved.sessions.hold.write();
            *every = Some(match every.take() {
                Some(other) => format!("{other}. And {}", held.reason),
                None => held.reason.clone(),
            });
        }
        // A process keeps what its start found: its Hub has been filled accordingly.
        let _ = self.moved.sessions.delivery.set(found);
    }

    /// None: nothing is held. It counts for this whole process.
    ///
    /// # Errors
    /// When it cannot be told. The caller then lets nothing leave.
    pub async fn delivery_hold(&self) -> Result<Option<DeliveryHold>> {
        let Some(found) = self.moved.sessions.delivery.get() else {
            return self.find_delivery_hold().await;
        };
        let mut found = found.clone();
        if let Some(held) = &mut found
            && let Some(ledger) = self.origins.last_restore(DataFile::Ledger)
        {
            held.ledger = ledger;
        }
        Ok(found)
    }

    /// Whether both files were observed and no restore of either was ever recorded. A
    /// trial that ended because of one stays ended, whatever a person has reviewed.
    #[must_use]
    pub fn was_never_restored(&self) -> bool {
        [DataFile::Main, DataFile::Ledger]
            .into_iter()
            .all(|file| self.origins.last_restore(file) == Some(None))
    }

    /// A person has looked at this restore: `main` and `ledger` are the epochs that
    /// [`Self::delivery_hold`] has shown, and `by` is who it was. It counts from the next
    /// start on, and for these very copies.
    ///
    /// Nobody can say what was sent since. So every session keeps all that waits, behind
    /// a pause that only a person passes. An actor pauses before it does anything else. A
    /// timer that falls due then waits there too. A request to send at once that had to
    /// wait is over. Returns how many sessions that are.
    ///
    /// # Errors
    /// Nothing has changed then. When nothing is held, a file was not observed, or the
    /// epochs are others.
    pub async fn review_restored_deliveries(
        &self,
        main: Option<i64>,
        ledger: Option<i64>,
        by: &Value,
    ) -> Result<usize> {
        let held = self.delivery_hold().await?;
        ensure!(held.is_some(), "no restore waits for a review");
        for (file, seen) in [(DataFile::Main, main), (DataFile::Ledger, ledger)] {
            let now = self.origins.last_restore(file);
            let now = now.with_context(|| {
                format!("this start could not observe the file {}", file.as_str())
            })?;
            ensure!(
                now == seen,
                "another restore than the one that was looked at"
            );
        }
        let at_ms = now_ms();
        let marks = self.session_marks().await?;
        let mut tx = begin(self.marks_in()?).await?;
        // Also those in the Trash: a restore from there can start a timer.
        let ids: Vec<String> = sql::query_scalar("SELECT id FROM sessions ORDER BY id")
            .fetch_all(&mut *tx)
            .await?;
        for id in &ids {
            let mark = marks.get(id);
            // Who settles a held one pauses it.
            if matches!(mark, Some(Mark::Held { .. })) {
                continue;
            }
            // Either side can have one that is still moving.
            if mark.is_some() {
                put(&mut tx, &format!("{PAUSE}{id}"), &at_ms.to_string()).await?;
            }
            if !matches!(mark, Some(Mark::Moved { .. })) {
                let paused = format!("{SESSION_QUEUE_PAUSED_PREFIX}{id}");
                put(&mut tx, &paused, "true").await?;
                let reason = json!(crate::model::PAUSE_MAY_HAVE_BEEN_SENT).to_string();
                let key = format!("{SESSION_PAUSE_REASON_PREFIX}{id}");
                put(&mut tx, &key, &reason).await?;
                end_requests(&mut tx, id, at_ms).await?;
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("inside the review of a restore")?;
        let review = Reviewed {
            main,
            ledger,
            at_ms,
            by: by.clone(),
        };
        put(&mut tx, REVIEW, &serde_json::to_string(&review)?).await?;
        sql::commit(tx).await?;
        tracing::warn!(?main, ?ledger, %by, sessions = ids.len(), "a person reviewed a restore");
        Ok(ids.len())
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::{
        actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup, WriteClass},
        file_origin::WITNESS,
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
        std::fs::create_dir_all(home(dir)).unwrap();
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

    /// The Home opens later, and records what it finds.
    async fn opens(store: &Store, dir: &Path) -> HomeWriter {
        let evidence = || RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        for _ in 0..200 {
            let (home, origins) = (home(dir), Some(&*store.origins));
            let opened =
                HomeWriter::open_observed(&home, 10, 1024, Startup::Live, evidence(), origins);
            if let Ok(writer) = opened {
                return writer;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the ledger is still open");
    }

    async fn ends(store: Store) {
        store.marks_in().unwrap().pool.close().await;
    }

    async fn start(dir: &Path) -> (Store, Option<DeliveryHold>) {
        let store = looks(dir).await;
        let early = store.delivery_hold().await.unwrap();
        drop(opens(&store, dir).await);
        let held = store.delivery_hold().await.unwrap();
        // Opening the Home adds an epoch, and decides nothing.
        assert_eq!(early.map(|it| it.reason), held.clone().map(|it| it.reason));
        assert_eq!(
            store.every_session_held(),
            held.as_ref().map(|it| it.reason.clone())
        );
        (store, held)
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

    /// Whichever file comes back, with the same move in both, nothing may leave until a
    /// person has reviewed exactly this pair. Then all of it still waits for a person.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_a_restore_of_either_file_holds_until_its_own_review() {
        let by = json!("person");
        for (one, other) in [(true, false), (false, true), (true, true)] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            seed(dir).await;
            let (store, held) = start(dir).await;
            assert_eq!(held, None, "a normal start");
            assert!(store.was_never_restored());
            assert!(
                store
                    .review_restored_deliveries(None, None, &by)
                    .await
                    .is_err()
            );
            ends(store).await;
            drop(opens(&looks(dir).await, dir).await);
            let copies = [dir.join("main.copy"), dir.join("ledger.copy")];
            copy(&main(dir), &copies[0]);
            copy(&ledger(dir), &copies[1]);
            // The prompt leaves in this one.
            let (store, held) = start(dir).await;
            assert_eq!(held, None);
            ends(store).await;
            let restore = || {
                if one {
                    put_back(&copies[0], &main(dir));
                }
                if other {
                    put_back(&copies[1], &ledger(dir));
                }
            };
            restore();

            let mut seen = None;
            for _ in 0..3 {
                let (store, held) = start(dir).await;
                let held = held.expect("a restart is no review");
                assert_eq!((held.main.is_some(), held.ledger.is_some()), (one, other));
                let pair = (held.main, held.ledger);
                assert_eq!(*seen.get_or_insert(pair), pair);
                assert!(!store.was_never_restored());
                assert!(!store.is_run_by_actor(&super::super::LeftOut::Moved { generation: 1 }));
                assert_eq!(queue(&store).await.to_string(), json_text(QUEUE));
                ends(store).await;
            }
            let (main_epoch, ledger_epoch) = seen.unwrap();
            let (store, _) = start(dir).await;
            for wrong in [
                (None, None),
                (main_epoch.map(|it| it - 1).or(Some(1)), ledger_epoch),
                (main_epoch, ledger_epoch.map(|it| it - 1).or(Some(1))),
            ] {
                let wrong = store
                    .review_restored_deliveries(wrong.0, wrong.1, &by)
                    .await;
                assert!(wrong.is_err());
            }
            let review = store.review_restored_deliveries(main_epoch, ledger_epoch, &by);
            let failing = faults::failing_at("inside the review of a restore", review);
            assert!(failing.await.is_err());
            assert_eq!(setting(&store, REVIEW).await, None);
            let paused = format!("{SESSION_QUEUE_PAUSED_PREFIX}{HUB}");
            assert_eq!(setting(&store, &paused).await, None);
            let review = store.review_restored_deliveries(main_epoch, ledger_epoch, &by);
            assert_eq!(review.await.unwrap(), 2);
            assert!(
                store.every_session_held().is_some(),
                "from the next start on"
            );
            ends(store).await;

            let (store, held) = start(dir).await;
            assert_eq!(held, None);
            assert!(
                !store.was_never_restored(),
                "a trial that ended stays ended"
            );
            assert_eq!(setting(&store, &paused).await.as_deref(), Some("true"));
            let reason = setting(&store, &format!("{SESSION_PAUSE_REASON_PREFIX}{HUB}")).await;
            assert_eq!(
                reason,
                Some(json!(crate::model::PAUSE_MAY_HAVE_BEEN_SENT).to_string())
            );
            let left = queue(&store).await;
            assert_eq!(
                left,
                json!([{"id": "q1", "text": "sent once", "cmid": "c1"}])
            );
            let asked = store.actors_to_pause().await.unwrap();
            assert_eq!(asked.iter().map(|(id, _)| id).collect::<Vec<_>>(), [ACTOR]);
            ends(store).await;
            // The same copies once more are another restore.
            restore();
            let (store, held) = start(dir).await;
            let held = held.expect("another restore");
            assert_ne!((held.main, held.ledger), (main_epoch, ledger_epoch));
            ends(store).await;
        }
    }

    fn json_text(text: &str) -> String {
        serde_json::from_str::<Value>(text).unwrap().to_string()
    }

    /// What is missing or cannot be read is no proof, and there is nothing to review.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_a_file_that_nobody_can_tell_about_holds() {
        type Damage = fn(&Path);
        let gone: Damage = |dir| std::fs::remove_file(ledger(dir)).unwrap();
        let unreadable: Damage = |dir| std::fs::write(ledger(dir), "no database").unwrap();
        let no_witness: Damage = |dir| std::fs::write(home(dir).join(WITNESS), "{").unwrap();
        for (damage, why) in [
            (gone, "the ledger is gone"),
            (unreadable, "nobody could tell whether the ledger"),
            (no_witness, "the main Store was put back"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            seed(dir).await;
            let (store, held) = start(dir).await;
            assert_eq!(held, None);
            ends(store).await;
            damage(dir);
            let store = looks(dir).await;
            let held = store.delivery_hold().await.unwrap().expect(why);
            assert!(held.reason.contains(why), "{}", held.reason);
            assert!(store.every_session_held().is_some());
            let by = json!("person");
            let review = store.review_restored_deliveries(held.main, held.ledger, &by);
            assert!(review.await.is_err(), "the ledger was not observed");
            ends(store).await;
        }
        // The file is back as it was: then nothing was restored.
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        seed(dir).await;
        let (store, _) = start(dir).await;
        ends(store).await;
        let aside = dir.join("aside");
        copy(&ledger(dir), &aside);
        unreadable(dir);
        ends(looks(dir).await).await;
        put_back(&aside, &ledger(dir));
        let (store, held) = start(dir).await;
        assert_eq!(held, None);
        ends(store).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_a5_without_a_home_nothing_is_held() {
        let root = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}?mode=rwc", main(root.path()).display());
        let store = Store::connect(&url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store.settle_session_marks(None, None).await.unwrap();
        assert_eq!(store.delivery_hold().await.unwrap(), None);
        assert!(!store.was_never_restored(), "nobody has looked");
    }
}
