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
            Domain::Notifications => return None,
            Domain::Library => store.library_place().await,
            Domain::SignIns => store.sign_ins_place(),
            Domain::Work => store.work_place().await,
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
    // As on that host: nothing without a reader has moved there.
    set_floor(dir, ledger_format::READER);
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

/// The pushes that wait, as the ledger has them.
fn waiting(dir: &Path) -> Vec<String> {
    let ledger = Connection::open(state(dir).join("home.sqlite3")).unwrap();
    let query = "SELECT dedupe_key || ' ' || endpoint || ' ' || attempts
        FROM core_notifications_deliveries WHERE state='pending' ORDER BY 1";
    let mut query = ledger.prepare(query).unwrap();
    let rows = query.query_map([], |row| row.get(0)).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

/// One start and one more push that waits. Returns where the pushes are.
async fn start_with_a_push(dir: &Path, number: usize) -> DomainPlace {
    let started = Started::new(dir).await;
    let store = &started.store;
    let home = open(dir).await;
    let deliveries = Arc::<Deliveries>::default();
    let connected = deliveries.connect(Some(store), Some(&home.service)).await;
    connected.unwrap();
    let place = deliveries.domain_place();
    if place == DomainPlace::Home {
        Deliveries::wait_for_test(&home.service, number).await;
    }
    home.shutdown().await.unwrap();
    drop((deliveries, home));
    started.stop().await;
    place
}

/// The deliveries are found once the Home is open, and only then does anything
/// send them. A start alone moves none.
#[test]
fn a_controller_start_finds_the_waiting_pushes_where_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    in_its_own_process(dir, async {
        let server = seeded(dir).await;
        for (number, state) in [(1, "pending"), (2, "sent")] {
            for row in [
                format!(
                    "INSERT INTO notification_intents(dedupe_key,owner_user_id,session_id,
                         category,destination,marker,due_at_ms,created_at_ms,expires_at_ms,expanded_at_ms)
                     VALUES('old-{number}','owner','one','input','call:1','1',1,1,{},1)",
                    i64::MAX
                ),
                format!(
                    "INSERT INTO notification_deliveries(dedupe_key,endpoint_sha256,state,
                         attempts,next_attempt_at_ms) VALUES('old-{number}','phone','{state}',2,1)"
                ),
            ] {
                server.store.execute_sql_for_test(&row).await.unwrap();
            }
        }
        server.stop().await;
    });
    // Without a command they stay.
    admit_sessions(dir);
    let place = in_its_own_process(dir, start_with_a_push(dir, 0));
    assert_eq!(place, DomainPlace::Main);
    in_its_own_process(dir, async {
        let server = Server::start(dir).await;
        server.move_there(Domain::Notifications).await;
        let back = server.domains.move_to(Domain::Notifications, Target::Main);
        assert!(back.await.unwrap().is_err());
        server.stop().await;
    });
    admit(dir);
    assert_eq!(waiting(dir), ["old-1 phone 2"]);
    for number in 1..3 {
        let place = in_its_own_process(dir, start_with_a_push(dir, number));
        assert_eq!(place, DomainPlace::Home);
    }
    let all = ["new-1 phone 0", "new-2 phone 0", "old-1 phone 2"];
    assert_eq!(waiting(dir), all);

    // A start that cannot ask the ledger goes on, and sends nothing.
    in_its_own_process(dir, async {
        let started = Started::new(dir).await;
        let deliveries = Deliveries::default();
        let found = deliveries.connect(Some(&started.store), None).await;
        assert!(found.is_err());
        assert_eq!(deliveries.domain_place(), DomainPlace::Unreadable);
        started.stop().await;
    });
    let place = in_its_own_process(dir, start_with_a_push(dir, 3));
    assert_eq!((place, waiting(dir).len()), (DomainPlace::Home, 4));
}

