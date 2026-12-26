//! Each test forces one order of what the Machine says, a connection ends and
//! somebody acts.
use tokio::net::UnixListener;

use super::super::reset_admission::tests::named_reload_fixture;
use super::super::{
    CoreCommand, Frame, FrameReader, Hub, PROTOCOL_VERSION, RemoteRuntime, connection_manager,
    write_frame,
};
use super::*;
use crate::core::{
    NamedReleaseCarry, PrepareProviderReloadRollback, StoreReceiver, StoreSink, StoreWrite,
};

const S: &str = "s";
const NEW: (&str, &str) = ("3.6.58", "sha256:new");
/// Longer than any stop can take.
const LONG: Duration = Duration::from_mins(7);

struct Scene {
    hub: Hub,
    runtime: Arc<RemoteRuntime>,
    /// The one that the reload left.
    old: WorkerSnapshot,
    waits: Waits,
    writes: StoreReceiver,
}

/// A reload to `NEW` whose connection ended, on a connection that has said
/// nothing yet.
fn scene(stop_left: bool) -> Scene {
    let health = Arc::new(crate::core::PersistenceHealth::default());
    let (sink, writes) = StoreSink::channel(64, health);
    let (hub, runtime, old, before, behavior) = named_reload_fixture(S, Some(sink));
    let carry = NamedReleaseCarry {
        session_id: S.into(),
        auth_generation: 2,
        version: NEW.0.into(),
        digest: NEW.1.into(),
    };
    hub.begin_provider_reload(&before, NEW.0, NEW.1, &behavior, false, Some(&carry))
        .unwrap();
    runtime.shared.workers.lock().clear();
    let mut scene = Scene {
        hub,
        runtime,
        old,
        waits: Waits::default(),
        writes,
    };
    if stop_left {
        // As a Controller finds it that starts anew.
        scene.stored();
        let key = Hub::rollback_setting_key(S);
        let mut record = scene.hub.setting(&key).unwrap();
        record["phase"] = "stop_attempted".into();
        record["stop_command_id"] = "reset-1".into();
        scene.end_record();
        scene.hub.set_setting(key, record);
    }
    scene
}

impl Scene {
    /// Storage confirms the reload.
    fn stored(&mut self) {
        while let Ok(write) = self.writes.try_recv() {
            if let StoreWrite::ReloadProviderWithRollback {
                ack_id: Some(ack), ..
            } = write
            {
                self.hub.store_ack_sink().complete(ack, Ok(true));
            }
        }
    }

    fn look(&mut self, later: Duration) {
        self.runtime.shared.interrupted_reloads.ask(later);
        settle_when_asked(&self.runtime.shared, &mut self.waits);
    }

    fn status(&self) -> Status {
        self.hub.status(S).unwrap()
    }

    fn wait(&self) -> Option<String> {
        self.hub.session_list()[0].resource_wait.clone()
    }

    fn end_record(&self) {
        let reload = self.hub.provider_reload_operation(S).unwrap();
        self.hub.clear_provider_reload_rollback(S, &reload);
    }

    fn has_record(&self) -> bool {
        !(self.hub.starting_provider_reloads(None)).is_empty()
    }
}

#[tokio::test]
async fn a_session_without_a_worker_stops_after_the_wait_only() {
    for stop_left in [false, true] {
        let mut scene = scene(stop_left);
        for seconds in [0, 30, 300] {
            scene.look(Duration::from_secs(seconds));
            assert_eq!(scene.status(), Status::Starting, "{seconds}");
        }
        scene.look(LONG);
        assert_eq!(scene.status(), Status::Exited);
        assert_eq!(scene.wait(), None);
    }
}

/// The last look finds the worker that registered since the one before.
#[tokio::test]
async fn a_worker_that_registers_late_is_no_missing_one() {
    for stop_left in [false, true] {
        let mut scene = scene(stop_left);
        scene.stored();
        scene.look(Duration::ZERO);
        let old = scene.old.clone();
        named(&scene.runtime.shared, &old);
        scene.look(LONG);
        assert_eq!(scene.status(), Status::Starting);
        let inventory = scene.runtime.shared.pending_inventory.lock();
        assert!(inventory.contains_key(S), "it is admitted again");
    }
}

