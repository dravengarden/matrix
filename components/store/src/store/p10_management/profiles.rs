//! Versioned Portolan B management profile persistence and immutable revision
//! bindings (`p10_management_profiles`, `p10_profile_bindings`, `req-v2a108`).

use super::types::{
    NewP10ProfileBinding, P10BindingTargetKind, P10CurrentTargetBinding,
    P10ManagementProfileRecord, P10ProfileBindingRecord, P10ProfileDependency, P10ProfileKind,
    P10ProfileWriteOutcome, PutP10ManagementProfile, compute_profile_payload_digest,
    is_lower_hex64, normalize_dependencies, portolan_profile_projection, valid_id, valid_slug,
};
use crate::digest::hex_sha256;
use crate::store::{
    Store, observed_sql as sql,
    portolan::{BlueprintCommit, Edit},
};
use anyhow::{Context as _, Result, ensure};

const PROFILE_COLS: &str = "owner_user_id,kind,slug,revision,payload_json,dependencies_json,\
    payload_digest,archived,actor_id,created_at_ms,operation_id";
const BINDING_COLS: &str = "owner_user_id,target_kind,target_id,target_revision,\
    profile_kind,profile_slug,profile_revision,payload_digest,created_at_ms";

#[derive(sqlx::FromRow)]
struct ProfileRow {
    owner_user_id: String,
    kind: String,
    slug: String,
    revision: i64,
    payload_json: String,
    dependencies_json: String,
    payload_digest: String,
    archived: bool,
    actor_id: String,
    created_at_ms: i64,
    operation_id: String,
}

impl ProfileRow {
    fn into_record(self) -> Result<P10ManagementProfileRecord> {
        let dependencies: Vec<P10ProfileDependency> =
            serde_json::from_str(&self.dependencies_json)?;
        Ok(P10ManagementProfileRecord {
            owner_user_id: self.owner_user_id,
            kind: P10ProfileKind::parse(&self.kind)?,
            slug: self.slug,
            revision: self.revision,
            payload_json: self.payload_json,
            dependencies,
            payload_digest: self.payload_digest,
            archived: self.archived,
            actor_id: self.actor_id,
            created_at_ms: self.created_at_ms,
            operation_id: self.operation_id,
        })
    }
}

#[derive(sqlx::FromRow)]
struct BindingRow {
    owner_user_id: String,
    target_kind: String,
    target_id: String,
    target_revision: i64,
    profile_kind: String,
    profile_slug: String,
    profile_revision: i64,
    payload_digest: String,
    created_at_ms: i64,
}

impl BindingRow {
    fn into_record(self) -> Result<P10ProfileBindingRecord> {
        Ok(P10ProfileBindingRecord {
            owner_user_id: self.owner_user_id,
            target_kind: P10BindingTargetKind::parse(&self.target_kind)?,
            target_id: self.target_id,
            target_revision: self.target_revision,
            profile_kind: P10ProfileKind::parse(&self.profile_kind)?,
            profile_slug: self.profile_slug,
            profile_revision: self.profile_revision,
            payload_digest: self.payload_digest,
            created_at_ms: self.created_at_ms,
        })
    }
}

/// The newest revision of each profile that is not archived, for the Portolan baseline.
pub(in crate::store) const CURRENT_PROFILES: &str = "SELECT p.owner_user_id, p.kind, p.slug, p.payload_json, p.dependencies_json \
                     FROM p10_management_profiles p \
                     WHERE NOT p.archived \
                       AND NOT EXISTS ( \
                         SELECT 1 FROM p10_management_profiles n \
                         WHERE n.owner_user_id = p.owner_user_id AND n.kind = p.kind \
                           AND n.slug = p.slug AND n.revision > p.revision \
                       ) \
                     ORDER BY p.owner_user_id, p.kind, p.slug";

macro_rules! read_backend {
    ($store:expr, $db:ident, $body:expr) => {{
        let $db = $store.sqlite();
        $body
    }};
}

macro_rules! check_profile_dependencies_tx {
    ($tx:expr, $owner:expr, $self_kind:expr, $self_slug:expr, $deps:expr) => {{
        for dep in $deps {
            ensure!(
                !(dep.kind == $self_kind && dep.slug.as_str() == $self_slug.as_str()),
                "cyclic_dependency"
            );
            let head: Option<(i64, bool)> = sql::query_as(
                "SELECT revision, archived FROM p10_management_profiles \
                 WHERE owner_user_id=$1 AND kind=$2 AND slug=$3 \
                 ORDER BY revision DESC LIMIT 1",
            )
            .bind($owner)
            .bind(dep.kind.as_str())
            .bind(&dep.slug)
            .fetch_optional(&mut *$tx)
            .await?;
            let Some((rev, archived)) = head else {
                anyhow::bail!("dependency_not_found");
            };
            ensure!(!archived && rev == dep.revision, "dependency_drift");
        }
    }};
}

