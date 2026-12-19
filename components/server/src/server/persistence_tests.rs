use super::*;
use crate::core_security::ControllerLock;

#[tokio::test]
async fn sqlite_persistence_post_open_startup_error_drains_before_unlock() {
    use clap::Parser as _;
    use matrix_cli::cli::{Cli, Command};

    let dir = tempfile::tempdir().unwrap();
    let plugins = crate::plugin_dir::PluginDir::open(dir.path()).unwrap();
    let mut owner = PersistenceLifetime::default();
    owner.install_lock(ControllerLock::acquire(&plugins).unwrap());
    let url = format!(
        "sqlite://{}?mode=rwc",
        dir.path().join("early-error.db").display()
    );
    let cli = Cli::try_parse_from([
        "matrix",
        "serve",
        "--data-dir",
        dir.path().to_str().unwrap(),
        "--database-url",
        &url,
    ])
    .unwrap();
    let Command::Serve(args) = cli.command else {
        panic!("expected serve args")
    };
    let identity = crate::service_identity::load_or_create(dir.path()).unwrap();
    let auth = provider_accounts::retirement::open_provider_auth(dir.path()).unwrap();
    let runtime = Arc::new(RuntimeHealth::default());
    let persistence = open_persistence(
        &args,
        None,
        &plugins,
        (identity.as_str(), &auth),
        None,
        &runtime,
        &mut owner,
    )
    .await
    .unwrap();
    let barrier = persistence.hub.store_barrier().unwrap();
    let startup = anyhow::anyhow!("fixture failure after open_persistence, before listener");
    assert_eq!(
        owner.finish(Err(startup)).await.unwrap_err().to_string(),
        "fixture failure after open_persistence, before listener"
    );
    assert!(barrier.await.unwrap().unwrap());
    assert!(ControllerLock::acquire(&plugins).is_err());
    drop(owner);
    ControllerLock::acquire(&plugins).unwrap();
}
