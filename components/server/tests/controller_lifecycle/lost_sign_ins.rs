//! The program itself, once its sign-ins moved to a file that is lost. The start
//! has steps of its own that a test of the Store does not see. All people, keys and
//! secrets are made up.

use super::*;
use futures::{SinkExt as _, StreamExt as _};
use matrix_server::{
    admin::{ADMIN_SESSION_COOKIE, ADMIN_SETUP_COOKIE},
    file_origin::Origins,
    machine_auth::MachineIdentity,
    machine_protocol::{MACHINE_PROTOCOL_VERSION, MachineFrame, MachineHello, challenge_proof_v3},
    product_auth::USER_SESSION_COOKIE,
    store::{Store, auth_file::AuthFile, auth_file::Lost},
};
use reqwest::Method;
use sqlx::Connection as _;
use std::path::PathBuf;
use tokio_tungstenite::tungstenite::Message;

const MACHINE: &str = "made-up-machine";
/// The public key of the X25519 base point.
const ENCRYPTION: &str = "CQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const REASON: &str = "the sign-ins are unavailable";

struct Host {
    root: tempfile::TempDir,
    address: std::net::SocketAddr,
    machine: MachineIdentity,
    /// Signed in before the sign-ins were lost.
    user: Option<String>,
    admin: Option<String>,
}

impl Host {
    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// A Service in use with a user, an administrator, a Machine and a session,
    /// whose sign-ins have moved.
    async fn new() -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let root = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let machine = MachineIdentity::load_or_create(&root.path().join("machine")).unwrap();
        let mut host = Self {
            root,
            address,
            machine,
            user: None,
            admin: None,
        };

        let controller = start(host.root.path(), address).await;
        let mut browser = Browser::new(address).await;
        let token = std::fs::read_to_string(host.path("admin-setup.token")).unwrap();
        let person = serde_json::json!({"account": ACCOUNT, "password": PASSWORD});
        let post = |browser: &Browser, path: &str, body: &serde_json::Value| {
            browser.request(Method::POST, path).json(body).send()
        };
        let setup = serde_json::json!({"token": token.trim()});
        let setup = post(&browser, "/api/auth/setup", &setup).await.unwrap();
        browser.keep_cookie(&setup, &format!("{ADMIN_SETUP_COOKIE}="));
        let registered = post(&browser, "/api/auth/register", &person).await.unwrap();
        assert_eq!(registered.status(), 200);
        browser.keep_cookie(&registered, &format!("{USER_SESSION_COOKIE}="));
        host.user = browser.cookie.clone();
        let admin = post(&browser, "/api/admin/auth/login", &person)
            .await
            .unwrap();
        assert_eq!(admin.status(), 200, "{}", admin.text().await.unwrap());
        browser.keep_cookie(&admin, &format!("{ADMIN_SESSION_COOKIE}="));
        host.admin = browser.cookie.clone();
        // Each of the requests below is answered while the sign-ins are there.
        for (cookie, path) in [
            (&host.user, "/api/auth/me"),
            (&host.user, "/api/folders"),
            (&host.admin, "/api/admin/overview"),
        ] {
            browser.cookie = cookie.clone();
            let response = browser.request(Method::GET, path).send().await.unwrap();
            assert_eq!(response.status(), 200, "{path}");
        }
        assert!(controller.terminate().await.success());

        let main = host.path("controller.sqlite3");
        let url = format!("sqlite://{}", main.display());
        let store = Store::connect(&url, host.path("artifacts")).await.unwrap();
        let token = store
            .create_machine_enrollment(MACHINE, "Made up", 60)
            .await
            .unwrap();
        store
            .consume_machine_enrollment(&token, host.machine.public_key(), ENCRYPTION)
            .await
            .unwrap();
        store
            .execute_for_test(
                "INSERT INTO sessions(id,provider,machine_id,cwd,title,status,origin)
                 VALUES('kept','fixture-agent','made-up-machine','/','kept','exited','web')",
            )
            .await
            .unwrap();
        // A dropped Store closes its files later, and the last one to close folds
        // the log into the database: a copy taken meanwhile can miss rows.
        store.close_for_test().await;
        host.connect_machine_to(start(host.root.path(), address).await)
            .await;