macro_rules! ensure_profile_unreferenced_tx {
    ($tx:expr, $owner:expr, $kind:expr, $slug:expr) => {{
        let binding_refs: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM p10_profile_bindings \
             WHERE owner_user_id=$1 AND profile_kind=$2 AND profile_slug=$3",
        )
        .bind($owner)
        .bind($kind.as_str())
        .bind($slug)
        .fetch_one(&mut *$tx)
        .await?;
        ensure!(binding_refs == 0, "profile_in_use");

        let heads: Vec<(String, String, String)> = sql::query_as(
            "SELECT p.kind, p.slug, p.dependencies_json FROM p10_management_profiles p \
             WHERE p.owner_user_id=$1 AND NOT p.archived \
               AND NOT (p.kind=$2 AND p.slug=$3) \
               AND NOT EXISTS ( \
                 SELECT 1 FROM p10_management_profiles n \
                 WHERE n.owner_user_id=p.owner_user_id AND n.kind=p.kind \
                   AND n.slug=p.slug AND n.revision > p.revision \
               )",
        )
        .bind($owner)
        .bind($kind.as_str())
        .bind($slug)
        .fetch_all(&mut *$tx)
        .await?;
        for (_, _, deps_raw) in heads {
            let deps: Vec<P10ProfileDependency> = serde_json::from_str(&deps_raw)?;
            if deps
                .iter()
                .any(|d| d.kind == $kind && d.slug.as_str() == $slug.as_str())
            {
                anyhow::bail!("profile_in_use");
            }
        }
    }};
}

/// One project has at most one document.
macro_rules! ensure_only_document_tx {
    ($tx:expr, $req:expr) => {{
        let others: Vec<(String,)> = sql::query_as(
            "SELECT p.payload_json FROM p10_management_profiles p \
             WHERE p.owner_user_id=$1 AND p.kind=$2 AND p.slug<>$3 AND NOT p.archived \
               AND NOT EXISTS ( \
                 SELECT 1 FROM p10_management_profiles n \
                 WHERE n.owner_user_id=p.owner_user_id AND n.kind=p.kind \
                   AND n.slug=p.slug AND n.revision > p.revision \
               )",
        )
        .bind(&$req.owner_user_id)
        .bind($req.kind.as_str())
        .bind(&$req.slug)
        .fetch_all(&mut *$tx)
        .await?;
        let project = super::environments::selection(&$req.payload_json)?.project;
        for (payload,) in others {
            ensure!(
                super::environments::selection(&payload)?.project != project,
                "project_already_configured"
            );
        }
    }};
}

macro_rules! verify_binding_target_tx {
    ($tx:expr, $owner:expr, $kind:expr, $id:expr, $rev:expr) => {{
        let exists: Option<i64> = match $kind {
            P10BindingTargetKind::Agent => {
                sql::query_scalar(
                    "SELECT CAST(1 AS BIGINT) FROM agent_revisions r \
                     JOIN agents a ON a.owner_user_id=r.owner_user_id AND a.id=r.agent_id \
                     WHERE r.owner_user_id=$1 AND r.agent_id=$2 AND r.revision=$3 AND NOT a.archived",
                )
                .bind($owner)
                .bind($id)
                .bind($rev)
                .fetch_optional(&mut *$tx)
                .await?
            }
            P10BindingTargetKind::Route => {
                sql::query_scalar(
                    "SELECT CAST(1 AS BIGINT) FROM routes \
                     WHERE owner_user_id=$1 AND id=$2 AND revision=$3",
                )
                .bind($owner)
                .bind($id)
                .bind($rev)
                .fetch_optional(&mut *$tx)
                .await?
            }
            P10BindingTargetKind::PolicyProfile => {
                sql::query_scalar(
                    "SELECT CAST(1 AS BIGINT) FROM policy_profiles \
                     WHERE owner_user_id=$1 AND id=$2 AND revision=$3 AND NOT archived",
                )
                .bind($owner)
                .bind($id)
                .bind($rev)
                .fetch_optional(&mut *$tx)
                .await?
            }
        };
        ensure!(exists.is_some(), "target_revision_not_found");
    }};
}

#[derive(sqlx::FromRow)]
struct JoinedBindingRow {
    #[sqlx(flatten)]
    binding: BindingRow,
    p_payload_json: Option<String>,
    p_dependencies_json: Option<String>,
    p_payload_digest: Option<String>,
    p_archived: Option<bool>,
    p_actor_id: Option<String>,
    p_created_at_ms: Option<i64>,
    p_operation_id: Option<String>,
    head_archived: bool,
}

