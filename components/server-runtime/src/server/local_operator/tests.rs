use super::*;
use std::io::Write as _;

#[tokio::test]
#[allow(clippy::used_underscore_binding)] // Inspect only the private ownership guard.
async fn endpoint_owner_releases_shared_description_without_unlocking_a_successor() {
    let root = tempfile::tempdir().unwrap();
    let directory = directory(root.path()).unwrap();
    let live = Arc::new(AtomicBool::new(true));
    let (listener, owner) = bind_socket(&directory, live.clone()).unwrap();
    // dup and pre-exec fork inheritance retain the same flock description.
    let inherited = owner._lock.0.try_clone().unwrap();
    assert!(bind_socket(&directory, Arc::new(AtomicBool::new(true))).is_err());
    drop(listener);
    drop(owner);
    assert!(!live.load(Ordering::Acquire));
    let (listener, owner) = bind_socket(&directory, Arc::new(AtomicBool::new(true))).unwrap();
    drop(inherited);
    assert!(bind_socket(&directory, Arc::new(AtomicBool::new(true))).is_err());
    drop(listener);
    drop(owner);
}

#[tokio::test]
async fn endpoint_ownership_prevents_unlinking_live_or_foreign_paths_and_revokes_on_exit() {
    let root = tempfile::tempdir().unwrap();
    let directory = directory(root.path()).unwrap();
    let path = directory.join(SOCKET_NAME);
    let live = Arc::new(AtomicBool::new(true));
    let (listener, owner) = bind_socket(&directory, live.clone()).unwrap();
    let inode = std::fs::symlink_metadata(&path).unwrap().ino();
    assert!(bind_socket(&directory, Arc::new(AtomicBool::new(true))).is_err());
    assert_eq!(std::fs::symlink_metadata(&path).unwrap().ino(), inode);
    assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    drop(listener);
    drop(owner);
    assert!(!live.load(Ordering::Acquire));
    assert!(!path.exists());
    // A crash can leave an owned socket; the next exclusive owner may replace it.
    drop(UnixListener::bind(&path).unwrap());
    let (listener, owner) = bind_socket(&directory, Arc::new(AtomicBool::new(true))).unwrap();
    // Cleanup must not remove a path that somebody replaced after our bind.
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, b"foreign file").unwrap();
    drop(listener);
    drop(owner);
    assert_eq!(std::fs::read(&path).unwrap(), b"foreign file");
    assert!(bind_socket(&directory, Arc::new(AtomicBool::new(true))).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"foreign file");
}

