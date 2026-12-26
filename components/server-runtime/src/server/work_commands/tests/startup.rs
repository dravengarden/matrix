//! The start of the Controller itself, in the order of `server.rs`.
use super::*;
use crate::server::workflow_actor::Step;
use crate::{
    actor_ledger::Connection,
    core::Hub,
    core_security::ControllerLock,
    ledger_format::{LedgerState, READER, inspect},
    plugin_dir::PluginDir,
    serve_args::ServeArgs,
    server::{
        RuntimeHealth,
        home_domains::{self, HomeDomains},
        notice_actor::watches,
        notifications::Deliveries,
        open_persistence,
        persistence_lifetime::PersistenceLifetime,
        provider_accounts,
        startup_restore::locate_domains,
    },
    service_identity,
    store::{
        DomainPlace,
        notices::{AskedStep, rules},
    },
};

/// `bg1` has ended, and the queue of its session has the notice.
const NOTICE: &str = "bg-command-notice:a-bg1";

struct Controller {
    hub: Hub,
    store: Store,
    lifetime: PersistenceLifetime,
    home: OpenedHomeAdmission,
    domains: Arc<HomeDomains>,
}

fn args(dir: &Path) -> ServeArgs {
    let mut args = ServeArgs::test_plugin_check(&dir.join("data"));
    let config = dir.join("home.json");
    std::fs::write(&config, json!({"state_dir": state(dir)}).to_string()).unwrap();
    args.home_admission_config = Some(config);
    args.ledger_reader_floor = Some(dir.join("floor.json"));
    args.database_url = Some(format!("sqlite://{}", dir.join("main.sqlite").display()));
    std::fs::create_dir_all(&args.data_dir).unwrap();
    args
}

/// Everything that a start could take from the wrong place.
async fn answers(store: &Store) -> Vec<String> {
    let mut all = Vec::new();
    for session in SESSIONS {
        all.extend(seen(store, session).await);
        for row in store.session_work(session).await.unwrap() {
            // In the ledger there is one watch for each prompt, without a generation.
            all.push(format!("{row:?}").replace("a|b|p|last", "a|b|p"));
        }
    }
    all
}

impl Controller {
    /// `before`: what the last process saw at its end. The work is asked for before
    /// the Home is open, and again with it.
    async fn start(dir: &Path, before: &[String]) -> Self {
        let args = args(dir);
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
        assert_eq!(answers(&store).await, before);
        locate_domains(&args, Some(&store)).await.unwrap();
        store.may_write_work_for_test();
        let (placement, files) = home_domains::open_placement(&args).unwrap();
        let hold = home_domains::hold_work(Some(&store), &files).await;
        // It may move them. If nobody has asked, nothing waits for the Home.
        let in_ledger = store.notices_tell_themselves().await.unwrap();
        let asked = store.work_asked().await.unwrap();
        let moves = asked.is_some_and(|asked| asked.step == AskedStep::Waiting);
        assert_eq!(hold.is_some(), in_ledger || moves);
        assert_eq!(store.notices_go_on(), hold.is_none());
        let home = open(dir).await;
        home_domains::move_work(Some(&store), hold.as_ref(), &files, &home.service).await;
        let (told, sessions) = (Arc::<Deliveries>::default(), Arc::default());
        let main = Some(&store);
        let connected =
            home_domains::connect(main, &placement, files, &told, &home.service, sessions);
        let domains = connected.await;
        drop(hold);
        assert!(store.notices_go_on());
        let after = store.notices_tell_themselves().await.unwrap();
        let asked = store.work_asked().await.unwrap();
        assert_eq!(after, in_ledger ^ moves, "{asked:?}");
        assert_eq!(answers(&store).await, before);
        Self {
            hub,
            store,
            lifetime,
            home,
            domains: domains.unwrap(),
        }
    }

    async fn stop(self) {
        let Self {
            hub,
            store,
            mut lifetime,
            home,
            domains,
        } = self;
        let runtime = Arc::downgrade(&home.runtime().unwrap());
        home.shutdown().await.unwrap();
        lifetime.finish(Ok(())).await.unwrap();
        drop((home, hub, store, domains, lifetime));
        gone(&runtime).await;
    }
}