impl JoinedBindingRow {
    fn into_current_binding(self) -> Result<P10CurrentTargetBinding> {
        let binding = self.binding.into_record()?;
        let profile = match (
            self.p_payload_json,
            self.p_dependencies_json,
            self.p_payload_digest,
            self.p_archived,
            self.p_actor_id,
            self.p_created_at_ms,
            self.p_operation_id,
        ) {
            (
                Some(payload_json),
                Some(dependencies_json),
                Some(payload_digest),
                Some(archived),
                Some(actor_id),
                Some(created_at_ms),
                Some(operation_id),
            ) => match serde_json::from_str::<Vec<P10ProfileDependency>>(&dependencies_json) {
                Ok(dependencies) => Some(P10ManagementProfileRecord {
                    owner_user_id: binding.owner_user_id.clone(),
                    kind: binding.profile_kind,
                    slug: binding.profile_slug.clone(),
                    revision: binding.profile_revision,
                    payload_json,
                    dependencies,
                    payload_digest,
                    archived,
                    actor_id,
                    created_at_ms,
                    operation_id,
                }),
                Err(error) => {
                    tracing::warn!(%error, slug = %binding.profile_slug, "corrupt bound profile dependencies");
                    None
                }
            },
            _ => None,
        };
        Ok(P10CurrentTargetBinding {
            binding,
            profile,
            head_archived: self.head_archived,
        })
    }
}

const CURRENT_TARGET_BINDINGS_SQL: &str = "\
SELECT b.owner_user_id, b.target_kind, b.target_id, b.target_revision, \
       b.profile_kind, b.profile_slug, b.profile_revision, \
       b.payload_digest, b.created_at_ms, \
       p.payload_json AS p_payload_json, \
       p.dependencies_json AS p_dependencies_json, \
       p.payload_digest AS p_payload_digest, \
       p.archived AS p_archived, \
       p.actor_id AS p_actor_id, \
       p.created_at_ms AS p_created_at_ms, \
       p.operation_id AS p_operation_id, \
       COALESCE((SELECT h.archived FROM p10_management_profiles h \
                 WHERE h.owner_user_id = b.owner_user_id \
                   AND h.kind = b.profile_kind \
                   AND h.slug = b.profile_slug \
                 ORDER BY h.revision DESC LIMIT 1), FALSE) AS head_archived \
FROM p10_profile_bindings b \
LEFT JOIN p10_management_profiles p \
  ON p.owner_user_id = b.owner_user_id \
 AND p.kind = b.profile_kind \
 AND p.slug = b.profile_slug \
 AND p.revision = b.profile_revision \
WHERE b.owner_user_id = $1 \
  AND ( \
    (b.target_kind = 'agent' AND EXISTS ( \
      SELECT 1 FROM agents a \
      WHERE a.owner_user_id = b.owner_user_id \
        AND a.id = b.target_id \
        AND a.current_revision = b.target_revision \
        AND NOT a.archived \
    )) \
    OR (b.target_kind = 'route' AND EXISTS ( \
      SELECT 1 FROM routes r \
      WHERE r.owner_user_id = b.owner_user_id \
        AND r.id = b.target_id \
        AND r.revision = b.target_revision \
    )) \
    OR (b.target_kind = 'policy_profile' AND EXISTS ( \
      SELECT 1 FROM policy_profiles pp \
      WHERE pp.owner_user_id = b.owner_user_id \
        AND pp.id = b.target_id \
        AND pp.revision = b.target_revision \
        AND NOT pp.archived \
        AND pp.revision = ( \
          SELECT MAX(pp2.revision) FROM policy_profiles pp2 \
          WHERE pp2.owner_user_id = pp.owner_user_id AND pp2.id = pp.id \
        ) \
    )) \
  ) \
ORDER BY b.target_kind ASC, b.target_id ASC, b.profile_kind ASC";

impl Store {
    /// Bounded counts for P10-C Card facet admission pinning.
    pub async fn card_p10_facet_counts(&self, owner: &str) -> Result<(i64, i64)> {
        Ok(read_backend!(self, db, {
            sql::query_as(
                "SELECT (SELECT COUNT(*) FROM (SELECT slug FROM p10_management_profiles WHERE owner_user_id=$1 LIMIT 301) AS p), \
                        (SELECT COUNT(*) FROM (SELECT pool FROM p10_reservation_ledger WHERE owner_user_id=$1 LIMIT 301) AS r)",
            )
            .bind(owner)
            .fetch_one(&db.pool)
            .await?
        }))
    }