/// A live worker that cannot be taken: the session waits however long that is,
/// says so, and starts nothing.
#[tokio::test]
async fn a_live_worker_that_cannot_be_taken_is_waited_for_and_shown() {
    for stop_left in [false, true] {
        for (version, why) in [
            ("3.6.50", wait_reason::OTHER_RELEASE),
            // The new one, which nobody has admitted yet.
            (NEW.0, wait_reason::UNCLEAR_RELOAD),
        ] {
            let mut scene = scene(stop_left);
            let mut other = scene.old.clone();
            let launch = other.launch.as_mut().unwrap();
            launch.provider_version = version.into();
            launch.provider_generation_digest = NEW.1.into();
            named(&scene.runtime.shared, &other);
            scene.look(Duration::ZERO);
            assert_eq!(scene.wait(), None, "it may still end by itself");
            for minutes in [7, 13, 60] {
                scene.look(Duration::from_mins(minutes));
                assert_eq!(scene.status(), Status::Starting, "{version} {minutes}");
            }
            assert_eq!(scene.wait().as_deref(), Some(why));
            assert!(scene.has_record());
            assert!(scene.runtime.pending_for_test().is_empty());
            // It is said once.
            let entries = scene.hub.snapshot(S).unwrap().0.len();
            scene.look(LONG);
            assert_eq!(scene.hub.snapshot(S).unwrap().0.len(), entries);
            // The worker ends.
            other.state = WorkerState::Exited;
            named(&scene.runtime.shared, &other);
            // Its process may have lost the broker only.
            scene.look(LONG);
            assert_eq!(scene.status(), Status::Starting);
            scene.look(2 * LONG);
            assert_eq!(scene.status(), Status::Exited);
        }
    }
}

/// The way back is under way in storage: nobody can tell yet which release the
/// session has.
#[tokio::test]
async fn an_undo_without_an_answer_keeps_the_session() {
    for alive in [true, false] {
        let mut scene = scene(false);
        scene.stored();
        let old = scene.old.clone();
        let hub = scene.hub.clone();
        let operation = hub.provider_reload_operation(S);
        let operation = operation.as_deref();
        let undo = hub.prepare_provider_reload_rollback(S, Some(&old), NEW, operation, false, None);
        let PrepareProviderReloadRollback::Pending(undo, _answer) = undo else {
            panic!("no undo");
        };
        hub.mark_provider_reload_rollback_uncertain(&undo);
        if alive {
            named(&scene.runtime.shared, &old);
        }
        scene.look(Duration::ZERO);
        for minutes in [7, 13] {
            // The pump took what the look before gave it, without a result.
            let shared = &scene.runtime.shared;
            let replayed = shared.pending_inventory.lock().remove(S).is_some();
            assert_eq!(replayed, alive, "only that can read it back");
            scene.look(Duration::from_mins(minutes));
            assert_eq!(scene.status(), Status::Starting);
        }
        assert!(scene.wait().is_some());
        assert!(scene.has_record());
    }
}

/// The old worker waits for the reload's own write, and a record that ended
/// meanwhile does not come back.
#[tokio::test]
async fn a_lost_stop_waits_for_the_write_and_brings_no_record_back() {
    for ended in [false, true] {
        let mut scene = scene(false);
        let old = scene.old.clone();
        assert!(!scene.hub.give_up_reload_stop(&old, true), "not stored yet");
        if ended {
            scene.end_record();
        }
        scene.stored();
        assert_eq!(scene.hub.give_up_reload_stop(&old, true), !ended);
        assert_eq!(scene.has_record(), !ended);
    }
}

/// An observation that waits for the pump is newer than the look.
#[tokio::test]
async fn a_newer_observation_is_not_replaced() {
    let mut scene = scene(false);
    scene.stored();
    let old = scene.old.clone();
    named(&scene.runtime.shared, &old);
    let mut newer = old;
    newer.worker_epoch = "newer".into();
    let shared = Arc::clone(&scene.runtime.shared);
    let waiting = (newer.clone(), PROTOCOL_VERSION, false);
    (shared.pending_inventory.lock()).insert(S.into(), waiting);
    scene.look(LONG);
    assert_eq!(shared.pending_inventory.lock()[S].0, newer);
}

#[tokio::test]
async fn a_connection_that_was_replaced_changes_nothing() {
    let mut scene = scene(false);
    scene.look(Duration::ZERO);
    scene.runtime.disconnect();
    scene.look(LONG);
    assert_eq!(scene.status(), Status::Starting);
    assert!(scene.has_record());
}

