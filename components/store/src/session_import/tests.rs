use serde_json::json;

use super::*;
use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};
use crate::session_rows::Use;
use crate::store::Store;
use crate::store::fixtures::{TestPool, session};
use crate::store::session_export::{TABLES, schema};

mod work;

const S: &str = "sess-1";

struct Main {
    store: Store,
    _dir: tempfile::TempDir,
}

impl Main {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store.insert_session(&session(S)).await.unwrap();
        let main = Self { store, _dir: dir };
        main.setting(TRANSCRIPT, &json!("moved")).await;
        main
    }

    async fn sql(&self, text: &str) {
        let TestPool::Sqlite(pool) = self.store.test_pool() else {
            panic!("a SQLite Store");
        };
        let text = sqlx::AssertSqlSafe(text.to_owned());
        sqlx::raw_sql(text).execute(pool).await.unwrap();
    }

    async fn setting(&self, prefix: &str, value: &Value) {
        let value = value.to_string().replace('\'', "''");
        self.sql(&format!(
            "INSERT OR REPLACE INTO settings(key,value) VALUES('{prefix}{S}','{value}')"
        ))
        .await;
    }

    async fn read(&self) -> StoredSession {
        self.store.stored_session(S).await.unwrap().unwrap()
    }

    async fn refused(&self) -> Vec<&'static str> {
        let found = refusals(&self.read().await);
        found.iter().map(Refusal::name).collect()
    }
}

fn row(id: &str, cmid: Option<&str>) -> Value {
    json!({"id": id, "text": "t", "cmid": cmid})
}

fn home(dir: &std::path::Path) -> HomeWriter {
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let mut home = HomeWriter::open(dir, 10, 1_000, Startup::Live, evidence).unwrap();
    home.install_core::<SessionTables>().unwrap();
    home
}

#[tokio::test]
async fn every_column_that_names_a_session_is_in_the_list() {
    let main = Main::new().await;
    let schema = schema(&main.store).await;
    for (table, column) in &schema {
        let listed = TABLES
            .iter()
            .any(|(known, name, _)| known == table && name == column);
        // `session_work` and other views have their rows from these tables.
        assert!(
            listed || !column.contains("session"),
            "decide what the move of a session does with {table}.{column}"
        );
    }
    let references = main
        .store
        .texts(
            "SELECT t.name || '.' || f.\"from\" FROM sqlite_master t
             JOIN pragma_foreign_key_list(t.name) f WHERE t.type='table' AND f.\"table\"='sessions'",
        )
        .await;
    assert!(!references.is_empty());
    for reference in references {
        let listed = TABLES
            .iter()
            .any(|(table, column, _)| format!("{table}.{column}") == reference);
        assert!(listed, "decide what the move does with {reference}");
    }
    for (table, column, _) in TABLES {
        let there = schema
            .iter()
            .any(|(known, name)| known == table && name == column);
        assert!(there, "{table}.{column} is gone");
    }
}

#[tokio::test]
async fn every_column_and_every_setting_of_a_session_is_in_a_list() {
    let main = Main::new().await;
    let columns: Vec<_> = main.read().await.columns.into_keys().collect();
    let mut listed: Vec<_> = COLUMNS.iter().map(|(name, _)| *name).collect();
    listed.sort_unstable();
    assert_eq!(columns, listed);

    let prefixes: BTreeSet<_> = SETTINGS.iter().map(|(prefix, _)| *prefix).collect();
    assert_eq!(prefixes.len(), SETTINGS.len(), "one entry for each");
    for key in keys::examples() {
        if let Some(prefix) = key.strip_suffix("sess-1") {
            assert!(prefixes.contains(prefix), "decide about {prefix}");
        }
    }
    for prefix in keys::SESSION_STATE_PREFIXES {
        assert!(prefixes.contains(prefix), "decide about {prefix}");
    }
}

#[tokio::test]
async fn an_idle_session_may_move_and_reading_it_changes_nothing() {
    let main = Main::new().await;
    assert_eq!(main.refused().await, Vec::<&str>::new());
    let before = main.read().await;
    assert_eq!(before, main.read().await);
    assert!(main.store.stored_session("other").await.unwrap().is_none());
    // The ID of one session can be the end of another's.
    main.sql("INSERT INTO settings(key,value) VALUES('session_fork:x-sess-1','{}')")
        .await;
    assert_eq!(before, main.read().await);
}