    /// Append a new immutable revision of a Portolan B P10 management profile
    /// (`placement_profile`, `call_policy`, `environment_profile`) with expected
    /// head revision CAS, dependency revision rechecks, idempotent operation
    /// replay, and atomic Portolan journaling.
    pub async fn p10_put_management_profile(
        &self,
        req: &PutP10ManagementProfile,
        commit: Option<BlueprintCommit<'_>>,
    ) -> Result<P10ProfileWriteOutcome> {
        let deps = normalize_dependencies(&req.dependencies)?;
        let expected_digest = compute_profile_payload_digest(&req.payload_json, &deps)?;
        ensure!(
            valid_id(&req.owner_user_id)
                && valid_slug(&req.slug)
                && req.expected_revision >= 0
                && !req.payload_json.is_empty()
                && req.payload_json.len() <= 65_536
                && is_lower_hex64(&req.payload_digest)
                && req.payload_digest == expected_digest
                && valid_id(&req.operation_id)
                && req.now_ms > 0,
            "invalid_profile_write"
        );
        self.check_environment_write(req)?;
        let deps_json = serde_json::to_string(&deps)?;
        let guard = self.portolan.admit().await?;
        let capture = guard.enabled;
        let outcome = {
            let db = self.sqlite();
            let mut tx = sql::immediate(&db.pool, "p10_management::put_profile").await?;
            let out = {
                if false {
                    let lock_key = format!(
                        "matrix:p10:profile:{}:{}:{}",
                        req.owner_user_id,
                        req.kind.as_str(),
                        // Documents of one project compete, whatever their slugs.
                        if req.kind == P10ProfileKind::ProjectEnvironment {
                            ""
                        } else {
                            req.slug.as_str()
                        }
                    );
                    sql::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                        .bind(&lock_key)
                        .execute(&mut *tx)
                        .await?;
                }
                let existing_op: Option<ProfileRow> = sql::query_as(&format!(
                    "SELECT {PROFILE_COLS} FROM p10_management_profiles \
             WHERE owner_user_id=$1 AND operation_id=$2"
                ))
                .bind(&req.owner_user_id)
                .bind(&req.operation_id)
                .fetch_optional(&mut *tx)
                .await?;
                if let Some(prev) = existing_op {
                    let rec = prev.into_record()?;
                    ensure!(
                        rec.kind == req.kind
                            && rec.slug == req.slug
                            && rec.payload_digest == req.payload_digest
                            && rec.archived == req.archived
                            && rec.actor_id == req.actor_id,
                        "operation_reused"
                    );
                    P10ProfileWriteOutcome::Replayed(rec)
                } else {
                    let current_rev: i64 = sql::query_scalar(
                        "SELECT COALESCE(MAX(revision), 0) FROM p10_management_profiles \
                 WHERE owner_user_id=$1 AND kind=$2 AND slug=$3",
                    )
                    .bind(&req.owner_user_id)
                    .bind(req.kind.as_str())
                    .bind(&req.slug)
                    .fetch_one(&mut *tx)
                    .await?;
                    if current_rev != req.expected_revision {
                        P10ProfileWriteOutcome::Conflict {
                            current_revision: current_rev,
                        }
                    } else {
                        let next_rev = current_rev.checked_add(1).context("revision_overflow")?;
                        if req.archived {
                            ensure!(current_rev > 0, "profile_not_found");
                            ensure_profile_unreferenced_tx!(
                                tx,
                                &req.owner_user_id,
                                req.kind,
                                &req.slug
                            );
                        } else {
                            check_profile_dependencies_tx!(
                                tx,
                                &req.owner_user_id,
                                req.kind,
                                &req.slug,
                                &deps
                            );
                            if req.kind == P10ProfileKind::ProjectEnvironment {
                                ensure_only_document_tx!(tx, req);
                            }
                        }
                        if let Some(bc) = commit {
                            if req.privileged {
                                db.confirm_step_up(
                                    &mut tx,
                                    &req.owner_user_id,
                                    &req.operation_id,
                                    bc,
                                )
                                .await?;
                            }
                        } else {
                            ensure!(!req.privileged, "missing_step_up_confirmation");
                        }
                        sql::query(
                            "INSERT INTO p10_management_profiles \
                     (owner_user_id,kind,slug,revision,payload_json,dependencies_json,\
                      payload_digest,archived,actor_id,created_at_ms,operation_id) \
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
                        )
                        .bind(&req.owner_user_id)
                        .bind(req.kind.as_str())
                        .bind(&req.slug)
                        .bind(next_rev)
                        .bind(&req.payload_json)
                        .bind(&deps_json)
                        .bind(&req.payload_digest)
                        .bind(req.archived)
                        .bind(&req.actor_id)
                        .bind(req.now_ms)
                        .bind(&req.operation_id)
                        .execute(&mut *tx)
                        .await
                        .context("INSERT p10_management_profiles")?;
                        if capture || commit.is_some() {
                            let projection = portolan_profile_projection(
                                req.kind,
                                &req.slug,
                                &req.payload_json,
                                &deps,
                                req.archived,
                            )?;
                            let digest = req
                                .portolan_digest
                                .clone()
                                .or_else(|| commit.map(|c| c.digest.to_owned()))
                                .unwrap_or_else(|| hex_sha256(projection.as_bytes()));
                            let base = req
                                .portolan_base
                                .or_else(|| commit.map(|c| c.base).filter(|b| *b > 0));
                            db.append_portolan(
                                &mut tx,
                                Edit {
                                    owner: &req.owner_user_id,
                                    operation: &req.operation_id,
                                    digest: &digest,
                                    agent_session: req.agent_session.as_deref(),
                                    base,
                                    projection,
                                    privileged: req.privileged,
                                },
                            )
                            .await?;
                        }
                        let row: ProfileRow = sql::query_as(&format!(
                            "SELECT {PROFILE_COLS} FROM p10_management_profiles \
                     WHERE owner_user_id=$1 AND kind=$2 AND slug=$3 AND revision=$4"
                        ))
                        .bind(&req.owner_user_id)
                        .bind(req.kind.as_str())
                        .bind(&req.slug)
                        .bind(next_rev)
                        .fetch_one(&mut *tx)
                        .await?;
                        P10ProfileWriteOutcome::Applied(row.into_record()?)
                    }
                }
            };
            sql::commit(tx).await?;
            out
        };
        drop(guard);
        if matches!(outcome, P10ProfileWriteOutcome::Applied(_)) && (capture || commit.is_some()) {
            self.portolan.notify.notify_one();
        }
        Ok(outcome)
    }

