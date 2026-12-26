//! The start itself with the sign-ins in `auth.sqlite3`. A helper that asks for
//! their place does not show what the start reads before it does. All people and
//! secrets are made up.
use crate::file_origin::{DataFile, Origins, SNAPSHOT_ID};
use clap::Parser as _;
use matrix_cli::cli::{Cli, Command};
use sqlx::{ConnectOptions as _, Connection as _};

use super::*;
use crate::admin::{
    ADMIN_IDENTITIES_SETTING, AdminIdentities, REGISTRATION_SETTING, RegistrationPolicy,
};
use crate::core_security::ControllerLock;
use crate::store::preferences::faults::KILL_AT;
use crate::store::{
    DomainPlace, ProductUser, ProductUserSession, Store,
    auth_file::AuthFile,
    auth_switch::{ALLOWED_IN_A_TEST, Asked, Step},
};

use std::sync::atomic::Ordering;

const ANN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ROOT: &str = "AUTH_START_ROOT";
const CRASH: &str = "before administrators sign in again";

struct Host(PathBuf);

/// What a start leaves: the Store and the Hub that requests would ask.
struct Started {
    persistence: Persistence,
    lifetime: PersistenceLifetime,
}

impl Host {
    fn main(&self) -> PathBuf {
        self.0.join("matrix.sqlite3")
    }

    fn file(&self) -> PathBuf {
        self.0.join("auth.sqlite3")
    }

    /// The start of the Controller, as `serve` does it.
    async fn start(&self) -> anyhow::Result<Started> {
        let root = &self.0;
        let config = root.join("home.json");
        std::fs::create_dir_all(root.join("home"))?;
        std::fs::write(
            &config,
            serde_json::json!({"state_dir": root.join("home")}).to_string(),
        )?;
        let cli = Cli::try_parse_from([
            "matrix",
            "serve",
            "--data-dir",
            root.to_str().unwrap(),
            "--database-url",
            &format!("sqlite://{}?mode=rwc", self.main().display()),
            "--home-admission-config",
            config.to_str().unwrap(),
        ])?;
        let Command::Serve(args) = cli.command else {
            panic!("expected serve args")
        };
        let plugins = crate::plugin_dir::PluginDir::open(root)?;
        let identity = crate::service_identity::load_or_create(root)?;
        let auth = provider_accounts::retirement::open_provider_auth(root)?;
        let runtime = Arc::new(RuntimeHealth::default());
        let mut lifetime = PersistenceLifetime::default();
        lifetime.install_lock(ControllerLock::acquire(&plugins)?);
        let persistence = open_persistence(
            &args,
            None,
            &plugins,
            (identity.as_str(), &auth),
            None,
            &runtime,
            &mut lifetime,
        )
        .await?;
        Ok(Started {
            persistence,
            lifetime,
        })
    }

    /// A start in a process of its own that is killed there.
    async fn start_dies_at(&self, point: &str) {
        use std::os::unix::process::ExitStatusExt as _;
        let name = module_path!().split_once("::").unwrap().1;
        let status = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([&format!("{name}::a_start_that_dies"), "--exact"])
            .env(ROOT, &self.0)
            .env(KILL_AT, point)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await
            .unwrap();
        assert_eq!(status.signal(), Some(9), "{point}");
    }

    /// A Service in use in which somebody has asked for the move.
    async fn asked(&self) {
        self.in_use().await;
        ALLOWED_IN_A_TEST.store(true, Ordering::Relaxed);
        let started = self.start().await.unwrap();
        started.ask(DomainPlace::Home).await.unwrap();
        assert_eq!(
            started.shown().await,
            (DomainPlace::Main, Some(Step::Waiting))
        );
        assert_eq!(started.signed_in().await, (true, true));
        started.stop().await;
        assert!(!self.file().exists(), "it only asked");
    }

    /// A statement on one of the files, without the Store.
    async fn count(&self, path: &std::path::Path, sql: &'static str) -> i64 {
        let options = sqlx::sqlite::SqliteConnectOptions::new().filename(path);
        let mut db = options.connect().await.unwrap();
        let counted = sqlx::query_scalar(sql).fetch_one(&mut db).await.unwrap();
        db.close().await.unwrap();
        counted
    }