        let origins = Origins::default();
        std::fs::create_dir(host.path("witness")).unwrap();
        origins.locate(host.path("witness"));
        // Both wait for the lock of the database, so not on the runtime's thread.
        tokio::task::spawn_blocking(move || {
            origins.observe_main(&main);
            AuthFile::beside(&main, &origins).relocate()
        })
        .await
        .unwrap()
        .unwrap();
        host.copy("", "whole-");
        host
    }

    /// Both databases with what belongs to them.
    fn copy(&self, from: &str, to: &str) {
        for name in ["controller.sqlite3", "auth.sqlite3"] {
            for suffix in ["", "-wal", "-shm"] {
                let target = self.path(&format!("{to}{name}{suffix}"));
                let _ = std::fs::remove_file(&target);
                let source = self.path(&format!("{from}{name}{suffix}"));
                if source.exists() {
                    std::fs::copy(source, target).unwrap();
                }
            }
        }
    }

    async fn sql(&self, file: &str, sql: &'static str) {
        let url = format!("sqlite://{}?mode=rwc", self.path(file).display());
        let mut db = sqlx::SqliteConnection::connect(&url).await.unwrap();
        sqlx::raw_sql(sql).execute(&mut db).await.unwrap();
        db.close().await.unwrap();
    }

    async fn sessions(&self) -> Vec<(String, String)> {
        let url = format!("sqlite://{}", self.path("controller.sqlite3").display());
        let mut db = sqlx::SqliteConnection::connect(&url).await.unwrap();
        let sessions = sqlx::query_as("SELECT id,status FROM sessions ORDER BY id")
            .fetch_all(&mut db)
            .await
            .unwrap();
        db.close().await.unwrap();
        sessions
    }

    /// The Machine that runs the sessions is welcome, and the process still ends
    /// in order.
    async fn connect_machine_to(&self, controller: TestController) {
        let url = format!("ws://{}/api/machine/connect", self.address);
        let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let mut next = async || loop {
            let message = tokio::time::timeout(Duration::from_secs(5), socket.next());
            if let Message::Text(text) = message.await.unwrap().unwrap().unwrap() {
                return serde_json::from_str::<MachineFrame>(&text).unwrap();
            }
        };
        let MachineFrame::Challenge {
            challenge_id,
            nonce,
            expires_at_ms,
            ..
        } = next().await
        else {
            panic!("no challenge")
        };
        let mut hello: MachineHello = serde_json::from_value(serde_json::json!({
            "machine_id": MACHINE, "display_name": "Made up", "platform": "linux",
            "arch": "x86_64", "connection_mode": "outbound_tls",
            "min_protocol": 1, "max_protocol": MACHINE_PROTOCOL_VERSION,
            "min_runtime_protocol": 1, "max_runtime_protocol": 1, "host_build": "test",
            "encryption_public_key": ENCRYPTION, "challenge_id": challenge_id,
        }))
        .unwrap();
        let proof = challenge_proof_v3(&challenge_id, &nonce, expires_at_ms, &hello);
        hello.challenge_signature = Some(self.machine.sign(&proof).unwrap());
        let hello = serde_json::to_string(&MachineFrame::Hello { hello }).unwrap();
        socket.send(Message::Text(hello.into())).await.unwrap();
        let mut next = async || loop {
            let message = tokio::time::timeout(Duration::from_secs(5), socket.next());
            if let Message::Text(text) = message.await.unwrap().unwrap().unwrap() {
                return serde_json::from_str::<MachineFrame>(&text).unwrap();
            }
        };
        assert!(matches!(next().await, MachineFrame::Welcome { .. }));
        drop(socket);
        assert!(controller.terminate().await.success());
    }

    /// Every way to be, or to become, signed in.
    async fn nobody_gets_in(&self, lost: &str) {
        let mut browser = Browser::new(self.address).await;
        for (cookie, path) in [
            (&self.user, "/api/auth/me"),
            (&self.user, "/api/folders"),
            (&self.user, "/ws"),
            (&self.admin, "/api/admin/overview"),
            (&None, "/api/auth/status"),
        ] {
            browser.cookie = cookie.clone();
            let response = browser.request(Method::GET, path).send().await.unwrap();
            assert_eq!(response.status(), 503, "{lost}: {path}");
        }
        for token in ["cow_access_made_up", "cow_automation_made_up"] {
            let request = browser.request(Method::GET, "/api/sessions");
            let response = request.bearer_auth(token).send().await.unwrap();
            assert_eq!(response.status(), 503, "{lost}: {token}");
        }
        let body = serde_json::json!({
            "account": ACCOUNT, "username": ACCOUNT, "password": PASSWORD, "token": "made up",
        });
        for path in [
            "/api/auth/login",
            "/api/auth/register",
            "/api/auth/setup",
            "/api/auth/device/refresh",
            "/api/admin/auth/login",
            "/api/admin/auth/setup",
            "/api/admin/auth/bootstrap",
        ] {
            let request = browser.request(Method::POST, path).json(&body);
            let response = request.send().await.unwrap();
            assert_eq!(response.status(), 503, "{lost}: {path}");
            assert!(response.headers().get("set-cookie").is_none());
        }
        assert!(!self.path("admin-setup.token").exists(), "{lost}");
    }
}

