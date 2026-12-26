use super::*;
use crate::store::{
    ProductDeviceRefreshToken,
    fixtures::{SqliteMainContention, session},
    observed_sql as sql,
};
use crate::{agent_model::Event, model::Envelope};
use std::collections::HashMap;
use std::time::Duration;

const USER: &str = "0123456789abcdef0123456789abcdef";
const SESSION: &str = "reserve-fixture";
const BINDING_COOKIE: &str = "cowboy_user";
const BINDING_KEY: &str = "fixture-browser-key";

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    user: ProductUser,
    cookie: ProductUserSession,
    token: ProductApiToken,
    device: ProductDevice,
}
async fn seed_machine_and_content(store: &Store, now: i64) {
    let enrollment = store
        .create_machine_enrollment("reserved-machine", "Reserved Machine", 60)
        .await
        .unwrap();
    let encryption_public = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([7u8; 32])).as_bytes(),
    );
    store
        .consume_machine_enrollment(&enrollment, "ssh-ed25519 QUJD", &encryption_public)
        .await
        .unwrap();
    store
        .machine_connected(
            "reserved-machine",
            "ssh-ed25519 QUJD",
            "reserved-epoch",
            "linux",
            "x86_64",
            "outbound_wss",
            &serde_json::json!([]),
        )
        .await
        .unwrap();
    let mut meta = session(SESSION);
    meta.owner_user_id = Some(USER.into());
    store.insert_session(&meta).await.unwrap();
    store.upsert_event_batch(&[Envelope {
        session_id: SESSION.into(), seq: 1, cmid: None,
        event: Event::Update { update: serde_json::json!({
            "sessionUpdate":"cowboy_subagent","sessionId":"child","state":"running","revision":1
        }) },
    }], &HashMap::from([(SESSION.into(), 1)])).await.unwrap();
    assert_eq!(
        store.backfill_subagent_anchors(SESSION).await.unwrap(),
        Some(1)
    );
    store
        .acknowledge_task(USER, SESSION, "task", "marker", now)
        .await
        .unwrap();
}