/// Change something in each of the five domains, through its own actor.
async fn change(store: &Store, home: &Arc<HomeAdmissionHttpService>, round: usize) {
    let actors = Actors(Arc::downgrade(home));
    let hidden = store.dismiss_managed_call("a", "a-c3", round == 0).await;
    assert!(hidden.unwrap());
    let task = match round {
        0 => task_actor::commands::Command::Running {
            machine: "host-a".into(),
            started_at_ms: 30,
            deadline_ms: 90,
        },
        _ => task_actor::commands::Command::Stop,
    };
    let task = task_actor::Command::Command(task);
    actors.give::<TaskActor>("a-bg0", task).await.unwrap();
    let step = match round {
        0 => Step::Runs {
            incarnation: "run-a-w".into(),
        },
        _ => Step::Cancel { plan: false },
    };
    let step = workflow_actor::Command { at_ms: 30, step };
    let reply = actors.give::<WorkflowActor>("a-w", step).await.unwrap();
    assert_eq!(reply, workflow_actor::Reply::Yes);
    let (target, prompt) = ("b".into(), "p".into());
    let watch = match round {
        0 => watches::Command::Settle {
            target,
            prompt,
            text: "ended".into(),
            may_wait: true,
        },
        _ => watches::Command::Drop { target, prompt },
    };
    let watch = notice_actor::Command::Watch(watch);
    let reply = actors.give::<NoticeActor>("a", watch).await.unwrap();
    assert_eq!(reply, notice_actor::Reply::Done);
    // The turn that heard of the third command ends. Then the agent of `a` hears of the
    // second one, and that turn ends too.
    let mut steps = vec![rules::Step::TurnEnd {
        seq: 8,
        completed: true,
    }];
    if round == 0 {
        steps.push(rules::Step::Prompt {
            seq: 9,
            cmid: Some(NOTICE.into()),
            proven: true,
        });
        steps.push(rules::Step::TurnEnd {
            seq: 10,
            completed: true,
        });
    }
    let follow = notice_actor::Command::Follow {
        from: 0,
        next: 11,
        steps,
        known: Vec::new(),
        over: Vec::new(),
    };
    let reply = actors.give::<NoticeActor>(SESSIONS[round], follow).await;
    assert_eq!(reply.unwrap(), notice_actor::Reply::Done);
}

/// A process of its own: at its end, nothing of it runs any more.
fn process<T>(dir: &Path, run: impl Future<Output = T>) -> T {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let result = runtime.block_on(run);
    runtime.shutdown_timeout(std::time::Duration::from_secs(10));
    released(dir);
    result
}

/// A release without a number for this work refuses a ledger that has it, before it
/// reads anything. Go on as a release that has one.
fn as_a_later_release(dir: &Path) {
    let refused = matches!(inspect(&state(dir)), LedgerState::TooNew(_));
    assert!(
        refused,
        "this release would start on work that it does not read"
    );
    let ledger = Connection::open(state(dir).join("home.sqlite3")).unwrap();
    let changed = ledger.execute("UPDATE ledger_use SET reader=?", [READER]);
    assert_eq!(changed.unwrap(), 1);
}

/// The rows of the last process of a release that kept its work in the main Store.
async fn last_release(dir: &Path) -> Vec<String> {
    let store = main_store(dir).await;
    let watch = "INSERT INTO peer_watches(sender,target,prompt,kind,started_at_ms,generation,
             sender_created_at_ms,target_created_at_ms)
         VALUES ('a','b','p','submit',1,'last',1,1)";
    store.execute_for_test(watch).await.unwrap();
    // The Hub of the last process had the notice in its queue.
    let queued = json!([{"id": "q1", "cmid": NOTICE, "text": "done"}]);
    let queue = format!("UPDATE sessions SET queue='{queued}' WHERE id='a'");
    store.execute_for_test(&queue).await.unwrap();
    // A start refuses sessions that run on the accounts of old releases.
    let ended = "UPDATE sessions SET status='exited'";
    store.execute_for_test(ended).await.unwrap();
    answers(&store).await
}