#[tokio::test]
async fn a_session_with_an_unknown_setting_is_refused() {
    let main = Main::new().await;
    main.setting("session_of_tomorrow:", &json!(true)).await;
    assert_eq!(main.refused().await, ["unknown_setting"]);
}

#[tokio::test]
async fn a_moving_setting_with_an_unknown_value_is_refused() {
    for (prefix, setting) in SETTINGS {
        let Setting::Moves(_) = setting else { continue };
        let main = Main::new().await;
        for value in [json!({"new": 1}), json!([{"new": 1}]), json!(7)] {
            main.setting(prefix, &value).await;
            assert_eq!(main.refused().await, ["setting_value"], "{prefix} {value}");
        }
        main.setting(prefix, &Value::Null).await;
        assert_eq!(main.refused().await, Vec::<&str>::new(), "{prefix}");
    }
}

#[tokio::test]
async fn known_values_of_moving_settings_are_taken() {
    let main = Main::new().await;
    for (prefix, value) in [
        (keys::SESSION_QUEUE_PAUSED_PREFIX, json!(true)),
        (
            keys::SESSION_PAUSE_REASON_PREFIX,
            json!(crate::model::PAUSE_MAY_HAVE_BEEN_SENT),
        ),
        (
            keys::SESSION_AUTOMATIC_RESTART_PREFIX,
            json!({"cmid":"a","started":true,"held":false}),
        ),
        (
            keys::SESSION_RESOURCE_WAIT_PREFIX,
            json!({"reason":"r","since_ms":1,"retry_dispatch":"a","retry_target":true,"for_person":["a"]}),
        ),
        (
            keys::SESSION_HELD_SENDS_PREFIX,
            json!([{"cmid":"a","at_ms":1},"old"]),
        ),
        (keys::SESSION_REMOVED_PROMPTS_PREFIX, json!(["a"])),
    ] {
        main.setting(prefix, &value).await;
    }
    assert_eq!(main.refused().await, Vec::<&str>::new());
}

#[tokio::test]
async fn each_open_setting_refuses_by_its_name() {
    let prompt = json!({"command_id": "c", "prompt": {}});
    let cases = [
        (
            keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX,
            json!({"prompts": [prompt], "seen_receipts": []}),
            "prompt_in_flight",
        ),
        (
            keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX,
            json!([prompt]),
            "prompt_in_flight",
        ),
        (
            keys::SESSION_CANCELLED_PROMPTS_PREFIX,
            json!(["a"]),
            "cancelled_prompt",
        ),
        (
            keys::SESSION_STEER_RESERVATIONS_PREFIX,
            json!({"a": {}}),
            "steer",
        ),
        (
            keys::SESSION_DELIVERY_HOLD_PREFIX,
            json!({"operation": "op"}),
            "setting_value",
        ),
        (
            keys::SESSION_PENDING_UNDELIVERED_NOTICES_PREFIX,
            json!([1]),
            "undelivered_notice",
        ),
        (
            keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
            json!({"a": 1}),
            "provider_reload",
        ),
        (
            keys::SESSION_STARTUP_CLEANUP_PREFIX,
            json!("n"),
            "startup_cleanup",
        ),
        (
            keys::SESSION_OUTPUT_PAUSE_PREFIX,
            json!({"w": 1}),
            "output_paused",
        ),
        (
            keys::SESSION_WAITING_DELETION_PREFIX,
            json!({"trashed_at_ms": 1, "reason": null}),
            "waiting_deletion",
        ),
        (
            keys::SESSION_FORK_PREFIX,
            json!({"state": "staging"}),
            "fork_staging",
        ),
        (
            keys::SESSION_FORK_PREFIX,
            json!({"state": "new"}),
            "setting_value",
        ),
        (
            keys::SESSION_CONTEXT_PREFIX,
            json!({"delivery": {"state": "preparing"}}),
            "context_delivery",
        ),
        (
            keys::SESSION_CONTEXT_PREFIX,
            json!({"delivery": {"state": "unknown"}}),
            "context_delivery",
        ),
        (
            keys::SESSION_CONTEXT_PREFIX,
            json!({"delivery": {"state": "new"}}),
            "setting_value",
        ),
        (TRANSCRIPT, json!("moving"), "transcript"),
        (TRANSCRIPT, Value::Null, "transcript"),
        ("transcript_ledger:clear:", json!({"a": 1}), "transcript"),
    ];
    for (prefix, value, name) in cases {
        let main = Main::new().await;
        main.setting(prefix, &value).await;
        assert_eq!(main.refused().await, [name], "{prefix} {value}");
    }
    let main = Main::new().await;
    for (prefix, value) in [
        (
            keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX,
            json!({"prompts": [], "seen_receipts": ["r"]}),
        ),
        (keys::SESSION_FORK_PREFIX, json!({"state": "forked"})),
        (
            keys::SESSION_CONTEXT_PREFIX,
            json!({"delivery": {"state": "accepted"}}),
        ),
        (keys::SESSION_CANCELLED_PROMPTS_PREFIX, json!([])),
    ] {
        main.setting(prefix, &value).await;
    }
    assert_eq!(main.refused().await, Vec::<&str>::new());
}