    /// Look up an already committed profile write by `(owner_user_id, operation_id)`.
    pub async fn p10_get_management_profile_by_operation(
        &self,
        owner_user_id: &str,
        operation_id: &str,
    ) -> Result<Option<P10ManagementProfileRecord>> {
        ensure!(
            valid_id(owner_user_id) && valid_id(operation_id),
            "invalid_operation_lookup"
        );
        let q = format!(
            "SELECT {PROFILE_COLS} FROM p10_management_profiles \
             WHERE owner_user_id=$1 AND operation_id=$2"
        );
        let row: Option<ProfileRow> = read_backend!(
            self,
            db,
            sql::query_as(&q)
                .bind(owner_user_id)
                .bind(operation_id)
                .fetch_optional(&db.pool)
                .await?
        );
        row.map(ProfileRow::into_record).transpose()
    }

    /// Check whether a profile is currently referenced by any active binding or
    /// non-archived dependent profile head.
    pub async fn p10_profile_has_active_references(
        &self,
        owner_user_id: &str,
        kind: P10ProfileKind,
        slug: &str,
    ) -> Result<bool> {
        ensure!(
            valid_id(owner_user_id) && valid_slug(slug),
            "invalid_profile_lookup"
        );
        let binding_refs: i64 = read_backend!(
            self,
            db,
            sql::query_scalar(
                "SELECT COUNT(*) FROM p10_profile_bindings \
                 WHERE owner_user_id=$1 AND profile_kind=$2 AND profile_slug=$3",
            )
            .bind(owner_user_id)
            .bind(kind.as_str())
            .bind(slug)
            .fetch_one(&db.pool)
            .await?
        );
        if binding_refs > 0 {
            return Ok(true);
        }
        let heads = self
            .p10_list_management_profile_heads(owner_user_id, None, false)
            .await?;
        Ok(heads.iter().any(|h| {
            !(h.kind == kind && h.slug == slug)
                && h.dependencies
                    .iter()
                    .any(|d| d.kind == kind && d.slug == slug)
        }))
    }