#[tokio::test]
async fn a_start_without_the_sign_ins_keeps_sessions_and_lets_nobody_in() {
    let host = Host::new().await;
    let auth = host.path("auth.sqlite3");
    let private = |path: &Path, mode: u32| {
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    };
    for lost in [
        Lost::Missing,
        Lost::NotPrivate,
        Lost::Unreadable,
        Lost::Foreign,
        Lost::NewerFormat,
        Lost::OtherMove,
        Lost::Unmarked,
        Lost::UnknownOrigin,
        Lost::UnknownMark,
    ] {
        host.copy("whole-", "");
        match lost {
            Lost::Missing => std::fs::remove_file(&auth).unwrap(),
            Lost::NotPrivate => private(&auth, 0o640),
            Lost::Unreadable => {
                let mut bytes = std::fs::read(&auth).unwrap();
                bytes[..100].fill(7);
                std::fs::write(&auth, bytes).unwrap();
            }
            Lost::Foreign => {
                std::fs::remove_file(&auth).unwrap();
                host.sql("auth.sqlite3", "CREATE TABLE other(x)").await;
                private(&auth, 0o600);
            }
            Lost::NewerFormat => {
                let newer = "UPDATE auth_file SET format=format+1";
                host.sql("auth.sqlite3", newer).await;
            }
            Lost::OtherMove => {
                let other = "UPDATE auth_file SET move_id='another'";
                host.sql("auth.sqlite3", other).await;
            }
            Lost::Unmarked => {
                let unmarked = "DELETE FROM agent_api_operations
                    WHERE owner_user_id='matrix.moved' AND operation_id='auth'";
                host.sql("controller.sqlite3", unmarked).await;
            }
            // This Service has no Home, so nothing says where the file is from.
            Lost::UnknownOrigin => {}
            Lost::UnknownMark => {
                let unknown = "UPDATE agent_api_operations SET request_hash='made up'
                    WHERE owner_user_id='matrix.moved' AND operation_id='auth'";
                host.sql("controller.sqlite3", unknown).await;
            }
        }
        let (lost, log) = (lost.as_str(), host.path("controller.log"));
        let kept = host.sessions().await;
        assert_eq!(kept.len(), 1);
        std::fs::write(&log, "").unwrap();
        let controller = start(host.root.path(), host.address).await;
        host.nobody_gets_in(lost).await;
        // What runs beside the requests has asked by then.
        tokio::time::sleep(Duration::from_secs(1)).await;
        host.connect_machine_to(controller).await;
        assert_eq!(host.sessions().await, kept, "{lost}");

        let log = std::fs::read_to_string(&log).unwrap();
        let named: Vec<_> = log.lines().filter(|line| line.contains(REASON)).collect();
        assert_eq!(named.len(), 1, "{lost}: {named:#?}");
        assert!(named[0].contains(lost), "{lost}: {}", named[0]);
        for never in ["admin_setup_token", "activation failed", "panicked"] {
            assert!(!log.contains(never), "{lost}: {never}: {log}");
        }
    }
}
