//! The restart record for a peer completion watch.
use super::{StorageBackend, Store};
use crate::prompt_origin::DeliveryOrigin;
use crate::store::notices::watches::{self, WatchTables};
use crate::store::observed_sql as sql;
use crate::store::session_fence::Pass;
use crate::store::transcript_steps::{PROMPT, TURN_END};
use crate::store::transcripts::{Find, Read, Row};
use anyhow::Result;
use std::ops::ControlFlow;

#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct PeerWatch {
    pub sender: String,
    pub target: String,
    pub prompt: String,
    pub owner: Option<String>,
    pub kind: String,
    pub started_at_ms: i64,
    pub generation: String,
    pub sender_created_at_ms: Option<i64>,
    pub target_created_at_ms: Option<i64>,
    pub terminal: Option<String>,
    pub reminders: String,
}

/// Which sessions of a watch have an actor that has granted a lease for it. The other
/// ones are with the Hub, so their rows are asked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Leased {
    pub sender: bool,
    pub target: bool,
}

impl Leased {
    /// Each session with its lease, and what to answer if it cannot be in a watch.
    fn of(self, watch: &PeerWatch) -> [(&String, bool, PeerWatchAdmission); 2] {
        let (sender, target) = (&watch.sender, &watch.target);
        [
            (sender, self.sender, PeerWatchAdmission::SenderUnavailable),
            (target, self.target, PeerWatchAdmission::TargetUnavailable),
        ]
    }
}

/// Whether a peer watch may be admitted while its target is in Trash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerWatchAdmissionMode {
    /// A new live watch: the target must be neither trashed nor deleted.
    Live,
    /// Re-admission of an existing obligation (restart recovery): the target
    /// only has to exist and not be soft-deleted.
    Recovery,
}

/// Typed outcome of [`Store::admit_peer_watch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerWatchAdmission {
    /// Recorded (or already present) with both exact session births.
    Admitted,
    /// The sender is missing, trashed, soft-deleted or has moved to an actor.
    SenderUnavailable,
    /// The target is missing, soft-deleted or has moved to an actor (or trashed
    /// for live admission).
    TargetUnavailable,
}

/// Outcome of [`Store::retarget_peer_watch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerWatchRetarget {
    /// The record now names the new sender, with its exact birth.
    Moved { sender_created_at_ms: i64 },
    /// The new sender already watches this prompt; the old record is gone.
    Duplicate,
    /// No unsettled record exists for the old sender.
    Missing,
    /// The new sender is missing, trashed, deleted or has moved to an actor;
    /// nothing changed.
    Unavailable,
}

/// Whether the row is an echo that the Controller's own notice left. An echo
/// from before origins were recorded has none.
fn notice_origin(row: &Row, or_unrecorded: bool) -> bool {
    match row.payload.pointer("/update/promptOrigin") {
        None | Some(serde_json::Value::Null) => or_unrecorded,
        Some(origin) => origin["actor"] == "cowboy" && origin["source"] == "session_notice",
    }
}

fn echoes(cmid: &str) -> Find<'_> {
    Find {
        kinds: &[PROMPT],
        cmid: Some(cmid),
        ..Find::default()
    }
}

const INSERT_WATCH: &str = "INSERT INTO peer_watches (sender,target,prompt,owner,kind,\
     started_at_ms,generation,sender_created_at_ms,target_created_at_ms) \
     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING";

impl Store {
    /// Admit a watch under the `[sender, target]` session row locks taken in
    /// ascending id order (`FOR UPDATE` on PostgreSQL, `BEGIN IMMEDIATE` on
    /// SQLite), the same order Trash uses, binding both exact creation times
    /// read under those locks.
    pub async fn admit_peer_watch(
        &self,
        watch: &PeerWatch,
        mode: PeerWatchAdmissionMode,
    ) -> Result<PeerWatchAdmission> {
        if self.watches_have_moved().await? {
            // What is open there is never lost, so nobody has to admit it again.
            anyhow::ensure!(mode == PeerWatchAdmissionMode::Live, "the ledger has it");
            return self.moved.new_work.get()?.watch(watch).await;
        }
        self.admit_leased_peer_watch(watch, mode, Leased::default())
            .await
    }

