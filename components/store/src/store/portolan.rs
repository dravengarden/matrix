//! Single journal sequence shared by owner writers. Never acknowledge an
//! export until the caller has durably published the corresponding ref.
use super::auth::push::PushDocuments;
use super::push_subscriptions::{PushChange, PushEdit, PushSettings};
use super::{
    PostgresStorage, SqliteStorage, StorageBackend, Store, observed_sql as sql,
    preferences::Preferences,
};
use crate::digest::hex_sha256;
use anyhow::{Result, ensure};
use serde_json::json;
pub mod authorization;
pub(super) mod baseline;
type Validator = fn(&str) -> Result<()>;
static VALIDATE: std::sync::OnceLock<Validator> = std::sync::OnceLock::new();
pub(super) fn tombstone(kind: &str, id: &str) -> String {
    json!({"version":1,"kind":kind,"id":id,"deleted":true}).to_string()
}
use tokio::sync::{Mutex, MutexGuard, Notify};

#[derive(Default)]
pub(super) struct Barrier {
    remote: std::sync::atomic::AtomicBool,
    quarantined: std::sync::atomic::AtomicBool,
    state: Mutex<Admission>,
    closing: std::sync::atomic::AtomicBool,
    pub(super) notify: Notify,
    /// Where the preferences are. It changes only while `state` is held.
    pub(super) preferences: super::preferences::source::Place,
}
#[derive(Default)]
pub struct Admission {
    pub(super) enabled: bool,
    defaults_owner: Option<String>,
    closed: bool,
}
impl Barrier {
    pub(super) async fn admit(&self) -> Result<MutexGuard<'_, Admission>> {
        let guard = self.state.lock().await;
        ensure!(
            !guard.closed && !self.closing.load(std::sync::atomic::Ordering::Acquire),
            "config_admission_closed"
        );
        Ok(guard)
    }
}
pub(super) struct Edit<'a> {
    pub owner: &'a str,
    pub operation: &'a str,
    pub digest: &'a str,
    pub agent_session: Option<&'a str>,
    pub base: Option<i64>,
    pub projection: String,
    pub privileged: bool,
}
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Revision {
    pub revision: i64,
    pub actor: String,
    pub privileged: bool,
    pub accepted_ms: i64,
    pub owner_id: String,
    pub projection: String,
    pub commit_oid: Option<String>,
}
pub(super) fn project(next: &Preferences) -> Result<Option<String>> {
    let mut fields = next.values.clone();
    let Some(map) = fields.as_object_mut() else {
        return Ok(None);
    };
    match next.scope.as_str() {
        "about" => map.retain(|k, _| {
            matches!(
                k.as_str(),
                "usage_order" | "usage_top_bar_hidden" | "usage_windows" | "machine_order"
            )
        }),
        "trash" => map.retain(|k, _| k == "retention_days"),
        "context_rollover" => map.retain(|k, _| {
            matches!(
                k.as_str(),
                "enabled" | "min_context_tokens" | "idle_minutes"
            )
        }),
        "skills" => map.retain(|k, _| matches!(k.as_str(), "review" | "delegation")),
        "doc_translation" => map.retain(|k, _| {
            matches!(
                k.as_str(),
                "enabled"
                    | "default_mode"
                    | "target_lang"
                    | "provider"
                    | "model"
                    | "reasoning_effort"
            )
        }),
        _ => return Ok(None),
    }
    if map.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::to_string(
        &json!({"kind":"preferences","version":1,"id":next.scope.replace('_',"-"),"fields":fields}),
    )?))
}
pub fn agent_projection(
    id: &str,
    name: &str,
    agent: &super::reader_floor::AgentRevision,
) -> Result<String> {
    let mut doc: serde_json::Value = serde_json::from_str(&agent_index_projection(
        id,
        name,
        &agent.tools,
        &agent.skills,
        &agent.model,
        &agent.effort,
    )?)?;
    doc["fields"]["concurrency"] = json!(agent.concurrency);
    doc["fields"]["mcp_bindings"] = json!(agent.mcp_bindings);
    Ok(doc.to_string())
}

