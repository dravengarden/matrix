//! Writes once the Home ledger has the preferences, and the move there.
use super::{
    PreferenceChange, PreferenceResult, SKILLS_SCOPE, known_commit, person_only_scope,
    rows::{Approval, Audit, Command, Domain, Owed, PreferenceTables, Reply, Write},
    rules::{Authority, Decided, decide},
    source::{Home, MARK, MOVED, MOVING, Part, PreferenceCommands, Source, ledger_has_them, main},
};
use crate::{
    actor_ledger::{Ledger, WriteClass},
    ledger_format,
    store::{
        StorageBackend, Store, observed_sql as sql,
        portolan::{self, Admission, BlueprintCommit},
    },
};
use anyhow::{Context as _, Result, bail, ensure};
use std::{path::Path, sync::Arc};

/// Another writer can only be a request whose caller has gone.
const ATTEMPTS: usize = 3;

/// One checked request to change preferences.
#[derive(Clone, Copy)]
pub(super) struct Request<'a> {
    pub owner: &'a str,
    pub operation: &'a str,
    pub change: &'a PreferenceChange,
    /// Digest of `change`.
    pub hash: &'a str,
    pub agent_session: Option<&'a str>,
    pub commit: Option<BlueprintCommit<'a>>,
    pub authority: Authority,
}

impl Request<'_> {
    fn write(&self, owed: Option<Owed>) -> Command {
        Command::Write(Box::new(Write {
            operation: self.operation.into(),
            request_hash: self.hash.into(),
            change: self.change.clone(),
            authority: self.authority,
            owed,
        }))
    }
}

impl Store {
    /// `update_preferences_as` for preferences in the ledger. The owner's
    /// actor decides again on what is stored at its commit.
    pub(super) async fn update_in_home(
        &self,
        home: &Home,
        barrier: &Admission,
        request: Request<'_>,
    ) -> Result<PreferenceResult> {
        let Request {
            owner,
            operation,
            change,
            agent_session,
            commit,
            ..
        } = request;
        for _ in 0..ATTEMPTS {
            self.settle_preferences(barrier).await?;
            if let Some((hash, result)) = home.operation(owner, operation).await? {
                if agent_session.is_some() && person_only_scope(&change.scope) {
                    return Ok(PreferenceResult::Invalid("owner_only_preference"));
                }
                let known = match commit {
                    Some(commit) => main!(self, db, {
                        known_commit!(&db.pool, owner, operation, agent_session, commit)
                    }),
                    None => true,
                };
                return Ok(if known && hash == request.hash {
                    PreferenceResult::Applied(serde_json::from_str(&result)?)
                } else {
                    PreferenceResult::Invalid("operation_reused")
                });
            }
            let stored = home.document(owner, &change.scope, Part::Value).await?;
            let (next, privileged) =
                match decide(stored.flatten().as_deref(), change, request.authority)? {
                    Decided::Answer(answer) => return Ok(answer),
                    Decided::Store { next, privileged } => (next, privileged),
                };
            let projection = if request.authority.capture {
                portolan::project(&next)?.or_else(|| {
                    (change.scope == SKILLS_SCOPE)
                        .then(|| portolan::tombstone("preferences", "skills"))
                })
            } else {
                None
            };
            let reply = if privileged || projection.is_some() {
                self.write_with_main(home, request, privileged, projection)
                    .await?
            } else {
                home.command(owner, request.write(None)).await?
            };
            match reply {
                Reply::Stored(stored) => {
                    if request.authority.capture {
                        self.portolan.notify.notify_one();
                    }
                    return Ok(PreferenceResult::Applied(stored));
                }
                Reply::Stale => {}
                Reply::Settled | Reply::Unchanged => {
                    bail!("unexpected answer of the preference actor")
                }
            }
        }
        bail!("the preferences keep changing")
    }

