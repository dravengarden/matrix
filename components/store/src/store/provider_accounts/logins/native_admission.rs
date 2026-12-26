//! Current binding checks under the same locks as cancellation and revocation.
use super::{NativeCompletion, Receipt, Registry, Result, StorageBackend, Store};
use crate::store::native_conversation_purges::writers::track_agent_session_id_change_sqlite as track_sq;
use crate::store::observed_sql as sql;

enum BindingUse<'a> {
    Latest,
    Insert(
        &'a crate::model::SessionMeta,
        Option<&'a crate::store::experiments::SessionEnrollmentInput>,
        Option<&'a mut Vec<crate::store::experiments::SessionExperimentAssignmentRecord>>,
    ),
    /// Session id and the exact release persisted on its row. A compatible
    /// later release may differ from the login's own (see `native_generation`).
    Existing(&'a str, &'a str, &'a str),
    /// Existing session snapshot/event carrying a Controller-admitted native
    /// credential donor generation.
    ExistingWithDonor(&'a str, &'a str, &'a str, u64),
    /// Existing session worker launch or turn-boundary prompt admission:
    /// atomically resolves whether the session uses its exact login generation
    /// (`None`) or a strictly newer compatible admitted donor (`Some(effective)`).
    ExistingLaunch(&'a str, &'a str, &'a str),
    TransitionFinish(&'a str, &'a str),
    Transition(&'a str, &'a super::super::transitions::Intent),
    TransitionDispatch(&'a str, &'a super::super::transitions::Intent),
    TransitionCommit(
        &'a str,
        &'a super::super::transitions::Intent,
        &'a super::super::transitions::BindingCommit,
    ),
    TransitionStop(
        &'a str,
        &'a super::super::transitions::Intent,
        &'a super::super::revocation::stops::Evidence,
    ),
}

type BoxedUnitFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>>;
type BoxedAsyncAction<'a> = Box<dyn FnOnce(Option<u64>) -> BoxedUnitFuture<'a> + Send + 'a>;

fn checked_receipt(value: &str, completion: &NativeCompletion) -> Result<(Receipt, i64)> {
    let profile = &completion.profile;
    let receipt: Receipt = serde_json::from_str(value)?;
    anyhow::ensure!(
        !receipt.cancel_requested
            && receipt.dispatch_rejection.is_none()
            && receipt.native_logout.is_none(),
        "login_not_admitted"
    );
    anyhow::ensure!(
        receipt.native_completion.as_ref() == Some(completion)
            && receipt.native_generation == Some(profile.generation),
        "native_completion_scope_mismatch"
    );
    let revision = receipt
        .native_binding_revision
        .ok_or_else(|| anyhow::anyhow!("native_identity_not_bound"))?;
    Ok((receipt, revision))
}

fn check_generation(
    usage: &BindingUse<'_>,
    receipts: &[Receipt],
    completion: &NativeCompletion,
    latest: u64,
) -> Result<()> {
    let profile = &completion.profile;
    let existing = matches!(
        usage,
        BindingUse::Existing(..)
            | BindingUse::ExistingWithDonor(..)
            | BindingUse::ExistingLaunch(..)
            | BindingUse::TransitionFinish(..)
    );
    anyhow::ensure!(
        profile.generation > 0
            && if existing {
                profile.generation <= latest
            } else {
                profile.generation
                    == super::native_selection::effective_generation(
                        receipts,
                        &profile.account_id,
                        &completion.machine_id,
                        latest,
                    )
            },
        "native_generation_superseded"
    );
    Ok(())
}

// An existing login never needs replacement selection. A reported donor
// still needs all matches at that exact generation to detect ambiguity.
macro_rules! admission_receipts {
    ($tx:ident,$owner:ident,$usage:ident,$generation:literal) => {{
        let values: Vec<String> = match $usage {
            BindingUse::Existing(..) | BindingUse::TransitionFinish(..) => Vec::new(),
            BindingUse::ExistingWithDonor(_, _, _, donor) => {
                sql::query_scalar(concat!(
                    "SELECT value FROM provider_login_operations WHERE owner_user_id=$1 AND ",
                    $generation,
                    "=$2"
                ))
                .bind($owner)
                .bind(donor.to_string())
                .fetch_all(&mut *$tx)
                .await?
            }
            _ => {
                sql::query_scalar(
                    "SELECT value FROM provider_login_operations WHERE owner_user_id=$1",
                )
                .bind($owner)
                .fetch_all(&mut *$tx)
                .await?
            }
        };
        values
            .iter()
            .filter_map(|value| serde_json::from_str::<Receipt>(value).ok())
            .collect::<Vec<_>>()
    }};
}

fn existing_binding_target<'a>(
    usage: &'a BindingUse<'a>,
    profile: &'a crate::provider_account::NativeProfileReceipt,
) -> Option<(&'a str, &'a str, &'a str)> {
    match *usage {
        BindingUse::Existing(id, version, digest)
        | BindingUse::ExistingWithDonor(id, version, digest, _)
        | BindingUse::ExistingLaunch(id, version, digest) => Some((id, version, digest)),
        BindingUse::TransitionFinish(_, id) => Some((
            id,
            profile.provider_version.as_str(),
            profile.generation_digest.as_str(),
        )),
        _ => None,
    }
}

fn latest_committed_or_completed_generation(
    receipts: &[Receipt],
    account: &crate::provider_account::ProviderAccountId,
    machine: &str,
    session_generation: u64,
    latest: u64,
) -> u64 {
    let mut best = session_generation;
    for candidate in receipts {
        if candidate.input.account_id != *account || candidate.input.machine_id != machine {
            continue;
        }
        let Some(generation) = candidate.native_generation else {
            continue;
        };
        if generation <= best || generation > latest {
            continue;
        }
        if candidate.native_completion.is_some() || candidate.native_logout.is_some() {
            best = generation;
        }
    }
    best
}

fn resolve_donor_for_usage(
    usage: &BindingUse<'_>,
    receipts: &[Receipt],
    registry: &Registry,
    receipt: &Receipt,
    completion: &NativeCompletion,
    latest: u64,
) -> Result<Option<u64>> {
    let profile = &completion.profile;
    match *usage {
        BindingUse::ExistingWithDonor(_, _, _, donor) => {
            anyhow::ensure!(donor <= latest, "native_donor_incompatible");
            verify_compatible_native_donor(receipts, registry, receipt, completion, donor, false)?;
            Ok(Some(donor))
        }
        BindingUse::ExistingLaunch(_, _, _) => {
            if !crate::provider_account::native_only(&profile.provider_id)
                || crate::account_controls::keeps_conversation_across_sign_ins(&profile.provider_id)
            {
                return Ok(None);
            }
            let target = latest_committed_or_completed_generation(
                receipts,
                &profile.account_id,
                &completion.machine_id,
                profile.generation,
                latest,
            );
            if target == profile.generation {
                Ok(None)
            } else {
                verify_compatible_native_donor(
                    receipts, registry, receipt, completion, target, true,
                )?;
                Ok(Some(target))
            }
        }
        _ => Ok(None),
    }
}

fn verify_compatible_native_donor(
    receipts: &[Receipt],
    registry: &Registry,
    session_receipt: &Receipt,
    session_completion: &NativeCompletion,
    donor_generation: u64,
    allow_pending_code: bool,
) -> Result<()> {
    let profile = &session_completion.profile;
    anyhow::ensure!(
        donor_generation > profile.generation,
        "native_donor_incompatible"
    );
    let mut matching = receipts.iter().filter(|candidate| {
        candidate.input.account_id == profile.account_id
            && candidate.input.machine_id == session_completion.machine_id
            && candidate.native_generation == Some(donor_generation)
            && !super::native_selection::abandoned(candidate)
    });
    let Some(donor_receipt) = matching.next() else {
        anyhow::bail!(if allow_pending_code {
            "native_login_pending"
        } else {
            "native_donor_incompatible"
        });
    };
    anyhow::ensure!(matching.next().is_none(), "native_generation_ambiguous");
    if donor_receipt.native_logout.is_some()
        || donor_receipt.cancel_requested
        || donor_receipt.dispatch_rejection.is_some()
    {
        anyhow::bail!("native_donor_incompatible");
    }
    let (Some(donor_rev), Some(donor_completion)) = (
        donor_receipt.native_binding_revision,
        donor_receipt.native_completion.as_ref(),
    ) else {
        anyhow::bail!(if allow_pending_code {
            "native_login_pending"
        } else {
            "native_donor_incompatible"
        });
    };
    let donor_profile = &donor_completion.profile;
    let fingerprint = donor_profile
        .identity
        .fingerprint(&donor_profile.provider_id)
        .map_err(anyhow::Error::msg)?;
    let donor_admitted = registry.accounts.iter().any(|account| {
        account.admits_binding(donor_rev, registry.revision)
            && account.id == profile.account_id
            && account.provider_id == profile.provider_id
            && account.available()
            && account.identity_fingerprint.as_ref() == Some(&fingerprint)
    });
    anyhow::ensure!(
        donor_admitted
            && donor_completion.machine_id == session_completion.machine_id
            && donor_completion.recipient_fingerprint == session_completion.recipient_fingerprint
            && donor_profile.account_id == profile.account_id
            && donor_profile.provider_id == profile.provider_id
            && donor_profile.generation == donor_generation
            && donor_profile.identity == profile.identity
            && donor_profile.auth_contract_fingerprint == profile.auth_contract_fingerprint
            && donor_receipt.input.method == session_receipt.input.method,
        "native_donor_incompatible"
    );
    Ok(())
}

// Postgres and SQLite insert the same record and enroll it under the caller's
// existing native-binding transaction.
macro_rules! insert_enrolled_native_session {
    ($usage:expr, $profile:expr, $tx:ident, $enroll_fn:path, $created_column:literal, $created_expr:literal, $mirror:path) => {
        if let BindingUse::Insert(m, enrollment, enrolled_out) = $usage {
            sql::query(concat!("INSERT INTO sessions(id,provider,provider_version,provider_generation_digest,provider_auth_generation,provider_behavior,machine_id,workspace_id,workspace_name,workspace_source_path,cwd,title,origin,status,next_seq,system,owner_user_id,execution_binding,provider_account_id,", $created_column, ",required_policy_schema) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,0,$15,$16,$17,$18,", $created_expr, ",(SELECT required_policy_schema FROM session_policy_intents WHERE session_id=$1))"))
                .bind(&m.id).bind(&m.provider).bind(&m.provider_version).bind(&m.provider_generation_digest)
                .bind(i64::try_from($profile.generation)?)
                .bind(m.provider_behavior.as_ref().map(serde_json::to_value).transpose()?)
                .bind(&m.machine_id).bind(m.workspace_id.as_deref()).bind(m.workspace_name.as_deref())
                .bind(m.workspace_source_path.as_deref()).bind(&m.cwd).bind(crate::store::strip_nul_str(&m.title))
                .bind(crate::store::origin_to_str(m.origin)).bind(crate::store::status_to_str(m.status))
                .bind(m.system).bind(crate::store::session_metadata::session_owner_fk(m.owner_user_id.as_deref()))
                .bind(m.execution_binding.as_ref().map(crate::execution_environment::ExecutionBinding::record))
                .bind(m.provider_account_id.as_str()).bind(m.created_at_ms).execute(&mut *$tx).await?;
             $mirror(&mut $tx, &m.id).await?;
            let enrolled = $enroll_fn(&mut $tx, m, enrollment).await?;
            if let Some(slot) = enrolled_out {
                *slot = enrolled;
            }
        }
    };
}

macro_rules! commit_native_transition {
    ($usage:expr,$tx:ident,$owner:expr,$operation:expr,$r:ident,$completion:expr,$profile:ident,$track_root_release:path,$mirror:path) => {{
                    if let BindingUse::TransitionCommit(_, _, commit) = $usage {
                        let stopped: Option<String> = sql::query_scalar("SELECT value FROM provider_session_transition_stops WHERE owner_user_id=$1 AND operation_id=$2")
                            .bind($owner).bind($operation).fetch_optional(&mut *$tx).await?;
                        let evidence: super::super::revocation::stops::Evidence = serde_json::from_str(&stopped.ok_or_else(|| anyhow::anyhow!("transition_stop_unconfirmed"))?)?;
                        evidence.require_transition_stop($operation)?;
                        anyhow::ensure!(evidence.account_id == $r.account_id && evidence.session_id == $r.session_id
                            && evidence.machine_id == $r.machine_id && evidence.recipient_fingerprint == $completion.recipient_fingerprint, "transition_stop_scope_mismatch");
                        let keeps = $profile.account_id == $r.account_id && crate::account_controls::keeps_conversation_across_sign_ins(&$r.provider);
                        if !(keeps && $r.from_digest == $profile.generation_digest) { $track_root_release(&mut $tx, &$r.session_id, None, chrono::Utc::now().timestamp_millis()).await?; }
                        sql::query("UPDATE sessions SET provider_version=$1,provider_generation_digest=$2,provider_auth_generation=$3,provider_behavior=$4,agent_session_id=CASE WHEN $6 AND provider_generation_digest=$2 THEN agent_session_id ELSE NULL END,status='exited' WHERE id=$5")
                            .bind(&$profile.provider_version).bind(&$profile.generation_digest).bind(i64::try_from($profile.generation)?)
                            .bind(serde_json::to_value(&commit.behavior)?).bind(&$r.session_id).bind(keeps).execute(&mut *$tx).await?;
                        $mirror(&mut $tx, &$r.session_id).await?;
                        sql::query("INSERT INTO provider_session_transition_commits(owner_user_id,operation_id,value) VALUES ($1,$2,$3)")
                            .bind($owner).bind($operation).bind(serde_json::to_string(commit)?).execute(&mut *$tx).await?;
                    }
    }};
}

impl Store {
    /// Call only after the exact Broker readmission ACK. The callback checks
    /// the live runtime connection; failure rolls back the finished flag.
    pub async fn finish_native_session_transition(
        &self,
        owner: &str,
        operation: &str,
        admitted: &crate::provider_account::PreparedBinding,
        validate: impl FnOnce() -> Result<()> + Send,
    ) -> Result<()> {
        let intent = self
            .native_session_transition(owner, operation)
            .await?
            .ok_or_else(|| anyhow::anyhow!("transition_not_found"))?;
        let stopped = self
            .native_session_transition_stop(owner, operation)
            .await?
            .and_then(|value| value.tree_exit)
            .ok_or_else(|| anyhow::anyhow!("transition_stop_missing"))?;
        anyhow::ensure!(
            admitted.operation == operation
                && admitted.target == intent.target.profile
                && admitted.stopped == stopped,
            "transition_admission_scope_mismatch"
        );
        anyhow::ensure!(
            self.native_session_transition_commit(owner, operation)
                .await?
                .is_some(),
            "transition_commit_missing"
        );
        if self
            .native_session_transition_finished(owner, operation)
            .await?
        {
            return Ok(());
        }
        self.native_binding_action(
            owner,
            &intent.request.target_login_operation,
            &intent.target,
            BindingUse::TransitionFinish(operation, &intent.request.session_id),
            || std::future::ready(validate()),
        )
        .await
    }
    /// Atomic metadata commit only; the Machine fence remains in place.
    /// Caller supplies behavior from the exact signed target package.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn commit_native_session_transition(
        &self,
        owner: &str,
        operation: &str,
        commit: &super::super::transitions::BindingCommit,
    ) -> Result<()> {
        self.commit_native_session_transition_checked(owner, operation, commit, || Ok(()))
            .await
    }

    /// The Controller rechecks its live connection and trusted package here,
    /// after asynchronous admission reads and before the transaction commits.
    #[allow(dead_code, reason = "public migration remains gated")]
    pub async fn commit_native_session_transition_checked(
        &self,
        owner: &str,
        operation: &str,
        commit: &super::super::transitions::BindingCommit,
        validate: impl FnOnce() -> Result<()> + Send,
    ) -> Result<()> {
        if let Some(old) = self
            .native_session_transition_commit(owner, operation)
            .await?
        {
            anyhow::ensure!(old == *commit, "transition_commit_conflict");
            return Ok(());
        }
        let intent = self
            .native_session_transition(owner, operation)
            .await?
            .ok_or_else(|| anyhow::anyhow!("transition_not_found"))?;
        self.native_binding_action(
            owner,
            &intent.request.target_login_operation,
            &intent.target,
            BindingUse::TransitionCommit(operation, &intent, commit),
            || std::future::ready(validate()),
        )
        .await
    }
    /// Queue one idempotent migration stop under current account, target-login
    /// and original-session admission. The callback checks the live runtime.
    #[allow(dead_code, reason = "public migration remains gated")]
    pub async fn dispatch_native_session_transition_stop<T: Send>(
        &self,
        owner: &str,
        operation: &str,
        enqueue: impl FnOnce(&super::super::transitions::Intent) -> Result<T> + Send,
    ) -> Result<T> {
        let intent = self
            .native_session_transition(owner, operation)
            .await?
            .ok_or_else(|| anyhow::anyhow!("transition_not_found"))?;
        self.native_binding_action(
            owner,
            &intent.request.target_login_operation,
            &intent.target,
            BindingUse::TransitionDispatch(operation, &intent),
            || std::future::ready(enqueue(&intent)),
        )
        .await
    }
    /// Call only after acknowledged quiescence and a fresh Machine tree query.
    /// The predicate must recheck the authenticated query connection under lock.
    #[allow(dead_code, reason = "public migration remains gated")]
    pub async fn record_native_session_transition_stop(
        &self,
        owner: &str,
        operation: &str,
        evidence: &super::super::revocation::stops::Evidence,
        connection_is_current: impl FnOnce() -> bool + Send,
    ) -> Result<()> {
        evidence.require_transition_stop(operation)?;
        if let Some(old) = self
            .native_session_transition_stop(owner, operation)
            .await?
        {
            anyhow::ensure!(old == *evidence, "transition_stop_conflict");
            return Ok(());
        }
        let intent = self
            .native_session_transition(owner, operation)
            .await?
            .ok_or_else(|| anyhow::anyhow!("transition_not_found"))?;
        anyhow::ensure!(
            evidence.account_id == intent.request.account_id
                && evidence.session_id == intent.request.session_id
                && evidence.machine_id == intent.request.machine_id
                && evidence.recipient_fingerprint == intent.target.recipient_fingerprint,
            "transition_stop_scope_mismatch"
        );
        self.native_binding_action(
            owner,
            &intent.request.target_login_operation,
            &intent.target,
            BindingUse::TransitionStop(operation, &intent, evidence),
            || async move {
                anyhow::ensure!(connection_is_current(), "machine_connection_changed");
                Ok(())
            },
        )
        .await
    }
    /// Persist a migration proposal while the target login is freshly admitted.
    /// Exact replay is historical; it must not redispatch any process operation.
    #[allow(dead_code, reason = "public migration remains gated")]
    pub async fn plan_native_session_transition(
        &self,
        owner: &str,
        operation: &str,
        intent: &super::super::transitions::Intent,
    ) -> Result<()> {
        anyhow::ensure!(
            crate::managed_calls::valid_id(operation),
            "invalid_transition_operation"
        );
        intent.validate()?;
        // The transaction repeats this lookup to serialize concurrent claims.
        if let Some(old) = self.native_session_transition(owner, operation).await? {
            anyhow::ensure!(old == *intent, "operation_reused");
            return Ok(());
        }
        self.native_binding_action(
            owner,
            &intent.request.target_login_operation,
            &intent.target,
            BindingUse::Transition(operation, intent),
            || std::future::ready(Ok(())),
        )
        .await
    }
    pub async fn register_native_session_with_projection(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        session: crate::model::SessionMeta,
        project: impl FnOnce(crate::model::SessionMeta) -> Result<()> + Send,
    ) -> Result<()> {
        self.register_native_session_with_projection_and_enrollment(
            owner,
            operation,
            completion,
            session,
            None,
            |meta, _| project(meta),
        )
        .await
    }

    pub async fn register_native_session_with_projection_and_enrollment(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        session: crate::model::SessionMeta,
        enrollment: Option<&crate::store::experiments::SessionEnrollmentInput>,
        project: impl FnOnce(
            crate::model::SessionMeta,
            Vec<crate::store::experiments::SessionExperimentAssignmentRecord>,
        ) -> Result<()>
        + Send,
    ) -> Result<()> {
        let assignments = self
            .insert_native_session_with_enrollment(
                owner, operation, completion, &session, enrollment,
            )
            .await?;
        self.with_native_login_binding(owner, operation, completion, || {
            project(session, assignments)
        })
        .await
    }

    /// Execute one synchronous action against a current native binding. This
    /// is not a worker lease: later revocation needs confirmed runtime cleanup.
    /// The callback must not await or reenter Store; no authorization object is
    /// returned for later reuse. Callers also check their live connection and
    /// the action's own permission before enqueuing any Machine command.
    pub async fn with_native_login_binding<T: Send>(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        action: impl FnOnce() -> Result<T> + Send,
    ) -> Result<T> {
        self.native_binding_action(owner, operation, completion, BindingUse::Latest, || {
            std::future::ready(action())
        })
        .await
    }

    /// Only for bounded transport writes or synchronous projection of an
    /// already committed binding. Hold revocation admission through the action;
    /// neither a queued frame nor a projection proves remote completion.
    pub async fn with_native_session_binding<
        T: Send,
        F: std::future::Future<Output = Result<T>> + Send,
    >(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        session: &str,
        action: impl FnOnce() -> F + Send,
    ) -> Result<T> {
        self.native_binding_action(
            owner,
            operation,
            completion,
            BindingUse::Existing(
                session,
                &completion.profile.provider_version,
                &completion.profile.generation_digest,
            ),
            action,
        )
        .await
    }

    /// Admit runtime traffic for a session pinned to `version`/`digest`, which
    /// registration accepted as the login's release or a compatible later one.
    pub async fn with_native_session_release_binding<
        T: Send,
        F: std::future::Future<Output = Result<T>> + Send,
    >(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        session: &crate::model::SessionMeta,
        action: impl FnOnce() -> F + Send,
    ) -> Result<T> {
        self.native_binding_action(
            owner,
            operation,
            completion,
            BindingUse::Existing(
                &session.id,
                &session.provider_version,
                &session.provider_generation_digest,
            ),
            action,
        )
        .await
    }

    /// Admit a worker snapshot or event for an existing native session,
    /// verifying any reported `credential_auth_generation` donor inside the
    /// same transaction against the committed login registry.
    pub async fn with_native_session_snapshot_binding<
        T: Send,
        F: std::future::Future<Output = Result<T>> + Send,
    >(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        session: &crate::model::SessionMeta,
        credential_auth_generation: Option<u64>,
        action: impl FnOnce() -> F + Send,
    ) -> Result<T> {
        let usage = match credential_auth_generation {
            Some(donor) => BindingUse::ExistingWithDonor(
                &session.id,
                &session.provider_version,
                &session.provider_generation_digest,
                donor,
            ),
            None => BindingUse::Existing(
                &session.id,
                &session.provider_version,
                &session.provider_generation_digest,
            ),
        };
        self.native_binding_action(owner, operation, completion, usage, action)
            .await
    }

    /// Admit a native worker launch or turn-boundary prompt, atomically
    /// resolving inside the DB transaction whether the session uses its exact
    /// login generation (`None`) or a compatible strictly newer admitted donor
    /// (`Some(effective)`).
    pub async fn with_native_session_launch_binding<
        T: Send,
        F: std::future::Future<Output = Result<T>> + Send,
    >(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        session: &crate::model::SessionMeta,
        action: impl FnOnce(Option<u64>) -> F + Send,
    ) -> Result<T> {
        self.native_binding_action_with_donor(
            owner,
            operation,
            completion,
            BindingUse::ExistingLaunch(
                &session.id,
                &session.provider_version,
                &session.provider_generation_digest,
            ),
            action,
        )
        .await
    }

    /// Persist before projecting into Hub or starting a worker. Revocation
    /// captures the row under the same owner lock, including after a crash.
    #[allow(dead_code, reason = "named session admission remains rollout gated")]
    pub async fn insert_native_session(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        session: &crate::model::SessionMeta,
    ) -> Result<()> {
        self.insert_native_session_with_enrollment(owner, operation, completion, session, None)
            .await
            .map(|_| ())
    }

    pub async fn insert_native_session_with_enrollment(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        session: &crate::model::SessionMeta,
        enrollment: Option<&crate::store::experiments::SessionEnrollmentInput>,
    ) -> Result<Vec<crate::store::experiments::SessionExperimentAssignmentRecord>> {
        let profile = &completion.profile;
        anyhow::ensure!(
            session.owner_user_id.as_deref() == Some(owner)
                && session.provider_account_id == profile.account_id
                && session.machine_id == completion.machine_id
                && session.provider == profile.provider_id
                // The release may differ from the one used to sign in when its
                // authentication contract matches; registration resolves that
                // and the Machine verifies it before launch.
                && !session.provider_version.is_empty()
                && !session.provider_generation_digest.is_empty()
                && session.provider_auth_generation == Some(profile.generation)
                && session.status == crate::agent_model::Status::Starting,
            "native_session_scope_mismatch"
        );
        let mut enrolled = Vec::new();
        self.native_binding_action(
            owner,
            operation,
            completion,
            BindingUse::Insert(session, enrollment, Some(&mut enrolled)),
            || std::future::ready(Ok(())),
        )
        .await?;
        Ok(enrolled)
    }

    async fn native_binding_action<T: Send, F: std::future::Future<Output = Result<T>> + Send>(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        usage: BindingUse<'_>,
        action: impl FnOnce() -> F + Send,
    ) -> Result<T> {
        self.native_binding_action_with_donor(owner, operation, completion, usage, |_| action())
            .await
    }

    async fn native_binding_action_with_donor<
        T: Send,
        F: std::future::Future<Output = Result<T>> + Send,
    >(
        &self,
        owner: &str,
        operation: &str,
        completion: &NativeCompletion,
        usage: BindingUse<'_>,
        action: impl FnOnce(Option<u64>) -> F + Send,
    ) -> Result<T> {
        let mut out: Option<T> = None;
        let slot = &mut out;
        self.native_binding_action_inner(
            owner,
            operation,
            completion,
            usage,
            Box::new(move |donor| {
                let fut = action(donor);
                Box::pin(async move {
                    *slot = Some(fut.await?);
                    Ok(())
                })
            }),
        )
        .await?;
        Ok(out.expect("native_binding_action completed without producing output"))
    }

    #[allow(clippy::too_many_lines)] // Keep both backends in one ordered admission transaction.
    async fn native_binding_action_inner<'a>(
        &'a self,
        owner: &'a str,
        operation: &'a str,
        completion: &'a NativeCompletion,
        usage: BindingUse<'a>,
        action: BoxedAsyncAction<'a>,
    ) -> Result<()> {
        let profile = &completion.profile;
        anyhow::ensure!(!profile.account_id.is_default(), "native_account_required");
        let fingerprint = profile
            .identity
            .fingerprint(&profile.provider_id)
            .map_err(anyhow::Error::msg)?;
        if let StorageBackend::Sqlite(db) = &self.backend
            && matches!(
                usage,
                BindingUse::Existing(..) | BindingUse::ExistingWithDonor(..)
            )
        {
            return sqlite_existing(&db.pool, owner, operation, completion, usage, action).await;
        }
        {
            let mut tx = sql::begin(&self.sqlite().pool).await?;
            let locked = sqlite_observe::query_origin("provider_accounts::native_admission", sql::query("UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1")
            .bind(owner).execute(&mut *tx)).await?;
            anyhow::ensure!(locked.rows_affected() == 1, "account_unavailable");
            if let BindingUse::TransitionCommit(operation, _, commit) = usage {
                let old: Option<String> = sql::query_scalar("SELECT value FROM provider_session_transition_commits WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(operation).fetch_optional(&mut *tx).await?;
                if let Some(old) = old {
                    anyhow::ensure!(
                        serde_json::from_str::<super::super::transitions::BindingCommit>(&old)?
                            == *commit,
                        "transition_commit_conflict"
                    );
                    let result = action(None).await?;
                    sql::commit(tx).await?;
                    return Ok(result);
                }
            }
            if let BindingUse::Transition(operation, intent) = usage {
                let old: Option<String> = sql::query_scalar("SELECT value FROM provider_session_transitions WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(operation).fetch_optional(&mut *tx).await?;
                if let Some(old) = old {
                    anyhow::ensure!(
                        serde_json::from_str::<super::super::transitions::Intent>(&old)? == *intent,
                        "operation_reused"
                    );
                    let result = action(None).await?;
                    sql::commit(tx).await?;
                    return Ok(result);
                }
            }
            let value: String = sql::query_scalar("SELECT value FROM provider_login_operations WHERE owner_user_id=$1 AND operation_id=$2")
            .bind(owner).bind(operation).fetch_one(&mut *tx).await?;
            let (receipt, revision) = checked_receipt(&value, completion)?;
            let generation: i64 = sql::query_scalar("SELECT generation FROM provider_native_generations WHERE owner_user_id=$1 AND account_id=$2 AND machine_id=$3")
            .bind(owner).bind(profile.account_id.as_str()).bind(&completion.machine_id).fetch_one(&mut *tx).await?;
            let latest = u64::try_from(generation)?;
            // New sessions use the effective generation: abandoned newer
            // replacements (cancelled or refused, never completed) do not
            // supersede the previous working login; pending ones still do.
            let receipts = admission_receipts!(
                tx,
                owner,
                usage,
                "CAST(json_extract(value, '$.native_generation') AS TEXT)"
            );
            check_generation(&usage, &receipts, completion, latest)?;
            let machine = sql::query(
                "UPDATE machines SET encryption_public_key=encryption_public_key WHERE id=$1 AND \
            revoked_at_ms IS NULL",
            )
            .bind(&completion.machine_id)
            .execute(&mut *tx)
            .await?;
            anyhow::ensure!(machine.rows_affected() == 1, "machine_unavailable");
            let recipient: Option<String> =
                sql::query_scalar("SELECT encryption_public_key FROM machines WHERE id=$1")
                    .bind(&completion.machine_id)
                    .fetch_one(&mut *tx)
                    .await?;
            anyhow::ensure!(
                recipient
                    .as_ref()
                    .is_some_and(|key| crate::digest::hex_sha256(key.as_bytes())
                        == completion.recipient_fingerprint),
                "machine_enrollment_changed"
            );
            let value: String = sql::query_scalar(
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
            )
            .bind(owner)
            .fetch_one(&mut *tx)
            .await?;
            let registry: Registry = serde_json::from_str(&value)?;
            anyhow::ensure!(
                registry.accounts.iter().any(|account| account
                    .admits_binding(revision, registry.revision)
                    && account.id == profile.account_id
                    && account.provider_id == profile.provider_id
                    && account.available()
                    && account.identity_fingerprint.as_ref() == Some(&fingerprint)),
                "native_binding_changed"
            );
            let resolved_donor = resolve_donor_for_usage(
                &usage, &receipts, &registry, &receipt, completion, latest,
            )?;
            if let Some((id, version, digest)) = existing_binding_target(&usage, profile) {
                // Lock the exact persisted binding, including against concurrent
                // deletion or edits. A Hub snapshot alone cannot authorize reuse.
                let row = sql::query("UPDATE sessions SET id=id WHERE id=$1 AND COALESCE(owner_user_id,CASE WHEN required_policy_schema=1 THEN 'local' END)=$2 AND provider_account_id=$3 AND machine_id=$4 AND provider=$5 AND provider_version=$6 AND provider_generation_digest=$7 AND provider_auth_generation=$8")
                .bind(id).bind(owner).bind(profile.account_id.as_str()).bind(&completion.machine_id)
                .bind(&profile.provider_id).bind(version).bind(digest)
                .bind(i64::try_from(profile.generation)?).execute(&mut *tx).await?;
                anyhow::ensure!(row.rows_affected() == 1, "native_session_binding_changed");
            }
            if let BindingUse::TransitionFinish(transition, id) = usage {
                let changed = sql::query("UPDATE provider_session_transitions SET finished=TRUE WHERE owner_user_id=$1 AND operation_id=$2 AND session_id=$3 AND EXISTS (SELECT 1 FROM provider_session_transition_commits c WHERE c.owner_user_id=$1 AND c.operation_id=$2)")
                .bind(owner).bind(transition).bind(id).execute(&mut *tx).await?;
                anyhow::ensure!(changed.rows_affected() == 1, "transition_commit_missing");
            }
            if let BindingUse::Transition(operation, intent)
            | BindingUse::TransitionStop(operation, intent, _)
            | BindingUse::TransitionDispatch(operation, intent)
            | BindingUse::TransitionCommit(operation, intent, _) = usage
            {
                let r = &intent.request;
                let row = sql::query("UPDATE sessions SET id=id WHERE id=$1 AND COALESCE(owner_user_id,CASE WHEN required_policy_schema=1 THEN 'local' END)=$2 AND provider_account_id=$3 AND machine_id=$4 AND provider=$5 AND provider_version=$6 AND provider_generation_digest=$7 AND provider_auth_generation=$8")
                .bind(&r.session_id).bind(owner).bind(r.account_id.as_str()).bind(&r.machine_id)
                .bind(&r.provider).bind(&r.from_version).bind(&r.from_digest)
                .bind(i64::try_from(r.from_generation)?).execute(&mut *tx).await?;
                anyhow::ensure!(row.rows_affected() == 1, "native_session_binding_changed");
                if matches!(
                    usage,
                    BindingUse::TransitionStop(..)
                        | BindingUse::TransitionDispatch(..)
                        | BindingUse::TransitionCommit(..)
                ) {
                    let current: (String, bool) = sql::query_as("SELECT value,finished FROM provider_session_transitions WHERE owner_user_id=$1 AND operation_id=$2")
                    .bind(owner).bind(operation).fetch_one(&mut *tx).await?;
                    anyhow::ensure!(
                        !current.1
                            && serde_json::from_str::<super::super::transitions::Intent>(
                                &current.0
                            )? == *intent,
                        "transition_changed"
                    );
                    commit_native_transition!(
                        usage,
                        tx,
                        owner,
                        operation,
                        r,
                        completion,
                        profile,
                        track_sq,
                        crate::store::session_agents::mirror_sqlite
                    );
                    if let BindingUse::TransitionStop(_, _, evidence) = usage {
                        let old: Option<String> = sql::query_scalar("SELECT value FROM provider_session_transition_stops WHERE owner_user_id=$1 AND operation_id=$2").bind(owner).bind(operation).fetch_optional(&mut *tx).await?;
                        if let Some(old) = old {
                            anyhow::ensure!(
                                serde_json::from_str::<super::super::revocation::stops::Evidence>(
                                    &old
                                )? == *evidence,
                                "transition_stop_conflict"
                            );
                        } else {
                            sql::query("INSERT INTO provider_session_transition_stops(owner_user_id,operation_id,value) VALUES ($1,$2,$3)").bind(owner).bind(operation).bind(serde_json::to_string(evidence)?).execute(&mut *tx).await?;
                        }
                    }
                } else {
                    sql::query("INSERT INTO provider_session_transitions(owner_user_id,operation_id,session_id,value) VALUES ($1,$2,$3,$4)")
                    .bind(owner).bind(operation).bind(&r.session_id).bind(serde_json::to_string(intent)?)
                    .execute(&mut *tx).await?;
                }
            }
            insert_enrolled_native_session!(
                usage,
                profile,
                tx,
                crate::store::experiments::enroll_session_in_tx_sqlite,
                "created_at_ms",
                "COALESCE($19, CAST(strftime('%s', 'now') AS INTEGER) * 1000)",
                crate::store::session_agents::mirror_sqlite
            );
            let result = action(resolved_donor).await?;
            sql::commit(tx).await?;
            result
        };
        Ok(())
    }
}

async fn sqlite_existing(
    pool: &sqlx::SqlitePool,
    owner: &str,
    operation: &str,
    completion: &NativeCompletion,
    usage: BindingUse<'_>,
    action: BoxedAsyncAction<'_>,
) -> Result<()> {
    const ORIGIN: &str = "provider_accounts::native_admission";
    let profile = &completion.profile;
    let fingerprint = profile
        .identity
        .fingerprint(&profile.provider_id)
        .map_err(anyhow::Error::msg)?;
    let (id, version, digest) = existing_binding_target(&usage, profile).expect("existing binding");
    let mut retry = false;
    loop {
        let mut tx = if retry {
            sql::immediate(pool, ORIGIN).await?
        } else {
            sql::begin(pool).await?
        };
        let row:Option<(String,i64,Option<String>,String,bool)>=sql::query_as(
            "SELECT l.value,g.generation,m.encryption_public_key,r.value,
                EXISTS(SELECT 1 FROM sessions WHERE id=$5 AND COALESCE(owner_user_id,CASE WHEN required_policy_schema=1 THEN 'local' END)=$1 AND provider_account_id=$3 AND machine_id=$4 AND provider=$6 AND provider_version=$7 AND provider_generation_digest=$8 AND provider_auth_generation=$9)
             FROM provider_login_operations l
             JOIN provider_native_generations g ON g.owner_user_id=l.owner_user_id AND g.account_id=$3 AND g.machine_id=$4
             JOIN provider_account_registries r ON r.owner_user_id=l.owner_user_id
             LEFT JOIN machines m ON m.id=$4 AND m.revoked_at_ms IS NULL
             WHERE l.owner_user_id=$1 AND l.operation_id=$2"
        ).bind(owner).bind(operation).bind(profile.account_id.as_str()).bind(&completion.machine_id)
        .bind(id).bind(&profile.provider_id).bind(version).bind(digest).bind(i64::try_from(profile.generation)?)
        .fetch_optional(&mut *tx).await?;
        let (value, generation, key, registry, bound) =
            row.ok_or_else(|| anyhow::anyhow!("account_unavailable"))?;
        let (receipt, revision) = checked_receipt(&value, completion)?;
        let latest = u64::try_from(generation)?;
        let receipts = admission_receipts!(
            tx,
            owner,
            usage,
            "CAST(json_extract(value, '$.native_generation') AS TEXT)"
        );
        check_generation(&usage, &receipts, completion, latest)?;
        let key = key.ok_or_else(|| anyhow::anyhow!("machine_unavailable"))?;
        anyhow::ensure!(
            crate::digest::hex_sha256(key.as_bytes()) == completion.recipient_fingerprint,
            "machine_enrollment_changed"
        );
        let registry: Registry = serde_json::from_str(&registry)?;
        anyhow::ensure!(
            registry.accounts.iter().any(|account| account
                .admits_binding(revision, registry.revision)
                && account.id == profile.account_id
                && account.provider_id == profile.provider_id
                && account.available()
                && account.identity_fingerprint.as_ref() == Some(&fingerprint)),
            "native_binding_changed"
        );
        let donor =
            resolve_donor_for_usage(&usage, &receipts, &registry, &receipt, completion, latest)?;
        anyhow::ensure!(bound, "native_session_binding_changed");
        if !retry && !super::super::portable::promote_snapshot(&mut tx, ORIGIN).await? {
            sql::rollback(tx).await?;
            retry = true;
            continue;
        }
        action(donor).await?;
        sql::commit(tx).await?;
        return Ok(());
    }
}
