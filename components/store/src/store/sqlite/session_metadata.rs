use super::*;
use crate::store::observed_sql as sql;

impl SqliteStorage {
    pub(in crate::store) async fn update_session_usage(
        &self,
        session_id: &str,
        usage: Option<&serde_json::Value>,
    ) -> Result<()> {
        let mut usage = usage.cloned();
        if let Some(value) = usage.as_mut() {
            strip_nul(value);
        }
        sql::query("UPDATE sessions SET last_usage = ?1 WHERE id = ?2")
            .bind(usage)
            .bind(session_id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("UPDATE SQLite session last_usage {session_id}"))?;
        Ok(())
    }

    pub(in crate::store) async fn update_config_options(
        &self,
        session_id: &str,
        options: &serde_json::Value,
    ) -> Result<()> {
        let mut options = options.clone();
        strip_nul(&mut options);
        sql::query("UPDATE sessions SET config_options = ?1, updated_at_ms = ?2 WHERE id = ?3")
            .bind(options)
            .bind(now_ms())
            .bind(session_id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("UPDATE SQLite session config_options {session_id}"))?;
        Ok(())
    }
}

impl SqliteStorage {
    /// See `PostgresStorage::clear_conversation_inner`.
    pub(in crate::store) async fn clear_conversation_inner(
        &self,
        store: &crate::store::Store,
        session_id: &str,
        transcript: Option<i64>,
        fence: Option<crate::store::session_metadata::ClearFence<'_>>,
        also: &[crate::store::session_metadata::ClearFence<'_>],
    ) -> Result<Option<serde_json::Value>> {
        let (mut tx, prepared) =
            Box::pin(crate::store::eval_sources::pre_delete::begin_clear_sqlite(
                store,
                &self.pool,
                session_id,
                transcript.is_some(),
            ))
            .await?;
        let now = now_ms();
        let merged = if let Some((key, proposed)) = fence {
            Some(
                crate::store::session_agents::merge_clear_fence_sqlite(
                    &mut tx,
                    session_id,
                    key,
                    proposed,
                    transcript.is_some(),
                )
                .await?,
            )
        } else {
            None
        };
        let fence = fence
            .zip(merged.as_ref())
            .map(|((key, _), value)| (key, value));
        crate::store::native_conversation_purges::writers::enqueue_released_on_clear_sqlite(
            &mut tx,
            session_id,
            transcript.is_some(),
            fence.is_some(),
            prepared.children(),
            now,
        )
        .await?;
        if let Some(calls_before_ms) = transcript {
            crate::store::session_lineage::seal_lineage_on_clear_sqlite(&mut tx, session_id, now)
                .await?;
            crate::store::transcripts::note_clear(&mut tx, session_id, now).await?;
            crate::store::turn_cache_facts::project_missing_for_session_sqlite(&mut tx, session_id)
                .await?;
            sql::query("DELETE FROM events WHERE session_id = ?1")
                .bind(session_id)
                .execute(&mut *tx)
                .await
                .with_context(|| format!("DELETE SQLite events for {session_id}"))?;
            crate::store::session_widgets::clear_transcript_projections_sqlite(&mut tx, session_id)
                .await?;
            crate::store::subagents::clear_on_transcript_clear_sqlite(&mut tx, session_id, now)
                .await?;
            clear_work(&mut tx, session_id, calls_before_ms, now).await?;
        }
        if fence.is_some() {
            sql::query(
                "UPDATE sessions SET agent_session_id = NULL, updated_at_ms = ?1 WHERE id = ?2",
            )
            .bind(now)
            .bind(session_id)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("UPDATE SQLite session agent_session_id {session_id}"))?;
            crate::store::session_agents::mirror_sqlite(&mut tx, session_id).await?;
        }
        for (key, value) in fence.into_iter().chain(also.iter().copied()) {
            sql::query(
                "INSERT INTO settings(key, value, updated_at_ms) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value, \
                 updated_at_ms = excluded.updated_at_ms",
            )
            .bind(key)
            .bind(value)
            .bind(now)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("UPSERT SQLite Hub setting {key}"))?;
        }
        sql::commit(tx)
            .await
            .context(crate::store::session_metadata::CommitUnconfirmed)?;
        Ok(merged)
    }
}