    /// [`Self::admit_peer_watch`], when an actor has one of the two sessions or both.
    /// An actor that has granted a lease has answered for the Trash.
    pub async fn admit_leased_peer_watch(
        &self,
        watch: &PeerWatch,
        mode: PeerWatchAdmissionMode,
        leased: Leased,
    ) -> Result<PeerWatchAdmission> {
        let _here = self.change_in_main::<WatchTables>().await?;
        let mut ids = vec![watch.sender.as_str(), watch.target.as_str()];
        ids.sort_unstable();
        ids.dedup();
        macro_rules! admit {
            ($storage:ty, $pool:expr, $begin:literal, $for_update:literal, $birth:literal, $deleted:literal) => {{
                let mut tx = sql::labeled_begin($pool, $begin, "peer_watches::admit").await?;
                let mut births = std::collections::HashMap::new();
                for id in &ids {
                    let row: Option<(i64, i64, i64)> = sql::query_as(concat!(
                        "SELECT ",
                        $birth,
                        ", CAST(CASE WHEN trashed_at_ms IS NULL THEN 0 ELSE 1 END AS BIGINT), ",
                        "CAST(CASE WHEN ",
                        $deleted,
                        " IS NULL THEN 0 ELSE 1 END AS BIGINT) ",
                        "FROM sessions WHERE id = $1",
                        $for_update
                    ))
                    .bind(*id)
                    .fetch_optional(&mut *tx)
                    .await?;
                    births.insert(*id, row);
                }
                let available = |id: &str, allow_trashed: bool| {
                    births
                        .get(id)
                        .copied()
                        .flatten()
                        .and_then(|(birth, trashed, deleted)| {
                            (deleted == 0 && (allow_trashed || trashed == 0)).then_some(birth)
                        })
                };
                let Some(sender_birth) = available(&watch.sender, leased.sender) else {
                    sql::rollback(tx).await?;
                    return Ok(PeerWatchAdmission::SenderUnavailable);
                };
                let Some(target_birth) = available(
                    &watch.target,
                    leased.target || mode == PeerWatchAdmissionMode::Recovery,
                ) else {
                    sql::rollback(tx).await?;
                    return Ok(PeerWatchAdmission::TargetUnavailable);
                };
                let mut passes = Vec::new();
                for (session, leased, refused) in leased.of(watch) {
                    let pass = <$storage>::pass_fence(&mut tx, session, leased).await?;
                    if matches!(pass, Pass::Refused) || leased != matches!(pass, Pass::Open(_)) {
                        sql::rollback(tx).await?;
                        return Ok(refused);
                    }
                    passes.push((session, pass));
                }
                sql::query(INSERT_WATCH)
                    .bind(&watch.sender)
                    .bind(&watch.target)
                    .bind(&watch.prompt)
                    .bind(&watch.owner)
                    .bind(&watch.kind)
                    .bind(watch.started_at_ms)
                    .bind(&watch.generation)
                    .bind(sender_birth)
                    .bind(target_birth)
                    .execute(&mut *tx)
                    .await?;
                for (session, pass) in passes {
                    <$storage>::fence_again(&mut tx, session, pass).await?;
                }
                sql::commit(tx).await?;
                Ok(PeerWatchAdmission::Admitted)
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => admit!(
                crate::store::PostgresStorage,
                &db.pool,
                "BEGIN",
                " FOR UPDATE",
                "round(extract(epoch FROM created_at) * 1000)::bigint",
                "deleted_at"
            ),
            StorageBackend::Sqlite(db) => admit!(
                crate::store::SqliteStorage,
                &db.pool,
                "BEGIN IMMEDIATE",
                "",
                "created_at_ms",
                "deleted_at_ms"
            ),
        }
    }

    /// Move an unsettled watch to the session that took over its sender, under
    /// both session row locks in the order Trash and admission use. A settled
    /// watch stays: its outcome is already on its way to the old sender.
    pub async fn retarget_peer_watch(
        &self,
        watch: &PeerWatch,
        sender: &str,
    ) -> Result<PeerWatchRetarget> {
        self.retarget_leased_peer_watch(watch, sender, false).await
    }

    /// [`Self::retarget_peer_watch`]. `leased`: the new session has an actor, which has
    /// granted a lease.
    pub async fn retarget_leased_peer_watch(
        &self,
        watch: &PeerWatch,
        sender: &str,
        leased: bool,
    ) -> Result<PeerWatchRetarget> {
        let _here = self.change_in_main::<WatchTables>().await?;
        let mut ids = [watch.sender.as_str(), sender];
        ids.sort_unstable();
        macro_rules! retarget {
            ($storage:ty, $pool:expr, $begin:literal, $for_update:literal, $birth:literal, $deleted:literal) => {{
                let mut tx = sql::labeled_begin($pool, $begin, "peer_watches::retarget").await?;
                let mut birth = None;
                for id in ids {
                    let row: Option<(i64, i64)> = sql::query_as(concat!(
                        "SELECT ",
                        $birth,
                        ", CAST(CASE WHEN ",
                        $deleted,
                        " IS NULL AND (trashed_at_ms IS NULL OR $2 = 1) THEN 1 ELSE 0 END AS BIGINT) \
                         FROM sessions WHERE id = $1",
                        $for_update
                    ))
                    .bind(id)
                    .bind(i32::from(leased))
                    .fetch_optional(&mut *tx)
                    .await?;
                    if id == sender {
                        birth = row.and_then(|(birth, live)| (live == 1).then_some(birth));
                    }
                }
                let Some(birth) = birth else {
                    sql::rollback(tx).await?;
                    return Ok(PeerWatchRetarget::Unavailable);
                };
                let pass = <$storage>::pass_fence(&mut tx, sender, leased).await?;
                if leased != matches!(pass, Pass::Open(_)) || matches!(pass, Pass::Refused) {
                    sql::rollback(tx).await?;
                    return Ok(PeerWatchRetarget::Unavailable);
                }
                let duplicate: Option<i64> = sql::query_scalar(
                    "SELECT started_at_ms FROM peer_watches \
                     WHERE sender=$1 AND target=$2 AND prompt=$3 AND generation=$4",
                )
                .bind(sender)
                .bind(&watch.target)
                .bind(&watch.prompt)
                .bind(&watch.generation)
                .fetch_optional(&mut *tx)
                .await?;
                let statement = if duplicate.is_some() {
                    "DELETE FROM peer_watches WHERE sender=$1 AND target=$2 AND prompt=$3 \
                     AND generation=$4 AND terminal IS NULL AND sender<>$5 AND $6=$6"
                } else {
                    "UPDATE peer_watches SET sender=$5, sender_created_at_ms=$6 \
                     WHERE sender=$1 AND target=$2 AND prompt=$3 AND generation=$4 \
                     AND terminal IS NULL"
                };
                let changed = sql::query(statement)
                    .bind(&watch.sender)
                    .bind(&watch.target)
                    .bind(&watch.prompt)
                    .bind(&watch.generation)
                    .bind(sender)
                    .bind(birth)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                <$storage>::fence_again(&mut tx, sender, pass).await?;
                sql::commit(tx).await?;
                Ok(match (changed, duplicate) {
                    (0, _) => PeerWatchRetarget::Missing,
                    (_, Some(_)) => PeerWatchRetarget::Duplicate,
                    _ => PeerWatchRetarget::Moved {
                        sender_created_at_ms: birth,
                    },
                })
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => retarget!(
                crate::store::PostgresStorage,
                &db.pool,
                "BEGIN",
                " FOR UPDATE",
                "round(extract(epoch FROM created_at) * 1000)::bigint",
                "deleted_at"
            ),
            StorageBackend::Sqlite(db) => retarget!(
                crate::store::SqliteStorage,
                &db.pool,
                "BEGIN IMMEDIATE",
                "",
                "created_at_ms",
                "deleted_at_ms"
            ),
        }
    }

    pub async fn insert_peer_watch(&self, watch: &PeerWatch) -> Result<()> {
        let _here = self.change_in_main::<WatchTables>().await?;
        // Bind both identities in the INSERT itself, before a retry or an
        // independent read could sample a replacement session.
        macro_rules! insert {
            ($db:expr, $birth:literal, $deleted:literal) => {
                sql::query(concat!(
                    "INSERT INTO peer_watches (sender,target,prompt,owner,kind,started_at_ms,generation,sender_created_at_ms,target_created_at_ms) ",
                    "VALUES ($1,$2,$3,$4,$5,$6,$7, ",
                    "(SELECT ", $birth, " FROM sessions WHERE id=$1 AND ", $deleted, " IS NULL), ",
                    "(SELECT ", $birth, " FROM sessions WHERE id=$2 AND ", $deleted, " IS NULL)) ON CONFLICT DO NOTHING"
                ))
                    .bind(&watch.sender)
                    .bind(&watch.target)
                    .bind(&watch.prompt)
                    .bind(&watch.owner)
                    .bind(&watch.kind)
                    .bind(watch.started_at_ms)
                    .bind(&watch.generation)
                    .execute(&$db.pool)
                    .await?
                    .rows_affected()
            };
        }
        match &self.backend {
            StorageBackend::Postgres(db) => insert!(
                db,
                "round(extract(epoch FROM created_at) * 1000)::bigint",
                "deleted_at"
            ),
            StorageBackend::Sqlite(db) => insert!(db, "created_at_ms", "deleted_at_ms"),
        };
        Ok(())
    }

    /// Read both live creation times in the same snapshot. Millisecond
    /// precision matches the Controller's PostgreSQL-to-SQLite copy contract.
    pub async fn peer_watch_session_births(
        &self,
        watch: &PeerWatch,
    ) -> Result<(Option<i64>, Option<i64>)> {
        macro_rules! read {
            ($db:expr, $birth:literal, $deleted:literal) => {
                sql::query_as(concat!(
                    "SELECT (SELECT ",
                    $birth,
                    " FROM sessions WHERE id=$1 AND ",
                    $deleted,
                    " IS NULL), ",
                    "(SELECT ",
                    $birth,
                    " FROM sessions WHERE id=$2 AND ",
                    $deleted,
                    " IS NULL)"
                ))
                .bind(&watch.sender)
                .bind(&watch.target)
                .fetch_one(&$db.pool)
                .await?
            };
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(
                db,
                "round(extract(epoch FROM created_at) * 1000)::bigint",
                "deleted_at"
            ),
            StorageBackend::Sqlite(db) => read!(db, "created_at_ms", "deleted_at_ms"),
        })
    }

    pub async fn delete_peer_watch(&self, watch: &PeerWatch) -> Result<()> {
        let _here = self.change_in_main::<WatchTables>().await?;
        let sql = "DELETE FROM peer_watches WHERE sender=$1 AND target=$2 AND prompt=$3 AND generation=$4";
        macro_rules! remove {
            ($db:expr) => {
                sql::query(sql)
                    .bind(&watch.sender)
                    .bind(&watch.target)
                    .bind(&watch.prompt)
                    .bind(&watch.generation)
                    .execute(&$db.pool)
                    .await?
                    .rows_affected()
            };
        }
        match &self.backend {
            StorageBackend::Postgres(db) => remove!(db),
            StorageBackend::Sqlite(db) => remove!(db),
        };
        Ok(())
    }

    /// Whether it is still there. In the ledger there is one for each prompt, of
    /// whichever Controller.
    pub async fn peer_watch_exists(
        &self,
        sender: &str,
        target: &str,
        prompt: &str,
        generation: &str,
    ) -> Result<bool> {
        let stay = self.stay::<WatchTables>().await?;
        if let Some(home) = stay.home() {
            let of = [sender, target, prompt].map(ToOwned::to_owned);
            let read = move |db: &_| watches::exists(db, of.each_ref().map(String::as_str));
            return home.read::<WatchTables, _>(read).await;
        }
        let sql = "SELECT 1 FROM peer_watches WHERE sender=$1 AND target=$2 AND prompt=$3 AND generation=$4";
        macro_rules! exists {
            ($db:expr) => {
                sql::query_scalar::<_, i32>(sql)
                    .bind(sender)
                    .bind(target)
                    .bind(prompt)
                    .bind(generation)
                    .fetch_optional(&$db.pool)
                    .await?
            };
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => exists!(db),
            StorageBackend::Sqlite(db) => exists!(db),
        }
        .is_some())
    }

    /// Whether the session is soft-deleted (or no longer exists): it can never
    /// consume a notice again.
    pub async fn session_soft_deleted(&self, session_id: &str) -> Result<bool> {
        let live: Option<String> = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_scalar("SELECT id FROM sessions WHERE id = $1 AND deleted_at IS NULL")
                    .bind(session_id)
                    .fetch_optional(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_scalar("SELECT id FROM sessions WHERE id = $1 AND deleted_at_ms IS NULL")
                    .bind(session_id)
                    .fetch_optional(&db.pool)
                    .await?
            }
        };
        Ok(live.is_none())
    }

    pub async fn save_peer_watch_terminal(&self, watch: &PeerWatch, terminal: &str) -> Result<()> {
        self.update_peer_watch(watch, "UPDATE peer_watches SET terminal=$5 WHERE sender=$1 AND target=$2 AND prompt=$3 AND generation=$4", terminal).await
    }

    pub async fn save_peer_watch_reminders(
        &self,
        watch: &PeerWatch,
        reminders: &str,
    ) -> Result<()> {
        self.update_peer_watch(watch, "UPDATE peer_watches SET reminders=$5 WHERE sender=$1 AND target=$2 AND prompt=$3 AND generation=$4", reminders).await
    }

    async fn update_peer_watch(&self, watch: &PeerWatch, sql: &str, value: &str) -> Result<()> {
        let _here = self.change_in_main::<WatchTables>().await?;
        macro_rules! update {
            ($db:expr) => {{
                sql::query(sql)
                    .bind(&watch.sender)
                    .bind(&watch.target)
                    .bind(&watch.prompt)
                    .bind(&watch.generation)
                    .bind(value)
                    .execute(&$db.pool)
                    .await?;
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => update!(db),
            StorageBackend::Sqlite(db) => update!(db),
        }
        Ok(())
    }

    /// Proven recipient handoff. Dispatch provenance alone is insufficient,
    /// and an echo only counts when an authoritative Cowboy `prompt_dispatches`
    /// row backs the cmid: a client-authored message that reused the
    /// `session-notice:` prefix never proves a Controller notice was handed off.
    /// A dispatched notice whose echo may be a row that this release cannot
    /// decode counts, because it must not go out again.
    pub async fn has_peer_notice_echo(&self, sender: &str, cmid: &str) -> Result<bool> {
        let echoed = {
            let mut rows = self.transcript(sender).await?;
            let mut echoed = rows.unclear_echo(cmid, None).await?.is_some();
            if !echoed {
                let found = rows.find(&echoes(cmid)).await?;
                echoed = found.iter().any(|row| notice_origin(row, true));
            }
            echoed
        };
        let Some((dispatched_at_ms, returned)) = self.trusted_peer_dispatch(sender, cmid).await?
        else {
            return Ok(false);
        };
        if echoed || returned {
            return Ok(echoed);
        }
        let claim = self.claim(sender, cmid, dispatched_at_ms).await?;
        let mut rows = self.transcript(sender).await?;
        let unclear = rows.unclear_echo(cmid, Some(&claim)).await?;
        Ok(unclear.is_some())
    }

    /// Cold proof for failed-launch cleanup. Unlike the watch's result read,
    /// this needs neither assistant text nor tool facts, and a later completed
    /// turn also qualifies after an interrupted notice turn.
    pub async fn startup_notice_consumed(&self, sender: &str, cmid: &str) -> Result<bool> {
        let consumed = {
            let mut rows = self.transcript(sender).await?;
            let echoes = rows.find(&echoes(cmid)).await?;
            let echo = echoes.iter().find(|row| notice_origin(row, false));
            let Some(echo) = echo else {
                return Ok(false);
            };
            let ends = Find {
                range: echo.seq.saturating_add(1)..u64::MAX,
                kinds: &[TURN_END],
                ..Find::default()
            };
            let mut completed = false;
            // A later completed turn counts as well, so an end that this release
            // cannot decode is passed over.
            rows.each_read(ends, |end| {
                let Read::Row(end) = end else {
                    return ControlFlow::Continue(());
                };
                let reason = end.text("/stop_reason").unwrap_or_default();
                let reason = reason.replace('_', "").to_ascii_lowercase();
                completed = matches!(reason.as_str(), "endturn" | "done");
                if completed {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            })
            .await?;
            completed
        };
        Ok(consumed && self.trusted_peer_dispatch(sender, cmid).await?.is_some())
    }

    /// Whether the Controller itself dispatched the prompt as a peer notice:
    /// when, and whether the worker returned it.
    async fn trusted_peer_dispatch(
        &self,
        session: &str,
        cmid: &str,
    ) -> Result<Option<(i64, bool)>> {
        let origin = serde_json::to_string(&DeliveryOrigin::cowboy("session_notice"))?;
        let query = "SELECT dispatched_at_ms, CAST(undelivered_retired AS BIGINT) \
                     FROM prompt_dispatches WHERE session_id = $1 AND cmid = $2 AND origin = $3";
        macro_rules! dispatched {
            ($db:expr) => {
                sql::query_as(query)
                    .bind(session)
                    .bind(cmid)
                    .bind(origin)
                    .fetch_optional(&$db.pool)
                    .await?
            };
        }
        let found: Option<(i64, i64)> = match &self.backend {
            StorageBackend::Postgres(db) => dispatched!(db),
            StorageBackend::Sqlite(db) => dispatched!(db),
        };
        Ok(found.map(|(at_ms, returned)| (at_ms, returned != 0)))
    }

    /// The watches that this Controller takes over from the last one. Of those in the
    /// ledger only the open ones: their actors go on with the results.
    pub async fn peer_watches_before_generation(&self, generation: &str) -> Result<Vec<PeerWatch>> {
        let stay = self.stay::<WatchTables>().await?;
        if let Some(home) = stay.home() {
            return home.read::<WatchTables, _>(watches::open).await;
        }
        let mut all = self.peer_watches().await?;
        all.retain(|watch| watch.generation != generation);
        Ok(all)
    }

    /// All watches in the main Store. None once the ledger has them.
    pub async fn watches_in_main(&self) -> Result<Option<Vec<PeerWatch>>> {
        if self.watches_have_moved().await? {
            return Ok(None);
        }
        self.peer_watches().await.map(Some)
    }

    /// Whether the session is the sender of a watch in the main Store.
    pub async fn waits_in_a_watch(&self, session: &str) -> Result<bool> {
        let watches = self.watches_in_main().await?;
        Ok(watches.is_some_and(|all| all.iter().any(|watch| watch.sender == session)))
    }

    /// The peer notices of the main Store that have no end yet, the oldest first, as
    /// session, ID and text. Not those that are on their way to another session.
    pub async fn open_peer_notices(&self) -> Result<Vec<(String, String, String)>> {
        const OPEN: &str = "SELECT parent_session_id, completion_id, notice_text \
             FROM peer_notices WHERE state IN ('enqueued', 'accepted') AND reason IS NULL \
             ORDER BY created_at_ms, completion_id";
        if self.notices_tell_themselves().await? {
            return Ok(Vec::new());
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(OPEN).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as(OPEN).fetch_all(&db.pool).await?,
        })
    }

    /// Those of every Controller, the oldest first.
    pub(in crate::store) async fn peer_watches(&self) -> Result<Vec<PeerWatch>> {
        let sql = "SELECT sender,target,prompt,owner,kind,started_at_ms,generation,sender_created_at_ms,target_created_at_ms,terminal,reminders FROM peer_watches ORDER BY started_at_ms,sender,target,prompt,generation";
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(sql).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as(sql).fetch_all(&db.pool).await?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sqlite_peer_watch_restart_records() {
        exercise("sqlite::memory:").await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_peer_watch_restart_records() {
        exercise(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
    }

    async fn exercise(url: &str) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect(url, directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let mut old = PeerWatch {
            sender: "planner".into(),
            target: "executor".into(),
            prompt: "initial:executor".into(),
            owner: Some("owner".into()),
            kind: "create".into(),
            started_at_ms: 1_000,
            generation: "old".into(),
            sender_created_at_ms: None,
            target_created_at_ms: None,
            terminal: None,
            reminders: "[]".into(),
        };
        for id in ["planner", "executor"] {
            store
                .insert_session(&crate::store::fixtures::session(id))
                .await
                .unwrap();
        }
        (old.sender_created_at_ms, old.target_created_at_ms) =
            store.peer_watch_session_births(&old).await.unwrap();
        assert!(old.sender_created_at_ms.is_some() && old.target_created_at_ms.is_some());
        let current = PeerWatch {
            generation: "current".into(),
            ..old.clone()
        };
        store.insert_peer_watch(&old).await.unwrap();
        store.insert_peer_watch(&old).await.unwrap();
        store.insert_peer_watch(&current).await.unwrap();
        assert_eq!(
            store
                .peer_watches_before_generation("current")
                .await
                .unwrap(),
            vec![old.clone()]
        );
        assert!(
            store
                .peer_watch_exists("planner", "executor", "initial:executor", "old")
                .await
                .unwrap()
        );
        assert!(
            !store
                .peer_watch_exists("other", "executor", "initial:executor", "old")
                .await
                .unwrap()
        );
        store
            .save_peer_watch_terminal(&old, r#"{"kind":"discard"}"#)
            .await
            .unwrap();
        store
            .save_peer_watch_reminders(&old, r#"["session-notice:executor:initial:executor:r1"]"#)
            .await
            .unwrap();
        let saved = store
            .peer_watches_before_generation("current")
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(saved.terminal.as_deref(), Some(r#"{"kind":"discard"}"#));
        assert!(saved.reminders.contains(":r1"));

        check_retarget(&store, &old).await;
        check_replaced_birth(&store, &old).await;
        check_echo_evidence(&store).await;
        store.delete_peer_watch(&old).await.unwrap();
        assert!(
            store
                .peer_watches_before_generation("current")
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .peer_watch_exists("planner", "executor", "initial:executor", "current")
                .await
                .unwrap()
        );
    }

    /// A Replace moves only unsettled watches, to a live destination, once.
    async fn check_retarget(store: &Store, watch: &PeerWatch) {
        store
            .insert_session(&crate::store::fixtures::session("successor"))
            .await
            .unwrap();
        let retarget = |record: PeerWatch, to: &'static str| {
            let store = store.clone();
            async move { store.retarget_peer_watch(&record, to).await.unwrap() }
        };
        let live = PeerWatch {
            prompt: "moving".into(),
            ..watch.clone()
        };
        store.insert_peer_watch(&live).await.unwrap();
        assert_eq!(
            retarget(live.clone(), "nobody").await,
            PeerWatchRetarget::Unavailable
        );
        let PeerWatchRetarget::Moved {
            sender_created_at_ms,
        } = retarget(live.clone(), "successor").await
        else {
            panic!("a live watch moves");
        };
        let moved = PeerWatch {
            sender: "successor".into(),
            sender_created_at_ms: Some(sender_created_at_ms),
            ..live.clone()
        };
        assert_eq!(
            store.peer_watch_session_births(&moved).await.unwrap().0,
            moved.sender_created_at_ms
        );
        assert!(
            store
                .session_work("successor")
                .await
                .unwrap()
                .iter()
                .any(|row| row.work_kind == "peer_watch" && row.blocks_trash)
        );
        assert_eq!(
            retarget(live.clone(), "successor").await,
            PeerWatchRetarget::Missing
        );
        store.insert_peer_watch(&live).await.unwrap();
        assert_eq!(
            retarget(live.clone(), "successor").await,
            PeerWatchRetarget::Duplicate
        );
        store.delete_peer_watch(&moved).await.unwrap();
        store.insert_peer_watch(&live).await.unwrap();
        store
            .save_peer_watch_terminal(&live, r#"{"kind":"discard"}"#)
            .await
            .unwrap();
        assert_eq!(
            retarget(live.clone(), "successor").await,
            PeerWatchRetarget::Missing,
            "a settled watch delivers to the old sender first"
        );
        store.delete_peer_watch(&live).await.unwrap();
    }

    async fn check_replaced_birth(store: &Store, old: &PeerWatch) {
        // Change the creation time behind the same id on either backend.
        match store.test_pool() {
            crate::store::fixtures::TestPool::Postgres(pool) => {
                sql::query(
                    "UPDATE sessions SET created_at=created_at + interval '1 second' WHERE id=$1",
                )
                .bind(&old.target)
                .execute(pool)
                .await
                .unwrap();
            }
            crate::store::fixtures::TestPool::Sqlite(pool) => {
                sql::query("UPDATE sessions SET created_at_ms=created_at_ms+1000 WHERE id=$1")
                    .bind(&old.target)
                    .execute(pool)
                    .await
                    .unwrap();
            }
        }
        let (sender, target) = store.peer_watch_session_births(old).await.unwrap();
        assert_eq!(sender, old.sender_created_at_ms);
        assert_eq!(target, old.target_created_at_ms.map(|time| time + 1000));
        store.insert_peer_watch(old).await.unwrap();
        let retained = store
            .peer_watches_before_generation("current")
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(retained.target_created_at_ms, old.target_created_at_ms);
    }

    async fn check_echo_evidence(store: &Store) {
        let cmid = "session-notice:executor:initial:executor";
        store
            .insert_session(&crate::store::fixtures::session("planner"))
            .await
            .unwrap();
        let echo = |seq, kind: &str| crate::model::Envelope {
            session_id: "planner".into(),
            seq,
            event: crate::agent_model::Event::Update {
                update: serde_json::json!({"sessionUpdate": kind}),
            },
            cmid: Some(cmid.into()),
        };
        store
            .upsert_event_batch(
                &[echo(1, "agent_message_chunk")],
                &std::collections::HashMap::new(),
            )
            .await
            .unwrap();
        assert!(!store.has_peer_notice_echo("planner", cmid).await.unwrap());
        store
            .upsert_event_batch(
                &[echo(2, "user_message_chunk")],
                &std::collections::HashMap::new(),
            )
            .await
            .unwrap();
        // A user echo of the reserved prefix without an authoritative Cowboy
        // dispatch (a client message under S1) is not a Controller handoff.
        assert!(!store.has_peer_notice_echo("planner", cmid).await.unwrap());
        let record = |origin: &crate::prompt_origin::DeliveryOrigin| {
            crate::prompt_origin::PromptDispatchRecord {
                session_id: "planner".into(),
                cmid: cmid.into(),
                origin: origin.clone(),
                trigger: origin.clone(),
                dispatched_at_ms: 1,
                undelivered_retired: false,
                dispatch_seq: 0,
            }
        };
        store
            .record_prompt_dispatch(&record(&crate::prompt_origin::DeliveryOrigin::cowboy(
                "session_notice",
            )))
            .await
            .unwrap();
        assert!(store.has_peer_notice_echo("planner", cmid).await.unwrap());
    }
}