/// The main Store still has every row as it was before the move. A start that asked
/// it, or restored the Hub first, would show or store that again.
#[test]
fn a_controller_start_finds_the_work_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let unmoved = process(dir, last_release(dir));

    // Before the move, a start changes nothing about it. Neither does the first release
    // that can write it, on a host that allows it: nobody has asked.
    for allowed in [false, true] {
        if allowed {
            let floor = json!({"schema": 1, "readerSchema": ledger_format::WORK});
            std::fs::write(dir.join("floor.json"), floor.to_string()).unwrap();
        }
        process(dir, async {
            let first = Controller::start(dir, &unmoved).await;
            let held = first.store.every_session_held();
            assert_eq!(held, None, "allowed: {allowed}");
            assert!(first.hub.queued_row_id_by_cmid("a", NOTICE).is_some());
            first.stop().await;
        });
    }

    let mut before = process(dir, async {
        let moved = start(dir).await;
        moved.move_all(dir).await;
        moved.connect().await;
        assert_eq!(answers(&moved.store).await, unmoved);
        change(&moved.store, &moved.home.service, 0).await;
        let changed = answers(&moved.store).await;
        assert_ne!(changed, unmoved);
        moved.stop().await;
        changed
    });
    as_a_later_release(dir);

    for round in 1..3 {
        before = process(dir, async {
            let controller = Controller::start(dir, &before).await;
            // The Hub was restored by the notice as it is now, not by its old row.
            assert_eq!(controller.hub.queued_row_id_by_cmid("a", NOTICE), None);
            let mut after = before.clone();
            if round == 1 {
                change(&controller.store, &controller.home.service, round).await;
                after = answers(&controller.store).await;
                assert_ne!(after, before);
            }
            controller.stop().await;
            after
        });
    }
}

/// The same rows, but everything is over, and both sessions have an actor.
async fn finished(dir: &Path) -> Vec<String> {
    last_release(dir).await;
    let store = open_store(dir).await;
    let over = [
        "UPDATE sessions SET queue='[]'",
        "DELETE FROM peer_watches",
        "DELETE FROM managed_agent_calls WHERE state NOT IN ('completed','failed','cancelled')",
        "UPDATE background_commands SET state='completed', cleanup_state='confirmed',
             finished_at_ms=20 WHERE finished_at_ms IS NULL",
        "UPDATE workflows SET state='completed', cleanup_state='confirmed',
             target_cleanup_confirmed=1, finished_at_ms=20",
        "UPDATE managed_call_notices SET state='consumed'",
        "UPDATE background_command_notices SET state='consumed'",
        "INSERT INTO settings(key,value) SELECT 'session_ledger:session:'||id,
             '{\"state\":\"moved\",\"generation\":1}' FROM sessions",
    ];
    for change in over {
        store.execute_for_test(change).await.unwrap();
    }
    answers(&store).await
}

/// Both ways by request, each through the start of the Controller. The starts after
/// each of them find the work there, and what a person changes meanwhile comes along.
#[test]
fn a_controller_start_takes_the_work_there_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut before = process(dir, finished(dir));
    // Without a ledger, a floor of this format would hold every session.
    process(dir, async {
        Controller::start(dir, &before).await.stop().await;
    });
    let floor = dir.join("floor.json");
    let text = json!({"schema": 1, "readerSchema": ledger_format::WORK});
    std::fs::write(&floor, text.to_string()).unwrap();

    for (round, to) in [DomainPlace::Home, DomainPlace::Main]
        .into_iter()
        .enumerate()
    {
        before = process(dir, async {
            let controller = Controller::start(dir, &before).await;
            controller.store.ask_work(to, Some(&floor)).await.unwrap();
            // Asking moves nothing.
            assert_ne!(controller.store.work_place().await, to);
            let dismissed = controller
                .store
                .dismiss_managed_call("a", "a-c3", round == 0);
            assert!(dismissed.await.unwrap());
            let after = answers(&controller.store).await;
            assert_ne!(after, before);
            controller.stop().await;
            after
        });
        // The one that moves it, and the two after it.
        for n in 0..3 {
            process(dir, async {
                let controller = Controller::start(dir, &before).await;
                let store = &controller.store;
                assert_eq!(store.work_place().await, to, "start {n}");
                let asked = store.work_asked().await.unwrap().unwrap();
                assert_eq!((asked.step, asked.tries), (AskedStep::Done, 1));
                assert_eq!(store.every_session_held(), None);
                controller.stop().await;
            });
            if n == 0 && to == DomainPlace::Home {
                as_a_later_release(dir);
            }
        }
    }
}