impl SqliteStorage {
    pub(in crate::store) async fn apply_session_metadata_batch(
        &self,
        entries: &[crate::store::session_metadata::PreparedMetadataEntry],
    ) -> Result<()> {
        let mut tx = sql::immediate(&self.pool, "sessions::apply_session_metadata_batch").await?;
        let now = now_ms();
        for entry in entries {
            let has_status = entry.status.is_some();
            let status = entry.status.map(status_to_str);
            let (has_agent, agent) = entry.agent_session_id.as_update();
            let agent = agent.map(String::as_str);
            if has_agent {
                crate::store::native_conversation_purges::writers::track_agent_session_id_change_sqlite(
                    &mut tx,
                    &entry.session_id,
                    agent,
                    now,
                )
                .await?;
            }
            let has_options = entry.config_options.is_some();
            let options = entry.config_options.as_ref();
            let (has_usage, usage) = entry.last_usage.as_update();
            sql::query(
                "UPDATE sessions                  SET status = CASE WHEN ?2 THEN ?3 ELSE status END,                      agent_session_id = CASE WHEN ?4 THEN ?5 ELSE agent_session_id END,                      config_options = CASE WHEN ?6 THEN ?7 ELSE config_options END,                      last_usage = CASE WHEN ?8 THEN ?9 ELSE last_usage END,                      updated_at_ms = CASE WHEN (?2 OR ?4 OR ?6) THEN ?10 ELSE updated_at_ms END                  WHERE id = ?1",
            )
            .bind(&entry.session_id)
            .bind(has_status)
            .bind(status)
            .bind(has_agent)
            .bind(agent)
            .bind(has_options)
            .bind(options)
            .bind(has_usage)
            .bind(usage)
            .bind(now)
            .execute(&mut *tx)
            .await
            .with_context(|| {
                format!("UPDATE SQLite session metadata batch {}", entry.session_id)
            })?;
            crate::store::session_agents::mirror_sqlite(&mut tx, &entry.session_id).await?;
        }
        sql::commit(tx).await?;
        Ok(())
    }
}

impl SqliteStorage {
    pub(in crate::store) async fn get_setting(
        &self,
        key: &str,
    ) -> Result<Option<serde_json::Value>> {
        if !crate::model::settings_keys::is_persisted_setting_key(key) {
            return Ok(None);
        }
        sql::query_scalar("SELECT value FROM settings WHERE key = ?1")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .with_context(|| format!("SELECT SQLite Hub setting {key}"))
    }

    pub(in crate::store) async fn insert_session_idempotent(
        &self,
        meta: &SessionMeta,
    ) -> Result<()> {
        let _ = self
            .insert_session_idempotent_with_enrollment(meta, None)
            .await?;
        Ok(())
    }

