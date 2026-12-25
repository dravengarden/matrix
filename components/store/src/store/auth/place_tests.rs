use super::*;
use crate::store::ProductUserSession;
use crate::store::preferences::faults;

pub(in crate::store::auth) struct Host {
    pub(in crate::store::auth) root: tempfile::TempDir,
    pub(in crate::store::auth) store: Store,
}

pub(in crate::store::auth) const ANN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BOB: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const EVE: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

fn user(id: &str, name: &str) -> ProductUser {
    ProductUser {
        id: id.into(),
        username: name.into(),
        password_algo: "argon2".into(),
        password_hash: "made up".into(),
        created_at_ms: 1,
        updated_at_ms: 1,
        disabled_at_ms: None,
    }
}

/// Move at a start, as the owner's request would.
pub(in crate::store) async fn relocate(store: &Store, main: &std::path::Path) {
    let home = main.with_file_name("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("home-epoch.json"), "{}").unwrap();
    store.observe_origin(home).await.unwrap();
    let (main, origins) = (main.to_owned(), std::sync::Arc::clone(&store.origins));
    let moved = move || AuthFile::beside(&main, &origins).relocate();
    tokio::task::spawn_blocking(moved).await.unwrap().unwrap();
}

impl Host {
    pub(in crate::store::auth) async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let store = Self::open(root.path()).await;
        store.migrate().await.unwrap();
        for (id, name) in [(ANN, "ann"), (BOB, "bob")] {
            store.insert_user(&user(id, name)).await.unwrap();
        }
        store.insert_user_session(&session("one")).await.unwrap();
        Self { root, store }
    }

    pub(in crate::store::auth) async fn open(root: &std::path::Path) -> Store {
        let url = format!("sqlite://{}", root.join("matrix.sqlite3").display());
        Store::connect_without_template(&url, root.join("artifacts"))
            .await
            .unwrap()
    }

    /// The next start.
    pub(in crate::store::auth) async fn start(&mut self) -> Place {
        self.store = Self::open(self.root.path()).await;
        let home = self.root.path().join("home");
        self.store.observe_origin(home).await.unwrap();
        self.store.locate_auth().await.unwrap()
    }

    pub(in crate::store::auth) async fn moved() -> Self {
        let mut host = Self::new().await;
        relocate(&host.store, &host.root.path().join("matrix.sqlite3")).await;
        assert_eq!(host.start().await, Place::File { voided: None });
        host
    }

    pub(in crate::store::auth) fn file(&self) -> std::path::PathBuf {
        self.root.path().join("auth.sqlite3")
    }

    /// Without a log beside the file, so that it can be moved on its own.
    pub(in crate::store::auth) async fn close(&self) {
        let StorageBackend::Sqlite(file) = self.store.auth_rows().unwrap() else {
            unreachable!()
        };
        file.pool.close().await;
    }

    /// The names that the main Store keeps.
    async fn names(&self) -> Vec<String> {
        let StorageBackend::Sqlite(db) = &self.store.backend else {
            unreachable!()
        };
        let users = db.list_users().await.unwrap();
        users.into_iter().map(|user| user.username).collect()
    }
}

pub(in crate::store::auth) fn session(name: &str) -> ProductUserSession {
    let now = chrono::Utc::now().timestamp_millis();
    ProductUserSession {
        token_hash: format!("hash of {name}"),
        session_id: format!("made-up-sign-in-{name}"),
        user_id: ANN.into(),
        client_kind: "browser".into(),
        principal_class: "human".into(),
        created_at_ms: now,
        expires_at_ms: now + 3_600_000,
        last_seen_at_ms: now,
        user_agent: None,
        passkey_verified_at_ms: None,
        primary_authenticated_at_ms: now,
        primary_auth_method: Some("password".into()),
        revoked_at_ms: None,
        revoke_reason: None,
        auth_provider_id: None,
        auth_issuer: None,
        auth_subject: None,
        auth_sid: None,
        id_token_ciphertext: None,
    }
}

fn refused<T: std::fmt::Debug>(answer: Result<T>, lost: Lost) {
    let error = answer.unwrap_err();
    assert_eq!(error.downcast_ref(), Some(&AuthUnavailable(lost)));
}

