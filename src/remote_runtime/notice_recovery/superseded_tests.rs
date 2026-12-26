//! A notice whose worker was replaced before the Machine answered it. It goes back into
//! the queue only after a refusal that proves that no worker had it.
use super::*;
use crate::core::Hub;
use crate::remote_runtime::{Frame, RemoteRuntime, config_sync, tests::snapshot};
use std::time::Duration;

const NOTICE: &str = "call-notice:n";
const PROVIDERS: [&str; 4] = ["claude-code", "codex", "antigravity", "grok"];

struct World {
    hub: Hub,
    runtime: Arc<RemoteRuntime>,
    command: String,
}

/// The notice was written for the first worker, and then the second is reported.
async fn replaced(provider: &str) -> World {
    let hub = Hub::new();
    let text = str::to_owned;
    let origin = crate::model::SessionOrigin::Web;
    let (tmp, title) = (text("/tmp"), text("t"));
    // Some providers run only where the host allows them.
    hub.pin_test_runtime(&format!("{provider}=local"));
    hub.create_local_session(text("s"), text(provider), tmp, title, origin, false);
    let worker = |epoch: &str| {
        let mut worker = snapshot("s");
        worker.worker_epoch = text(epoch);
        worker.state = WorkerState::Running;
        worker.launch.as_mut().unwrap().provider = text(provider);
        worker
    };
    let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker("epoch-1")]);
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
    let world = World {
        hub,
        runtime,
        command,
    };
    world.report(worker("epoch-2")).await;
    world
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
async fn a_clear_refusal_after_the_report_gives_the_notice_back_once() {
    for provider in PROVIDERS {
        let world = replaced(provider).await;
        assert!(world.waits_for_an_answer(), "{provider}");
        for _ in 0..2 {
            let why = "unhanded: worker epoch changed before prompt admission";
            world.answer(false, Some(why)).await;
            assert!(!world.waits_for_an_answer(), "{provider}");
            assert_eq!(world.queued(), 1, "{provider}");
        }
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
                let current = world.runtime.shared.workers.lock().get("s").cloned();
                let mut worker = current.unwrap();
                worker.state = WorkerState::Crashed;
                world.report(worker).await;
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