/// The guidance itself stays behind, but no actor gets a row that has it.
#[tokio::test]
async fn a_row_with_the_retired_guidance_keeps_its_session() {
    let main = Main::new().await;
    let marker = json!({"schema": 1, "revision": 1, "enabled": true});
    main.setting(keys::SESSION_SOL_DELEGATION_PREFIX, &marker)
        .await;
    let claim = json!({"cmid": "a", "target": true, "text": "guidance"});
    let delivery = json!({"delivered": null, "epoch": 1, "claimed": claim});
    main.setting(keys::SESSION_SOL_DELEGATION_DELIVERY_PREFIX, &delivery)
        .await;
    assert_eq!(main.refused().await, Vec::<&str>::new());
    let text = |text: &str| json!({"type": "text", "text": text});
    for (cmid, last, refused) in [
        ("a", "guidance", true),
        ("b", "guidance", false),
        ("a", "what a person wrote", false),
    ] {
        for column in ["queue", "drafts"] {
            let mut row = row("r", Some(cmid));
            row["content"] = json!([text("t"), text(last)]);
            let update = format!("UPDATE sessions SET queue='[]', drafts='[]', {column}='[{row}]'");
            main.sql(&update).await;
            let expected: &[&str] = if refused { &["delegation"] } else { &[] };
            assert_eq!(main.refused().await, expected, "{column} {cmid} {last}");
        }
    }
}

#[tokio::test]
async fn each_open_row_refuses_by_its_name() {
    let update = |what: &str| format!("UPDATE sessions SET {what}");
    let cases = [
        (update("deleted_at_ms=1"), "deleted"),
        (update("system=1"), "system"),
        (update("provider='claude-code'"), "provider"),
        (update("provider='claude-deepseek'"), "provider"),
        (update("provider='matrix-pi-anthropic'"), "provider"),
        (update("provider='antigravity'"), "provider"),
        (update("queue='{}'"), "unreadable"),
        (
            update("drafts='[{\"id\":\"d\",\"cmid\":\"call-notice:a\"}]'"),
            "notice",
        ),
        (
            "INSERT INTO session_reservations VALUES('sess-1','o','trash',1)".to_owned(),
            "reserved",
        ),
        (
            "INSERT INTO session_agent_advances VALUES('sess-1','o','{}','{}','planned',NULL,1,1)"
                .to_owned(),
            "agent_advance",
        ),
        (
            "INSERT INTO session_duplicate_receipts(owner_user_id,source_session_id,operation_id,
                fingerprint,destination_session_id,state,created_at_ms,updated_at_ms)
             VALUES('u','sess-1','o','f','x','reserved',1,1)"
                .to_owned(),
            "duplicate",
        ),
        (
            "INSERT INTO session_duplicate_receipts(owner_user_id,source_session_id,operation_id,
                fingerprint,destination_session_id,state,created_at_ms,updated_at_ms)
             VALUES('u','x','o','f','sess-1','reserved',1,1)"
                .to_owned(),
            "duplicate",
        ),
        (
            "INSERT INTO provider_session_transitions VALUES('u','o','sess-1','{}',FALSE)"
                .to_owned(),
            "provider_transition",
        ),
        (
            "INSERT INTO session_draft_transfers VALUES('t','sess-1','{}',1,NULL)".to_owned(),
            "draft_transfer",
        ),
        (
            "INSERT INTO worktree_deletions VALUES('sess-1','r','e','i')".to_owned(),
            "worktree_deletion",
        ),
        (
            "INSERT INTO session_work_leases VALUES('sess-1','btw','w')".to_owned(),
            "work",
        ),
    ];
    for (change, name) in cases {
        let main = Main::new().await;
        main.sql(&change).await;
        assert_eq!(main.refused().await, [name], "{change}");
    }
    // A Provider that the session used before counts as well.
    let main = Main::new().await;
    let mut stored = main.read().await;
    stored.providers = vec!["claude-code".to_owned(), "codex".to_owned()];
    assert_eq!(refusals(&stored), [Refusal::Provider]);
}

