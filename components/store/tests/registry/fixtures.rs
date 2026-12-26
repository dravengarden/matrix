//! Synthetic inputs shared by registry transfer, restore and admission tests.
//! No Store startup, provider clients, account directories or file snapshots.
use rusqlite::{Connection, params};
use serde_json::{Value, json};

pub const ACCOUNT: &str = "11111111-1111-4111-8111-111111111111";
pub const LOGOUT: &str = "provider_account_logout:11111111-1111-4111-8111-111111111111";
pub const OPERATION: &str = r#"{ "future":7, "revocation_completed":false }"#;

pub fn pending_logout() -> Value {
    json!({
        "owner_user_id":"owner", "operation_id":"logout", "provider_id":"fake",
        "revision":2, "requested_at_ms":1, "targets":[{
            "machine_id":"offline", "login_operation":"login", "login_request_id":"request",
            "generation":1, "recipient_fingerprint":"synthetic", "state":"pending",
            "dispatched":true, "updated_at_ms":2
        }]
    })
}

/// Each connection has the real, empty Home schema. Use an empty side for a
/// one-sided owner. Populate independently to vary revision and denial facts.
pub fn empty() -> rusqlite::Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA foreign_keys = ON;")?;
    db.execute_batch(include_str!(
        "../../src/store/provider_accounts/home/schema.sql"
    ))?;
    Ok(db)
}

pub fn populated(revision: i64, enabled: bool, lifecycle: &str) -> rusqlite::Result<Connection> {
    let db = empty()?;
    let registry = json!({
        "revision":revision, "defaults":{"fake":ACCOUNT},
        "accounts":[{"id":ACCOUNT, "provider_id":"fake", "label":"Example",
                     "enabled":enabled, "revoking":false}]
    });
    db.execute(
        "INSERT INTO core_account_registry_rows VALUES ('owner',?,?)",
        params![revision, registry.to_string()],
    )?;
    db.execute(
        "INSERT INTO core_account_registry_account_metadata VALUES
        ('owner',?,'vendor','subscription','schema','portable',?,1,'scope',NULL,'deny')",
        params![ACCOUNT, lifecycle],
    )?;
    db.execute(
        "INSERT INTO core_account_registry_identities VALUES
        ('owner','id','vendor',NULL,'Example',?,1)",
        [ACCOUNT],
    )?;
    db.execute(
        "INSERT INTO core_account_registry_entitlements VALUES
        ('owner','ent','id','vendor','subscription',?,1)",
        [ACCOUNT],
    )?;
    db.execute(
        "INSERT INTO core_account_registry_provider_accounts VALUES
        ('owner',?,'ent')",
        [ACCOUNT],
    )?;
    db.execute(
        "INSERT INTO core_account_registry_provider_account_operations VALUES
        ('owner','stop','request-id',?)",
        [OPERATION],
    )?;
    db.execute(
        "INSERT INTO core_account_registry_provider_native_generations VALUES
        ('owner',?,'offline',1)",
        [ACCOUNT],
    )?;
    db.execute(
        "INSERT INTO core_account_registry_provider_native_login_renewals VALUES
        ('owner',?,'offline',1,'request','failed',1,1,0,0,0)",
        [ACCOUNT],
    )?;
    db.execute_batch(r#"
        INSERT INTO core_account_registry_identities VALUES ('owner','parent','vendor',NULL,'Parent','other',1);
        INSERT INTO core_account_registry_identity_links VALUES ('owner','id','parent','vendor');
        INSERT INTO core_account_registry_identity_link_operations VALUES ('owner','link','actor','{}','id','parent','committed');
        INSERT INTO core_account_registry_quota_pools VALUES ('owner','pool','ent','meter',1);
        INSERT INTO core_account_registry_quota_observation_pools VALUES ('owner','pool','meter',1,'verified');
        INSERT INTO core_account_registry_provider_account_stops VALUES ('owner','stop','session','{}');
        INSERT INTO core_account_registry_provider_account_agent_stops VALUES ('owner','stop','session',2147483647,'unknown');
        INSERT INTO core_account_registry_provider_login_operations VALUES ('owner','login','input','request','{"cancel_requested":true,"future":7}');
        INSERT INTO core_account_registry_provider_account_grants VALUES ('owner','grant','input','{"phase":{"state":"cancelled"}}');
        INSERT INTO core_account_registry_provider_grant_routes VALUES ('commitment','owner','grant');
        INSERT INTO core_account_registry_browser_placements VALUES ('owner','key','offline','instance',1,1);
        INSERT INTO core_account_registry_browser_pending_navigations VALUES ('nav','owner','key','offline','instance',1,1,1);
        INSERT INTO core_account_registry_provider_browser_shares VALUES ('owner','share','key','Shared',1,1,NULL,NULL);
        INSERT INTO core_account_registry_provider_browser_share_members VALUES ('owner','member','share','family');
        INSERT INTO core_account_registry_provider_browser_share_bindings VALUES ('owner','share','family','member');
        INSERT INTO core_account_registry_provider_legacy_browsers VALUES ('owner','card');
        INSERT INTO core_account_registry_moved VALUES (1,'same-generation',NULL,1);
    "#)?;
    Ok(db)
}