    pub(in crate::store) async fn insert_session_idempotent_with_enrollment(
        &self,
        meta: &SessionMeta,
        enrollment: Option<&crate::store::experiments::SessionEnrollmentInput>,
    ) -> Result<Vec<crate::store::experiments::SessionExperimentAssignmentRecord>> {
        let mut tx = sql::immediate(
            &self.pool,
            "sessions::insert_session_idempotent_with_enrollment",
        )
        .await?;
        let result = sql::query(
            "INSERT INTO sessions(id, provider, provider_version, provider_generation_digest, \
             provider_auth_generation, provider_behavior, machine_id, workspace_id, workspace_name, \
             workspace_source_path, cwd, title, origin, status, next_seq, system, owner_user_id, execution_binding, provider_account_id, created_at_ms,required_policy_schema) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0, ?15, ?16, ?17, ?18, COALESCE(?19, CAST(strftime('%s', 'now') AS INTEGER) * 1000),(SELECT required_policy_schema FROM session_policy_intents WHERE session_id=?1)) \
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(&meta.id)
        .bind(&meta.provider)
        .bind(&meta.provider_version)
        .bind(&meta.provider_generation_digest)
        .bind(
            meta.provider_auth_generation
                .and_then(|value| i64::try_from(value).ok()),
        )
        .bind(
            meta.provider_behavior
                .as_ref()
                .map(serde_json::to_value)
                .transpose()?,
        )
        .bind(&meta.machine_id)
        .bind(meta.workspace_id.as_deref())
        .bind(meta.workspace_name.as_deref())
        .bind(meta.workspace_source_path.as_deref())
        .bind(&meta.cwd)
        .bind(strip_nul_str(&meta.title))
        .bind(origin_to_str(meta.origin))
        .bind(status_to_str(meta.status))
        .bind(meta.system)
        // The synthetic local principal has no users row. Its identity is
        // recorded by the policy intent and verified snapshot instead.
        .bind(crate::store::session_metadata::session_owner_fk(meta.owner_user_id.as_deref()))
        .bind(meta.execution_binding.as_ref().map(crate::execution_environment::ExecutionBinding::record))
        .bind(meta.provider_account_id.as_str())
        .bind(meta.created_at_ms)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("INSERT SQLite session {}", meta.id))?;
        if result.rows_affected() == 1 {
            crate::store::session_agents::mirror_sqlite(&mut tx, &meta.id).await?;
            let assignments =
                crate::store::experiments::enroll_session_in_tx_sqlite(&mut tx, meta, enrollment)
                    .await?;
            sql::commit(tx).await?;
            return Ok(assignments);
        }
        let existing: Option<crate::store::session_metadata::CreationIdentityRow> = sql::query_as(
            "SELECT provider, machine_id, cwd, origin, system, COALESCE(owner_user_id,CASE WHEN required_policy_schema=1 THEN 'local' END), \
             execution_binding, provider_account_id FROM sessions WHERE id = ?1",
        )
        .bind(&meta.id)
        .fetch_optional(&mut *tx)
        .await
        .with_context(|| format!("verify existing SQLite session {}", meta.id))?;
        if existing
            .as_ref()
            .is_some_and(|row| crate::store::session_metadata::creation_identity_matches(meta, row))
        {
            sql::commit(tx).await?;
            return Ok(Vec::new());
        }
        Err(anyhow::Error::new(
            crate::store::SessionInsertConflictError(format!(
                "session {} already exists with a different creation identity",
                meta.id
            )),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NullableFieldUpdate, SessionMetadataBatchEntry, fixtures::session};

    #[tokio::test]
    async fn sqlite_events_count_uses_covering_index_and_tracks_mutations() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("count-index.sqlite3");
        let url = format!("sqlite://{}?mode=rwc", db.display());
        let store = Store::connect(&url, dir.path().join("artifacts")).await?;
        store.migrate().await?;
        let StorageBackend::Sqlite(sqlite) = &store.backend else {
            panic!("expected SQLite backend");
        };
        let plan: Vec<(i64, i64, i64, String)> =
            sql::query_as("EXPLAIN QUERY PLAN SELECT count(*) FROM events")
                .fetch_all(&sqlite.pool)
                .await?;
        assert!(
            plan.iter()
                .any(|(_, _, _, detail)| detail.contains("COVERING INDEX events_seq_idx")),
            "expected covering index scan on events_seq_idx, got: {plan:?}"
        );

        let meta = session("sess-count");
        store.insert_session(&meta).await?;
        let (_, before, _) = store.storage_metrics().await?;
        assert_eq!(before, 0);

        let batch = vec![
            Envelope {
                session_id: "sess-count".to_owned(),
                seq: 1,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "a"}
                    }),
                },
                cmid: None,
            },
            Envelope {
                session_id: "sess-count".to_owned(),
                seq: 2,
                event: Event::TurnEnd {
                    stop_reason: "end_turn".to_owned(),
                    usage: None,
                },
                cmid: None,
            },
        ];
        let hw = HashMap::from([("sess-count".to_owned(), 3)]);
        store.upsert_event_batch(&batch, &hw).await?;
        assert_eq!(store.storage_metrics().await?.1, 2);

        // Upsert on existing (session_id, seq) keeps count exact.
        let updated = vec![Envelope {
            session_id: "sess-count".to_owned(),
            seq: 1,
            event: Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "ab"}
                }),
            },
            cmid: None,
        }];
        store.upsert_event_batch(&updated, &hw).await?;
        assert_eq!(store.storage_metrics().await?.1, 2);

        store.clear_events("sess-count", i64::MAX).await?;
        assert_eq!(store.storage_metrics().await?.1, 0);
        Ok(())
    }

    #[tokio::test]
    async fn sqlite_session_metadata_batch_applies_fields_and_preserves_usage_timestamp()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("meta-batch.sqlite3");
        let url = format!("sqlite://{}?mode=rwc", db.display());
        let store = Store::connect(&url, dir.path().join("artifacts")).await?;
        store.migrate().await?;
        let mut s1 = session("sess-1");
        s1.agent_session_id = Some("old-agent".to_owned());
        let s2 = session("sess-2");
        store.insert_session(&s1).await?;
        store.insert_session(&s2).await?;

        let StorageBackend::Sqlite(sqlite) = &store.backend else {
            panic!("expected SQLite backend");
        };
        let s2_updated_before: i64 =
            sql::query_scalar("SELECT updated_at_ms FROM sessions WHERE id = 'sess-2'")
                .fetch_one(&sqlite.pool)
                .await?;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;

        let usage = crate::agent_model::SessionUsage {
            used: 1234,
            size: 200_000,
            raw: serde_json::json!({"ok": "v\0"}),
            observed_at_ms: 42,
            compacted_at_ms: None,
        };
        store
            .apply_session_metadata_batch(&[
                SessionMetadataBatchEntry {
                    session_id: "sess-1".to_owned(),
                    status: Some(Status::Busy),
                    agent_session_id: NullableFieldUpdate::Set(Some("new-agent".to_owned())),
                    config_options: Some(serde_json::json!([{"id":"mode","value":"fast\0"}])),
                    last_usage: NullableFieldUpdate::Set(Some(usage.clone())),
                },
                SessionMetadataBatchEntry {
                    session_id: "sess-2".to_owned(),
                    status: None,
                    agent_session_id: NullableFieldUpdate::Unchanged,
                    config_options: None,
                    last_usage: NullableFieldUpdate::Set(Some(usage)),
                },
            ])
            .await?;

        let s2_updated_after: i64 =
            sql::query_scalar("SELECT updated_at_ms FROM sessions WHERE id = 'sess-2'")
                .fetch_one(&sqlite.pool)
                .await?;
        assert_eq!(
            s2_updated_before, s2_updated_after,
            "last_usage-only update must not bump updated_at_ms"
        );

        let loaded = store.load_all().await?;
        let loaded_s1 = loaded.iter().find(|s| s.meta.id == "sess-1").expect("s1");
        assert_eq!(loaded_s1.meta.status, Status::Busy);
        assert_eq!(
            loaded_s1.meta.agent_session_id.as_deref(),
            Some("new-agent")
        );
        assert_eq!(loaded_s1.meta.context_used, 1234);
        assert_eq!(
            loaded_s1.config_options,
            Some(serde_json::json!([{"id":"mode","value":"fast"}]))
        );
        let loaded_s2 = loaded.iter().find(|s| s.meta.id == "sess-2").expect("s2");
        assert_eq!(loaded_s2.meta.status, s2.status);
        assert_eq!(loaded_s2.meta.context_used, 1234);

        // Explicit None clears agent_session_id and last_usage without touching status.
        store
            .apply_session_metadata_batch(&[SessionMetadataBatchEntry {
                session_id: "sess-1".to_owned(),
                status: None,
                agent_session_id: NullableFieldUpdate::Set(None),
                config_options: None,
                last_usage: NullableFieldUpdate::Set(None),
            }])
            .await?;
        let loaded = store.load_all().await?;
        let loaded_s1 = loaded.iter().find(|s| s.meta.id == "sess-1").expect("s1");
        assert_eq!(loaded_s1.meta.status, Status::Busy);
        assert_eq!(loaded_s1.meta.agent_session_id, None);
        assert_eq!(loaded_s1.meta.usage, None);

        Ok(())
    }

    #[tokio::test]
    async fn sqlite_session_metadata_batch_skips_nul_agent_session_id_without_affecting_peers()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("meta-nul.sqlite3");
        let url = format!("sqlite://{}?mode=rwc", db.display());
        let store = Store::connect(&url, dir.path().join("artifacts")).await?;
        store.migrate().await?;
        store.insert_session(&session("sess-1")).await?;
        store.insert_session(&session("sess-2")).await?;
        store
            .apply_session_metadata_batch(&[
                SessionMetadataBatchEntry {
                    session_id: "sess-1".to_owned(),
                    status: Some(Status::Running),
                    agent_session_id: NullableFieldUpdate::Set(Some("bad\0id".to_owned())),
                    config_options: None,
                    last_usage: NullableFieldUpdate::Unchanged,
                },
                SessionMetadataBatchEntry {
                    session_id: "sess-2".to_owned(),
                    status: Some(Status::Busy),
                    agent_session_id: NullableFieldUpdate::Set(Some("good-id".to_owned())),
                    config_options: None,
                    last_usage: NullableFieldUpdate::Unchanged,
                },
            ])
            .await?;
        let loaded = store.load_all().await?;
        let loaded_s1 = loaded.iter().find(|s| s.meta.id == "sess-1").expect("s1");
        let loaded_s2 = loaded.iter().find(|s| s.meta.id == "sess-2").expect("s2");
        assert_eq!(loaded_s1.meta.status, Status::Running);
        assert_eq!(loaded_s1.meta.agent_session_id, None);
        assert_eq!(loaded_s2.meta.status, Status::Busy);
        assert_eq!(loaded_s2.meta.agent_session_id.as_deref(), Some("good-id"));
        Ok(())
    }
}

/// The calls, commands and workflows of a cleared conversation, and their notices.
/// Those in the Home ledger are only noted.
async fn clear_work(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session: &str,
    calls_before_ms: i64,
    now: i64,
) -> Result<()> {
    use crate::store::{background_commands, managed_calls, notices, workflows};
    if notices::note_work_clear(tx, session, calls_before_ms, now).await? {
        return Ok(());
    }
    managed_calls::clear_calls_on_transcript_clear_sqlite(tx, session, calls_before_ms).await?;
    background_commands::clear_on_transcript_clear_sqlite(tx, session, now).await?;
    workflows::clear_on_transcript_clear_sqlite(tx, session, now).await
}
