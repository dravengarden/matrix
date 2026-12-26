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
    let hub = Hub::new();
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
            let origin = crate::prompt_origin::DeliveryOrigin::cowboy("managed_call");
            // As a dispatch does it: only then the echo belongs to the notice.
            (world.hub).record_prompt_dispatch("s", NOTICE.into(), origin.clone(), origin, 1);
            let content = serde_json::json!({"type": "text", "text": "done"});
            let event = RuntimeEvent::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk", "content": content,
                }),
                cmid: Some(NOTICE.to_owned()),
            };
            let key = ("s".to_owned(), "epoch-1".to_owned());
            let shared = &world.runtime.shared;
            project_worker_outcome(shared, &key, "s", 1, event, None, None);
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

/// The notice went back into the queue, and its first command was not retired yet.
#[tokio::test(start_paused = true)]
async fn a_notice_that_is_queued_again_gets_no_draft() {
    for provider in PROVIDERS {
        let world = replaced(provider).await;
        let request = NoticeRequeueRequest {
            session_id: "s".to_owned(),
            text: "done".to_owned(),
            content: vec![serde_json::json!({"type": "text", "text": "done"})],
            cmid: NOTICE.to_owned(),
            expected_command_id: Some(world.command.clone()),
            expected_worker_epoch: None,
            require_worker_epoch_match: false,
            receipt_key: "proof".to_owned(),
            require_claim_release: true,
        };
        let hub = &world.hub;
        assert!(matches!(
            hub.preview_and_send_undelivered_notice_requeue(request),
            UndeliveredRequeue::NoStore
        ));
        tokio::time::sleep(Duration::from_secs(31)).await;
        assert!(!world.waits_for_an_answer(), "{provider}");
        let (queue, drafts) = hub.queue_and_drafts("s", |_| true).unwrap();
        assert_eq!((queue.len(), drafts.len()), (1, 0), "{provider}");
    }
}

/// No other worker ran in between: the notice goes back as without the report.
#[tokio::test(start_paused = true)]
async fn a_worker_that_never_ran_does_not_change_a_clear_refusal() {
    for provider in PROVIDERS {
        let world = written(provider);
        world.second_ends(provider, WorkerState::Crashed).await;
        for _ in 0..2 {
            world.answer(false, Some("unhanded: gone")).await;
            assert_eq!(world.queued(), 1, "{provider}");
        }
    }
}