/// Never "no such user" and never "not signed in", which would mean a new
/// instance or end the sign-in of a browser.
#[tokio::test]
async fn lost_sign_ins_are_an_error_for_every_question() {
    let mut host = Host::moved().await;
    let aside = host.root.path().join("aside");
    host.close().await;
    std::fs::rename(host.file(), &aside).unwrap();
    assert_eq!(host.start().await, Place::Lost(Lost::Missing));
    let (store, lost) = (&host.store, Lost::Missing);
    refused(store.list_users().await, lost);
    refused(store.user_by_id(ANN).await, lost);
    refused(store.user_by_username("ann").await, lost);
    refused(store.user_session_by_token_hash("hash of one").await, lost);
    let reserved = store.control_reads();
    let answer = reserved.user_session_by_token_hash("hash of one").await;
    refused(answer, lost);
    refused(store.user_api_token_by_hash("x").await, lost);
    refused(store.list_user_devices_for_user(ANN).await, lost);
    refused(store.user_passkey_policy(ANN).await, lost);
    refused(store.browser_device_key("cookie", "x", 1).await, lost);
    refused(store.security_authority().await, lost);
    refused(store.admit_v4_login("request", "receipt").await, lost);
    let session = session("two");
    refused(store.insert_user_session(&session).await, lost);
    refused(
        store.admit_user_session(&session, 9, true, true).await,
        lost,
    );
    refused(store.insert_user(&user(EVE, "eve")).await, lost);
    refused(store.delete_user(ANN).await, lost);
    // The start goes on without them.
    let dir = crate::plugin_dir::PluginDir::open(host.root.path()).unwrap();
    let passkeys = store.initialize_core_security(None, &dir).await;
    passkeys.unwrap();
    assert_eq!(host.names().await, ["ann", "bob"]);
    assert!(!host.file().exists(), "not created again");
    assert!(
        host.store.locate_auth().await.is_err(),
        "decided once at each start"
    );

    std::fs::rename(aside, host.file()).unwrap();
    assert_eq!(host.start().await, Place::File { voided: None });
    let store = &host.store;
    let found = store.user_session_by_token_hash("hash of one").await;
    assert!(found.unwrap().is_some());
}

/// The rows left behind would still accept the sign-in.
#[tokio::test]
async fn a_sign_in_revoked_after_the_move_stays_revoked() {
    let mut host = Host::moved().await;
    let store = &host.store;
    store.delete_user_session("hash of one").await.unwrap();
    for _ in 0..2 {
        let found = host.store.user_session_by_token_hash("hash of one").await;
        assert!(found.unwrap().is_none());
        host.start().await;
    }
}

#[tokio::test]
async fn an_unreadable_mark_is_not_taken_for_none() {
    let mut host = Host::new().await;
    host.store
        .execute_for_test(
            "INSERT INTO agent_api_operations(owner_user_id,parent_session_id,operation_id,
             request_hash,created_at_ms) VALUES('matrix.moved','','auth','something new',0)",
        )
        .await
        .unwrap();
    assert_eq!(host.start().await, Place::Lost(Lost::UnknownMark));
    refused(host.store.list_users().await, Lost::UnknownMark);
}

/// A crash at `point` is a start that finds what was committed until then.
#[tokio::test]
async fn a_user_is_added_and_deleted_in_both_files() {
    let mut host = Host::moved().await;
    let point = "before the user can sign in";
    let adding = faults::failing_at(point, host.store.insert_user(&user(EVE, "eve"))).await;
    assert!(adding.is_err());
    host.start().await;
    assert_eq!(host.names().await, ["ann", "bob", "eve"]);
    assert!(host.store.user_by_username("eve").await.unwrap().is_none());
    // With an ID of its own, as the next try has.
    let again = user("ffffffffffffffffffffffffffffffff", "eve");
    host.store.insert_user(&again).await.unwrap();
    assert_eq!(host.names().await, ["ann", "bob", "eve"]);
    let found = host.store.user_by_username("eve").await.unwrap().unwrap();
    assert_eq!(
        (found.id, found.password_hash),
        (again.id, "made up".into())
    );
    // A name that is taken changes nobody.
    assert!(host.store.insert_user(&user(EVE, "ann")).await.is_err());
    let ann = host.store.user_by_username("ann").await.unwrap().unwrap();
    assert_eq!(ann.id, ANN);

    let point = "before the name of the user goes";
    let deleting = faults::failing_at(point, host.store.delete_user(ANN)).await;
    assert!(deleting.is_err());
    host.start().await;
    assert!(host.store.user_by_id(ANN).await.unwrap().is_none());
    let found = host.store.user_session_by_token_hash("hash of one").await;
    assert!(found.unwrap().is_none());
    host.store.delete_user(ANN).await.unwrap();
    assert_eq!(host.names().await, ["bob", "eve"]);
}