/// Only Codex, whatever transcripts may move. Another Provider needs a decision of
/// its own.
#[tokio::test]
async fn only_sessions_of_codex_may_move() {
    assert_eq!(PROVIDERS, ["codex"]);
    let main = Main::new().await;
    let mut stored = main.read().await;
    for (provider, refused) in [
        ("codex", false),
        ("antigravity", true),
        ("claude-code", true),
        ("claude-deepseek", true),
        ("matrix-pi-anthropic", true),
    ] {
        stored.providers = vec![provider.to_owned()];
        let expected: &[Refusal] = if refused { &[Refusal::Provider] } else { &[] };
        assert_eq!(refusals(&stored), expected, "{provider}");
    }
}

#[tokio::test]
async fn a_first_message_that_waits_for_its_agent_refuses() {
    let main = Main::new().await;
    main.setting(
        keys::SESSION_CONTEXT_PREFIX,
        &json!({"injection": {"cmid": "first"}}),
    )
    .await;
    main.setting(keys::SESSION_CONTINUED_FROM_PREFIX, &json!("sess-0"))
        .await;
    assert_eq!(main.refused().await, Vec::<&str>::new());
    let queue = json!([row("1", Some("first"))]);
    main.sql(&format!("UPDATE sessions SET queue='{queue}'"))
        .await;
    assert_eq!(main.refused().await, ["waits_for_agent"]);
}

/// A session with an ID in every place that can have one.
async fn used() -> (StoredSession, Vec<Echo>, BTreeSet<String>) {
    let main = Main::new().await;
    let mut head = row("1", Some("again"));
    head["explicit"] = json!({"command": "send-now"});
    let queue = json!([head, row("2", Some("queued")), row("3", None)]);
    let drafts = json!([
        row("4", Some("draft")),
        row("5", Some("back")),
        row("recovery-6", Some("unsure"))
    ]);
    main.sql(&format!(
        "UPDATE sessions SET queue='{queue}', drafts='{drafts}'"
    ))
    .await;
    for (cmid, origin, retired, seq) in [
        ("sent", json!({"kind": "owner"}), 0, 4),
        (
            "peer",
            json!({"kind": "peer", "from_session": "sess-2"}),
            0,
            1,
        ),
        ("unsure", json!({"kind": "automation"}), 1, 5),
        ("again", json!({"kind": "owner"}), 0, 3),
        ("back", json!(DeliveryOrigin::matrix("schedule")), 0, 2),
    ] {
        main.sql(&format!(
            "INSERT INTO prompt_dispatches VALUES('{S}','{cmid}','{origin}','{origin}',{seq},{retired},{seq})"
        ))
        .await;
    }
    main.setting(keys::SESSION_REMOVED_PROMPTS_PREFIX, &json!(["removed"]))
        .await;
    main.setting(
        keys::SESSION_HELD_SENDS_PREFIX,
        &json!([{"cmid": "sent-now", "at_ms": 1}, "old-now"]),
    )
    .await;
    main.sql("INSERT INTO session_draft_transfers VALUES('t','sess-1','{}',1,2)")
        .await;
    let echo = |cmid: &str| Echo {
        cmid: cmid.to_owned(),
        at_ms: 1,
    };
    let memory = ["sent", "only-memory"].map(str::to_owned);
    (
        main.read().await,
        vec![echo("legacy"), echo("sent"), echo("peer")],
        memory.into_iter().collect(),
    )
}