pub fn agent_index_projection(
    id: &str,
    name: &str,
    tools: &[String],
    skills: &[String],
    model: &serde_json::Value,
    effort: &serde_json::Value,
) -> Result<String> {
    let mut fields = json!({"name":name,"tools":tools,"skills":skills});
    for (key, value) in [("model", model), ("effort", effort)] {
        if value.is_string() {
            fields[key] = value.clone();
        }
    }
    Ok(serde_json::to_string(
        &json!({"version":1,"kind":"agents","id":id,"fields":fields}),
    )?)
}
macro_rules! journal {
    ($(#[$attr:meta])* $storage:ty, $db:ty) => {
        $(#[$attr])*
        impl $storage {
            pub(super) async fn append_portolan(
                &self, tx: &mut sqlx::Transaction<'_, $db>, edit: Edit<'_>,
            ) -> Result<()> {
                self.append_projection(tx,edit,true).await
            }
            pub(super) async fn append_agent_projections(&self,tx:&mut sqlx::Transaction<'_,$db>,resources:Vec<String>,edit:Edit<'_>)->Result<()>{
                let Edit{owner,operation,digest,agent_session,privileged,..}=edit;
                self.append_projection(tx,edit,true).await?;
                for (index,projection) in resources.into_iter().enumerate(){
                    let operation=format!("agent-resource-{}-{index}",hex_sha256(operation.as_bytes()));
                    self.append_projection(tx,Edit{owner,operation:&operation,digest,agent_session,base:None,projection,privileged},false).await?;
                }
                Ok(())
            }
            pub(super) async fn append_replacement_batch(
                &self, tx:&mut sqlx::Transaction<'_,$db>, owner:&str, operation:&str,digest:&str, projections:Vec<String>
            )->Result<()> {
                let request=authorization::request().ok_or_else(||anyhow::anyhow!("missing authorization"))?;
                ensure!(request.purpose==authorization::Purpose::Agent && request.digest==digest,"invalid agent approval");
                for (index,projection) in projections.into_iter().enumerate() {
                    let part = format!("agent-replace-{}-{index}",hex_sha256(operation.as_bytes()));
                    self.append_projection(tx,Edit{owner,operation:&part,digest,agent_session:None,
                        base:None,projection,privileged:true},index==0).await?;
                }
                Ok(())
            }
            async fn lock_registry(
                tx:&mut sqlx::Transaction<'_,$db>, owner:&str, expected:i64,
            )->Result<Option<String>>{
                Ok(sql::query_scalar("UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1 AND revision=$2 RETURNING value")
                    .bind(owner).bind(expected).fetch_optional(&mut **tx).await?)
            }
            async fn append_projection(
                &self, tx:&mut sqlx::Transaction<'_,$db>,edit:Edit<'_>,first:bool,
            )->Result<()> {
                VALIDATE.get().ok_or_else(||anyhow::anyhow!("missing projection validator"))?(&edit.projection)?;
                let request=authorization::request();
                if let Some(req)=&request {
                    req.check(edit.owner,edit.privileged)?;
                    ensure!(req.digest==edit.digest,"plan changed");
                    self.require_session(tx,edit.owner,&req.session).await?;
                    // Agent PATCH locks and checks both revisions before the head write.
                    if let Some(rev)=req.registry_revision && !matches!(req.purpose,authorization::Purpose::AgentPatch{..}) {
                        ensure!(Self::lock_registry(tx,edit.owner,rev).await?.is_some(),"account policy changed");
                    }
                }
                let proof=request.as_ref().and_then(|r|r.proof.as_deref());
                ensure!(!edit.privileged || proof.is_some(),"missing step-up challenge");
                // One confirmed replacement can emit an Agent and several Route
                // projections. The unique proof belongs to the first audit row.
                // Each projection still checks the same authorization and digest.
                let audit_proof = proof.filter(|_| first);
                let actor = hex_sha256(&serde_json::to_vec(&(edit.owner,edit.agent_session))?);
                let revision: i64 = sql::query_scalar(
                    "INSERT INTO portolan_watermark(singleton,accepted) VALUES (1,1)
                     ON CONFLICT(singleton) DO UPDATE SET accepted=portolan_watermark.accepted+1
                     RETURNING accepted"
                ).fetch_one(&mut **tx).await?;
                ensure!(edit.base.is_none_or(|base|base==revision-1),"stale_base");
                if let Some(req)=&request {req.check(edit.owner,edit.privileged)?;}
                sql::query("INSERT INTO portolan_audit
                    (revision,owner_id,operation_id,digest,actor,privileged,accepted_ms,projection,proof_id)
                    VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)")
                    .bind(revision).bind(edit.owner).bind(edit.operation).bind(edit.digest)
                    .bind(actor).bind(edit.privileged).bind(chrono::Utc::now().timestamp_millis())
                    .bind(edit.projection).bind(audit_proof).execute(&mut **tx).await?;
                sql::query("INSERT INTO portolan_outbox(revision) VALUES($1)")
                    .bind(revision).execute(&mut **tx).await?;
                if let Some(req)=request{req.check(edit.owner,edit.privileged)?;}
                Ok(())
            }

        }
    };
}
journal!(SqliteStorage, sqlx::Sqlite);
journal!(
    #[allow(
        dead_code,
        reason = "Open Agent writers still call these journal methods"
    )]
    PostgresStorage,
    sqlx::Postgres
);
impl SqliteStorage {
    /// What the journal has to learn when these push rows go.
    pub(super) async fn removed_push_edits(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        (endpoint, generation): (Option<&str>, Option<i64>),
        session: Option<&str>,
        new_owner: Option<&str>,
    ) -> Result<Vec<PushEdit>> {
        let rows:Vec<(String,String)>=sql::query_as("SELECT p.owner_user_id,p.binding_id FROM automation_notification_prefs p JOIN web_push_subscriptions s ON s.endpoint_sha256=p.endpoint_sha256 AND s.owner_user_id=p.owner_user_id
                    WHERE p.binding_id IS NOT NULL AND (s.endpoint_sha256=$1 OR s.enrolled_session_id=$2)
                    AND s.subscription_generation=COALESCE($3,s.subscription_generation) AND p.owner_user_id<>COALESCE($4,'') ORDER BY p.binding_id")
                    .bind(endpoint).bind(session).bind(generation).bind(new_owner).fetch_all(&mut **tx).await?;
        Ok(rows
            .into_iter()
            .map(|(owner, id)| PushEdit::removed(owner, &id))
            .collect())
    }
    /// The preferences of each browser as the journal has them.
    pub(super) async fn push_documents(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    ) -> Result<Vec<(String, String)>> {
        let mut documents = Vec::new();
        let notifications: Vec<(String, String, bool, bool, bool)> = sql::query_as(
            "SELECT p.owner_user_id,p.endpoint_sha256,p.completed,p.needs_attention,p.failed
                     FROM automation_notification_prefs p JOIN web_push_subscriptions s
                     ON s.endpoint_sha256=p.endpoint_sha256 AND s.owner_user_id=p.owner_user_id
                     ORDER BY p.owner_user_id,p.endpoint_sha256",
        )
        .fetch_all(&mut **tx)
        .await?;
        for (owner, endpoint, completed, attention, failed) in notifications {
            let id:String=sql::query_scalar("UPDATE automation_notification_prefs
                        SET binding_id=COALESCE(binding_id,$3) WHERE owner_user_id=$1 AND endpoint_sha256=$2 RETURNING binding_id")
                        .bind(&owner).bind(endpoint).bind(crate::model::short_id::mint_l("notify"))
                        .fetch_one(&mut **tx).await?;
            let doc = json!({"version":1,"kind":"notifications","id":id,
                        "fields":{"completed":completed,"needs_attention":attention,"failed":failed}});
            documents.push((owner, doc.to_string()));
        }
        Ok(documents)
    }
    async fn baseline_settings(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        defaults_owner: Option<&str>,
        shadow: bool,
        documents: &mut Vec<(String, String)>,
    ) -> Result<()> {
        let settings:Vec<(String,serde_json::Value)>=sql::query_as("SELECT key,value FROM settings WHERE substr(key,1,12)='agent_tools:' OR substr(key,1,20)='agent_review_effort:' OR substr(key,1,18)='agent_turn_budget:'").fetch_all(&mut **tx).await?;
        if let Some(owner) = defaults_owner.filter(|_| shadow) {
            let providers = settings
                .iter()
                .filter_map(|(key, _)| key.split_once(':').map(|(_, p)| p))
                .collect::<std::collections::BTreeSet<_>>();
            for provider in providers {
                self.shadow_defaults(tx, owner, provider).await?;
            }
        }
        documents.extend(baseline::defaults(settings, defaults_owner)?);
        let p10_profiles: Vec<(String, String, String, String, String)> =
            sql::query_as(super::p10_management::CURRENT_PROFILES)
                .fetch_all(&mut **tx)
                .await?;
        for (owner, kind_str, slug, payload_json, deps_json) in p10_profiles {
            let kind = super::p10_management::P10ProfileKind::parse(&kind_str)?;
            let deps: Vec<super::p10_management::P10ProfileDependency> =
                serde_json::from_str(&deps_json)?;
            let doc = super::p10_management::portolan_profile_projection(
                kind,
                &slug,
                &payload_json,
                &deps,
                false,
            )?;
            documents.push((owner, doc));
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    async fn baseline(
        &self,
        prefs: Vec<(String, String)>,
        defaults_owner: Option<&str>,
        reconcile: bool,
        shadow: bool,
        push: PushDocuments,
    ) -> Result<()> {
        let mut tx = sql::begin(&self.pool).await?;
        let inserted = sql::query(
            "INSERT INTO portolan_watermark(singleton) VALUES(1)
                    ON CONFLICT(singleton) DO NOTHING",
        )
        .execute(&mut *tx)
        .await?;
        let gap: bool =
            sql::query_scalar("SELECT capture_gap FROM portolan_watermark WHERE singleton=1")
                .fetch_one(&mut *tx)
                .await?;
        ensure!(
            !gap || reconcile,
            "capture_gap: verify DB state then start once with --config-reconcile"
        );
        sql::query("UPDATE portolan_watermark SET capture_gap=FALSE WHERE singleton=1")
            .execute(&mut *tx)
            .await?;
        let history: Vec<(String, String)> =
            sql::query_as("SELECT owner_id,projection FROM portolan_audit ORDER BY revision")
                .fetch_all(&mut *tx)
                .await?;
        let known = match &push {
            PushDocuments::Unknown => baseline::notifications(history.clone())?
                .into_iter()
                .map(|((owner, _), doc)| (owner, doc))
                .collect(),
            _ => Vec::new(),
        };
        let mut documents = Vec::new();
        for (owner, raw) in prefs {
            if let Some(doc) = project(&serde_json::from_str(&raw)?)? {
                documents.push((owner, doc));
            }
        }
        let agents:Vec<(String,String,String,String)>=sql::query_as(
                    "SELECT a.owner_user_id,a.id,a.name,r.payload FROM agents a JOIN agent_revisions r
                     ON r.owner_user_id=a.owner_user_id AND r.agent_id=a.id AND r.revision=a.current_revision
                     WHERE a.archived=FALSE ORDER BY a.owner_user_id,a.id"
                ).fetch_all(&mut *tx).await?;
        for (owner, id, name, raw) in agents {
            let doc = self
                .policy_projection(&mut tx, &owner, &id, &name, &serde_json::from_str(&raw)?)
                .await?;
            documents.push((owner, doc));
        }
        let mut derived = std::collections::BTreeSet::new();
        for table in ["skills", "mcp_servers", "policy_profiles"] {
            let query=format!("SELECT r.owner_user_id,r.id,r.revision,r.archived,r.payload,r.digest,r.schema_version,
                       (SELECT a.payload FROM agent_{table} b JOIN agent_revisions a ON a.owner_user_id=b.owner_user_id AND a.agent_id=b.agent_id AND a.revision=b.agent_revision
                        WHERE b.owner_user_id=r.owner_user_id AND b.resource_id=r.id AND b.resource_revision=r.revision AND b.constraints IS NULL AND b.agent_revision>=4503599627370496 ORDER BY b.agent_revision LIMIT 1) AS automation
                       FROM {table} r WHERE NOT EXISTS(SELECT 1 FROM {table} n WHERE n.owner_user_id=r.owner_user_id AND n.id=r.id AND n.revision>r.revision) ORDER BY r.owner_user_id,r.id");
            for row in sql::query_as::<_, baseline::RegistryHead>(&query)
                .fetch_all(&mut *tx)
                .await?
            {
                if let Some(doc) = row.document(table, &mut derived)? {
                    documents.push(doc);
                }
            }
        }
        let routes: Vec<(String, String, String, Option<String>)> = sql::query_as(
            "SELECT owner_user_id,id,agent_ids,overlay FROM routes ORDER BY owner_user_id,id",
        )
        .fetch_all(&mut *tx)
        .await?;
        for (owner, id, members, overlay) in routes {
            let ids: Vec<String> = serde_json::from_str(&members)?;
            documents.push((owner, routes::document(&id, &ids, overlay.as_deref())?));
        }
        documents.extend(match push {
            PushDocuments::InMain => Self::push_documents(&mut tx).await?,
            PushDocuments::Moved(push) => push,
            PushDocuments::Unknown => known,
        });
        self.baseline_settings(&mut tx, defaults_owner, shadow, &mut documents)
            .await?;
        for (owner, projection) in baseline::changes(
            history,
            documents,
            &derived,
            inserted.rows_affected() == 1 || reconcile,
        )? {
            let digest = hex_sha256(projection.as_bytes());
            self.append_portolan(
                &mut tx,
                Edit {
                    owner: &owner,
                    operation: &crate::model::short_id::mint_l("baseline"),
                    digest: &digest,
                    agent_session: None,
                    base: None,
                    projection,
                    privileged: false,
                },
            )
            .await?;
        }
        sql::commit(tx).await?;
        Ok(())
    }
}

// Route writes still use this block form.
macro_rules! both {
    ($store:expr,$db:ident,$body:block) => {{
        let StorageBackend::Sqlite($db) = &$store.backend else {
            unreachable!("a Store is built on SQLite only");
        };
        $body
    }};
}
impl Store {
    pub fn report_exporter_health(&self, remote: bool, quarantined: bool) {
        use std::sync::atomic::Ordering::Release;
        self.portolan.remote.store(remote, Release);
        self.portolan.quarantined.store(quarantined, Release);
    }
    pub fn exporter_state(&self) -> (bool, bool) {
        use std::sync::atomic::Ordering::Acquire;
        (
            self.portolan.remote.load(Acquire),
            self.portolan.quarantined.load(Acquire),
        )
    }
    pub async fn suspend_capture(&self) -> Result<()> {
        let guard = self.portolan.state.lock().await;
        ensure!(!guard.enabled, "capture still active");
        let db = self.sqlite();
        sql::query("UPDATE portolan_watermark SET capture_gap=TRUE WHERE singleton=1 AND capture_gap=FALSE").execute(&db.pool).await?;
        Ok(())
    }
    pub async fn start_capture(
        &self,
        validate: Validator,
        resolver: defaults::Resolver,
        defaults_owner: Option<&str>,
        reconcile: bool,
    ) -> Result<()> {
        let mut guard = self.portolan.admit().await?;
        ensure!(!guard.enabled, "capture_already_started");
        VALIDATE.get_or_init(|| validate);
        defaults::RESOLVER.get_or_init(|| resolver);
        // No writer runs before this barrier opens.
        let prefs = self.preference_documents(None).await?;
        // The profiles in the ledger follow the defaults once the Home is open.
        let shadow = self.catalog_domain_place().await == super::DomainPlace::Main;
        let push = self.moved_push_documents().await?;
        let db = self.sqlite();
        db.baseline(prefs, defaults_owner, reconcile, shadow, push)
            .await?;
        guard.defaults_owner = defaults_owner.map(String::from);
        guard.enabled = true;
        Ok(())
    }
    pub fn close_config_admission(&self) {
        self.portolan
            .closing
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub async fn config_barrier(&self, stop: bool) -> MutexGuard<'_, Admission> {
        let mut guard = self.portolan.state.lock().await;
        guard.closed |= stop;
        guard
    }
    pub async fn config_changed(&self) {
        self.portolan.notify.notified().await;
    }
    /// Indexed range scan for scheduling. Never re-read exported projections
    /// or touch the Git object database while waiting for the debounce timer.
    pub async fn portolan_pending(&self) -> Result<Vec<Revision>> {
        Ok(sql::query_as(
            "SELECT a.revision,actor,privileged,accepted_ms,owner_id,projection,commit_oid
                FROM portolan_audit a JOIN portolan_outbox o ON o.revision=a.revision
                WHERE a.revision > (SELECT exported FROM portolan_watermark WHERE singleton=1)
                ORDER BY a.revision",
        )
        .fetch_all(&self.sqlite().pool)
        .await?)
    }
    pub async fn portolan_history(&self) -> Result<Vec<Revision>> {
        Ok(sql::query_as("SELECT a.revision,actor,privileged,accepted_ms,owner_id,projection,commit_oid FROM portolan_audit a JOIN portolan_outbox o ON o.revision=a.revision ORDER BY a.revision").fetch_all(&self.sqlite().pool).await?)
    }
    pub async fn acknowledge_export(&self, first: i64, last: i64, oid: &str) -> Result<()> {
        ensure!(
            first > 0
                && last >= first
                && oid.len() == 40
                && oid.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid_range"
        );
        let db = self.sqlite();
        let mut tx = sql::begin(&db.pool).await?;
        let changed=sql::query("UPDATE portolan_watermark SET exported=$1 WHERE singleton=1 AND exported=$2 AND accepted >= $1").bind(last).bind(first-1).execute(&mut *tx).await?;
        ensure!(changed.rows_affected() == 1, "export_conflict");
        let rows=sql::query("UPDATE portolan_outbox SET commit_oid=$1 WHERE revision BETWEEN $2 AND $3 AND commit_oid IS NULL").bind(oid).bind(first).bind(last).execute(&mut *tx).await?;
        ensure!(
            rows.rows_affected() == (last - first + 1).cast_unsigned(),
            "export_gap"
        );
        sql::commit(tx).await?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct Confirmation<'a> {
    pub owner: &'a str,
    pub digest: &'a str,
    pub session: &'a super::ProductUserSession,
    pub expires_ms: i64,
}
#[derive(Clone, Copy)]
pub struct BlueprintCommit<'a> {
    pub confirmation: Option<Confirmation<'a>>,
    pub base: i64,
    pub digest: &'a str,
}

pub struct NotificationUpdate {
    pub digest: String,
    pub binding: String,
    pub operation: String,
    pub agent_session: Option<String>,
    pub base: i64,
    pub expected_revision: i64,
    pub generation: i64,
    pub completed: Option<bool>,
    pub needs_attention: Option<bool>,
    pub failed: Option<bool>,
}
impl Store {
    pub async fn revise_notification(&self, owner: &str, edit: &NotificationUpdate) -> Result<()> {
        let guard = self.portolan.admit().await?;
        ensure!(
            guard.enabled && crate::managed_calls::valid_id(&edit.operation),
            "invalid_notification_operation"
        );
        let endpoint: String = sql::query_scalar("SELECT endpoint_sha256 FROM automation_notification_prefs WHERE owner_user_id=$1 AND binding_id=$2")
                .bind(owner).bind(&edit.binding).fetch_one(&self.sqlite_auth()?.pool).await?;
        let change = PushChange::Settings(PushSettings {
            endpoint: &endpoint,
            owner,
            max_payload_version: None,
            completed: edit.completed,
            needs_attention: edit.needs_attention,
            failed: edit.failed,
            now_ms: chrono::Utc::now().timestamp_millis(),
            expected: Some(edit),
        });
        self.change_push(&change, true).await?;
        self.portolan.notify.notify_one();
        Ok(())
    }
}

impl Store {
    pub async fn next_portolan_push(&self) -> Result<Option<(i64, i64, String)>> {
        Ok(sql::query_as("SELECT MIN(revision),MAX(revision),commit_oid FROM portolan_outbox
                WHERE pushed=FALSE AND commit_oid IS NOT NULL GROUP BY commit_oid ORDER BY MIN(revision) LIMIT 1")
                .fetch_optional(&self.sqlite().pool).await?)
    }
    pub async fn confirm_portolan_push(&self, first: i64, last: i64, commit: &str) -> Result<()> {
        ensure!(first > 0 && last >= first, "invalid push range");
        let db = self.sqlite();
        let mut tx = sql::begin(&db.pool).await?;
        let cursor=sql::query("UPDATE portolan_watermark SET pushed=$1 WHERE singleton=1 AND pushed=$2 AND exported >= $1")
                .bind(last).bind(first-1).execute(&mut *tx).await?;
        ensure!(cursor.rows_affected() == 1, "push cursor conflict");
        let rows=sql::query("UPDATE portolan_outbox SET pushed=TRUE WHERE revision BETWEEN $1 AND $2 AND commit_oid=$3 AND pushed=FALSE")
                .bind(first).bind(last).bind(commit).execute(&mut *tx).await?;
        ensure!(
            rows.rows_affected() == (last - first + 1).cast_unsigned(),
            "push gap"
        );
        sql::commit(tx).await?;
        Ok(())
    }
    pub async fn notification_revision(
        &self,
        owner: &str,
        binding: &str,
    ) -> Result<Option<(i64, i64)>> {
        Ok(sql::query_as("SELECT p.revision,s.subscription_generation FROM automation_notification_prefs p JOIN web_push_subscriptions s
                ON p.endpoint_sha256=s.endpoint_sha256 AND p.owner_user_id=s.owner_user_id
                WHERE p.owner_user_id=$1 AND p.binding_id=$2")
                .bind(owner).bind(binding).fetch_optional(&self.sqlite_auth()?.pool).await?)
    }
}

impl Store {
    /// Only the same owner, actor and immutable operation payload can replay.
    pub async fn blueprint_replay(
        &self,
        owner: &str,
        session: Option<&str>,
        operation: &str,
        digest: &str,
    ) -> Result<bool> {
        ensure!(
            crate::managed_calls::valid_id(operation),
            "invalid_operation_id"
        );
        let receipt: Option<(String, String)> = sql::query_as(
            "SELECT actor,digest FROM portolan_audit WHERE owner_id=$1 AND operation_id=$2",
        )
        .bind(owner)
        .bind(operation)
        .fetch_optional(&self.sqlite().pool)
        .await?;
        let Some((actor, old)) = receipt else {
            return Ok(false);
        };
        ensure!(
            old == digest && actor == hex_sha256(&serde_json::to_vec(&(owner, session))?),
            "operation_reused"
        );
        Ok(true)
    }
}

mod owed;
pub mod routes;

pub mod defaults;

macro_rules! confirm {
    ($(#[$attr:meta])* $store:ty,$db:ty) => {
        $(#[$attr])*
        impl $store {
            // Lock the same owner row as policy writers, even when capture is off.
            pub(super) async fn confirm_agent_patch(
                &self, tx:&mut sqlx::Transaction<'_,$db>,owner:&str,operation:&str,
                req:&authorization::Request,account:&str,
            )->Result<()> {
                let authorization::Purpose::AgentPatch{admission_revision}=req.purpose else {
                    anyhow::bail!("invalid agent approval")
                };
                let expected=req.registry_revision.ok_or_else(||anyhow::anyhow!("missing account policy"))?;
                let raw=Self::lock_registry(tx,owner,expected).await?
                    .ok_or_else(||anyhow::anyhow!("agent_conflict"))?;
                let registry:super::provider_accounts::Registry=serde_json::from_str(&raw)?;
                ensure!(registry.revision==expected && registry.accounts.iter().any(|a|
                    a.id.as_str()==account && a.available() && a.admission_revision.unwrap_or(expected)==admission_revision
                ),"agent_conflict");
                self.confirm_request(tx,owner,operation,req).await
            }
            pub(super) async fn confirm_agent_edit(&self,tx:&mut sqlx::Transaction<'_,$db>,owner:&str,operation:&str,digest:&str)->Result<()>{
                let Some(req)=authorization::request() else {return Ok(())};
                ensure!(req.purpose==authorization::Purpose::Agent && req.digest==digest,"invalid agent approval");
                self.confirm_request(tx,owner,operation,&req).await
            }
            async fn confirm_request(&self,tx:&mut sqlx::Transaction<'_,$db>,owner:&str,operation:&str,req:&authorization::Request)->Result<()>{
                let digest=&req.digest;
                let confirmation=Confirmation{owner,session:&req.session,digest,expires_ms:req.proof_expires_ms.ok_or_else(||anyhow::anyhow!("missing proof"))?};
                self.confirm_step_up(tx,owner,operation,BlueprintCommit{confirmation:Some(confirmation),base:0,digest}).await
            }
            pub(super) async fn confirm_step_up(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                owner: &str,
                operation: &str,
                commit: BlueprintCommit<'_>,
            ) -> Result<()> {
                let proof = commit
                    .confirmation
                    .ok_or_else(|| anyhow::anyhow!("confirmation required"))?;
                let now = chrono::Utc::now().timestamp_millis();
                let session = proof.session;
                ensure!(
                    proof.owner == owner
                        && session.user_id == owner
                        && proof.digest == commit.digest
                        && session.auth_provider_id.as_deref() == Some("cardea")
                        && session.principal_class != "automation"
                        && session.revoked_at_ms.is_none()
                        && session.expires_at_ms > now
                        && proof.expires_ms > now,
                    "stale_confirmation"
                );
                self.require_session(tx, owner, session).await?;
                let request = authorization::request().ok_or_else(||anyhow::anyhow!("missing authorization"))?;
                ensure!(request.digest == commit.digest && request.session.session_id == session.session_id
                    && request.session.token_hash == session.token_hash && request.proof_expires_ms == Some(proof.expires_ms), "confirmation mismatch");
                request.check(owner,true)?;
                sql::query("INSERT INTO portolan_approvals(proof_id,owner_id,operation_id,digest) VALUES($1,$2,$3,$4)")
                    .bind(request.proof.as_deref()).bind(owner).bind(operation).bind(commit.digest).execute(&mut **tx).await?;
                request.check(owner,true)
            }
            async fn require_session(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                owner: &str,
                session: &super::ProductUserSession,
            ) -> Result<()> {
                let current = self.live_session(tx, owner, &session.token_hash).await?;
                ensure!(
                    current.as_deref() == Some(&session.session_id),
                    "stale_confirmation"
                );
                Ok(())
            }
        }
    };
}
confirm!(SqliteStorage, sqlx::Sqlite);
confirm!(
    #[allow(
        dead_code,
        reason = "Open Agent writers still call these journal methods"
    )]
    PostgresStorage,
    sqlx::Postgres
);

impl SqliteStorage {
    /// Reserve the SQLite writer before short reads of the main Store.
    /// A deferred transaction cannot wait to upgrade its read snapshot.
    pub(super) async fn portolan_tx(
        &self,
        label: &'static str,
        reserve_writer: bool,
    ) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>> {
        if reserve_writer {
            self.policy_write_tx(label).await
        } else {
            Ok(sql::begin(&self.pool).await?)
        }
    }

    /// The ID of a sign-in that is valid now, and stays so until this request
    /// has committed: in the same transaction, or behind the gate if the
    /// sign-ins are in a file of their own.
    async fn live_session(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        owner: &str,
        token_hash: &str,
    ) -> Result<Option<String>> {
        let live = sql::query_scalar(
            "SELECT session_id FROM user_sessions WHERE token_hash=$1 AND user_id=$2 AND revoked_at_ms IS NULL AND expires_at_ms > CAST(strftime('%s','now') AS INTEGER)*1000 AND EXISTS (SELECT 1 FROM users WHERE id=$2 AND disabled_at_ms IS NULL)",
        )
        .bind(token_hash)
        .bind(owner);
        Ok(match self.auth.confirming().await? {
            Some(file) => live.fetch_optional(&file.pool).await?,
            None => live.fetch_optional(&mut **tx).await?,
        })
    }
}

impl PostgresStorage {
    #[allow(dead_code, reason = "Open Agent writers still call this method")]
    pub(super) async fn portolan_tx(
        &self,
        _label: &'static str,
        _reserve_writer: bool,
    ) -> Result<sqlx::Transaction<'static, sqlx::Postgres>> {
        Ok(sql::begin(&self.pool).await?)
    }

    async fn live_session(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        owner: &str,
        token_hash: &str,
    ) -> Result<Option<String>> {
        Ok(sql::query_scalar(
            "SELECT session_id FROM user_sessions WHERE token_hash=$1 AND user_id=$2 AND revoked_at IS NULL AND expires_at>clock_timestamp() AND EXISTS (SELECT 1 FROM users WHERE id=$2 AND disabled_at IS NULL FOR UPDATE) FOR UPDATE",
        )
        .bind(token_hash)
        .bind(owner)
        .fetch_optional(&mut **tx)
        .await?)
    }
}

impl Store {
    /// The completeness gate checks the real catalog after applying every
    /// migration. Temporary rewrite tables are classified separately.
    pub async fn portolan_catalog(&self) -> Result<Vec<String>> {
        Ok(sql::query_scalar("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name <> '_sqlx_migrations' ORDER BY name").fetch_all(&self.sqlite().pool).await?)
    }
}