    /// Prepare the rows of the main Store, let the ledger commit decide, and
    /// only then commit them. The ledger carries them in between.
    async fn write_with_main(
        &self,
        home: &Home,
        request: Request<'_>,
        privileged: bool,
        projection: Option<String>,
    ) -> Result<Reply> {
        let Request {
            owner,
            operation,
            commit,
            agent_session,
            ..
        } = request;
        let reply = main!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            // Take the write lock before the first read.
            let marked = sql::query(
                "UPDATE user_preference_owners SET revision=revision WHERE owner_user_id=$1",
            )
            .bind(MARK)
            .execute(&mut *tx)
            .await?;
            ensure!(marked.rows_affected() == 1, "the preferences are not moved");
            let mut owed = Owed::default();
            if privileged {
                let commit = commit.context("missing confirmation")?;
                db.confirm_step_up(&mut tx, owner, operation, commit)
                    .await?;
                owed.approval = Some(
                    sql::query_as::<_, Approval>(
                        "SELECT proof_id,digest FROM portolan_approvals WHERE owner_id=$1 AND operation_id=$2",
                    )
                    .bind(owner)
                    .bind(operation)
                    .fetch_one(&mut *tx)
                    .await?,
                );
            }
            if let Some(projection) = projection {
                let edit = portolan::Edit {
                    owner,
                    operation,
                    digest: commit.map_or(request.hash, |commit| commit.digest),
                    agent_session,
                    base: commit
                        .filter(|_| !request.authority.card)
                        .map(|commit| commit.base),
                    projection,
                    privileged,
                };
                db.append_portolan(&mut tx, edit).await?;
                owed.audit = Some(
                    sql::query_as::<_, Audit>(
                        "SELECT digest,actor,privileged,accepted_ms,projection,proof_id \
                         FROM portolan_audit WHERE owner_id=$1 AND operation_id=$2",
                    )
                    .bind(owner)
                    .bind(operation)
                    .fetch_one(&mut *tx)
                    .await?,
                );
            }
            if privileged {
                portolan::authorization::request()
                    .context("missing authorization")?
                    .check(owner, true)?;
            }
            let reply = home.command(owner, request.write(Some(owed))).await?;
            if !matches!(reply, Reply::Stored(_)) {
                return Ok(reply);
            }
            #[cfg(any(test, feature = "test-support"))]
            super::faults::hit("before the main commit")?;
            sql::commit(tx).await?;
            reply
        });
        let done = Command::Settled {
            operation: operation.into(),
        };
        if let Err(error) = home.command(owner, done).await {
            // The next write or start does it.
            tracing::warn!(%error, "a settled preference change stays open");
        }
        Ok(reply)
    }

    /// Write what earlier changes still owe the main Store. Repeating it
    /// changes nothing.
    pub(super) async fn settle_preferences(&self, _barrier: &Admission) -> Result<()> {
        let Source::Home(home) = self.place().current().await else {
            return Ok(());
        };
        for (owner, operation, owed) in home.owed().await? {
            main!(self, db, {
                let mut tx = sql::begin(&db.pool).await?;
                sql::query(
                    "UPDATE user_preference_owners SET revision=revision WHERE owner_user_id=$1",
                )
                .bind(MARK)
                .execute(&mut *tx)
                .await?;
                if let Some(Approval { proof_id, digest }) = &owed.approval {
                    sql::query(
                        "INSERT INTO portolan_approvals(proof_id,owner_id,operation_id,digest) \
                         VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING",
                    )
                    .bind(proof_id)
                    .bind(&owner)
                    .bind(&operation)
                    .bind(digest)
                    .execute(&mut *tx)
                    .await?;
                }
                let recorded: Option<i64> = sql::query_scalar(
                    "SELECT revision FROM portolan_audit WHERE owner_id=$1 AND operation_id=$2",
                )
                .bind(&owner)
                .bind(&operation)
                .fetch_optional(&mut *tx)
                .await?;
                if let Some(audit) = owed.audit.as_ref().filter(|_| recorded.is_none()) {
                    // Its first number may have gone to another change since.
                    let revision: i64 = sql::query_scalar(
                        "INSERT INTO portolan_watermark(singleton,accepted) VALUES (1,1) \
                         ON CONFLICT(singleton) DO UPDATE SET accepted=portolan_watermark.accepted+1 \
                         RETURNING accepted",
                    )
                    .fetch_one(&mut *tx)
                    .await?;
                    sql::query(
                        "INSERT INTO portolan_audit \
                         (revision,owner_id,operation_id,digest,actor,privileged,accepted_ms,projection,proof_id) \
                         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)",
                    )
                    .bind(revision)
                    .bind(&owner)
                    .bind(&operation)
                    .bind(&audit.digest)
                    .bind(&audit.actor)
                    .bind(audit.privileged)
                    .bind(audit.accepted_ms)
                    .bind(&audit.projection)
                    .bind(audit.proof_id.as_deref())
                    .execute(&mut *tx)
                    .await?;
                    sql::query("INSERT INTO portolan_outbox(revision) VALUES($1)")
                        .bind(revision)
                        .execute(&mut *tx)
                        .await?;
                }
                sql::commit(tx).await?;
            });
            if home.is_connected() {
                home.command(&owner, Command::Settled { operation }).await?;
            }
        }
        Ok(())
    }

    /// Whether this release and this host allow the move at all.
    // Always false while nothing is written.
    #[allow(clippy::absurd_extreme_comparisons)]
    pub(super) fn preferences_can_move(floor: &Path) -> bool {
        ledger_format::WRITER >= ledger_format::PREFERENCES
            && ledger_format::reader_floor(floor) >= ledger_format::PREFERENCES
    }

    /// Move the preferences of all owners into the ledger of the open Home.
    /// One way; a failure leaves them in the main Store, and it can be
    /// repeated. Does nothing if they are already there. Refused until the
    /// host refuses every release that cannot find them there.
    pub(super) async fn move_preferences(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        commands: Arc<dyn PreferenceCommands>,
    ) -> Result<()> {
        self.move_preferences_as(home, ledger, floor, commands, ledger_format::WRITER)
            .await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like the move at a start.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_preferences_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        commands: Arc<dyn PreferenceCommands>,
    ) -> Result<()> {
        self.move_preferences_as(home, ledger, floor, commands, ledger_format::PREFERENCES)
            .await
    }

    async fn move_preferences_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        commands: Arc<dyn PreferenceCommands>,
        writer: u32,
    ) -> Result<()> {
        const FORMAT: u32 = ledger_format::PREFERENCES;
        ensure!(
            writer >= FORMAT && ledger_format::reader_floor(floor) >= FORMAT,
            "rollback_release_unverified"
        );
        // No write runs, and no new read starts, until the place is known.
        let _barrier = self.portolan.admit().await?;
        let mut place = self.place().hold().await;
        match &*place {
            Source::Main => {}
            Source::Home(_) => return Ok(()),
            Source::Lost(reason) => bail!("preferences unavailable: {reason}"),
        }
        let install = ledger.clone();
        tokio::task::spawn_blocking(move || install.install_core::<PreferenceTables>()).await??;
        self.set_preference_mark(Some(MOVING)).await?;
        let failure = self.import_preferences(ledger, floor, writer).await.err();
        let file = home.to_owned();
        let has_them = tokio::task::spawn_blocking(move || ledger_has_them(&file)).await?;
        match (has_them, failure) {
            (Ok(true), failure) => {
                if let Some(error) = failure {
                    tracing::warn!(%error, "the preferences moved, but the answer was lost");
                }
                let moved = Home::new(home);
                moved.connect(commands)?;
                *place = Source::Home(Arc::new(moved));
                self.set_preference_mark(Some(MOVED)).await
            }
            (Ok(false), failure) => {
                self.set_preference_mark(None).await?;
                Err(failure.context("the move left no trace")?)
            }
            (Err(error), _) => {
                *place = Source::Lost(format!("{error:#}").into());
                Err(error)
            }
        }
    }

    async fn import_preferences(&self, ledger: &Ledger, floor: &Path, writer: u32) -> Result<()> {
        #[cfg(any(test, feature = "test-support"))]
        super::faults::hit("after the mark")?;
        let mut domain = main!(self, db, {
            Domain {
                documents: sql::query_as("SELECT owner_user_id,scope,value FROM user_preferences")
                    .fetch_all(&db.pool)
                    .await?,
                operations: sql::query_as(
                    "SELECT owner_user_id,operation_id,request_hash,result FROM user_preference_operations",
                )
                .fetch_all(&db.pool)
                .await?,
            }
        });
        domain.sort();
        #[cfg(any(test, feature = "test-support"))]
        super::faults::hit("before the ledger commit")?;
        let (floor, at_ms) = (floor.to_owned(), chrono::Utc::now().timestamp_millis());
        ledger
            .core::<PreferenceTables, _>(WriteClass::Control, move |tx| {
                domain.import(tx, at_ms)?;
                ledger_format::mark_as(tx, &floor, ledger_format::PREFERENCES, writer)?;
                #[cfg(any(test, feature = "test-support"))]
                super::faults::hit("inside the ledger commit")?;
                Ok(())
            })
            .await?;
        #[cfg(any(test, feature = "test-support"))]
        super::faults::hit("after the ledger commit")?;
        Ok(())
    }
}
