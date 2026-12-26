//! Guard the consolidated startup-migration contract.

#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

#[test]
#[allow(clippy::too_many_lines)] // One migration fixture verifies preservation and both new constraints.
fn sqlite_generic_provider_actions_migration_preserves_rows_and_accepts_plugin_ids() {
    let connection = rusqlite::Connection::open_in_memory().expect("open SQLite database");
    connection
        .execute_batch(
            r"
            CREATE TABLE scheduled_provider_actions (
                provider TEXT PRIMARY KEY CHECK (provider IN ('codex', 'xai')),
                action TEXT NOT NULL CHECK (action = 'rate_limit_reset'),
                fire_at_ms INTEGER NOT NULL,
                idempotency_key TEXT NOT NULL,
                attempt_count INTEGER NOT NULL DEFAULT 0,
                next_attempt_at_ms INTEGER
            );
            CREATE TABLE provider_action_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                provider TEXT NOT NULL CHECK (provider IN ('codex', 'xai')),
                action TEXT NOT NULL CHECK (action = 'rate_limit_reset'),
                trigger TEXT NOT NULL CHECK (trigger IN ('manual', 'scheduled')),
                status TEXT NOT NULL CHECK (
                    status IN ('scheduled', 'started', 'retrying', 'succeeded', 'failed', 'unknown', 'cancelled')
                ),
                phase TEXT NOT NULL,
                message TEXT NOT NULL,
                credit_id TEXT,
                idempotency_suffix TEXT,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX provider_action_logs_created_idx
                ON provider_action_logs(created_at_ms DESC);
            INSERT INTO scheduled_provider_actions VALUES
                ('codex', 'rate_limit_reset', 100, 'codex-reset', 2, 200);
            INSERT INTO provider_action_logs
                (id, provider, action, trigger, status, phase, message, created_at_ms)
            VALUES (41, 'xai', 'rate_limit_reset', 'scheduled', 'succeeded', 'done', 'ok', 100);
            ",
        )
        .expect("create predecessor Provider-action schema");
    connection
        .execute_batch(include_str!(
            "../migrations/sqlite/0017_generic_provider_actions.sql"
        ))
        .expect("apply generic Provider-action migration");

    let preserved: (String, i64) = connection
        .query_row(
            "SELECT idempotency_key, attempt_count FROM scheduled_provider_actions \
             WHERE provider = 'codex'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("read preserved scheduled Provider action");
    assert_eq!(preserved, ("codex-reset".to_owned(), 2));
    let preserved_log: String = connection
        .query_row(
            "SELECT provider FROM provider_action_logs WHERE id = 41",
            [],
            |row| row.get(0),
        )
        .expect("read preserved Provider action log");
    assert_eq!(preserved_log, "xai");

    connection
        .execute(
            "INSERT INTO scheduled_provider_actions \
             (provider, action, fire_at_ms, idempotency_key, next_attempt_at_ms) \
             VALUES ('future-reset', 'rate_limit_reset', 300, 'future-reset', 300)",
            [],
        )
        .expect("insert a plugin-declared reset provider");
    connection
        .execute(
            "INSERT INTO provider_action_logs \
             (provider, action, trigger, status, phase, message, created_at_ms) \
             VALUES ('future-reset', 'rate_limit_reset', 'scheduled', 'scheduled', 'queued', 'ok', 300)",
            [],
        )
        .expect("insert a plugin-declared Provider action log");
    let next_log_id: i64 = connection
        .query_row(
            "SELECT id FROM provider_action_logs WHERE provider = 'future-reset'",
            [],
            |row| row.get(0),
        )
        .expect("read plugin-declared Provider action log");
    assert_eq!(
        next_log_id, 42,
        "AUTOINCREMENT sequence must survive rebuild"
    );

    for provider in [
        "",
        "Future",
        "-future",
        "future-",
        "future--reset",
        "future_reset",
    ] {
        assert!(
            connection
                .execute(
                    "INSERT INTO scheduled_provider_actions \
                     (provider, action, fire_at_ms, idempotency_key, next_attempt_at_ms) \
                     VALUES (?1, 'rate_limit_reset', 400, ?1, 400)",
                    [provider],
                )
                .is_err(),
            "database accepted invalid Provider action id {provider:?}"
        );
    }
    let oversized_provider = "a".repeat(65);
    assert!(
        connection
            .execute(
                "INSERT INTO provider_action_logs \
                 (provider, action, trigger, status, phase, message, created_at_ms) \
                 VALUES (?1, 'rate_limit_reset', 'scheduled', 'scheduled', 'queued', 'bad', 400)",
                [&oversized_provider],
            )
            .is_err(),
        "database accepted an oversized Provider action id"
    );
}

#[test]
fn sqlite_passkey_frequency_migration_tightens_retired_values() {
    let connection = rusqlite::Connection::open_in_memory().expect("open SQLite database");
    connection
        .execute_batch(
            "CREATE TABLE users (id TEXT PRIMARY KEY, passkey_reauth_interval_ms INTEGER NOT NULL);\
             INSERT INTO users VALUES\
             ('a', 14400000), ('b', 28800000), ('c', 43200000),\
             ('d', 86400000), ('e', 259200000), ('f', 604800000),\
             ('g', 1209600000);",
        )
        .expect("create predecessor Passkey schema");
    connection
        .execute_batch(include_str!(
            "../migrations/sqlite/0013_passkey_verification_frequency.sql"
        ))
        .expect("apply Passkey verification frequency migration");

    let mut statement = connection
        .prepare("SELECT passkey_verification_interval_ms FROM users ORDER BY id")
        .expect("prepare migrated interval query");
    let values = statement
        .query_map([], |row| row.get::<_, i64>(0))
        .expect("query migrated intervals")
        .collect::<Result<Vec<_>, _>>()
        .expect("read migrated intervals");
    assert_eq!(
        values,
        vec![
            14_400_000,
            21_600_000,
            43_200_000,
            86_400_000,
            259_200_000,
            86_400_000,
            86_400_000,
        ]
    );
    assert!(
        connection
            .execute(
                "UPDATE users SET passkey_verification_interval_ms = 604800000 WHERE id = 'a'",
                [],
            )
            .is_err(),
        "retired seven-day values must fail the new database constraint"
    );
}

#[test]
fn sqlite_session_auth_method_migration_preserves_legacy_sessions() {
    let connection = rusqlite::Connection::open_in_memory().expect("open SQLite database");
    connection
        .execute_batch(
            "CREATE TABLE user_sessions (token_hash TEXT PRIMARY KEY);\
             INSERT INTO user_sessions VALUES ('legacy');",
        )
        .expect("create predecessor session schema");
    connection
        .execute_batch(include_str!(
            "../migrations/sqlite/0014_session_primary_auth_method.sql"
        ))
        .expect("apply session authentication method migration");

    let legacy: Option<String> = connection
        .query_row(
            "SELECT primary_auth_method FROM user_sessions WHERE token_hash = 'legacy'",
            [],
            |row| row.get(0),
        )
        .expect("read legacy authentication method");
    assert_eq!(legacy, None);
    connection
        .execute(
            "UPDATE user_sessions SET primary_auth_method = 'cardea' WHERE token_hash = 'legacy'",
            [],
        )
        .expect("bind legacy session to a provider");
    assert!(
        connection
            .execute(
                "UPDATE user_sessions SET primary_auth_method = 'Cardea' WHERE token_hash = 'legacy'",
                [],
            )
            .is_err(),
        "provider IDs must retain the canonical login-method shape"
    );
}

#[test]
#[allow(clippy::too_many_lines)] // Keep the populated fixture and its preservation checks together.
fn sqlite_pinned_doc_plugin_resource_migration_preserves_rows_and_enforces_constraint() {
    use rusqlite::types::Value;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    db.execute_batch(include_str!(
        "../migrations/sqlite/0093_session_pinned_docs.sql"
    ))
    .unwrap();
    db.execute_batch(include_str!(
        "../migrations/sqlite/0098_pinned_doc_request_feedback.sql"
    ))
    .unwrap();
    db.execute_batch(
        "INSERT INTO session_doc_snapshots VALUES
            ('owner', 'current', X'61', 1, 0, 1),
            ('owner', 'previous', X'62', 1, 0, 2);
         INSERT INTO session_pinned_docs VALUES
            ('doc', 'owner', 'session', 'agent', 'unpinned', 'vasco_spec',
             'title', 'agent', 'summary', 'change', 'path', 'message', 'draft',
             'machine', 'branch', 'head', 'closed', 'revision', 'digest',
             'current', 'previous', 1, 'folder', 3, 'card', 4, 5, 6, 1);
         INSERT INTO session_pinned_docs
            (id, owner_user_id, presented_by, source_kind, title, title_source,
             revision_label, snapshot_sha, created_at_ms, updated_at_ms)
            VALUES ('detached', 'owner', 'human', 'draft_ref', 'draft', 'human',
                    'revision', 'previous', 7, 8);",
    )
    .unwrap();
    let rows = |columns: usize| {
        let mut stmt = db
            .prepare("SELECT * FROM session_pinned_docs ORDER BY id")
            .unwrap();
        stmt.query_map([], |row| {
            (0..columns)
                .map(|index| row.get::<_, Value>(index))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let indexes = || {
        let mut stmt = db.prepare("SELECT name, sql FROM sqlite_master WHERE type = 'index' AND tbl_name = 'session_pinned_docs' AND sql IS NOT NULL ORDER BY name").unwrap();
        stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let before = rows(29);
    let before_indexes = indexes();
    db.execute_batch(include_str!(
        "../migrations/sqlite/0100_pinned_doc_plugin_resource.sql"
    ))
    .unwrap();
    assert_eq!(rows(29), before);
    assert_eq!(indexes(), before_indexes);
    assert!(
        rows(33)
            .iter()
            .all(|row| row[29..].iter().all(|v| *v == Value::Null))
    );
    assert!(
        db.execute(
            "UPDATE session_pinned_docs SET source_kind = 'plugin_resource' WHERE id = 'doc'",
            []
        )
        .is_err()
    );
    db.execute("UPDATE session_pinned_docs SET source_kind = 'plugin_resource', resource_plugin_id = 'plugin', resource_kind = 'issue', resource_uri = 'uri', resource_key = 'key' WHERE id = 'doc'", []).unwrap();
    for column in [
        "resource_plugin_id",
        "resource_kind",
        "resource_uri",
        "resource_key",
        "title",
        "snapshot_sha",
    ] {
        assert!(
            db.execute(
                &format!("UPDATE session_pinned_docs SET {column} = NULL WHERE id = 'doc'"),
                []
            )
            .is_err()
        );
    }
    for update in [
        "source_kind = 'unknown'",
        "status = 'unknown'",
        "presented_by = 'unknown'",
        "title_source = 'unknown'",
        "snapshot_sha = 'missing'",
        "previous_snapshot_sha = 'missing'",
    ] {
        assert!(
            db.execute(
                &format!("UPDATE session_pinned_docs SET {update} WHERE id = 'doc'"),
                []
            )
            .is_err()
        );
    }
}

#[test]
fn sqlite_session_agents_preserves_predecessor_rows_and_conflict_targets() {
    let c = rusqlite::Connection::open_in_memory().unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;
       CREATE TABLE sessions(id TEXT PRIMARY KEY,provider TEXT NOT NULL,provider_account_id TEXT NOT NULL,provider_version TEXT NOT NULL,provider_generation_digest TEXT NOT NULL,provider_auth_generation INTEGER,provider_behavior TEXT,config_preferences TEXT,execution_binding TEXT,agent_session_id TEXT,created_at_ms INTEGER);
       CREATE TABLE provider_account_operations(owner_user_id TEXT,operation_id TEXT,PRIMARY KEY(owner_user_id,operation_id));
       CREATE TABLE session_native_conversations(session_id TEXT,native_conversation_id TEXT,PRIMARY KEY(session_id,native_conversation_id));
       CREATE TABLE subagent_events(session_id TEXT);
       CREATE TABLE transcript_anchors(session_id TEXT);
       CREATE TABLE session_experiment_assignments(session_id TEXT,session_created_at_ms INTEGER,experiment_id TEXT,layer TEXT,arm_id TEXT,PRIMARY KEY(session_id,session_created_at_ms,experiment_id));
       CREATE UNIQUE INDEX idx_sea_one_effective_per_layer ON session_experiment_assignments(session_id,session_created_at_ms,layer) WHERE arm_id IS NOT NULL;
       CREATE TABLE experiment_mcp_call_facts(session_id TEXT);
       CREATE TABLE turn_cache_facts(session_id TEXT);
       CREATE TABLE session_cache_events(session_id TEXT);
       CREATE TABLE events(session_id TEXT,seq INTEGER,payload TEXT);
       CREATE INDEX events_context_boundary_idx ON events(session_id,seq DESC) WHERE json_extract(payload,'$.update.sessionUpdate') IN ('context_cleared','context_rolled_over');
       CREATE INDEX events_session_context_marker_idx ON events(session_id,seq DESC,json_extract(payload,'$.update.sessionUpdate')) WHERE json_extract(payload,'$.kind')='update' AND json_extract(payload,'$.update.sessionUpdate') IN ('user_message_chunk','cowboy_fork_origin','context_cleared','context_rolled_over');
       INSERT INTO sessions VALUES ('legacy','codex','default','1','digest',7,NULL,'{}',NULL,'native',5);
       INSERT INTO session_native_conversations VALUES ('legacy','native');
       INSERT INTO session_experiment_assignments VALUES ('legacy',5,'e','prompt','a');").unwrap();
    c.execute_batch(include_str!("../migrations/sqlite/0101_session_agents.sql"))
        .unwrap();
    let agent: (i64,String,i64,String)=c.query_row("SELECT agent_no,provider,provider_auth_generation,agent_session_id FROM session_agents WHERE session_id='legacy'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(agent, (1, "codex".into(), 7, "native".into()));
    let segment: (i64, i64) = c
        .query_row(
            "SELECT start_seq,agent_no FROM session_agent_segments WHERE session_id='legacy'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(segment, (0, 1));
    c.execute_batch("INSERT INTO session_native_conversations(session_id,native_conversation_id) VALUES ('legacy','native') ON CONFLICT(session_id,native_conversation_id) DO NOTHING;
       INSERT INTO session_experiment_assignments(session_id,session_created_at_ms,experiment_id,layer,arm_id) VALUES ('legacy',5,'e','prompt','a') ON CONFLICT(session_id,session_created_at_ms,experiment_id) DO NOTHING;
       SELECT seq FROM events INDEXED BY events_context_boundary_idx WHERE session_id='legacy' AND json_extract(payload,'$.update.sessionUpdate') IN ('context_cleared','context_rolled_over');
       SELECT seq FROM events INDEXED BY events_session_context_marker_idx WHERE session_id='legacy' AND json_extract(payload,'$.kind')='update' AND json_extract(payload,'$.update.sessionUpdate') IN ('user_message_chunk','cowboy_fork_origin','context_cleared','context_rolled_over');").unwrap();
}

#[test]
fn sqlite_project_environments_migration_preserves_profiles_and_bindings() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    db.execute_batch(include_str!(
        "../migrations/sqlite/0122_p10_management_plane.sql"
    ))
    .unwrap();
    let digest = "a".repeat(64);
    let insert = |kind: &str, operation: &str| {
        db.execute(
            "INSERT INTO p10_management_profiles VALUES ('owner', ?1, 'slug', 1, '{}', '[]', ?2, FALSE, '', 1, ?3)",
            [kind, &digest, operation],
        )
    };
    insert("call_policy", "one").unwrap();
    assert!(insert("project_environment", "two").is_err());
    let bind = "INSERT INTO p10_profile_bindings VALUES ('owner', 'agent', ?1, 1, 'call_policy', ?2, 1, ?3, 1)";
    db.execute(bind, ["agent", "slug", &digest]).unwrap();
    let indexes = || {
        let mut stmt = db.prepare("SELECT name, sql FROM sqlite_master WHERE type = 'index' AND tbl_name IN ('p10_management_profiles', 'p10_profile_bindings') AND sql IS NOT NULL ORDER BY name").unwrap();
        stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let before = indexes();
    db.execute_batch(include_str!(
        "../migrations/sqlite/0123_project_environments.sql"
    ))
    .unwrap();
    assert_eq!(indexes(), before);
    let rows: (i64, i64) = db
        .query_row(
            "SELECT (SELECT COUNT(*) FROM p10_management_profiles WHERE kind = 'call_policy' AND operation_id = 'one'), (SELECT COUNT(*) FROM p10_profile_bindings WHERE target_id = 'agent')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(rows, (1, 1));
    insert("project_environment", "two").unwrap();
    assert!(insert("unknown", "three").is_err());
    // The moved bindings still reference the profiles table by its name.
    assert!(db.execute(bind, ["other", "missing", &digest]).is_err());
}