    async fn run(&self, path: &std::path::Path, sql: String) {
        let options = sqlx::sqlite::SqliteConnectOptions::new().filename(path);
        let mut db = options.connect().await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut db)
            .await
            .unwrap();
        // Now, not later beside a copy of the file.
        db.close().await.unwrap();
    }

    /// Put `path` back from a marked copy, as a restore does it.
    async fn restore(&self, path: &std::path::Path) {
        let copy = self.0.join("copy");
        let mark = format!(
            "CREATE TABLE snapshot_origin(id TEXT NOT NULL, taken_at_ms INTEGER NOT NULL);
            INSERT INTO snapshot_origin VALUES('s1',1766505600000);
            PRAGMA application_id={SNAPSHOT_ID};"
        );
        let _ = std::fs::remove_file(&copy);
        self.run(path, format!("VACUUM INTO '{}'", copy.display()))
            .await;
        self.run(&copy, mark).await;
        for suffix in ["-wal", "-shm", ""] {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            let _ = std::fs::remove_file(name);
        }
        std::fs::copy(&copy, path).unwrap();
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
    }

    /// A Service in use with a user and an administrator who are signed in.
    async fn in_use(&self) {
        let started = self.start().await.unwrap();
        let store = started.store();
        let user = ProductUser {
            id: ANN.into(),
            username: "ann".into(),
            password_algo: "argon2".into(),
            password_hash: "made up".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
            disabled_at_ms: None,
        };
        store.insert_user(&user).await.unwrap();
        store.insert_user_session(&sign_in()).await.unwrap();
        let admin = serde_json::json!({
            "accounts": [{"account": "ann", "role": "owner", "password_hash": "made up", "created_at_ms": 1}],
            "sessions": [{"token_hash": crate::admin::hex_sha256(b"made up"), "account": "ann",
                "expires_at_ms": sign_in().expires_at_ms}],
            "setup_token_hash": "made up",
        });
        store
            .put_setting(ADMIN_IDENTITIES_SETTING, &admin)
            .await
            .unwrap();
        let invitations = serde_json::json!({"enabled": true, "mode": "token", "tokens": [{
            "id": "used", "name": "used", "token_prefix": "made", "token_hash": "made up",
            "uses_allowed": 1, "uses_count": 0, "expires_at_ms": null, "created_at_ms": 1, "disabled": false,
        }]});
        store
            .put_setting(REGISTRATION_SETTING, &invitations)
            .await
            .unwrap();
        started.stop().await;
    }

    /// Its sign-ins have moved. The rows left behind would let other people in.
    async fn moved(&self) {
        self.in_use().await;
        // Both wait for the lock of the database, so not on the runtime's thread.
        let (home, main) = (self.0.join("home"), self.main());
        tokio::task::spawn_blocking(move || {
            let origins = Origins::default();
            origins.locate(home);
            origins.observe_main(&main);
            // Without this the administrators would have to sign in again.
            assert_eq!(origins.last_restore(DataFile::Main), Some(None));
            AuthFile::beside(&main, &origins).relocate().unwrap();
        })
        .await
        .unwrap();
        self.run(
            &self.main(),
            "DROP TRIGGER users_moved_update; UPDATE users SET password_hash='poison';
             DROP TRIGGER user_sessions_moved_update; UPDATE user_sessions SET token_hash='poison'"
                .into(),
        )
        .await;
    }
}