#[tokio::test]
async fn unix_identity_requires_a_private_grant_and_ignores_supplied_credentials() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let root = tempfile::tempdir().unwrap();
    let directory = directory(root.path()).unwrap();
    let socket = directory.join("fixture.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let live = Arc::new(AtomicBool::new(true));
    let app = Router::new()
        .route(
            "/scope",
            get(|Extension(grant): Extension<Arc<Grant>>| async move {
                Json(serde_json::json!({"actor":grant.actor()}))
            }),
        )
        .layer(middleware::from_fn_with_state(
            Boundary {
                directory: directory.clone(),
                live: live.clone(),
            },
            authenticate,
        ));
    let server = tokio::spawn(async move {
        axum::serve(listener, app.into_make_service_with_connect_info::<Peer>())
            .await
            .unwrap();
    });
    let client = reqwest::Client::builder()
        .unix_socket(socket)
        .no_proxy()
        .build()
        .unwrap();
    let request = || {
        client
            .get("http://localhost/scope")
            .header("x-cowboy-operator", "root")
            .header("authorization", "Bearer not-a-grant")
            .header("cookie", "cowboy_admin=not-a-grant")
    };
    assert_eq!(
        request().send().await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let path = directory.join("grant.json");
    let mut file = private_file(&path, true).unwrap();
    file.write_all(
        &serde_json::to_vec(&serde_json::json!({"schema":1,"generation":"a".repeat(64)})).unwrap(),
    )
    .unwrap();
    let response = request().send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.json::<serde_json::Value>().await.unwrap()["actor"]["account"],
        format!("unix-uid:{}", uid())
    );
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        request().send().await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    live.store(false, Ordering::Release);
    assert_eq!(
        request().send().await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    server.abort();
    let _ = server.await;
}

/// The routes of a Controller without a Home, over a socket of their own.
struct Fixture {
    root: tempfile::TempDir,
    store: Store,
    directory: PathBuf,
    client: reqwest::Client,
    server: tokio::task::JoinHandle<()>,
}

async fn without_a_home() -> Fixture {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let fixture = super::super::peer_notices::tests::fixture().await;
    let store = fixture.state.store.clone().unwrap();
    let root = tempfile::tempdir().unwrap();
    let directory = directory(root.path()).unwrap();
    let socket = directory.join("fixture.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let app = router(
        fixture.state.clone(),
        None,
        (None, None),
        Boundary {
            directory: directory.clone(),
            live: Arc::new(AtomicBool::new(true)),
        },
    );
    let server = tokio::spawn(async move {
        let _fixture = fixture;
        axum::serve(listener, app.into_make_service_with_connect_info::<Peer>())
            .await
            .unwrap();
    });
    let client = reqwest::Client::builder()
        .unix_socket(socket)
        .no_proxy()
        .build()
        .unwrap();
    Fixture {
        root,
        store,
        directory,
        client,
        server,
    }
}

impl Fixture {
    fn grant(&self) {
        let grant = serde_json::json!({"schema": 1, "generation": "a".repeat(64)});
        private_file(&self.directory.join("grant.json"), true)
            .unwrap()
            .write_all(grant.to_string().as_bytes())
            .unwrap();
    }

    /// The answers to a look at `path`, and to `body` sent to `to`.
    async fn ask(&self, path: &str, to: &str, body: serde_json::Value) -> (StatusCode, StatusCode) {
        let url = |path: &str| format!("http://localhost/v1/{path}");
        let shown = self.client.get(url(path)).send().await.unwrap().status();
        let sent = self.client.post(url(to)).json(&body).send().await.unwrap();
        (shown, sent.status())
    }
}

/// The way there and back that needs no release: the socket of the running
/// Controller. Without a grant nobody learns or moves anything.
#[tokio::test]
async fn a_domain_is_shown_and_moved_only_with_a_grant() {
    let operator = without_a_home().await;
    let ask = async |domain: &str, to: &str| {
        let (path, body) = ("home-domains", serde_json::json!({"to": to}));
        operator
            .ask(path, &format!("{path}/{domain}/move"), body)
            .await
    };
    // Old copies of deleted drafts are counted and erased under the same rule.
    let drafts = async || {
        let body = serde_json::json!({"drafts": 0});
        operator
            .ask("deleted-drafts", "deleted-drafts/erase", body)
            .await
    };
    let refused = (StatusCode::FORBIDDEN, StatusCode::FORBIDDEN);
    assert_eq!(ask("placement", "main").await, refused);
    assert_eq!(drafts().await, refused);
    operator.grant();
    // This fixture has no Home, so both say so.
    let no_home = StatusCode::CONFLICT;
    assert_eq!(ask("placement", "main").await, (no_home, no_home));
    // Its library has not moved, so there is nothing to count.
    assert_eq!(drafts().await, (no_home, no_home));
    let unknown = (no_home, StatusCode::BAD_REQUEST);
    assert_eq!(ask("transcripts", "home").await, unknown);
    let unknown = (no_home, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(ask("placement", "elsewhere").await, unknown);
    operator.server.abort();
    let _ = operator.server.await;
}

/// The ledger that took the holds is gone, so no Home is open. A person sees it and
/// settles it here, and only then.
#[tokio::test]
async fn lost_holds_are_shown_and_settled_without_a_home() {
    let operator = without_a_home().await;
    operator
        .store
        .execute_for_test(
            "INSERT INTO agent_api_operations \
                 (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms) \
             VALUES('matrix.moved','','holds','moved:gone',0)",
        )
        .await
        .unwrap();
    let home = operator.root.path().join("no-ledger");
    operator.store.locate_holds(Some(home)).await.unwrap();
    let ask = async |body| {
        let (path, to) = ("home-domains", "home-domains/holds/move");
        operator.ask(path, to, body).await
    };
    let refused = (StatusCode::FORBIDDEN, StatusCode::FORBIDDEN);
    let unseen = serde_json::json!({"to": "main"});
    assert_eq!(ask(unseen.clone()).await, refused);
    operator.grant();
    let not_yet = (StatusCode::OK, StatusCode::CONFLICT);
    assert_eq!(ask(unseen).await, not_yet);
    let other = serde_json::json!({"to": "main", "accept": "other"});
    assert_eq!(ask(other).await, not_yet);
    let url = "http://localhost/v1/home-domains";
    let shown = operator.client.get(url).send().await.unwrap();
    let shown: serde_json::Value = shown.json().await.unwrap();
    let accept = &shown["domains"]["holds"]["difference"]["accept"];
    assert!(shown["domains"]["machines"].is_null(), "{shown}");
    let body = serde_json::json!({"to": "main", "accept": accept});
    assert_eq!(ask(body).await, (StatusCode::OK, StatusCode::OK));
    assert!(operator.store.holds_doubt().await.unwrap().is_none());
    operator.server.abort();
    let _ = operator.server.await;
}

/// Nobody can choose a side while both domains are where they always were.
#[tokio::test]
async fn holds_and_machines_are_not_settled_without_a_doubt() {
    let operator = without_a_home().await;
    let run = async |sql: String| operator.store.execute_for_test(&sql).await.unwrap();
    run("CREATE TABLE written(at TEXT)".into()).await;
    for table in [
        "settings",
        "agent_api_operations",
        "provider_account_controls",
        "provider_account_fences",
        "machines",
        "machine_enrollment_tokens",
    ] {
        for change in ["INSERT", "UPDATE", "DELETE"] {
            run(format!(
                "CREATE TRIGGER seen_{table}_{change} AFTER {change} ON {table} \
                 BEGIN INSERT INTO written VALUES('{table}'); END"
            ))
            .await;
        }
    }
    run("CREATE TABLE no_more(rows INTEGER CHECK(rows=0))".into()).await;
    run("CREATE TABLE before AS SELECT name,sql FROM sqlite_schema".into()).await;
    let ask = async |answer| {
        for domain in ["holds", "machines"] {
            let to = format!("home-domains/{domain}/move");
            for side in ["main", "home"] {
                for body in [
                    serde_json::json!({"to": side}),
                    serde_json::json!({"to": side, "accept": "seen"}),
                ] {
                    let (_, sent) = operator.ask("home-domains", &to, body).await;
                    assert_eq!(sent, answer, "{domain} to {side}");
                }
            }
        }
        // Fails if there is one.
        run("INSERT INTO no_more SELECT count(*) FROM written".into()).await;
        run("INSERT INTO no_more SELECT count(*) FROM sqlite_schema \
             WHERE name<>'before' AND (name,sql) NOT IN (SELECT name,sql FROM before)"
            .into())
        .await;
    };
    ask(StatusCode::FORBIDDEN).await;
    operator.grant();
    ask(StatusCode::CONFLICT).await;
    operator.server.abort();
    let _ = operator.server.await;
}

/// A held session is shown and settled only with a grant, and only when the
/// person says which side stays.
#[tokio::test]
async fn a_held_session_is_shown_and_settled_only_with_a_grant() {
    let operator = without_a_home().await;
    let ask = async |path: &str, body| operator.ask(path, path, body).await;
    let keep = |side: &str| serde_json::json!({"keep": side});
    let refused = (StatusCode::FORBIDDEN, StatusCode::FORBIDDEN);
    assert_eq!(ask("sessions/a/held", keep("hub")).await, refused);
    assert_eq!(ask("session-hold", keep("hub")).await, refused);
    operator.grant();
    // Without a Home there is no other side to compare with.
    let no_home = StatusCode::CONFLICT;
    for side in ["hub", "actor"] {
        let answers = ask("sessions/a/held", keep(side)).await;
        assert_eq!(answers, (no_home, no_home));
    }
    let unsaid = (no_home, StatusCode::UNPROCESSABLE_ENTITY);
    for body in [serde_json::json!({}), keep("both")] {
        assert_eq!(ask("sessions/a/held", body).await, unsaid);
    }
    // The hold of every session needs no Home. Nothing is held here.
    let nothing = (StatusCode::OK, StatusCode::CONFLICT);
    for side in ["hub", "actor"] {
        assert_eq!(ask("session-hold", keep(side)).await, nothing);
    }
    operator.server.abort();
    let _ = operator.server.await;
}

/// After a restore a person sees which sessions are held and why, and ends the hold of
/// those that they name, or of all. Whatever is not exactly right releases nothing.
#[tokio::test]
async fn delivery_a5_a_person_releases_one_restored_session_or_all() {
    use crate::store::{fixtures, session_marks::delivery_hold::WORK};
    use serde_json::{Value, json};
    let operator = without_a_home().await;
    let store = &operator.store;
    let names = ["held-a", "held-b", "held-c"];
    for id in names {
        store.insert_session(&fixtures::session(id)).await.unwrap();
    }
    let look = async || -> (StatusCode, Value) {
        let url = "http://localhost/v1/session-hold";
        let answer = operator.client.get(url).send().await.unwrap();
        (answer.status(), answer.json().await.unwrap_or_default())
    };
    let release = async |body: Value| -> (StatusCode, Value) {
        let url = "http://localhost/v1/session-hold/release";
        let answer = operator.client.post(url).json(&body).send().await.unwrap();
        (answer.status(), answer.json().await.unwrap_or_default())
    };
    store.suppose_restored(&names);
    let hold = store.delivery_hold().await.unwrap().unwrap().hold.unwrap();
    let at_ms: i64 = hold.strip_prefix("restore:").unwrap().parse().unwrap();
    let held: serde_json::Map<_, _> = names
        .map(|id| (id.to_owned(), json!({})))
        .into_iter()
        .collect();
    let work = json!({"main": 1, "ledger": null, "at_ms": at_ms, "held": held});
    let noted = format!("INSERT INTO settings(key, value) VALUES('{WORK}', '{work}')");
    store.execute_for_test(&noted).await.unwrap();
    let all = json!({"hold": hold, "all": true});
    assert_eq!(look().await.0, StatusCode::FORBIDDEN);
    assert_eq!(release(all.clone()).await.0, StatusCode::FORBIDDEN);
    operator.grant();

    let (status, seen) = look().await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen["restore"]["hold"], hold);
    assert_eq!(seen["restore"]["sessions"], json!(names));
    let reason = seen["restore"]["reason"].as_str().unwrap();
    assert!(reason.contains("put back from a copy"), "{reason}");
    assert_eq!(seen["calls_that_never_start"], json!([]));
    assert!(seen["held"].is_null() && seen["hub"].is_object(), "{seen}");
    for wrong in [
        json!({"hold": hold}),
        json!({"hold": hold, "sessions": []}),
        json!({"hold": hold, "sessions": ["held-a"], "all": true}),
        json!({"hold": "restore:1", "all": true}),
        json!({"hold": "", "sessions": ["held-a"]}),
    ] {
        assert_eq!(
            release(wrong.clone()).await.0,
            StatusCode::CONFLICT,
            "{wrong}"
        );
    }
    let unsaid = release(json!({"all": true})).await.0;
    assert_eq!(unsaid, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(look().await.1, seen, "nothing has changed");

    // One that is not held does not keep the other.
    let some = json!({"hold": hold, "sessions": ["held-b", "unknown"]});
    let (status, answer) = release(some).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(answer["released"], json!(["held-b"]));
    assert_eq!(answer["failed"][0]["session_id"], "unknown");
    assert_eq!(answer["still_held"], 2);
    assert_eq!(answer["next"].as_array().unwrap().len(), 2, "{answer}");
    assert_eq!(
        look().await.1["restore"]["sessions"],
        json!(["held-a", "held-c"])
    );
    let (status, answer) = release(all.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["released"], json!(["held-a", "held-c"]));
    assert_eq!(answer["still_held"], 0);
    assert!(answer["next"][2].as_str().unwrap().contains("Restart"));
    assert!(look().await.1["restore"].is_null());
    let paused = crate::core::settings_keys::SESSION_QUEUE_PAUSED_PREFIX;
    for id in names {
        let paused = store.get_setting(&format!("{paused}{id}")).await.unwrap();
        assert_eq!(paused, Some(json!(true)), "{id} waits for a person");
    }
    assert_eq!(
        release(all).await.0,
        StatusCode::CONFLICT,
        "nothing is held"
    );
    operator.server.abort();
    let _ = operator.server.await;
}
