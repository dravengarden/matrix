//! Subscriptions and keys are made up.
use std::time::Duration;

use super::super::file::tests::Lines;
use super::super::file::{Lost, Place};
use super::super::place::tests::{ANN, Host, session};
use super::*;
use crate::store::ProductUserSession;
use crate::store::portolan::{Edit, NotificationUpdate, authorization as auth};
use crate::store::preferences::faults;
use crate::store::push_subscriptions::StoredSubscription;

const SECRET: &str = "made-up-secret";

fn subscription(browser: &str) -> StoredSubscription {
    StoredSubscription {
        endpoint_sha256: browser.into(),
        endpoint: format!("https://push.invalid/{SECRET}"),
        owner_user_id: ANN.into(),
        p256dh: format!("{SECRET}-key"),
        auth: format!("{SECRET}-auth"),
        preferences: "{}".into(),
    }
}

async fn capture(store: &Store) -> Result<()> {
    let start = store.start_capture(|_| Ok(()), |_, value| value, None, false);
    start.await
}

async fn subscribe(store: &Store, browser: &str) {
    let row = subscription(browser);
    let enrolled = store.upsert_web_push_subscription(&row, Some("made-up-sign-in-one"), 1);
    enrolled.await.unwrap();
}

async fn choose(store: &Store, browser: &str, failed: bool) -> Result<i64> {
    let set =
        store.upsert_automation_push_settings(browser, ANN, Some(2), None, None, Some(failed), 2);
    set.await
}

/// The journal, with a number instead of each ID.
async fn journal(store: &Store) -> Vec<String> {
    let mut ids = Vec::new();
    let mut lines = Vec::new();
    for row in store.portolan_history().await.unwrap() {
        let doc: serde_json::Value = serde_json::from_str(&row.projection).unwrap();
        let id = doc["id"].as_str().unwrap().to_owned();
        let number = ids
            .iter()
            .position(|known| *known == id)
            .unwrap_or_else(|| {
                ids.push(id);
                ids.len() - 1
            });
        let end = doc["deleted"] == true;
        lines.push(format!("{number} {} {end}", doc["fields"]["failed"]));
    }
    lines
}

async fn debts(host: &Host) -> i64 {
    let StorageBackend::Sqlite(file) = host.store.auth_rows().unwrap() else {
        unreachable!()
    };
    let count = sql::query_scalar("SELECT count(*) FROM auth_owed");
    count.fetch_one(&file.pool).await.unwrap()
}

/// The next start, with the journal.
async fn start(host: &mut Host) -> Place {
    let place = host.start().await;
    capture(&host.store).await.unwrap();
    place
}

#[tokio::test]
async fn the_journal_is_the_same_for_a_file_as_for_the_main_store() {
    let mut journals = Vec::new();
    for host in [Host::new().await, Host::moved().await] {
        let store = &host.store;
        subscribe(store, "before").await;
        choose(store, "before", true).await.unwrap();
        capture(store).await.unwrap();
        for browser in ["phone", "laptop", "tablet"] {
            subscribe(store, browser).await;
            choose(store, browser, false).await.unwrap();
        }
        choose(store, "phone", true).await.unwrap();
        assert!(choose(store, "nobody", true).await.is_err());
        store.remove_web_push_subscription("phone").await.unwrap();
        for (generation, removed) in [(7, false), (1, true)] {
            let late = store.remove_web_push_subscription_if_generation("laptop", generation);
            assert_eq!(late.await.unwrap(), removed);
        }
        let ended = store.remove_web_push_subscriptions_of_session("made-up-sign-in-one");
        ended.await.unwrap();
        assert!(store.web_push_subscriptions(ANN).await.unwrap().is_empty());
        // The last two went in one change, in the order of their random IDs.
        let mut lines = journal(store).await;
        lines[7..].sort();
        journals.push(lines);
    }
    assert_eq!(journals[0].len(), 9, "{:?}", journals[0]);
    assert_eq!(journals[0], journals[1]);
}

