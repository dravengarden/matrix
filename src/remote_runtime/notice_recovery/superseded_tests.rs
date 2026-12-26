//! A notice whose worker was replaced before the Machine answered it. It goes back into
//! the queue only after a refusal that proves that no worker had it.
use super::*;
use crate::core::Hub;
use crate::remote_runtime::{Frame, RemoteRuntime, config_sync, tests::snapshot};
use std::time::Duration;

const NOTICE: &str = "call-notice:n";
const PROVIDERS: [&str; 6] = [
    "claude-code",
    "codex",
    "antigravity",
    "grok",
    "claude-code-next",
    "not-known",
];
/// Nothing is sent to their accounts again by itself. The last two are not known.
const PROTECTED: [&str; 4] = [
    "claude-code",
    "antigravity",
    "claude-code-next",
    "not-known",
];

struct World {
    hub: Hub,
    runtime: Arc<RemoteRuntime>,
    command: String,
}

fn worker(provider: &str, epoch: &str) -> WorkerSnapshot {
    let mut worker = snapshot("s");
    worker.worker_epoch = epoch.to_owned();
    worker.state = WorkerState::Running;
    worker.launch.as_mut().unwrap().provider = provider.to_owned();
    worker
}

/// The notice was written for the first worker, and then the second is reported.
async fn replaced(provider: &str) -> World {
    let world = written(provider);
    world.report(worker(provider, "epoch-2")).await;
    world
}

fn written(provider: &str) -> World {
    written_in(Hub::new(), provider)
}

fn written_in(hub: Hub, provider: &str) -> World {
    let text = str::to_owned;
    let origin = crate::model::SessionOrigin::Web;
    let (tmp, title) = (text("/tmp"), text("t"));
    // Some providers run only where the host allows them.
    hub.pin_test_runtime(&format!("{provider}=local"));
    hub.create_local_session(text("s"), text(provider), tmp, title, origin, false);
    let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker(provider, "epoch-1")]);
    hub.set_status("s", Status::Running, None);
    let content = vec![serde_json::json!({"type": "text", "text": "done"})];
    let command = runtime.prompt("s", content, Some(text(NOTICE)));
    let shared = &runtime.shared;
    let (version, mut prompt) = {
        let pending = shared.pending.lock();
        let prompt = pending.get(&command).cloned().unwrap();
        (pending.version(&command).unwrap(), prompt)
    };
    let ready =
        config_sync::prepare_or_park_prompt_for_send(shared, &command, version, &mut prompt);
    assert!(ready, "{provider}");
    shared.attempted_sends.lock().insert(command.clone());
    shared.sent.lock().insert(command.clone());
    World {
        hub,
        runtime,
        command,
    }
}

impl World {
    async fn report(&self, worker: WorkerSnapshot) {
        let worker = Box::new(worker);
        let frame = Frame::Snapshot { worker };
        self.runtime.project_trace_fixture(frame).await;
    }