    /// Load a single P10 management profile revision (or the latest head if `revision` is `None`).
    pub async fn p10_get_management_profile(
        &self,
        owner_user_id: &str,
        kind: P10ProfileKind,
        slug: &str,
        revision: Option<i64>,
    ) -> Result<Option<P10ManagementProfileRecord>> {
        ensure!(
            valid_id(owner_user_id) && valid_slug(slug),
            "invalid_profile_lookup"
        );
        let row: Option<ProfileRow> = if let Some(rev) = revision {
            ensure!(rev > 0, "invalid_revision");
            let q = format!(
                "SELECT {PROFILE_COLS} FROM p10_management_profiles \
                 WHERE owner_user_id=$1 AND kind=$2 AND slug=$3 AND revision=$4"
            );
            read_backend!(
                self,
                db,
                sql::query_as(&q)
                    .bind(owner_user_id)
                    .bind(kind.as_str())
                    .bind(slug)
                    .bind(rev)
                    .fetch_optional(&db.pool)
                    .await?
            )
        } else {
            let q = format!(
                "SELECT {PROFILE_COLS} FROM p10_management_profiles \
                 WHERE owner_user_id=$1 AND kind=$2 AND slug=$3 \
                 ORDER BY revision DESC LIMIT 1"
            );
            read_backend!(
                self,
                db,
                sql::query_as(&q)
                    .bind(owner_user_id)
                    .bind(kind.as_str())
                    .bind(slug)
                    .fetch_optional(&db.pool)
                    .await?
            )
        };
        row.map(ProfileRow::into_record).transpose()
    }

    /// List latest head revisions of all P10 management profiles for `owner_user_id`.
    pub async fn p10_list_management_profile_heads(
        &self,
        owner_user_id: &str,
        kind: Option<P10ProfileKind>,
        include_archived: bool,
    ) -> Result<Vec<P10ManagementProfileRecord>> {
        ensure!(valid_id(owner_user_id), "invalid_owner");
        let archived_clause = if include_archived {
            ""
        } else {
            " AND NOT p.archived"
        };
        let rows: Vec<ProfileRow> = if let Some(kind) = kind {
            let q = format!(
                "SELECT {PROFILE_COLS} FROM p10_management_profiles p \
                 WHERE p.owner_user_id=$1 AND p.kind=$2{archived_clause} \
                   AND NOT EXISTS ( \
                     SELECT 1 FROM p10_management_profiles n \
                     WHERE n.owner_user_id=p.owner_user_id AND n.kind=p.kind \
                       AND n.slug=p.slug AND n.revision > p.revision \
                   ) \
                 ORDER BY p.kind ASC, p.slug ASC"
            );
            read_backend!(
                self,
                db,
                sql::query_as(&q)
                    .bind(owner_user_id)
                    .bind(kind.as_str())
                    .fetch_all(&db.pool)
                    .await?
            )
        } else {
            let q = format!(
                "SELECT {PROFILE_COLS} FROM p10_management_profiles p \
                 WHERE p.owner_user_id=$1{archived_clause} \
                   AND NOT EXISTS ( \
                     SELECT 1 FROM p10_management_profiles n \
                     WHERE n.owner_user_id=p.owner_user_id AND n.kind=p.kind \
                       AND n.slug=p.slug AND n.revision > p.revision \
                   ) \
                 ORDER BY p.kind ASC, p.slug ASC"
            );
            read_backend!(
                self,
                db,
                sql::query_as(&q)
                    .bind(owner_user_id)
                    .fetch_all(&db.pool)
                    .await?
            )
        };
        rows.into_iter().map(ProfileRow::into_record).collect()
    }