fn sign_in() -> ProductUserSession {
    let now = now_ms();
    ProductUserSession {
        token_hash: "made up".into(),
        session_id: "made-up-sign-in-one".into(),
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

impl Started {
    fn store(&self) -> &Store {
        self.persistence.store.as_ref().unwrap()
    }

    async fn ask(&self, to: DomainPlace) -> anyhow::Result<()> {
        self.store().ask_sign_ins(to, None).await
    }

    async fn note(&self) -> Option<Asked> {
        self.store().sign_ins_asked().await.unwrap()
    }

    /// Where the sign-ins are, and what became of the request.
    async fn shown(&self) -> (DomainPlace, Option<Step>) {
        let step = self.note().await.map(|asked| asked.step);
        (self.store().sign_ins_place(), step)
    }

    /// Whether the user and the administrator are still signed in.
    async fn signed_in(&self) -> (bool, bool) {
        let user = self.store().user_session_by_token_hash("made up").await;
        let setting = self.persistence.hub.setting(ADMIN_IDENTITIES_SETTING);
        let admin = AdminIdentities::from_setting(setting.as_ref());
        assert_eq!(admin.accounts.len(), 1, "an account is no sign-in");
        let known = admin.principal("made up", now_ms()).is_some();
        assert_eq!(admin.setup_token_hash.is_some(), known);
        let setting = self.persistence.hub.setting(REGISTRATION_SETTING);
        let policy = RegistrationPolicy::from_setting(setting.as_ref());
        assert!(policy.accepts_registration(), "the rule stays");
        assert_eq!(!policy.tokens.is_empty(), known, "invitations");
        (user.unwrap().is_some(), known)
    }

    /// As the end of the process: nothing of this start can write to the main
    /// Store afterwards. `finish` does not wait for the backfill of the turn
    /// cache, which may be about to begin a transaction.
    async fn stop(self) {
        let Self {
            persistence,
            mut lifetime,
        } = self;
        let store = persistence.store.clone().unwrap();
        drop(persistence);
        let _ = lifetime.finish(Ok(())).await;
        store.close_for_test().await;
    }
}

/// The other half of the crash below; as a test of its own it does nothing.
#[tokio::test]
async fn a_start_that_dies() {
    if let Some(root) = std::env::var_os(ROOT) {
        ALLOWED_IN_A_TEST.store(true, Ordering::Relaxed);
        let _ = Host(root.into()).start().await;
    }
}

#[tokio::test]
async fn a_start_asks_only_the_file_for_sign_ins() {
    let root = tempfile::tempdir().unwrap();
    let host = Host(root.path().canonicalize().unwrap());
    host.moved().await;
    for _ in 0..2 {
        // It fails if something asked for them before it knew where they are.
        let started = host.start().await.unwrap();
        assert_eq!(started.signed_in().await, (true, true));
        let poison = started.store().user_session_by_token_hash("poison").await;
        assert!(poison.unwrap().is_none());
        let user = started.store().user_by_id(ANN).await.unwrap().unwrap();
        assert_eq!(user.password_hash, "made up");
        started.stop().await;
        let left = "SELECT (SELECT count(*) FROM users WHERE password_hash='poison')
            + (SELECT count(*) FROM user_sessions WHERE token_hash='poison')";
        assert_eq!(host.count(&host.main(), left).await, 2, "written to");
    }
}

#[tokio::test]
async fn a_start_after_a_restore_ends_every_sign_in_also_after_a_crash() {
    for crash in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let host = Host(root.path().canonicalize().unwrap());
        host.moved().await;
        host.start().await.unwrap().stop().await;
        host.restore(&host.main()).await;
        host.restore(&host.file()).await;
        if crash {
            host.start_dies_at(CRASH).await;
            // The file is done, the main Store is not.
            let users = "SELECT count(*) FROM user_sessions";
            assert_eq!(host.count(&host.file(), users).await, 0);
            let admins = "SELECT json_array_length(value,'$.sessions') FROM settings
                WHERE json_type(value,'$.accounts') IS NOT NULL";
            assert_eq!(host.count(&host.main(), admins).await, 1);
        }
        let started = host.start().await.unwrap();
        assert_eq!(started.signed_in().await, (false, false), "crash {crash}");
        // Who signs in now stays signed in.
        started
            .store()
            .insert_user_session(&sign_in())
            .await
            .unwrap();
        started.stop().await;
        let started = host.start().await.unwrap();
        assert_eq!(started.signed_in().await, (true, false));
        started.stop().await;
    }
}

/// Health and logs can be read, and nobody is let in.
#[tokio::test]
async fn a_start_without_the_file_goes_on_and_refuses() {
    let root = tempfile::tempdir().unwrap();
    let host = Host(root.path().canonicalize().unwrap());
    host.moved().await;
    std::fs::remove_file(host.file()).unwrap();
    let started = host.start().await.unwrap();
    assert!(started.store().sign_ins_lost());
    for token in ["made up", "poison"] {
        let asked = started.store().user_session_by_token_hash(token).await;
        assert!(asked.is_err(), "{token}");
    }
    started.stop().await;
    assert!(!host.file().exists());
}

/// As every Service is today.
#[tokio::test]
async fn a_start_before_the_move_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let host = Host(root.path().canonicalize().unwrap());
    host.start().await.unwrap().stop().await;
    host.restore(&host.main()).await;
    host.start().await.unwrap().stop().await;
    assert!(!host.file().exists());
    let marks = "SELECT (SELECT count(*) FROM agent_api_operations WHERE operation_id LIKE 'auth%')
        + (SELECT count(*) FROM sqlite_schema WHERE sql LIKE '%have moved to auth.sqlite3%')";
    assert_eq!(host.count(&host.main(), marks).await, 0);
}