    async fn answer(&self, accepted: bool, reason: Option<&str>) {
        let frame = Frame::CommandAck {
            busy: None,
            session_id: "s".into(),
            command_id: self.command.clone(),
            accepted,
            reason: reason.map(str::to_owned),
        };
        self.runtime.project_trace_fixture(frame).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    /// The proof of its worker that it never ran the notice.
    fn returned(&self) -> NoticeRequeueRequest {
        NoticeRequeueRequest {
            session_id: "s".to_owned(),
            text: "done".to_owned(),
            content: vec![serde_json::json!({"type": "text", "text": "done"})],
            cmid: NOTICE.to_owned(),
            expected_command_id: Some(self.command.clone()),
            expected_worker_epoch: None,
            require_worker_epoch_match: false,
            receipt_key: "proof".to_owned(),
            require_claim_release: true,
        }
    }

    fn waits_for_an_answer(&self) -> bool {
        self.runtime
            .shared
            .pending
            .lock()
            .contains_key(&self.command)
    }

    async fn second_ends(&self, provider: &str, state: WorkerState) {
        let mut second = worker(provider, "epoch-2");
        second.state = state;
        self.report(second).await;
    }

    /// It is back in the queue once, or a person decides.
    async fn is_refused_twice(&self, provider: &str, why: &str) {
        for _ in 0..2 {
            self.answer(false, Some(why)).await;
            assert!(!self.waits_for_an_answer(), "{provider}");
            let kept = PROTECTED.contains(&provider);
            if kept {
                self.ends_unsent(provider, 1).await;
            }
            assert_eq!(self.queued(), usize::from(!kept), "{provider}");
        }
    }

    /// The first worker shows the notice in the transcript.
    fn is_shown(&self) {
        let origin = crate::prompt_origin::DeliveryOrigin::controller("managed_call".to_owned());
        // As a dispatch does it: only then the echo belongs to the notice.
        (self.hub).record_prompt_dispatch("s", NOTICE.into(), origin.clone(), origin, 1);
        let content = serde_json::json!({"type": "text", "text": "done"});
        let event = RuntimeEvent::Update {
            update: serde_json::json!({
                "sessionUpdate": "user_message_chunk", "content": content,
            }),
            cmid: Some(NOTICE.to_owned()),
        };
        let key = ("s".to_owned(), "epoch-1".to_owned());
        project_worker_outcome(&self.runtime.shared, &key, "s", 1, event, None, None);
    }

    fn queued(&self) -> usize {
        self.hub.session_info("s").unwrap().queue_count
    }

    /// The text is there `drafts` times for a person, now and when every wait is over,
    /// and nothing can send it by itself.
    async fn ends_unsent(&self, case: &str, drafts: usize) {
        for _ in 0..2 {
            assert!(!self.waits_for_an_answer(), "{case}");
            let (queue, kept) = self.hub.queue_and_drafts("s", |_| true).unwrap();
            let texts: Vec<_> = kept.iter().map(|draft| draft.text.as_str()).collect();
            assert_eq!((queue.len(), texts), (0, vec!["done"; drafts]), "{case}");
            assert!(kept.iter().all(|draft| draft.schedule.is_none()), "{case}");
            tokio::time::sleep(Duration::from_secs(120)).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_clear_refusal_after_the_report_leaves_the_notice_once() {
    for provider in PROVIDERS {
        let world = replaced(provider).await;
        assert!(world.waits_for_an_answer(), "{provider}");
        let why = "unhanded: worker epoch changed before prompt admission";
        world.is_refused_twice(provider, why).await;
    }
}

#[test]
fn no_protected_provider_is_tried_again() {
    use crate::supervisor::p10::EgressVendor;
    for provider in teardown::RETRIED_PROVIDERS {
        let vendor = EgressVendor::from_provider(provider);
        assert_eq!(vendor, EgressVendor::Ordinary, "{provider}");
        assert!(!PROTECTED.contains(&provider), "{provider}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_accepted_notice_does_not_come_back() {
    for provider in PROVIDERS {
        let world = replaced(provider).await;
        world.answer(true, None).await;
        world.ends_unsent(provider, 0).await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_unclear_refusal_does_not_give_the_notice_back() {
    let unclear = [
        Some("delivery_ambiguous: it"),
        Some("it did not work"),
        None,
    ];
    for provider in PROVIDERS {
        for why in unclear {
            let world = replaced(provider).await;
            world.answer(false, why).await;
            world.ends_unsent(&format!("{provider} {why:?}"), 1).await;
        }
    }
}

/// The next connection begins without this one's commands, so nobody would wait for the
/// answer there. The second worker may have ended before.
#[tokio::test(start_paused = true)]
async fn a_lost_connection_does_not_give_the_notice_back() {
    for provider in PROVIDERS {
        for ended in [false, true] {
            let world = replaced(provider).await;
            if ended {
                world.second_ends(provider, WorkerState::Crashed).await;
            }
            assert!(world.waits_for_an_answer(), "{provider}");
            world.runtime.disconnect();
            world.ends_unsent(provider, 1).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_machine_that_does_not_answer_ends_the_wait() {
    for provider in PROVIDERS {
        let world = replaced(provider).await;
        tokio::time::sleep(Duration::from_secs(29)).await;
        assert!(world.waits_for_an_answer(), "{provider}");
        tokio::time::sleep(Duration::from_secs(2)).await;
        world.ends_unsent(provider, 1).await;
    }
}

/// That the second worker ended says nothing of what became of the notice.
#[tokio::test(start_paused = true)]
async fn an_unclear_refusal_after_both_workers_ended_does_not_give_the_notice_back() {
    for provider in PROVIDERS {
        for state in [WorkerState::Crashed, WorkerState::Exited] {
            for forgotten in [false, true] {
                let case = format!("{provider} {state:?} {forgotten}");
                let world = replaced(provider).await;
                world.second_ends(provider, state).await;
                if forgotten {
                    world.runtime.shared.workers.lock().remove("s");
                }
                assert!(world.waits_for_an_answer(), "{case}");
                world.answer(false, Some("it did not work")).await;
                world.ends_unsent(&case, 1).await;
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_clear_refusal_after_both_workers_ended_leaves_the_notice_once() {
    for provider in PROVIDERS {
        let world = replaced(provider).await;
        world.second_ends(provider, WorkerState::Crashed).await;
        world.is_refused_twice(provider, "unhanded: gone").await;
    }
}

/// The first worker showed the notice in the transcript. Its answer was lost.
#[tokio::test(start_paused = true)]
async fn a_notice_in_the_transcript_gets_no_draft() {
    for provider in PROVIDERS {
        for disconnected in [false, true] {
            let world = written(provider);
            world.is_shown();
            world.report(worker(provider, "epoch-2")).await;
            if disconnected {
                world.runtime.disconnect();
            } else {
                tokio::time::sleep(Duration::from_secs(31)).await;
            }
            world.ends_unsent(provider, 0).await;
        }
    }
}

/// How a command ends that delivers nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ends {
    Refused,
    Unclear,
    ConnectionLost,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Before {
    Nothing,
    Shown,
    /// Its echo was seen, but nobody knows any more whose it was.
    Unclear,
    /// The return to the queue is stored after the recovery began.
    Returned,
    /// The Store refuses that return.
    NotReturned,
    /// The wait for the answer ends before the recovery has its turn.
    TimedOut,
    /// Another command has claimed it since, and ends as [`Ends`] says.
    Claimed(Ends),
}

/// A Hub whose Store takes every write, and the lengths of the queue and the drafts in the
/// last one that waited for an answer.
fn with_a_store() -> (Hub, Arc<std::sync::Mutex<(usize, usize)>>) {
    let health = Arc::new(crate::core::PersistenceHealth::default());
    let (sink, mut writes) = crate::core::StoreSink::channel(64, health);
    let hub = Hub::with_store(Some(sink));
    let acks = hub.store_ack_sink();
    let stored = Arc::new(std::sync::Mutex::new((0, 0)));
    let last = Arc::clone(&stored);
    tokio::spawn(async move {
        while let Some(write) = writes.recv().await {
            if let crate::core::StoreWrite::UpdatePending {
                ack_id: Some(id),
                queue,
                drafts,
                ..
            } = write
            {
                *last.lock().unwrap() = (queue.len(), drafts.len());
                acks.complete(id, Ok(true));
            }
        }
    });
    (hub, stored)
}

/// The execution of the session is recovered while the Machine still owes its answer: a
/// draft only when the text is nowhere else.
#[tokio::test(start_paused = true)]
async fn a_recovery_makes_a_draft_only_of_a_notice_that_is_nowhere_else() {
    for before in [
        Before::Nothing,
        Before::Shown,
        Before::Unclear,
        Before::Returned,
        Before::NotReturned,
        Before::TimedOut,
        Before::Claimed(Ends::Refused),
        Before::Claimed(Ends::Unclear),
        Before::Claimed(Ends::ConnectionLost),
    ] {
        let (hub, stored) = with_a_store();
        let mut world = written_in(hub, "codex");
        if before == Before::Shown {
            world.is_shown();
        }
        if before == Before::Unclear {
            world.hub.forget_echo_row("s", NOTICE);
        }
        world.report(worker("codex", "epoch-2")).await;
        assert!(world.waits_for_an_answer(), "{before:?}");
        let hub = world.hub.clone();
        let lock = hub.pending_commit_lock("s").await;
        let intent = crate::execution_environment::RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: "repair-1".into(),
            previous: crate::execution_environment::fixture().decode().unwrap(),
        };
        let launch = worker("codex", "epoch-2").launch.unwrap();
        world.runtime.recover_execution(launch, intent).unwrap();
        if matches!(before, Before::Returned | Before::NotReturned) {
            let UndeliveredRequeue::Pending(mut preview, stored) =
                hub.preview_and_send_undelivered_notice_requeue(world.returned())
            else {
                panic!("not stored");
            };
            assert!(stored.await.unwrap().unwrap());
            if before == Before::Returned {
                hub.commit_undelivered_notice_requeue(&mut preview);
            } else {
                hub.abort_undelivered_notice_requeue(&mut preview, false);
            }
        }
        let first = world.command.clone();
        if let Before::Claimed(_) = before {
            let content = vec![serde_json::json!({"type": "text", "text": "done"})];
            world.command = world.runtime.prompt("s", content, Some(NOTICE.to_owned()));
            hub.record_notice_claim("s", NOTICE, 2, world.command.clone());
        }
        if before == Before::TimedOut {
            tokio::time::sleep(Duration::from_secs(31)).await;
        }
        drop(lock);
        tokio::time::sleep(Duration::from_secs(31)).await;
        assert!(
            !world.runtime.shared.pending.lock().contains_key(&first),
            "{before:?}"
        );
        let recovers =
            |command: &CoreCommand| matches!(command, CoreCommand::RecoverExecutionSession { .. });
        assert!(world.runtime.pending_for_test().iter().any(recovers));
        let rows = || {
            let (queue, drafts) = hub.queue_and_drafts("s", |_| true).unwrap();
            let mut kept = queue.iter().chain(&drafts);
            assert!(kept.all(|row| row.text == "done"), "{before:?}");
            (queue.len(), drafts.len())
        };
        let expected = match before {
            Before::Nothing | Before::Unclear | Before::NotReturned | Before::TimedOut => (0, 1),
            Before::Shown | Before::Claimed(_) => (0, 0),
            Before::Returned => (1, 0),
        };
        assert_eq!(rows(), expected, "{before:?}");
        // The write that ends the recovery's part has the queue row that made a draft needless.
        assert_eq!(*stored.lock().unwrap(), expected, "{before:?}");
        let Before::Claimed(ends) = before else {
            continue;
        };
        assert!(world.waits_for_an_answer(), "{before:?}");
        match ends {
            Ends::Refused => world.answer(false, Some("unhanded: gone")).await,
            Ends::Unclear => world.answer(false, Some("delivery_ambiguous: it")).await,
            Ends::ConnectionLost => world.runtime.disconnect(),
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let kept = if ends == Ends::Unclear {
            (0, 1)
        } else {
            (1, 0)
        };
        assert_eq!(rows(), kept, "{before:?}");
    }
}

/// The notice went back into the queue, and its first command was not retired yet.
#[tokio::test(start_paused = true)]
async fn a_notice_that_is_queued_again_gets_no_draft() {
    for provider in PROVIDERS {
        let world = replaced(provider).await;
        let hub = &world.hub;
        assert!(matches!(
            hub.preview_and_send_undelivered_notice_requeue(world.returned()),
            UndeliveredRequeue::NoStore
        ));
        tokio::time::sleep(Duration::from_secs(31)).await;
        assert!(!world.waits_for_an_answer(), "{provider}");
        let (queue, drafts) = hub.queue_and_drafts("s", |_| true).unwrap();
        assert_eq!((queue.len(), drafts.len()), (1, 0), "{provider}");
    }
}

/// The refusal is still about a former worker, so the same Providers wait for a person.
#[tokio::test(start_paused = true)]
async fn a_replacement_that_never_ran_leaves_the_notice_once() {
    for provider in PROVIDERS {
        for state in [WorkerState::Crashed, WorkerState::Exited] {
            let world = written(provider);
            world.second_ends(provider, state).await;
            world.is_refused_twice(provider, "unhanded: gone").await;
        }
    }
}
