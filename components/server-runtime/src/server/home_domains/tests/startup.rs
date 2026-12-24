//! The start of the Controller itself, not the short one of the other tests.
use std::path::PathBuf;

use super::*;
use crate::{
    actor_ledger::Connection,
    core::Hub,
    core_security::ControllerLock,
    plugin_dir::PluginDir,
    server::{
        RuntimeHealth, open_persistence, persistence_lifetime::PersistenceLifetime,
        provider_accounts,
    },
    service_identity,
};

/// Whatever a start knows once it has restored the Hub.
struct Started {
    args: ServeArgs,
    hub: Hub,
    store: Store,
    lifetime: PersistenceLifetime,
}

impl Started {
    async fn new(dir: &Path) -> Self {
        let mut args = args(dir);
        args.database_url = Some(format!("sqlite://{}", dir.join("main.sqlite").display()));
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
        let early = opened.store.as_ref().unwrap().asked_too_early();
        assert!(
            early.is_empty(),
            "the Hub was restored before {early:?} were located"
        );
        Self {
            hub: opened.hub,
            store: opened.store.unwrap(),
            args,
            lifetime,
        }
    }

    /// Where the domain is before anything else of the start has run.
    async fn place(&self, domain: Domain) -> Option<DomainPlace> {
        let store = &self.store;
        Some(match domain {
            // Its file is opened after the Hub, which never asks for it.
            Domain::Placement => return None,
            Domain::Receipts => store.receipts_place().await,
            Domain::Experiments => store.definitions_place().await,
            Domain::Catalog => store.catalog_domain_place().await,
            Domain::PinnedDocuments => store.pins_place().await,
            Domain::Incidents => store.incidents_place().await,
        })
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

/// Until its process ends, a real start keeps tasks that hold the Store, and
/// with it the Home. Here its runtime ends.
fn in_its_own_process<T, F: Future<Output = T>>(dir: &Path, process: F) -> T {
    let runtime = runtime();
    let result = runtime.block_on(process);
    runtime.shutdown_timeout(std::time::Duration::from_secs(20));
    self::runtime().block_on(released(dir));
    result
}

/// A real start refuses live sessions on the retired default account.
fn admit_sessions(dir: &Path) {
    let main = Connection::open(dir.join("main.sqlite")).unwrap();
    let ended = "UPDATE sessions SET status='exited'";
    assert_eq!(main.execute(ended, []).unwrap(), 1);
}

/// It also refuses a format that this release does not read, and the kinds
/// without a reader have a provisional number. Give the ledger one of this
/// release.
fn admit(dir: &Path) {
    admit_sessions(dir);
    let ledger = Connection::open(state(dir).join("home.sqlite3")).unwrap();
    let lower = "UPDATE ledger_use SET reader=min(reader,?)";
    assert_eq!(ledger.execute(lower, [ledger_format::READER]).unwrap(), 1);
}

/// A real start answers `before`, already before the Home is open. Returns the
/// answers after one more change.
async fn start_and_change(dir: &Path, domain: Domain, before: &Value, number: usize) -> Value {
    let started = Started::new(dir).await;
    let place = started.place(domain).await;
    assert!(
        place.is_none_or(|place| place == DomainPlace::Home),
        "{domain:?}"
    );
    let (store, args) = (&started.store, &started.args);
    crate::server::startup_restore::locate_domains(args, Some(store))
        .await
        .unwrap();
    let (placement, files) = open_placement(args).unwrap();
    assert_eq!(&answers(store, &placement).await, before, "{domain:?}");
    let home = open(dir).await;
    let domains = connected(store, &placement, files, &home).await;
    let server = Server {
        store: store.clone(),
        placement,
        domains,
        home,
    };
    assert_eq!(&server.answers().await, before, "{domain:?}");
    server.change(number).await;
    let after = server.answers().await;
    assert_ne!(&after, before);
    // A start sends nothing by itself.
    assert_eq!(started.hub.session_info("one").unwrap().queue_count, 0);
    server.home.shutdown().await.unwrap();
    drop(server);
    started.stop().await;
    after
}

fn copy_of(dir: &Path) -> PathBuf {
    let copy = dir.join("aside");
    std::fs::create_dir(&copy).unwrap();
    copy
}

/// The main Store still has the rows of before the move. A start must not use
/// them, and one that cannot read the ledger still starts, and changes nothing.
#[test]
fn a_controller_start_finds_each_domain_where_it_is() {
    for domain in DOMAINS {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let answers = in_its_own_process(dir, async {
            let server = seeded(dir).await;
            server.move_there(domain).await;
            server.change(1).await;
            let answers = server.answers().await;
            server.stop().await;
            answers
        });
        admit(dir);
        let answers = in_its_own_process(dir, start_and_change(dir, domain, &answers, 2));
        let answers = in_its_own_process(dir, start_and_change(dir, domain, &answers, 3));

        let aside = copy_of(dir);
        move_ledger(&state(dir), &aside);
        let ledger = state(dir).join("home.sqlite3");
        std::fs::write(&ledger, b"damaged".repeat(1_000)).unwrap();
        in_its_own_process(dir, async {
            let started = Started::new(dir).await;
            let place = started.place(domain).await;
            let unreadable = |place| place == DomainPlace::Unreadable;
            assert!(place.is_none_or(unreadable), "{domain:?}: {place:?}");
            started.stop().await;
        });
        std::fs::remove_file(&ledger).unwrap();
        move_ledger(&aside, &state(dir));
        in_its_own_process(dir, start_and_change(dir, domain, &answers, 4));
    }
}
