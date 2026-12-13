use super::integrator::{Candidate, Integrator, full_oid, select_batch};
use super::{
    AtomicBundle, ChangeRecord, ChangeState, ReleaseManifest, RevisionRecord,
    validate_and_order_bundle,
};
use anyhow::{Context, Result, ensure};
use sqlx::{SqliteConnection, SqlitePool, types::Json};

#[derive(Clone)]
pub struct ChangeStore(SqlitePool);

impl ChangeStore {
    pub async fn init_schema(pool: &SqlitePool) -> Result<Self> {
        sqlx::raw_sql("
            CREATE TABLE IF NOT EXISTS registry_changes (
                id TEXT PRIMARY KEY NOT NULL, repo TEXT NOT NULL, branch TEXT NOT NULL, body TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS registry_revisions (
                id TEXT NOT NULL, revision INTEGER NOT NULL, body TEXT NOT NULL, PRIMARY KEY(id, revision));
            CREATE TABLE IF NOT EXISTS registry_bundles (
                id TEXT PRIMARY KEY NOT NULL, repo TEXT NOT NULL, branch TEXT NOT NULL, body TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS registry_candidates (
                repo TEXT NOT NULL, oid TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(repo, oid));
            CREATE TABLE IF NOT EXISTS registry_releases (
                id TEXT PRIMARY KEY NOT NULL, body TEXT NOT NULL);
        ").execute(pool).await?;
        Ok(Self(pool.clone()))
    }

    /// An initial snapshot may include revision 1. Approval is granted only
    /// through mark_approved, scoped to the exact revision.
    pub async fn submit_change(&self, change: &ChangeRecord) -> Result<()> {
        let mut c = change.clone();
        ensure!(
            !c.change_id.is_empty()
                && !c.repo.is_empty()
                && !c.target_branch.is_empty()
                && matches!(c.current_revision, 0 | 1)
                && if c.current_revision == 0 {
                    c.revision_oid.is_empty()
                } else {
                    full_oid(&c.revision_oid)
                },
            "invalid initial change"
        );
        c.approved = false;
        c.enqueue();
        sqlx::query("INSERT INTO registry_changes VALUES (?, ?, ?, ?)")
            .bind(&c.change_id)
            .bind(&c.repo)
            .bind(&c.target_branch)
            .bind(Json(&c))
            .execute(&self.0)
            .await?;
        Ok(())
    }

    pub async fn get_change(&self, id: &str) -> Result<ChangeRecord> {
        read_change(&mut *self.0.acquire().await?, id).await
    }

    pub async fn submit_revision(&self, r: &RevisionRecord) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let mut c = read_change(&mut tx, &r.change_id).await?;
        ensure!(
            full_oid(&r.oid)
                && r.ref_name == format!("refs/changes/{}/{}", r.change_id, r.revision)
                && r.revision > 0
                && !matches!(c.state, ChangeState::Integrated | ChangeState::Withdrawn),
            "invalid revision"
        );
        if c.current_revision == r.revision {
            ensure!(c.revision_oid == r.oid, "revision is immutable");
        } else {
            ensure!(
                c.current_revision.checked_add(1) == Some(r.revision),
                "revision out of sequence"
            );
            c.current_revision = r.revision;
            c.revision_oid.clone_from(&r.oid);
            c.approved = false;
            c.enqueue();
            save(&mut tx, &c).await?;
        }
        sqlx::query("INSERT INTO registry_revisions VALUES (?, ?, ?)")
            .bind(&r.change_id)
            .bind(r.revision)
            .bind(Json(r))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn mark_approved(&self, id: &str, revision: u32) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let mut c = read_change(&mut tx, id).await?;
        ensure!(
            revision > 0
                && c.current_revision == revision
                && matches!(c.state, ChangeState::Holding | ChangeState::Queued),
            "stale approval"
        );
        c.approved = true;
        c.enqueue();
        save(&mut tx, &c).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn submit_bundle(&self, bundle: &AtomicBundle) -> Result<Vec<String>> {
        let mut tx = self.0.begin().await?;
        let mut records = Vec::new();
        for id in &bundle.change_ids {
            let c = read_change(&mut tx, id).await?;
            ensure!(
                matches!(c.state, ChangeState::Holding | ChangeState::Queued),
                "inactive member"
            );
            records.push(c);
        }
        let ordered = validate_and_order_bundle(bundle, &records)?;
        let existing = bundles(&mut tx, &bundle.repo, &bundle.target_branch).await?;
        ensure!(
            !existing
                .iter()
                .any(|b| b.change_ids.iter().any(|id| ordered.contains(id))),
            "already bundled"
        );
        let mut b = bundle.clone();
        b.change_ids.clone_from(&ordered);
        sqlx::query("INSERT INTO registry_bundles VALUES (?, ?, ?, ?)")
            .bind(&b.bundle_id)
            .bind(&b.repo)
            .bind(&b.target_branch)
            .bind(Json(&b))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(ordered)
    }

    pub async fn list_eligible_queue(&self, repo: &str, branch: &str) -> Result<Vec<ChangeRecord>> {
        let mut tx = self.0.begin().await?;
        let queue = queue(&mut tx, repo, branch).await?;
        tx.commit().await?;
        Ok(queue)
    }

    pub async fn record_candidate(&self, c: &Candidate) -> Result<()> {
        sqlx::query("INSERT INTO registry_candidates VALUES (?, ?, ?)")
            .bind(&c.repo)
            .bind(&c.commit_oid)
            .bind(Json(c))
            .execute(&self.0)
            .await?;
        Ok(())
    }

    /// Call after the exact recorded commit passes its gate. Serialize queue
    /// edits across the CAS. Git and SQLite have no shared transaction: after
    /// an interrupted commit reconcile the recorded OID against the branch.
    pub async fn advance_verified(&self, writer: &Integrator<'_>, c: &Candidate) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let recorded: String =
            sqlx::query_scalar("SELECT body FROM registry_candidates WHERE repo=? AND oid=?")
                .bind(&c.repo)
                .bind(&c.commit_oid)
                .fetch_one(&mut *tx)
                .await?;
        ensure!(recorded == serde_json::to_string(c)?, "candidate mismatch");
        let current = queue(&mut tx, &c.repo, &c.target_branch).await?;
        let ids: Vec<_> = c.changes.iter().map(|r| &r.change_id).collect();
        let selected: Vec<_> = current
            .into_iter()
            .filter(|r| ids.contains(&&r.change_id))
            .collect();
        ensure!(selected == c.changes, "stale candidate");
        for b in bundles(&mut tx, &c.repo, &c.target_branch).await? {
            let count = b.change_ids.iter().filter(|id| ids.contains(id)).count();
            ensure!(count == 0 || count == b.change_ids.len(), "partial bundle");
        }
        for mut change in selected {
            for dep in &change.depends_on {
                ensure!(
                    read_change(&mut tx, dep).await?.state == ChangeState::Integrated,
                    "missing dependency"
                );
            }
            change.state = ChangeState::Integrated;
            save(&mut tx, &change).await?;
        }
        writer.advance_verified(c)?;
        tx.commit()
            .await
            .context("ref advanced, reconcile registry")
    }

    pub async fn record_release(&self, release: &ReleaseManifest) -> Result<()> {
        ensure!(
            !release.release_id.is_empty()
                && release.release_id != release.commit_oid
                && full_oid(&release.commit_oid)
                && !release.builder_id.is_empty()
                && !release.builder_signature.is_empty(),
            "invalid release identity"
        );
        sqlx::query("INSERT INTO registry_releases VALUES (?, ?)")
            .bind(&release.release_id)
            .bind(Json(release))
            .execute(&self.0)
            .await?;
        Ok(())
    }
}

async fn read_change(db: &mut SqliteConnection, id: &str) -> Result<ChangeRecord> {
    let Json(c) = sqlx::query_scalar("SELECT body FROM registry_changes WHERE id=?")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| super::BundleError::MissingChange(id.to_owned()))?;
    Ok(c)
}

async fn save(db: &mut SqliteConnection, c: &ChangeRecord) -> Result<()> {
    sqlx::query("UPDATE registry_changes SET body=? WHERE id=?")
        .bind(Json(c))
        .bind(&c.change_id)
        .execute(db)
        .await?;
    Ok(())
}

async fn bundles(db: &mut SqliteConnection, repo: &str, branch: &str) -> Result<Vec<AtomicBundle>> {
    let rows: Vec<Json<AtomicBundle>> = sqlx::query_scalar(
        "SELECT body FROM registry_bundles WHERE repo=? AND branch=? ORDER BY rowid",
    )
    .bind(repo)
    .bind(branch)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

async fn queue(db: &mut SqliteConnection, repo: &str, branch: &str) -> Result<Vec<ChangeRecord>> {
    let rows: Vec<Json<ChangeRecord>> = sqlx::query_scalar(
        "SELECT body FROM registry_changes WHERE repo=? AND branch=? ORDER BY rowid",
    )
    .bind(repo)
    .bind(branch)
    .fetch_all(&mut *db)
    .await?;
    let records: Vec<_> = rows.into_iter().map(|r| r.0).collect();
    Ok(select_batch(&records, &bundles(db, repo, branch).await?))
}
