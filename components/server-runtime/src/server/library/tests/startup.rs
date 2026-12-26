//! The start of the Controller itself, not the short one of these tests.
use super::{
    side::{is_home, move_contents},
    trash::{alice, twins},
    *,
};
use crate::{
    core_security::ControllerLock,
    plugin_dir::PluginDir,
    serve_args::ServeArgs,
    server::{
        RuntimeHealth, open_persistence, persistence_lifetime::PersistenceLifetime,
        provider_accounts, startup_restore::locate_domains,
    },
    service_identity,
};

pub(super) fn args(dir: &Path) -> ServeArgs {
    let mut args = ServeArgs::test_plugin_check(&dir.join("data"));
    let config = dir.join("home.json");
    std::fs::write(&config, json!({"state_dir": state(dir)}).to_string()).unwrap();
    args.home_admission_config = Some(config);
    args.database_url = Some(format!("sqlite://{}", dir.join("main.sqlite").display()));
    args
}

/// The part of a start that restores the Hub.
struct Started {
    args: ServeArgs,
    hub: Hub,
    store: Store,
    lifetime: PersistenceLifetime,
}

impl Started {
    async fn new(dir: &Path) -> Self {
        // A start refuses live sessions on the retired default account.
        let main = Connection::open(dir.join("main.sqlite")).unwrap();
        let ended = "UPDATE sessions SET status='exited'";
        assert!(main.execute(ended, []).unwrap() > 0);
        drop(main);
        let args = args(dir);
        std::fs::create_dir_all(&args.data_dir).unwrap();
        let plugins = PluginDir::open(&args.data_dir).unwrap();
        let mut lifetime = PersistenceLifetime::default();
        lifetime.install_lock(ControllerLock::acquire(&plugins).unwrap());
        let identity = service_identity::load_or_create(&args.data_dir).unwrap();
        let auth = provider_accounts::retirement::open_provider_auth(&args.data_dir).unwrap();
        let health = Arc::new(RuntimeHealth::default());
        let opened = open_persistence(
            &args,
            None,
            &plugins,
            (identity.as_str(), &auth),
            None,
            &health,
            &mut lifetime,
        );
        let opened = Box::pin(opened).await.unwrap();
        Self {
            hub: opened.hub,
            store: opened.store.unwrap(),
            args,
            lifetime,
        }
    }

    async fn flushed(&self) {
        assert!(self.hub.store_barrier().unwrap().await.unwrap().unwrap());
    }

    async fn stop(self) {
        let Self {
            hub,
            store,
            mut lifetime,
            ..
        } = self;
        lifetime.finish(Ok(())).await.unwrap();
        drop((hub, store, lifetime));
    }
}

fn rename(hub: &Hub, id: &str, name: &str) {
    let args = json!({"id": "x", "name": name});
    hub.sync_apply_as(&alice(), "folders", id.into(), "rename", &args)
        .unwrap();
}

/// Change both orders of the sidebar.
fn arrange(hub: &Hub, id: &str, order: [&str; 3]) {
    let args = json!({"order": order});
    hub.sync_apply("order", id.into(), "reorder", &args)
        .unwrap();
    let args = json!({"order": order.map(|session| format!("session:{session}"))});
    hub.sync_apply_as(&alice(), "workspace-order", id.into(), "reorder", &args)
        .unwrap();
}

/// The folders and both orders, as clients get them.
fn shown(hub: &Hub) -> [Value; 4] {
    let sessions: Vec<_> = hub.session_list().into_iter().map(|s| s.id).collect();
    [
        hub.sync_value("folders"),
        json!(sessions),
        hub.sync_value("order"),
        hub.sync_value("workspace-order"),
    ]
}

/// Until its process ends, a real start keeps tasks that hold the Store, and
/// with it the Home. Here its runtime ends.
async fn in_its_own_process<T, F>(process: impl FnOnce() -> F + Send + 'static) -> T
where
    T: Send + 'static,
    F: Future<Output = T>,
{
    let run = || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let result = runtime.block_on(process());
        runtime.shutdown_timeout(Duration::from_secs(20));
        result
    };
    tokio::task::spawn_blocking(run).await.unwrap()
}