#[tokio::test]
async fn every_message_id_is_taken_for_a_repeat_after_the_move() {
    let (stored, echoes, memory) = used().await;
    let ids = ids(&stored, &echoes, &memory).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut home = home(dir.path());
    // A second move writes them again.
    for at_ms in [10, 20] {
        home.core::<SessionTables, _>(|tx| {
            write_ids(tx, S, &ids, at_ms)?;
            write_transfers(tx, S, &stored.transfers)?;
            check_written(tx, S, &ids, &stored.transfers)
        })
        .unwrap();
    }
    home.core::<SessionTables, _>(|db| {
        for cmid in [
            "sent",
            "peer",
            "unsure",
            "again",
            "back",
            "queued",
            "draft",
            "removed",
            "only-memory",
            "legacy",
        ] {
            let known = rows::command(db, S, ClientId::Message(cmid))?.is_some()
                || rows::used(db, S, cmid, Use::Ever)?;
            assert!(known, "{cmid} would be sent again");
            assert!(
                !rows::used(db, S, cmid, Use::Now)?,
                "{cmid} is not on its way"
            );
        }
        let all = rows::all_used(db, S)?;
        for cmid in ["sent", "peer", "unsure", "legacy"] {
            assert!(all.iter().any(|known| known == cmid), "{cmid}");
        }
        for free in ["back", "draft", "again"] {
            assert!(!all.iter().any(|known| known == free), "{free} can leave");
        }
        assert_eq!(rows::command(db, S, ClientId::Message("never-seen"))?, None);
        let request = |id| rows::command(db, S, ClientId::Request(id));
        assert_eq!(request("send-now")?, Some(true));
        assert_eq!(request("sent-now")?, Some(false));
        assert_eq!(request("old-now")?, Some(false));
        assert_eq!(rows::transfer(db, S, "t")?.as_deref(), Some("{}"));
        assert!(rows::open_transfers(db, S)?.is_empty());
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn a_second_move_forgets_no_id_and_leaves_no_request_waiting() {
    let (stored, echoes, memory) = used().await;
    let first = ids(&stored, &echoes, &memory).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut home = home(dir.path());
    home.core::<SessionTables, _>(|tx| {
        write_ids(tx, S, &first, 10)?;
        // The transcript was cleared since, and nothing waits any more.
        write_ids(tx, S, &Ids::default(), 20)?;
        assert!(rows::command(tx, S, ClientId::Message("legacy"))?.is_some());
        assert_eq!(
            rows::command(tx, S, ClientId::Message("back"))?,
            Some(false)
        );
        let request = rows::command(tx, S, ClientId::Request("send-now"))?;
        assert_eq!(request, Some(false));
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn the_comparison_sees_every_missing_row() {
    let (stored, echoes, memory) = used().await;
    let ids = ids(&stored, &echoes, &memory).unwrap();
    for damage in [
        "DELETE FROM core_session_prompts WHERE cmid='sent'",
        "UPDATE core_session_prompts SET stage='ended' WHERE cmid='back'",
        "UPDATE core_session_prompts SET origin='{}' WHERE cmid='peer'",
        "DELETE FROM core_session_commands WHERE id='removed'",
        "UPDATE core_session_commands SET state='done' WHERE id='send-now'",
        "UPDATE core_session_transfers SET record='x'",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut home = home(dir.path());
        home.core::<SessionTables, _>(|tx| {
            write_ids(tx, S, &ids, 10)?;
            write_transfers(tx, S, &stored.transfers)?;
            check_written(tx, S, &ids, &stored.transfers)?;
            assert_eq!(tx.execute(damage, [])?, 1, "{damage}");
            assert!(
                check_written(tx, S, &ids, &stored.transfers).is_err(),
                "{damage}"
            );
            Ok(())
        })
        .unwrap();
    }
}