/// Another writer is at work between the read for the journal and the change.
#[tokio::test]
async fn a_change_waits_for_another_writer() {
    use crate::store::fixtures::behind_writer;
    let host = Host::new().await;
    let store = &host.store;
    capture(store).await.unwrap();
    for browser in ["phone", "laptop", "tablet"] {
        subscribe(store, browser).await;
        choose(store, browser, true).await.unwrap();
    }
    let row = subscription("phone");
    let again = store.upsert_web_push_subscription(&row, Some("made-up-sign-in-one"), 2);
    behind_writer(store, again).await.unwrap();
    let ends = store.remove_web_push_subscription("phone");
    behind_writer(store, ends).await.unwrap();
    let ends = store.remove_web_push_subscription_if_generation("laptop", 1);
    assert!(behind_writer(store, ends).await.unwrap());
    let ends = store.remove_web_push_subscriptions_of_session("made-up-sign-in-one");
    behind_writer(store, ends).await.unwrap();
    assert!(store.web_push_subscriptions(ANN).await.unwrap().is_empty());
}

/// The same process again, which kills itself at `point`.
fn dies(host: &Host, point: &str) {
    use std::os::unix::process::ExitStatusExt as _;
    let name = module_path!().split_once("::").unwrap().1;
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{name}::a_process_that_dies"), "--exact"])
        .env("AUTH_PUSH_DIR", host.root.path())
        .env(faults::KILL_AT, point)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL), "{point}");
}

/// The other half of [`dies`]; as a test of its own it does nothing.
#[tokio::test]
async fn a_process_that_dies() {
    let Some(root) = std::env::var_os("AUTH_PUSH_DIR") else {
        return;
    };
    let root = std::path::PathBuf::from(root);
    let store = Host::open(&root).await;
    store.observe_origin(root.join("home")).await.unwrap();
    store.locate_auth().await.unwrap();
    capture(&store).await.unwrap();
    let _ = choose(&store, "phone", false).await;
}

#[tokio::test]
async fn a_crash_loses_no_journal_row_and_writes_none_twice() {
    for (point, chosen) in [
        ("before the push rows commit", false),
        ("before the journal commit", true),
        ("before the push debt goes", true),
    ] {
        let mut host = Host::moved().await;
        capture(&host.store).await.unwrap();
        subscribe(&host.store, "phone").await;
        choose(&host.store, "phone", true).await.unwrap();
        dies(&host, point);
        for _ in 0..2 {
            assert_eq!(start(&mut host).await, Place::File { voided: None });
            let expected: &[&str] = if chosen {
                &["0 true false", "0 false false"]
            } else {
                &["0 true false"]
            };
            assert_eq!(journal(&host.store).await, expected, "{point}");
            assert_eq!(debts(&host).await, 0, "{point}");
        }
    }
}

/// Also of a subscription that is younger than the backup.
#[tokio::test]
async fn a_restore_ends_the_subscriptions_in_the_journal_as_well() {
    let mut host = Host::moved().await;
    capture(&host.store).await.unwrap();
    subscribe(&host.store, "old").await;
    choose(&host.store, "old", true).await.unwrap();
    host.close().await;
    let copy = host.root.path().join("copy");
    std::fs::copy(host.file(), &copy).unwrap();
    start(&mut host).await;
    subscribe(&host.store, "young").await;
    choose(&host.store, "young", true).await.unwrap();
    host.close().await;
    std::fs::rename(&copy, host.file()).unwrap();
    assert!(matches!(
        host.start().await,
        Place::File { voided: Some(_) }
    ));
    // The start may crash before the journal does, and the next finds the note.
    assert_eq!(debts(&host).await, 1);
    host.close().await;
    for _ in 0..2 {
        assert_eq!(start(&mut host).await, Place::File { voided: None });
        let mut lines = journal(&host.store).await;
        lines[2..].sort();
        assert_eq!(
            lines,
            ["0 true false", "1 true false", "0 null true", "1 null true"]
        );
        assert_eq!(debts(&host).await, 0);
        host.close().await;
    }
}