    /// Pin an immutable P10 profile revision to an existing owner target
    /// revision, enforcing step-up and Portolan journaling atomically.
    pub async fn p10_bind_profile_revision(
        &self,
        req: &NewP10ProfileBinding,
        commit: Option<BlueprintCommit<'_>>,
    ) -> Result<P10ProfileBindingRecord> {
        ensure!(
            valid_id(&req.owner_user_id)
                && valid_id(&req.target_id)
                && req.target_revision > 0
                && valid_slug(&req.profile_slug)
                && req.profile_revision > 0
                && is_lower_hex64(&req.payload_digest)
                && valid_id(&req.operation_id)
                && req.now_ms > 0,
            "invalid_profile_binding"
        );
        ensure!(
            req.profile_kind != P10ProfileKind::ProjectEnvironment,
            "kind_not_bindable"
        );
        let guard = self.portolan.admit().await?;
        let capture = guard.enabled;
        // The target is one of the catalog.
        let _copy = self.catalog_copy().await?;
        let row: BindingRow = {
            let db = self.sqlite();
            let mut tx = sql::immediate(&db.pool, "p10_management::bind_profile").await?;
            let out = {
                if false {
                    let lock_key = format!(
                        "matrix:p10:bind:{}:{}:{}",
                        req.owner_user_id,
                        req.target_kind.as_str(),
                        req.target_id
                    );
                    sql::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                        .bind(&lock_key)
                        .execute(&mut *tx)
                        .await?;
                }
                verify_binding_target_tx!(
                    tx,
                    &req.owner_user_id,
                    req.target_kind,
                    &req.target_id,
                    req.target_revision
                );
                let profile: ProfileRow = sql::query_as(&format!(
                    "SELECT {PROFILE_COLS} FROM p10_management_profiles \
             WHERE owner_user_id=$1 AND kind=$2 AND slug=$3 AND revision=$4"
                ))
                .bind(&req.owner_user_id)
                .bind(req.profile_kind.as_str())
                .bind(&req.profile_slug)
                .bind(req.profile_revision)
                .fetch_optional(&mut *tx)
                .await?
                .context("profile_revision_not_found")?;
                ensure!(
                    !profile.archived && profile.payload_digest == req.payload_digest,
                    "profile_binding_mismatch"
                );
                let head_archived: bool = sql::query_scalar(
                    "SELECT archived FROM p10_management_profiles \
             WHERE owner_user_id=$1 AND kind=$2 AND slug=$3 \
             ORDER BY revision DESC LIMIT 1",
                )
                .bind(&req.owner_user_id)
                .bind(req.profile_kind.as_str())
                .bind(&req.profile_slug)
                .fetch_optional(&mut *tx)
                .await?
                .unwrap_or(true);
                ensure!(!head_archived, "profile_archived");
                if !req.privileged {
                    let prior_digest: Option<String> = sql::query_scalar(
                        "SELECT payload_digest FROM p10_profile_bindings \
                 WHERE owner_user_id=$1 AND target_kind=$2 AND target_id=$3 \
                   AND profile_kind=$4 AND target_revision < $5 \
                 ORDER BY target_revision DESC LIMIT 1",
                    )
                    .bind(&req.owner_user_id)
                    .bind(req.target_kind.as_str())
                    .bind(&req.target_id)
                    .bind(req.profile_kind.as_str())
                    .bind(req.target_revision)
                    .fetch_optional(&mut *tx)
                    .await?;
                    ensure!(
                        prior_digest.is_some() && prior_digest == req.expected_prior_digest,
                        "binding_prior_drift"
                    );
                }
                if let Some(bc) = commit {
                    if req.privileged {
                        db.confirm_step_up(&mut tx, &req.owner_user_id, &req.operation_id, bc)
                            .await?;
                    }
                } else {
                    ensure!(!req.privileged, "missing_step_up_confirmation");
                }
                sql::query(
                    "INSERT INTO p10_profile_bindings \
             (owner_user_id,target_kind,target_id,target_revision,\
              profile_kind,profile_slug,profile_revision,payload_digest,created_at_ms) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
                )
                .bind(&req.owner_user_id)
                .bind(req.target_kind.as_str())
                .bind(&req.target_id)
                .bind(req.target_revision)
                .bind(req.profile_kind.as_str())
                .bind(&req.profile_slug)
                .bind(req.profile_revision)
                .bind(&req.payload_digest)
                .bind(req.now_ms)
                .execute(&mut *tx)
                .await
                .context("INSERT p10_profile_bindings")?;
                if capture || commit.is_some() {
                    let deps: Vec<P10ProfileDependency> =
                        serde_json::from_str(&profile.dependencies_json)?;
                    let projection = portolan_profile_projection(
                        req.profile_kind,
                        &req.profile_slug,
                        &profile.payload_json,
                        &deps,
                        false,
                    )?;
                    let digest = req
                        .portolan_digest
                        .clone()
                        .or_else(|| commit.map(|c| c.digest.to_owned()))
                        .unwrap_or_else(|| hex_sha256(projection.as_bytes()));
                    let base = req
                        .portolan_base
                        .or_else(|| commit.map(|c| c.base).filter(|b| *b > 0));
                    db.append_portolan(
                        &mut tx,
                        Edit {
                            owner: &req.owner_user_id,
                            operation: &req.operation_id,
                            digest: &digest,
                            agent_session: req.agent_session.as_deref(),
                            base,
                            projection,
                            privileged: req.privileged,
                        },
                    )
                    .await?;
                }
                let out: BindingRow = sql::query_as(&format!(
                    "SELECT {BINDING_COLS} FROM p10_profile_bindings \
             WHERE owner_user_id=$1 AND target_kind=$2 AND target_id=$3 \
               AND target_revision=$4 AND profile_kind=$5"
                ))
                .bind(&req.owner_user_id)
                .bind(req.target_kind.as_str())
                .bind(&req.target_id)
                .bind(req.target_revision)
                .bind(req.profile_kind.as_str())
                .fetch_one(&mut *tx)
                .await?;
                out
            };
            sql::commit(tx).await?;
            out
        };
        drop(guard);
        if capture || commit.is_some() {
            self.portolan.notify.notify_one();
        }
        row.into_record()
    }