/// Nobody signs in again, and one request is one move.
#[tokio::test]
async fn the_start_after_a_request_moves_the_sign_ins_and_keeps_them() {
    let root = tempfile::tempdir().unwrap();
    let host = Host(root.path().canonicalize().unwrap());
    host.asked().await;
    for _ in 0..2 {
        let started = host.start().await.unwrap();
        assert_eq!(started.shown().await, (DomainPlace::Home, Some(Step::Done)));
        assert_eq!(started.signed_in().await, (true, true));
        let note = started.note().await.unwrap();
        assert_eq!(note.rows.unwrap()["user_sessions"], 1);
        assert_eq!(note.reason, None);
        // There is no way back with a command, and a repeat changes nothing.
        assert!(started.ask(DomainPlace::Main).await.is_err());
        started.ask(DomainPlace::Home).await.unwrap();
        started.stop().await;
    }
}

/// In both cases everybody is still signed in.
#[tokio::test]
async fn a_start_that_ends_during_the_move_is_tried_once() {
    for (point, place, step) in [
        ("after the sign-ins' note", DomainPlace::Main, Step::Stopped),
        (
            "before the sign-ins are found",
            DomainPlace::Home,
            Step::Done,
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let host = Host(root.path().canonicalize().unwrap());
        host.asked().await;
        host.start_dies_at(point).await;
        for _ in 0..2 {
            let started = host.start().await.unwrap();
            assert_eq!(started.shown().await, (place, Some(step)), "{point}");
            assert_eq!(started.signed_in().await, (true, true), "{point}");
            started.stop().await;
        }
        assert_eq!(host.file().exists(), place == DomainPlace::Home);
        // Who asks again gets another try.
        let started = host.start().await.unwrap();
        started.ask(DomainPlace::Home).await.unwrap();
        started.stop().await;
        let started = host.start().await.unwrap();
        assert_eq!(started.shown().await, (DomainPlace::Home, Some(Step::Done)));
        assert_eq!(started.signed_in().await, (true, true));
        started.stop().await;
    }
}

/// The release or the host does not allow it, or the main Store was restored from a
/// backup with the request in it. The start goes on as before, and no later one tries.
#[tokio::test]
async fn a_start_refuses_a_request_that_does_not_hold_any_more() {
    for restored in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let host = Host(root.path().canonicalize().unwrap());
        host.asked().await;
        if restored {
            host.restore(&host.main()).await;
        }
        ALLOWED_IN_A_TEST.store(restored, Ordering::Relaxed);
        for _ in 0..2 {
            let started = host.start().await.unwrap();
            assert_eq!(
                started.shown().await,
                (DomainPlace::Main, Some(Step::Refused))
            );
            assert_eq!(started.signed_in().await, (true, true));
            let reason = started.note().await.unwrap().reason.unwrap();
            let says = if restored {
                "restored"
            } else {
                "rollback_release_unverified"
            };
            assert!(reason.contains(says), "{reason}");
            started.stop().await;
            ALLOWED_IN_A_TEST.store(true, Ordering::Relaxed);
        }
        assert!(!host.file().exists());
    }
}

/// Nothing moves without a request, and one can be taken back.
#[tokio::test]
async fn a_request_that_is_refused_or_taken_back_moves_nothing() {
    let root = tempfile::tempdir().unwrap();
    let host = Host(root.path().canonicalize().unwrap());
    host.in_use().await;
    let started = host.start().await.unwrap();
    let refused = started.ask(DomainPlace::Home).await.unwrap_err();
    assert_eq!(refused.to_string(), "rollback_release_unverified");
    assert_eq!(started.shown().await, (DomainPlace::Main, None));
    ALLOWED_IN_A_TEST.store(true, Ordering::Relaxed);
    started.ask(DomainPlace::Home).await.unwrap();
    started.ask(DomainPlace::Main).await.unwrap();
    started.stop().await;
    let started = host.start().await.unwrap();
    assert_eq!(started.shown().await, (DomainPlace::Main, None));
    started.stop().await;
    assert!(!host.file().exists());
}