impl Fixture {
    async fn open() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", dir.path().join("db.sqlite").display());
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let user = ProductUser {
            id: USER.into(),
            username: "reader".into(),
            password_algo: crate::product_auth::PASSWORD_ALGO_ARGON2ID.into(),
            password_hash:
                "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$dGVzdGhhc2h2YWx1ZW5vdHJlYWw"
                    .into(),
            created_at_ms: now,
            updated_at_ms: now,
            disabled_at_ms: None,
        };
        store.insert_user(&user).await.unwrap();
        let cookie = ProductUserSession {
            token_hash: "aa".repeat(32),
            session_id: "01aa01aa01aa01aa01aa01aa01aa01aa".into(),
            user_id: USER.into(),
            client_kind: "browser".into(),
            principal_class: "human".into(),
            created_at_ms: now,
            expires_at_ms: now + 60_000,
            last_seen_at_ms: now,
            user_agent: None,
            passkey_verified_at_ms: Some(now),
            primary_authenticated_at_ms: now,
            primary_auth_method: Some("password".into()),
            revoked_at_ms: None,
            revoke_reason: None,
            auth_provider_id: None,
            auth_issuer: None,
            auth_subject: None,
            auth_sid: None,
            id_token_ciphertext: None,
        };
        store.insert_user_session(&cookie).await.unwrap();
        store
            .bind_browser_device(
                BINDING_COOKIE,
                &cookie.token_hash,
                BINDING_KEY,
                cookie.created_at_ms,
                cookie.expires_at_ms,
            )
            .await
            .unwrap();
        let token = ProductApiToken {
            id: "abcdef0123456789abcdef0123456789".into(),
            user_id: USER.into(),
            name: "test".into(),
            token_prefix: "cow_abcd".into(),
            token_hash: "bb".repeat(32),
            created_at_ms: now,
            expires_at_ms: Some(now + 60_000),
            last_used_at_ms: None,
            revoked_at_ms: None,
        };
        store.insert_user_api_token(&token).await.unwrap();
        let signing_key = crate::client_auth::new_signing_key().unwrap();
        let device = ProductDevice {
            id: "deafbeefdeafbeefdeafbeefdeafbeef".into(),
            user_id: USER.into(),
            name: "test".into(),
            public_key: crate::client_auth::public_key_to_base64(&signing_key),
            created_at_ms: now,
            last_used_at_ms: None,
            revoked_at_ms: None,
        };
        let refresh = ProductDeviceRefreshToken {
            token_hash: "dd".repeat(32),
            device_id: device.id.clone(),
            family_id: "facefeedfacefeedfacefeedfacefeed".into(),
            created_at_ms: now,
            expires_at_ms: now + 60_000,
            used_at_ms: None,
            revoked_at_ms: None,
        };
        store.insert_user_device(&device, &refresh).await.unwrap();
        seed_machine_and_content(&store, now).await;
        Self {
            dir,
            store,
            user,
            cookie,
            token,
            device,
        }
    }

    async fn read_control(&self) {
        let read = self.store.control_reads();
        let before_expiry = self.cookie.created_at_ms;
        assert_eq!(
            read.browser_device_key(BINDING_COOKIE, &self.cookie.token_hash, before_expiry)
                .await
                .unwrap()
                .as_deref(),
            Some(BINDING_KEY)
        );
        for (cookie, hash, now) in [
            (
                "cowboy_admin",
                self.cookie.token_hash.as_str(),
                before_expiry,
            ),
            (
                BINDING_COOKIE,
                self.token.token_hash.as_str(),
                before_expiry,
            ),
            (
                BINDING_COOKIE,
                self.cookie.token_hash.as_str(),
                self.cookie.expires_at_ms,
            ),
        ] {
            assert_eq!(
                read.browser_device_key(cookie, hash, now).await.unwrap(),
                None
            );
        }
        assert_eq!(
            read.user_by_id(USER).await.unwrap().as_ref(),
            Some(&self.user)
        );
        assert_eq!(
            read.user_session_by_token_hash(&self.cookie.token_hash)
                .await
                .unwrap()
                .as_ref(),
            Some(&self.cookie)
        );
        assert_eq!(
            read.user_api_token_by_hash(&self.token.token_hash)
                .await
                .unwrap()
                .as_ref(),
            Some(&self.token)
        );
        let policy = read.user_passkey_policy(USER).await.unwrap().unwrap();
        assert!(!policy.enabled);
        assert_eq!(
            read.list_user_devices_for_user(USER)
                .await
                .unwrap()
                .as_slice(),
            std::slice::from_ref(&self.device)
        );
        assert!(
            read.list_machines()
                .await
                .unwrap()
                .iter()
                .any(|m| m.id == "reserved-machine" && m.status == "online")
        );
        assert!(
            read.machine_connection_is_current("reserved-machine", "reserved-epoch")
                .await
                .unwrap()
        );
    }

    async fn read_content(&self) {
        let read = self.store.content_reads();
        assert_eq!(read.backfill_subagent_anchors(SESSION).await.unwrap(), None);
        let anchors = read.subagent_anchor_rows(SESSION, |_| true).await.unwrap();
        assert_eq!(anchors.len(), 1);
        assert_eq!(anchors[0].anchor_seq, 1);
        assert_eq!(anchors[0].update["sessionId"], "child");
        let named = read
            .subagent_anchor_rows_for(SESSION, &["child".into(), "unknown".into()])
            .await
            .unwrap();
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].update, anchors[0].update);
        let tail = read.load_restore_tail(SESSION, 1).await.unwrap();
        assert_eq!(tail.events.len(), 1);
        assert_eq!(tail.events[0].seq, 1);
        assert!(tail.reached_start);
        assert_eq!(
            read.task_acknowledgements(USER, SESSION).await.unwrap(),
            [("task".into(), "marker".into())]
        );
        assert!(
            read.task_acknowledgements("other-owner", SESSION)
                .await
                .unwrap()
                .is_empty()
        );
    }

    fn pool(&self) -> &sqlx::SqlitePool {
        let db = self.store.sqlite();
        &db.pool
    }
}

#[tokio::test]
async fn sqlite_read_reservation_progress_before_writer_release() {
    let f = Fixture::open().await;
    let pool = f.pool();
    assert_eq!(pool.options().get_max_connections(), 10);
    let mut held = SqliteMainContention::hold(&f.store).await;
    // Progress while the holder is retained, not a latency SLO.
    tokio::time::timeout(Duration::from_secs(3), async {
        f.read_control().await;
        f.read_content().await;
    })
    .await
    .expect("independent committed reads must complete before main writers release");
    held.assert_held();
    held.release().await;
}

fn reservations(store: &Store) -> &ReadReservations {
    let db = store.sqlite();
    db.reservations.as_deref().expect("file-backed reserves")
}