/// A person reloads the session when the pump has just seen no reset of it.
fn reload_during_a_look(scene: &mut Scene, later: Duration) {
    let (hub, runtime) = (scene.hub.clone(), Arc::clone(&scene.runtime));
    let shared = Arc::clone(&runtime.shared);
    std::thread::scope(|scope| {
        // The look stops at its question for commands under way.
        let pending = shared.pending.lock();
        let look = scope.spawn(|| scene.look(later));
        std::thread::sleep(Duration::from_millis(200));
        let reload = scope.spawn(|| {
            let fence = runtime.begin_reload_fence(S);
            hub.set_status(S, Status::Starting, None);
            fence.disarm();
        });
        std::thread::sleep(Duration::from_millis(200));
        drop(pending);
        look.join().unwrap();
        reload.join().unwrap();
    });
}

#[tokio::test]
async fn a_reload_that_begins_during_the_last_look_wins() {
    let mut scene = scene(false);
    scene.look(Duration::ZERO);
    reload_during_a_look(&mut scene, LONG);
    assert_eq!(scene.status(), Status::Starting);
}

/// The same while it is about to say that the session waits for a person.
#[tokio::test]
async fn a_reload_that_begins_before_the_wait_is_shown_is_not_covered() {
    let mut scene = scene(true);
    let mut other = scene.old.clone();
    other.launch.as_mut().unwrap().provider_version = "3.6.50".into();
    named(&scene.runtime.shared, &other);
    scene.look(Duration::ZERO);
    scene.look(LONG);
    assert_eq!(scene.wait(), None);
    reload_during_a_look(&mut scene, 2 * LONG);
    assert_eq!(scene.status(), Status::Starting);
    assert_eq!(scene.wait(), None, "it does not wait: a person reloads it");
}

/// The broker of the Machine starts anew, and the Controller stays.
#[tokio::test]
async fn what_an_earlier_connection_said_and_waited_is_forgotten() {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("broker.sock");
    let broker = UnixListener::bind(&socket).unwrap();
    let mut scene = scene(true);
    let runtime = Arc::get_mut(&mut scene.runtime).unwrap();
    let requests = runtime.notify_rx.lock().take().unwrap();
    let shared = runtime.shared_mut_for_test();
    Arc::get_mut(shared).unwrap().socket = socket;
    let shared = Arc::clone(shared);
    // Not exactly the one that the reload left.
    let mut other = scene.old.clone();
    other.agent_session_id = Some("another".into());
    tokio::spawn(connection_manager(Arc::clone(&shared), requests, None));
    let look = async |later| {
        shared.interrupted_reloads.ask(later);
        shared.notify.send(()).unwrap();
        while shared.interrupted_reloads.asked() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    {
        let _connection = welcome(&broker, vec![other]).await;
        look(Duration::ZERO).await;
        assert!(live_worker(&shared, S).is_some());
    }
    let _connection = welcome(&broker, vec![]).await;
    look(LONG).await;
    assert!(live_worker(&shared, S).is_none());
    assert_eq!(scene.status(), Status::Starting, "a new wait begins");
    look(2 * LONG).await;
    assert_eq!(scene.status(), Status::Exited);
}

/// Accept the Controller, and say which workers there are.
async fn welcome(broker: &UnixListener, workers: Vec<WorkerSnapshot>) -> tokio::task::JoinSet<()> {
    let (stream, _) = broker.accept().await.unwrap();
    let (reader, mut writer) = stream.into_split();
    let mut reader = FrameReader::new(reader);
    assert!(matches!(
        reader.next().await.unwrap(),
        Some(Frame::Hello { .. })
    ));
    let welcome = Frame::Welcome {
        protocol: PROTOCOL_VERSION,
        controller_epoch: 1,
        workers,
    };
    write_frame(&mut writer, &welcome).await.unwrap();
    let mut connection = tokio::task::JoinSet::new();
    connection.spawn(async move {
        while let Ok(Some(frame)) = reader.next().await {
            assert!(!matches!(
                frame,
                Frame::CoreCommand {
                    command: CoreCommand::StopSession { .. }
                }
            ));
        }
        drop(writer);
    });
    connection
}