/// A real start shows `before`. Returns what it shows after some changes.
async fn start_and_change(
    dir: PathBuf,
    before: [Value; 4],
    orders: bool,
    contents: bool,
) -> [Value; 4] {
    let dir = dir.as_path();
    let rows = old_rows(dir);
    let started = Started::new(dir).await;
    let (hub, store) = (&started.hub, &started.store);
    assert_eq!(shown(hub), before);
    let kept = hub.session_info("f").unwrap().meta;
    assert_eq!(kept.trash_kept, contents, "the marks were compared");

    // The rest of the start, in its order.
    locate_domains(&started.args, Some(store)).await.unwrap();
    let home = open(dir).await;
    super::super::start(Some(store), &home.service, hub).await;
    assert_eq!(store.library_is_home().await, orders);
    rename(hub, "again", "Changed after the start");
    arrange(hub, "again", ["c", "e", "a"]);
    started.flushed().await;
    assert_eq!(old_rows(dir) == rows, orders, "only one place changes");
    let after = shown(hub);
    settle(Some(store), hub).await;
    let runtime = Arc::downgrade(&home.runtime().unwrap());
    home.shutdown().await.unwrap();
    drop(home);
    started.stop().await;
    gone(&runtime).await;
    after
}

/// The main Store still has the rows of before the move. A start that reads
/// them would store them over the changes made since. The two parts of the
/// library move separately.
async fn starts_where_it_is(orders: bool, contents: bool) {
    let (old, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    twins(old.path(), dir.path()).await;
    let dir = dir.path();
    let server = Server::start(dir).await;
    arrange(&server.hub, "first", ["a", "c", "e"]);
    server.flushed().await;
    if orders {
        move_to(&server.store, &server.home, dir).await.unwrap();
    }
    if contents {
        move_contents(&server, dir).await.unwrap();
    }
    let rows = old_rows(dir);
    rename(&server.hub, "after", "Changed after the move");
    arrange(&server.hub, "after", ["e", "a", "c"]);
    server.flushed().await;
    assert_eq!(old_rows(dir) == rows, orders, "only one place changes");
    let before = shown(&server.hub);
    assert!(before[0].to_string().contains("Changed after the move"));
    server.stop().await;
    if contents {
        // Only the main Store has this one in the Trash.
        let main = Connection::open(dir.join("main.sqlite")).unwrap();
        let trashed = "UPDATE sessions SET trashed_at_ms=1 WHERE id='f'";
        assert_eq!(main.execute(trashed, []).unwrap(), 1);
    }

    let (path, expected) = (dir.to_owned(), before.clone());
    let start = move || start_and_change(path, expected, orders, contents);
    let after = in_its_own_process(start).await;

    let server = Server::start(dir).await;
    assert_eq!(is_home(&server).await, contents);
    assert_eq!(server.store.library_is_home().await, orders);
    assert_eq!(shown(&server.hub), after);
    assert!(after[0].to_string().contains("Changed after the start"));
    assert!((1..4).all(|part| after[part] != before[part]));
    server.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_controller_start_reads_the_contents_where_they_are() {
    starts_where_it_is(false, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_controller_start_reads_the_orders_where_they_are() {
    starts_where_it_is(true, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_controller_start_reads_the_whole_library_where_it_is() {
    starts_where_it_is(true, true).await;
}

/// The sidebar then has its default order, and the next start with the ledger
/// has the real one again. A change in between is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_controller_start_without_the_ledger_replaces_no_order() {
    let (old, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    twins(old.path(), dir.path()).await;
    let dir = dir.path();
    let server = Server::start(dir).await;
    arrange(&server.hub, "first", ["a", "c", "e"]);
    server.flushed().await;
    move_to(&server.store, &server.home, dir).await.unwrap();
    arrange(&server.hub, "after", ["e", "a", "c"]);
    server.flushed().await;
    let before = shown(&server.hub);
    server.stop().await;
    let rows = old_rows(dir);

    let (ledger, away) = (state(dir), dir.join("away"));
    std::fs::rename(&ledger, &away).unwrap();
    let started = Started::new(dir).await;
    assert!(!started.store.library_is_home().await);
    let without = shown(&started.hub);
    assert_eq!(without[0], before[0]);
    assert_ne!(without[3], before[3]);
    for target in ["order", "workspace-order"] {
        let args = json!({"order": ["c", "e", "a"]});
        let refused = started
            .hub
            .sync_apply_as(&alice(), target, "lost".into(), "reorder", &args);
        assert!(refused.is_err(), "{target}: {refused:?}");
    }
    started.flushed().await;
    started.stop().await;
    assert_eq!(old_rows(dir), rows);
    assert!(!ledger.exists(), "a start creates no ledger here");
    std::fs::rename(&away, &ledger).unwrap();

    let started = Started::new(dir).await;
    assert_eq!(shown(&started.hub), before);
    started.stop().await;
}