    /// Load the latest binding for `(target_kind, target_id, profile_kind)` on a
    /// strictly preceding target revision (`target_revision < before_revision`).
    pub async fn p10_latest_profile_binding_before(
        &self,
        owner_user_id: &str,
        target_kind: P10BindingTargetKind,
        target_id: &str,
        before_revision: i64,
        profile_kind: P10ProfileKind,
    ) -> Result<Option<P10ProfileBindingRecord>> {
        ensure!(
            valid_id(owner_user_id) && valid_id(target_id) && before_revision > 0,
            "invalid_binding_lookup"
        );
        let q = format!(
            "SELECT {BINDING_COLS} FROM p10_profile_bindings \
             WHERE owner_user_id=$1 AND target_kind=$2 AND target_id=$3 \
               AND profile_kind=$4 AND target_revision < $5 \
             ORDER BY target_revision DESC LIMIT 1"
        );
        let row: Option<BindingRow> = read_backend!(
            self,
            db,
            sql::query_as(&q)
                .bind(owner_user_id)
                .bind(target_kind.as_str())
                .bind(target_id)
                .bind(profile_kind.as_str())
                .bind(before_revision)
                .fetch_optional(&db.pool)
                .await?
        );
        row.map(BindingRow::into_record).transpose()
    }

    /// List all immutable profile bindings owned by `owner_user_id`.
    pub async fn p10_list_owner_profile_bindings(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<P10ProfileBindingRecord>> {
        ensure!(valid_id(owner_user_id), "invalid_owner");
        let q = format!(
            "SELECT {BINDING_COLS} FROM p10_profile_bindings \
             WHERE owner_user_id=$1 \
             ORDER BY target_kind ASC, target_id ASC, target_revision DESC, profile_kind ASC \
             LIMIT 512"
        );
        let rows: Vec<BindingRow> = read_backend!(
            self,
            db,
            sql::query_as(&q)
                .bind(owner_user_id)
                .fetch_all(&db.pool)
                .await?
        );
        rows.into_iter().map(BindingRow::into_record).collect()
    }

    /// List immutable profile bindings pinned to a target.
    pub async fn p10_list_profile_bindings(
        &self,
        owner_user_id: &str,
        target_kind: P10BindingTargetKind,
        target_id: &str,
        target_revision: Option<i64>,
    ) -> Result<Vec<P10ProfileBindingRecord>> {
        ensure!(
            valid_id(owner_user_id) && valid_id(target_id),
            "invalid_binding_lookup"
        );
        let rows: Vec<BindingRow> = if let Some(rev) = target_revision {
            let q = format!(
                "SELECT {BINDING_COLS} FROM p10_profile_bindings \
                 WHERE owner_user_id=$1 AND target_kind=$2 AND target_id=$3 AND target_revision=$4 \
                 ORDER BY profile_kind ASC"
            );
            read_backend!(
                self,
                db,
                sql::query_as(&q)
                    .bind(owner_user_id)
                    .bind(target_kind.as_str())
                    .bind(target_id)
                    .bind(rev)
                    .fetch_all(&db.pool)
                    .await?
            )
        } else {
            let q = format!(
                "SELECT {BINDING_COLS} FROM p10_profile_bindings \
                 WHERE owner_user_id=$1 AND target_kind=$2 AND target_id=$3 \
                 ORDER BY target_revision DESC, profile_kind ASC"
            );
            read_backend!(
                self,
                db,
                sql::query_as(&q)
                    .bind(owner_user_id)
                    .bind(target_kind.as_str())
                    .bind(target_id)
                    .fetch_all(&db.pool)
                    .await?
            )
        };
        rows.into_iter().map(BindingRow::into_record).collect()
    }

    /// List all immutable profile bindings pinned to active targets' exact
    /// current revisions, joined with their management profile record and head
    /// archive state — with NO history-wide cap (`req-v2a106`, `req-v2a108`).
    pub async fn p10_list_current_target_bindings_with_profiles(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<P10CurrentTargetBinding>> {
        ensure!(valid_id(owner_user_id), "invalid_owner");
        let _copy = self.catalog_copy().await?;
        let rows: Vec<JoinedBindingRow> = read_backend!(
            self,
            db,
            sql::query_as(CURRENT_TARGET_BINDINGS_SQL)
                .bind(owner_user_id)
                .fetch_all(&db.pool)
                .await?
        );
        rows.into_iter()
            .map(JoinedBindingRow::into_current_binding)
            .collect()
    }

    /// Read the current accepted Portolan watermark (0 when empty).
    pub async fn p10_portolan_watermark(&self) -> Result<i64> {
        let accepted: Option<i64> = read_backend!(
            self,
            db,
            sql::query_scalar("SELECT accepted FROM portolan_watermark WHERE singleton=1")
                .fetch_optional(&db.pool)
                .await?
        );
        Ok(accepted.unwrap_or(0))
    }
}