async fn check_reader(reader: &Reader) {
    assert_eq!(reader.pool.options().get_max_connections(), 1);
    let mut conn = reader.pool.acquire().await.unwrap();
    assert_eq!(
        sql::query_scalar::<_, i64>("PRAGMA query_only")
            .fetch_one(&mut *conn)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sql::query_scalar::<_, String>("PRAGMA journal_mode")
            .fetch_one(&mut *conn)
            .await
            .unwrap()
            .to_lowercase(),
        "wal"
    );
    assert!(
        sql::query("CREATE TABLE not_writable(x INTEGER)")
            .execute(&mut *conn)
            .await
            .is_err()
    );
    // query_only is an additional check, not the physical read-only boundary.
    sql::query("PRAGMA query_only=OFF")
        .execute(&mut *conn)
        .await
        .unwrap();
    let error = sql::query("CREATE TABLE not_writable(x INTEGER)")
        .execute(&mut *conn)
        .await
        .unwrap_err();
    assert_eq!(
        error.as_database_error().unwrap().code().as_deref(),
        Some("8")
    );
    sql::query("PRAGMA query_only=ON")
        .execute(&mut *conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    // The replacement also executes after_connect under the held writer.
    assert_eq!(
        sql::query_scalar::<_, i64>("PRAGMA query_only")
            .fetch_one(&reader.pool)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn sqlite_read_reservation_open_recycle_and_independent_admission() {
    let f = Fixture::open().await;
    let mut held = SqliteMainContention::hold(&f.store).await;
    let readers = reservations(&f.store);
    tokio::time::timeout(Duration::from_secs(4), async {
        for reader in [&readers.control, &readers.content] {
            check_reader(reader).await;
        }
        let opened =
            ReadReservations::open(&f.dir.path().join("db.sqlite"), "opened-during-holder")
                .await
                .unwrap();
        for reader in [&opened.control, &opened.content] {
            check_reader(reader).await;
        }
        opened.close().await;
        let content_connection = readers.content.pool.acquire().await.unwrap();
        f.read_control().await;
        // Neither ordinary nor content reads may borrow the control slot.
        assert!(
            tokio::time::timeout(Duration::from_millis(80), f.store.user_by_id(USER))
                .await
                .is_err()
        );
        assert!(
            tokio::time::timeout(
                Duration::from_millis(80),
                f.store.browser_device_key(
                    BINDING_COOKIE,
                    &f.cookie.token_hash,
                    f.cookie.created_at_ms
                ),
            )
            .await
            .is_err()
        );
        assert!(
            tokio::time::timeout(
                Duration::from_millis(80),
                f.store.load_restore_tail(SESSION, 1)
            )
            .await
            .is_err()
        );
        assert!(
            tokio::time::timeout(
                Duration::from_millis(80),
                f.store.transcript_anchor(SESSION, "subagent:child")
            )
            .await
            .is_err()
        );
        assert!(
            tokio::time::timeout(
                Duration::from_millis(80),
                f.store.content_reads().task_acknowledgements(USER, SESSION)
            )
            .await
            .is_err()
        );
        drop(content_connection);
        f.read_content().await;
    })
    .await
    .expect("reserved setup, recycling and lane independence under WAL contention");
    let observed = sqlite_observe::drain();
    for suffix in ["::control_read", "::content_read"] {
        assert!(
            observed
                .iter()
                .any(|snap| snap.namespace == format!("db{suffix}") && snap.unobserved == 0)
        );
    }
    held.assert_held();
    held.release().await;
}

async fn commit_disable_and_remove_references(f: &Fixture, now: i64) {
    let mut tx = sql::immediate(f.pool(), "fixture::uncommitted")
        .await
        .unwrap();
    sql::query("UPDATE users SET disabled_at_ms=?1 WHERE id=?2")
        .bind(now)
        .bind(USER)
        .execute(&mut *tx)
        .await
        .unwrap();
    sql::query("DELETE FROM task_acknowledgements WHERE owner_user_id=?1 AND session_id=?2")
        .bind(USER)
        .bind(SESSION)
        .execute(&mut *tx)
        .await
        .unwrap();
    sql::query("DELETE FROM browser_device_bindings WHERE cookie_name=?1 AND token_hash=?2")
        .bind(BINDING_COOKIE)
        .bind(&f.cookie.token_hash)
        .execute(&mut *tx)
        .await
        .unwrap();
    f.read_control().await;
    f.read_content().await;
    sql::commit(tx).await.unwrap();
}

#[tokio::test]
async fn sqlite_read_reservation_freshness_and_failure_are_not_fallbacks() {
    let f = Fixture::open().await;
    let now = chrono::Utc::now().timestamp_millis();
    commit_disable_and_remove_references(&f, now).await;
    let reads = f.store.control_reads();
    assert_eq!(
        reads
            .browser_device_key(BINDING_COOKIE, &f.cookie.token_hash, now)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        reads
            .user_by_id(USER)
            .await
            .unwrap()
            .unwrap()
            .disabled_at_ms,
        Some(now)
    );
    assert!(
        f.store
            .content_reads()
            .task_acknowledgements(USER, SESSION)
            .await
            .unwrap()
            .is_empty()
    );
    f.store
        .revoke_user_session_for_user(USER, &f.cookie.session_id, "logout", now)
        .await
        .unwrap();
    f.store
        .revoke_user_api_token_for_user(USER, &f.token.id)
        .await
        .unwrap();
    f.store
        .revoke_user_device_for_user(USER, &f.device.id, now)
        .await
        .unwrap();
    f.store
        .set_user_passkey_reauth(USER, false, 3_600_000)
        .await
        .unwrap();
    assert!(
        reads
            .user_session_by_token_hash(&f.cookie.token_hash)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        reads
            .user_api_token_by_hash(&f.token.token_hash)
            .await
            .unwrap()
            .unwrap()
            .revoked_at_ms
            .is_some()
    );
    assert!(
        reads
            .list_user_devices_for_user(USER)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reads
            .user_passkey_policy(USER)
            .await
            .unwrap()
            .unwrap()
            .reauth_after_ms,
        3_600_000
    );
    reservations(&f.store).content.pool.close().await;
    assert!(
        f.store
            .content_reads()
            .load_restore_tail(SESSION, 1)
            .await
            .is_err()
    );
    assert!(f.store.load_restore_tail(SESSION, 1).await.is_ok());
    assert!(reads.user_by_id(USER).await.is_ok());
    f.store.close_for_test().await;
    assert!(reads.user_by_id(USER).await.is_err());
    assert!(f.store.user_by_id(USER).await.is_err());
}

#[tokio::test]
async fn sqlite_read_reservation_missing_marker_uses_original_locked_recheck() {
    let f = Fixture::open().await;
    let id = "missing-marker";
    f.store.insert_session(&session(id)).await.unwrap();
    let mut writer = sql::immediate(f.pool(), "fixture::marker").await.unwrap();
    sql::query("INSERT INTO transcript_anchors(session_id, anchor_key, seq, created_at_ms) VALUES (?1, ?2, 0, 1)")
        .bind(id).bind(crate::transcript_anchors::BACKFILL_SENTINEL).execute(&mut *writer).await.unwrap();
    let read = f.store.content_reads();
    let mut pending = std::pin::pin!(read.backfill_subagent_anchors(id));
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut pending)
            .await
            .is_err()
    );
    sql::commit(writer).await.unwrap();
    assert_eq!(
        pending.await.unwrap(),
        None,
        "writer must recheck marker after obtaining the lock"
    );
}

#[tokio::test]
async fn sqlite_read_reservation_memory_and_explicit_read_only_keep_one_handle() {
    let f = Fixture::open().await;
    let memory = Store::connect("sqlite::memory:", f.dir.path().join("mem"))
        .await
        .unwrap();
    let uri_memory = Store::connect("sqlite://?mode=memory", f.dir.path().join("uri-mem"))
        .await
        .unwrap();
    let url = format!("sqlite://{}", f.dir.path().join("db.sqlite").display());
    let reader = Store::connect_read_only(&url, f.dir.path().join("artifacts"))
        .await
        .unwrap();
    for store in [&memory, &uri_memory, &reader] {
        let db = store.sqlite();
        assert!(db.reservations.is_none());
        assert_eq!(db.pool.options().get_max_connections(), 1);
    }
    assert_eq!(
        reader.control_reads().user_by_id(USER).await.unwrap(),
        Some(f.user)
    );
    assert_eq!(
        reader
            .control_reads()
            .browser_device_key(BINDING_COOKIE, &f.cookie.token_hash, f.cookie.created_at_ms)
            .await
            .unwrap()
            .as_deref(),
        Some(BINDING_KEY)
    );
}