/// The marks are read before the Home is opened. So the marks alone must be enough:
/// what refuses the start afterwards comes too late to protect the old rows.
#[test]
fn a_start_without_the_ledger_of_a_used_home_keeps_the_marks_and_ends() {
    // A new installation has neither a ledger nor a mark, and starts.
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    in_its_own_process(dir, async {
        let started = Started::new(dir).await;
        assert!(!state(dir).join("home.sqlite3").exists());
        for domain in DOMAINS {
            let place = started.place(domain).await;
            assert!(place.is_none_or(|place| place == DomainPlace::Main));
        }
        let home = open(dir).await;
        home.shutdown().await.unwrap();
        started.stop().await;
    });
    in_its_own_process(dir, async {
        let server = seeded(dir).await;
        server.move_there(Domain::Receipts).await;
        let open = "UPDATE agent_api_operations SET request_hash='moving'
            WHERE owner_user_id='matrix.moved'";
        server.store.execute_sql_for_test(open).await.unwrap();
        server.stop().await;
    });
    admit(dir);
    let aside = copy_of(dir);
    move_ledger(&state(dir), &aside);
    for _ in 0..2 {
        in_its_own_process(dir, async {
            let started = Started::new(dir).await;
            let place = started.place(Domain::Receipts).await;
            assert_eq!(place, Some(DomainPlace::Lost));
            let used = dir.to_owned();
            let opened = tokio::spawn(async move { drop(open(&used).await) });
            assert!(opened.await.unwrap_err().is_panic(), "the Home opened");
            assert!(!state(dir).join("home.sqlite3").exists());
            started.stop().await;
        });
    }
    move_ledger(&aside, &state(dir));
    in_its_own_process(dir, async {
        let started = Started::new(dir).await;
        let place = started.place(Domain::Receipts).await;
        assert_eq!(place, Some(DomainPlace::Home));
        started.stop().await;
    });
}

#[cfg(debug_assertions)]
#[test]
fn start_without_main_restores_committed_actors_and_refuses_a_partial_move() -> anyhow::Result<()> {
    use crate::{
        actor_runtime::{
            Turn,
            tests::{open as open_actor, request},
        },
        matrix_session_rules::{
            Status,
            session::{Identity, Settings},
        },
        server::{
            session_actor::{Command, SessionActor},
            startup_restore::check_start_without_main,
        },
        session_rows::SessionTables,
    };
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    in_its_own_process(dir, async {
        let server = seeded(dir).await;
        for domain in DOMAINS {
            server.move_there(domain).await;
        }
        server.stop().await;
    });
    in_its_own_process(dir, async {
        let host = open_actor(&state(dir)).await?;
        let actor = SessionActor::new(host.cas().clone());
        let host = host.with_rust_actor(actor);
        host.ledger().install_core::<SessionTables>()?;
        let turn = Turn {
            component: Some("session"),
            input: serde_json::to_value(Command::Begin {
                identity: Identity::default(),
                status: Status::Running,
                settings: Settings {
                    title: Some("committed".into()),
                    preferences: None,
                },
            })?,
            ..request(host.ledger().epoch(), "session:one", "session/one/begin", 0)
        };
        host.turn_reply(&turn, None).await?;
        anyhow::Ok(())
    })?;
    // Keep the source intact. The simulated Controller sees a different, empty Main.
    let empty = dir.join("empty.sqlite");
    std::fs::File::create_new(&empty)?;
    let mut args = args(dir);
    args.check_plugin_hosts = false;
    args.database_url = Some(format!("sqlite://{}?mode=ro", empty.display()));
    assert!(check_start_without_main(&args).is_err());
    args.check_start_without_main = true;
    check_start_without_main(&args)?;
    let restored = crate::server::startup_restore::without_main::restore(&args)?;
    assert_eq!(restored.len(), 1);
    assert_eq!(
        restored["one"].0.settings.title.as_deref(),
        Some("committed")
    );
    assert_eq!(empty.metadata()?.len(), 0);
    let missing = dir.join("missing.sqlite");
    args.database_url = Some(format!("sqlite://{}?mode=ro", missing.display()));
    check_start_without_main(&args)?;
    assert!(!missing.exists());
    let ledger = Connection::open(state(dir).join("home.sqlite3"))?;
    assert_eq!(
        ledger.execute("UPDATE core_session_owners SET owner='hub'", [])?,
        1
    );
    assert!(check_start_without_main(&args).is_err());
    assert_eq!(
        ledger.execute("UPDATE core_session_owners SET owner='actor'", [])?,
        1
    );
    assert_eq!(ledger.execute("DELETE FROM core_pins_moved", [])?, 1);
    assert!(check_start_without_main(&args).is_err());
    Ok(())
}