/// The start goes on, and the journal does not take it for a change.
#[tokio::test]
async fn a_lost_file_changes_nothing_in_the_journal() {
    let mut host = Host::moved().await;
    capture(&host.store).await.unwrap();
    subscribe(&host.store, "phone").await;
    choose(&host.store, "phone", true).await.unwrap();
    host.close().await;
    std::fs::rename(host.file(), host.root.path().join("aside")).unwrap();
    assert_eq!(start(&mut host).await, Place::Lost(Lost::Missing));
    let store = &host.store;
    assert!(store.sign_ins_lost());
    assert_eq!(journal(store).await, ["0 true false"]);
    assert!(store.web_push_subscriptions(ANN).await.is_err());
    assert!(store.web_push_subscription("phone").await.is_err());
    assert!(store.automation_push_targets(ANN, "failed").await.is_err());
    assert!(store.notification_revision(ANN, "x").await.is_err());
    assert!(choose(store, "phone", false).await.is_err());
    assert!(store.remove_web_push_subscription("phone").await.is_err());
    std::fs::rename(host.root.path().join("aside"), host.file()).unwrap();
    assert_eq!(start(&mut host).await, Place::File { voided: None });
    assert_eq!(journal(&host.store).await, ["0 true false"]);
}

#[tokio::test]
async fn nothing_of_a_subscription_is_logged_or_owed() {
    let lines = Lines::default();
    let _captured = tracing::subscriber::set_default(lines.clone());
    let mut host = Host::moved().await;
    capture(&host.store).await.unwrap();
    subscribe(&host.store, "phone").await;
    let point = "before the push debt goes";
    let open = faults::failing_at(point, choose(&host.store, "phone", true)).await;
    assert!(!format!("{:?}", open.unwrap_err()).contains(SECRET));
    let StorageBackend::Sqlite(file) = host.store.auth_rows().unwrap() else {
        unreachable!()
    };
    let owed: String = sql::query_scalar("SELECT audit FROM auth_owed")
        .fetch_one(&file.pool)
        .await
        .unwrap();
    assert!(
        owed.contains("notifications") && !owed.contains(SECRET),
        "{owed}"
    );
    start(&mut host).await;
    tracing::info!("the end");
    let log = lines.0.lock().clone();
    assert!(log.contains("the end"), "nothing was captured");
    assert!(!log.contains(SECRET), "{log}");
}

fn request(digest: &str, session: ProductUserSession) -> auth::Request {
    auth::Request {
        purpose: auth::Purpose::Preference,
        session,
        current: Box::new(|| true),
        digest: digest.into(),
        proof_expires_ms: None,
        proof: None,
        registry_revision: None,
    }
}

const SAID: &str = r#"{"version":1,"kind":"notifications","id":"x","fields":{}}"#;

fn edit(operation: &str) -> Edit<'_> {
    Edit {
        owner: ANN,
        operation,
        digest: "digest",
        agent_session: None,
        base: None,
        projection: SAID.into(),
        privileged: false,
    }
}

/// One confirmed change of the main Store, held open before its commit until
/// `go` says so.
async fn confirm(
    store: Store,
    operation: &str,
    go: tokio::sync::oneshot::Receiver<()>,
) -> Result<()> {
    let work = async {
        let StorageBackend::Sqlite(main) = &store.backend else {
            unreachable!()
        };
        let mut tx = sql::immediate(&main.pool, "test").await?;
        main.append_portolan(&mut tx, edit(operation)).await?;
        let _ = go.await;
        Ok(sql::commit(tx).await?)
    };
    auth::authorized(request("digest", session("one")), work).await
}

#[tokio::test]
async fn a_sign_in_ends_only_after_the_confirmation_that_relies_on_it() {
    let host = Host::moved().await;
    capture(&host.store).await.unwrap();
    let (go, wait) = tokio::sync::oneshot::channel();
    let confirming = tokio::spawn(confirm(host.store.clone(), "first", wait));
    // Until the confirmation has asked and holds the gate.
    let StorageBackend::Sqlite(main) = &host.store.backend else {
        unreachable!()
    };
    while main.auth.is_free() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let store = host.store.clone();
    let mut ending = tokio::spawn(async move {
        store
            .revoke_user_session_for_user(ANN, "made-up-sign-in-one", "test", 5)
            .await
    });
    let early = tokio::time::timeout(Duration::from_millis(300), &mut ending).await;
    assert!(early.is_err(), "it did not wait");
    go.send(()).unwrap();
    confirming.await.unwrap().unwrap();
    assert_eq!(ending.await.unwrap().unwrap(), 1);
    assert_eq!(host.store.portolan_history().await.unwrap().len(), 1);

    // The next confirmation finds it ended.
    let (_go, wait) = tokio::sync::oneshot::channel();
    let late = confirm(host.store.clone(), "second", wait).await;
    assert_eq!(late.unwrap_err().to_string(), "stale_confirmation");
    assert_eq!(host.store.portolan_history().await.unwrap().len(), 1);
}

