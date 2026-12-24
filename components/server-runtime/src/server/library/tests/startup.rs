//! The start of the Controller itself, not the short one of these tests.
use super::{
    side::{is_home, move_contents, sidebar},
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

fn rename(hub: &Hub, id: &str, name: &str) {
    let args = json!({"id": "x", "name": name});
    hub.sync_apply_as(&alice(), "folders", id.into(), "rename", &args)
        .unwrap();
}

/// The main Store still has the rows of before the move. A start that reads
/// them would store them over the changes made since.
#[tokio::test(flavor = "multi_thread")]
async fn a_controller_start_reads_the_library_where_it_is() {
    let (old, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    twins(old.path(), dir.path()).await;
    let dir = dir.path();
    let server = Server::start(dir).await;
    move_to(&server.store, &server.home, dir).await.unwrap();
    move_contents(&server, dir).await.unwrap();
    rename(&server.hub, "after", "Changed after the move");
    server.flushed().await;
    let before = sidebar(&server);
    assert!(before.to_string().contains("Changed after the move"));
    server.stop().await;
    // Only the main Store has this one in the Trash.
    let main = Connection::open(dir.join("main.sqlite")).unwrap();
    let trashed = "UPDATE sessions SET trashed_at_ms=1 WHERE id='f'";
    assert_eq!(main.execute(trashed, []).unwrap(), 1);
    // A real start refuses running sessions without an account.
    main.execute("UPDATE sessions SET status='exited'", [])
        .unwrap();
    drop(main);

    // A real start refuses a format that it does not read. The library has only
    // a provisional number yet, so give the ledger one of this release.
    let ledger = Connection::open(state(dir).join("home.sqlite3")).unwrap();
    let lower = "UPDATE ledger_use SET reader=min(reader,?)";
    assert_eq!(ledger.execute(lower, [ledger_format::READER]).unwrap(), 1);
    drop(ledger);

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
    let (hub, store) = (opened.hub, opened.store.unwrap());
    let folders = |hub: &Hub| hub.sync_value("folders");
    assert_eq!(folders(&hub), before);
    let kept = hub.session_info("f").unwrap().meta;
    assert!(kept.trash_kept, "the marks were compared");

    // The rest of the start, in its order.
    locate_domains(&args, Some(&store)).await.unwrap();
    let home = open(dir).await;
    super::super::start(Some(&store), &home.service, &hub).await;
    rename(&hub, "again", "Changed after the start");
    assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
    let shown = folders(&hub);
    let runtime = Arc::downgrade(&home.runtime().unwrap());
    home.shutdown().await.unwrap();
    lifetime.finish(Ok(())).await.unwrap();
    drop((home, hub, store, lifetime));
    gone(&runtime).await;

    let server = Server::start(dir).await;
    assert!(is_home(&server).await);
    assert_eq!(sidebar(&server), shown);
    assert!(shown.to_string().contains("Changed after the start"));
    server.close().await;
}