/// The other order: it asks while the sign-in is ending, and waits for that.
#[tokio::test]
async fn a_confirmation_during_the_end_of_a_sign_in_is_refused() {
    let host = Host::moved().await;
    capture(&host.store).await.unwrap();
    let ending = host.store.ending_sign_ins().await;
    let (_go, wait) = tokio::sync::oneshot::channel();
    let confirming = tokio::spawn(confirm(host.store.clone(), "first", wait));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!confirming.is_finished());
    let StorageBackend::Sqlite(file) = host.store.auth_rows().unwrap() else {
        unreachable!()
    };
    file.delete_user_sessions_for_user(ANN).await.unwrap();
    drop(ending);
    let refused = confirming.await.unwrap().unwrap_err();
    assert_eq!(refused.to_string(), "stale_confirmation");
    assert!(host.store.portolan_history().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_disabled_user_confirms_nothing() {
    let host = Host::moved().await;
    capture(&host.store).await.unwrap();
    host.store.set_user_disabled_at(ANN, Some(5)).await.unwrap();
    // The row left behind still says that he is not.
    let (_go, wait) = tokio::sync::oneshot::channel();
    let refused = confirm(host.store.clone(), "first", wait).await;
    assert_eq!(refused.unwrap_err().to_string(), "stale_confirmation");
}

#[tokio::test]
async fn a_confirmation_is_refused_without_the_file_and_after_five_seconds() {
    let mut host = Host::moved().await;
    let StorageBackend::Sqlite(main) = &host.store.backend else {
        unreachable!()
    };
    let ending = host.store.ending_sign_ins().await;
    tokio::time::pause();
    let began = tokio::time::Instant::now();
    let asked = auth::authorized(request("digest", session("one")), main.auth.confirming());
    let late = asked.await.map(|_| ()).unwrap_err();
    assert_eq!(late.to_string(), "the sign-ins are changing");
    assert_eq!(began.elapsed().as_secs(), 5);
    tokio::time::resume();
    drop(ending);

    host.close().await;
    std::fs::remove_file(host.file()).unwrap();
    assert_eq!(start(&mut host).await, Place::Lost(Lost::Missing));
    let (_go, wait) = tokio::sync::oneshot::channel();
    let refused = confirm(host.store.clone(), "first", wait)
        .await
        .unwrap_err();
    let lost = refused.downcast_ref::<crate::store::AuthUnavailable>();
    assert_eq!(lost.map(|error| error.0), Some(Lost::Missing));
    assert!(host.store.portolan_history().await.unwrap().is_empty());
}

/// A browser changes its own preferences with a confirmed request, which takes
/// the gate and both files.
#[tokio::test]
async fn a_confirmed_change_of_the_preferences_passes_the_gate() {
    let host = Host::moved().await;
    let store = &host.store;
    capture(store).await.unwrap();
    subscribe(store, "phone").await;
    let generation = choose(store, "phone", true).await.unwrap();
    let history = store.portolan_history().await.unwrap();
    let doc: serde_json::Value = serde_json::from_str(&history[0].projection).unwrap();
    let mut change = NotificationUpdate {
        digest: "digest".into(),
        binding: doc["id"].as_str().unwrap().into(),
        operation: "made-up-operation".into(),
        agent_session: None,
        base: 1,
        expected_revision: 1,
        generation,
        completed: None,
        needs_attention: None,
        failed: Some(false),
    };
    let revise = store.revise_notification(ANN, &change);
    auth::authorized(request("digest", session("one")), revise)
        .await
        .unwrap();
    assert_eq!(journal(store).await, ["0 true false", "0 false false"]);
    // Both checks, of the journal and of the row, leave both files as they were.
    for (base, revision) in [(1, 2), (2, 1)] {
        (change.base, change.expected_revision) = (base, revision);
        change.operation = format!("made-up-{base}-{revision}");
        let revise = store.revise_notification(ANN, &change);
        let refused = auth::authorized(request("digest", session("one")), revise).await;
        assert!(refused.is_err());
    }
    assert_eq!(journal(store).await.len(), 2);
    assert_eq!(debts(&host).await, 0);
    let revision = store.notification_revision(ANN, &change.binding).await;
    assert_eq!(revision.unwrap(), Some((2, generation)));
}
