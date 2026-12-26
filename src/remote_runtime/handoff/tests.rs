//! No session of these tests is in the Hub: the handoff must not need one there.
use super::super::{FrameReader, UnixStream, connected, handle_frame, read_frame, write_frame};
use super::*;
use crate::core::Hub;
use std::sync::atomic::AtomicUsize;

mod account;

fn runtime() -> Arc<RemoteRuntime> {
    let workers = ["s", "other"].map(super::super::tests::snapshot);
    let runtime = RemoteRuntime::for_test(Hub::new(), workers.into());
    runtime.connect_for_test();
    let protocol = crate::runtime_wire::PROTOCOL_VERSION;
    runtime.shared.protocol.store(protocol, Ordering::Release);
    runtime
}

fn prompt(session: &str, id: &str) -> Handoff {
    Handoff {
        session_id: session.into(),
        part: 7,
        worker_epoch: "epoch-1".into(),
        command_id: format!("{ID_PREFIX}{id}"),
        turn_id: format!("turn-{id}"),
        cmid: Some(format!("cmid-{id}")),
        content: vec![serde_json::json!({"type": "text", "text": "work"})],
        provider: "codex".into(),
        account: ProviderAccountId::default(),
        credential: None,
    }
}

fn open_gate() -> FinalGate {
    Box::new(|| Ok(()))
}

/// Nothing was written, and that was not because the gate panicked.
fn is_unwritten(outcome: &Outcome) -> bool {
    match outcome {
        Outcome::NotWritten(why) => *why != NotWritten::Gate(NO_ANSWER.into()),
        _ => false,
    }
}

fn answer(session: &str, id: &str, accepted: bool, reason: Option<&str>) -> Frame {
    let id = format!("{ID_PREFIX}{id}");
    raw_answer(session, &id, accepted, reason)
}

fn raw_answer(session: &str, id: &str, accepted: bool, reason: Option<&str>) -> Frame {
    Frame::CommandAck {
        session_id: session.into(),
        command_id: id.into(),
        accepted,
        reason: reason.map(Into::into),
        busy: None,
    }
}

/// The command ID of the next prompt that reaches the Machine.
async fn next_prompt<R: tokio::io::AsyncRead + Unpin>(machine: &mut R) -> Option<String> {
    while let Ok(Some(frame)) = read_frame(machine).await {
        if let Frame::CoreCommand {
            command: CoreCommand::Prompt { command_id, .. },
        } = frame
        {
            let id = command_id.strip_prefix(ID_PREFIX);
            return Some(id.unwrap_or(&command_id).to_owned());
        }
    }
    None
}

/// A connection of the real loop to a Machine that the test plays.
async fn connect(
    runtime: &RemoteRuntime,
) -> (UnixStream, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let (client, machine) = UnixStream::pair().unwrap();
    let (reader, writer) = client.into_split();
    let shared = Arc::clone(&runtime.shared);
    // As the connection manager does before each connection.
    shared.sent.lock().clear();
    let task = tokio::spawn(async move {
        let (_notify, mut notified) = mpsc::unbounded_channel();
        let reader = FrameReader::new(reader);
        Box::pin(connected(
            &shared,
            reader,
            writer,
            Vec::new(),
            &mut notified,
        ))
        .await
    });
    while runtime.shared.handoff.live.lock().tx.is_none() {
        tokio::task::yield_now().await;
    }
    (machine, task)
}

/// Hand `prompt` over and let a connection without a loop take it. What it wrote.
async fn written(runtime: &RemoteRuntime, prompt: Handoff, gate: FinalGate) -> (Vec<u8>, Outcome) {
    let mut line = Attached::new(&runtime.shared);
    let awaiting = runtime.hand_off(prompt, gate);
    let mut wire = Vec::new();
    if let Ok(taken) = line.waiting.try_recv() {
        write(&runtime.shared, &mut wire, Taken(taken))
            .await
            .unwrap();
    }
    drop(line);
    (wire, awaiting.outcome().await.outcome)
}

#[tokio::test]
async fn the_worker_gets_the_prompt_once_and_its_answer_settles_it() {
    let runtime = runtime();
    let (mut machine, task) = connect(&runtime).await;
    let awaiting = runtime.hand_off(prompt("s", "once"), open_gate());
    let sent = loop {
        if let Some(Frame::CoreCommand {
            command: command @ CoreCommand::Prompt { .. },
        }) = read_frame(&mut machine).await.unwrap()
        {
            break serde_json::to_value(command).unwrap();
        }
    };
    assert_eq!(sent["session_id"], "s");
    assert_eq!(sent["command_id"], "handoff:once");
    assert_eq!(sent["turn_id"], "turn-once");
    assert_eq!(sent["cmid"], "cmid-once");
    assert_eq!(sent["expected_worker_epoch"], "epoch-1");
    assert!(runtime.pending_for_test().is_empty());
    // A second prompt waits for the first one, and one for another session does not.
    let second = runtime.hand_off(prompt("s", "once-more"), open_gate());
    let on_its_way = NotWritten::Worker("another command is on its way");
    assert_eq!(
        second.outcome().await.outcome,
        Outcome::NotWritten(on_its_way)
    );
    let other = runtime.hand_off(prompt("other", "elsewhere"), open_gate());
    assert_eq!(next_prompt(&mut machine).await.unwrap(), "elsewhere");
    // The answer of another session is not the answer.
    let wrong = answer("other", "once", false, Some("unhanded: wrong"));
    write_frame(&mut machine, &wrong).await.unwrap();
    for (session, id) in [("s", "once"), ("other", "elsewhere")] {
        let taken = answer(session, id, true, None);
        write_frame(&mut machine, &taken).await.unwrap();
    }
    let settled = awaiting.outcome().await;
    let expected = Settled {
        session_id: "s".into(),
        part: 7,
        worker_epoch: "epoch-1".into(),
        command_id: "handoff:once".into(),
        outcome: Outcome::Delivered,
    };
    assert_eq!(settled, expected);
    assert_eq!(other.outcome().await.outcome, Outcome::Delivered);
    task.abort();
}

#[tokio::test]
async fn a_lost_connection_after_the_write_is_unknown_and_nothing_goes_out_again() {
    let runtime = runtime();
    let (mut machine, task) = connect(&runtime).await;
    let awaiting = runtime.hand_off(prompt("s", "lost"), open_gate());
    assert_eq!(next_prompt(&mut machine).await.unwrap(), "lost");
    drop(machine);
    assert!(task.await.unwrap().is_err());
    assert_eq!(awaiting.outcome().await.outcome, Outcome::Unknown);
    // The next connection writes what the Hub has, and of the handoff nothing.
    let (mut machine, task) = connect(&runtime).await;
    let late = answer("s", "lost", true, None);
    write_frame(&mut machine, &late).await.unwrap();
    let repeated = runtime.hand_off(prompt("s", "lost"), open_gate());
    assert_eq!(repeated.outcome().await.outcome, Outcome::Repeated);
    let _fence = runtime.hand_off(prompt("other", "fence"), open_gate());
    assert_eq!(next_prompt(&mut machine).await.unwrap(), "fence");
    task.abort();
}

/// Whoever waited is gone, and gives the same prompt again. It does not hear that
/// nothing was written, or it would send the prompt under another ID.
#[tokio::test]
async fn a_repeat_of_a_written_prompt_does_not_say_that_nothing_was_written() {
    let runtime = runtime();
    let (mut machine, task) = connect(&runtime).await;
    let awaiting = runtime.hand_off(prompt("s", "left"), open_gate());
    assert_eq!(next_prompt(&mut machine).await.unwrap(), "left");
    drop(awaiting);
    let again = runtime.hand_off(prompt("s", "left"), open_gate());
    assert_eq!(again.outcome().await.outcome, Outcome::Repeated);
    let _fence = runtime.hand_off(prompt("other", "fence-left"), open_gate());
    assert_eq!(next_prompt(&mut machine).await.unwrap(), "fence-left");
    task.abort();
}

#[tokio::test]
async fn a_connection_that_ends_between_the_gate_and_the_write_is_unknown() {
    let runtime = runtime();
    let (machine, task) = connect(&runtime).await;
    let gate = Box::new(move || {
        drop(machine);
        Ok(())
    });
    let awaiting = runtime.hand_off(prompt("s", "broken"), gate);
    assert_eq!(awaiting.outcome().await.outcome, Outcome::Unknown);
    assert!(task.await.unwrap().is_err());
    assert!(runtime.pending_for_test().is_empty());
}

#[tokio::test]
async fn a_controller_that_stops_in_the_middle_of_the_write_leaves_it_unknown() {
    let runtime = runtime();
    let mut line = Attached::new(&runtime.shared);
    let awaiting = runtime.hand_off(prompt("s", "half"), open_gate());
    let taken = line.next().await.unwrap();
    // The Machine takes 16 bytes and no more.
    let (mut writer, _machine) = tokio::io::duplex(16);
    let mut writing = Box::pin(write(&runtime.shared, &mut writer, taken));
    let half = tokio::time::timeout(Duration::from_millis(50), &mut writing);
    assert!(half.await.is_err());
    drop(writing);
    drop(line);
    assert_eq!(awaiting.outcome().await.outcome, Outcome::Unknown);
}

#[tokio::test]
async fn what_waits_when_the_connection_ends_was_not_written() {
    let runtime = runtime();
    let gone = Outcome::NotWritten(NotWritten::NotConnected);
    let asked = Arc::new(AtomicUsize::new(0));
    let gate = || -> FinalGate {
        let asked = Arc::clone(&asked);
        Box::new(move || {
            asked.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    };
    let nowhere = runtime.hand_off(prompt("s", "nowhere"), gate());
    assert_eq!(nowhere.outcome().await.outcome, gone);
    let line = Attached::new(&runtime.shared);
    let awaiting = runtime.hand_off(prompt("s", "queued"), gate());
    drop(line);
    assert_eq!(awaiting.outcome().await.outcome, gone);
    assert_eq!(asked.load(Ordering::Relaxed), 0);
    let mut line = Attached::new(&runtime.shared);
    assert!(line.waiting.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn a_missing_answer_is_unknown_and_who_waits_no_longer_withdraws() {
    let runtime = runtime();
    let mut line = Attached::new(&runtime.shared);
    let mut wire = Vec::new();
    // Nobody waits any more, or not long enough: nothing is written later.
    drop(runtime.hand_off(prompt("s", "dropped"), open_gate()));
    let slow = runtime.hand_off(prompt("s", "slow"), open_gate());
    let gone = Outcome::NotWritten(NotWritten::TooLate);
    assert_eq!(slow.outcome().await.outcome, gone);
    for _ in 0..2 {
        let taken = line.next().await.unwrap();
        write(&runtime.shared, &mut wire, taken).await.unwrap();
    }
    assert!(wire.is_empty());
    let awaiting = runtime.hand_off(prompt("s", "silent"), open_gate());
    let taken = line.next().await.unwrap();
    write(&runtime.shared, &mut wire, taken).await.unwrap();
    assert!(!wire.is_empty());
    assert_eq!(awaiting.outcome().await.outcome, Outcome::Unknown);
}

#[tokio::test]
async fn the_gate_is_asked_last_and_its_refusal_writes_nothing() {
    let runtime = runtime();
    let gate = Box::new(|| Err("held".to_owned()));
    let (wire, outcome) = written(&runtime, prompt("s", "held"), gate).await;
    assert!(wire.is_empty());
    assert_eq!(
        outcome,
        Outcome::NotWritten(NotWritten::Gate("held".into()))
    );
    // It sees the transport as it is at the write: no lock is held around it.
    let shared = Arc::clone(&runtime.shared);
    let gate = Box::new(move || {
        assert!(shared.workers.try_lock().is_some());
        assert!(shared.pending.try_lock().is_some());
        assert!(shared.handoff.live.lock().open.is_empty());
        Ok(())
    });
    let (wire, outcome) = written(&runtime, prompt("s", "let-through"), gate).await;
    assert_eq!(
        next_prompt(&mut wire.as_slice()).await.unwrap(),
        "let-through"
    );
    assert_eq!(outcome, Outcome::Unknown, "its connection ended");
}

#[tokio::test]
async fn only_the_machine_can_say_that_no_worker_got_it() {
    let runtime = runtime();
    let unhanded = "unhanded: worker epoch changed before prompt admission";
    let refused = Outcome::Refused(unhanded.into());
    let unconfirmed = "delivery_ambiguous: original prompt handoff unconfirmed";
    for (id, reason, expected) in [
        ("refused", Some(unhanded), refused),
        ("ambiguous", Some(unconfirmed), Outcome::Unknown),
        ("other-reason", Some("anything else"), Outcome::Unknown),
        ("no-reason", None, Outcome::Unknown),
    ] {
        let mut line = Attached::new(&runtime.shared);
        let awaiting = runtime.hand_off(prompt("s", id), open_gate());
        let taken = line.next().await.unwrap();
        (write(&runtime.shared, &mut Vec::new(), taken).await).unwrap();
        let answer = answer("s", id, false, reason);
        (handle_frame(&runtime.shared, answer, &mut Vec::new()).await).unwrap();
        assert_eq!(awaiting.outcome().await.outcome, expected, "{id}");
    }
}

#[tokio::test]
async fn nothing_goes_to_a_worker_that_is_not_the_expected_one_or_not_free() {
    type Change = fn(&RemoteRuntime, &mut Handoff);
    let cases: [(&str, Change); 14] = [
        ("epoch", |_, it| it.worker_epoch = "epoch-0".into()),
        ("no-worker", |rt, _| {
            rt.shared.workers.lock().remove("s");
        }),
        ("placeholder", |rt, it| {
            it.worker_epoch = "broker-1".into();
            (rt.shared.workers.lock().get_mut("s").unwrap()).worker_epoch = "broker-1".into();
        }),
        ("starting", |rt, _| {
            (rt.shared.workers.lock().get_mut("s").unwrap()).state = WorkerState::Starting;
        }),
        ("drained", |rt, _| {
            (rt.shared.workers.lock().get_mut("s").unwrap()).drain_requested = true;
        }),
        ("held", |rt, _| {
            (rt.shared.workers.lock().get_mut("s").unwrap()).pending_prompt_count = 1;
        }),
        ("launch", |rt, _| {
            (rt.shared.workers.lock().get_mut("s").unwrap()).launch = None;
        }),
        ("provider", |_, it| it.provider = "opencode".into()),
        ("reset", |rt, _| {
            rt.shared.resetting.lock().insert("s".into());
        }),
        ("hub-command", |rt, _| {
            rt.set_config_option("s", "effort", "high".into());
        }),
        ("named", |rt, it| {
            it.account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
            let mut workers = rt.shared.workers.lock();
            let launch = workers.get_mut("s").unwrap().launch.as_mut().unwrap();
            launch.provider_account_id = it.account.clone();
        }),
        ("sign-in-of-the-default", |_, it| {
            it.credential = Some(Credential {
                owner_user: "owner".into(),
                auth_generation: 1,
            });
        }),
        ("old-machine", |rt, _| {
            (rt.shared.protocol).store(EPOCH_PROTOCOL - 1, Ordering::Release);
        }),
        ("shutdown", |rt, _| {
            rt.shared.shutdown.store(true, Ordering::Release);
        }),
    ];
    for (id, change) in cases {
        let runtime = runtime();
        let mut prompt = prompt("s", id);
        change(&runtime, &mut prompt);
        let gate = Box::new(move || panic!("{id} reached the gate"));
        let (wire, outcome) = written(&runtime, prompt, gate).await;
        assert!(wire.is_empty(), "{id}");
        assert!(is_unwritten(&outcome), "{id}: {outcome:?}");
    }
}

#[tokio::test]
async fn of_the_shipped_providers_only_the_listed_ones_get_a_prompt() {
    let plugins = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins");
    let mut handed_over = Vec::new();
    let mut refused = Vec::new();
    for plugin in std::fs::read_dir(plugins).unwrap() {
        let path = plugin.unwrap().path();
        if !path.join("provider.json").exists() {
            continue;
        }
        let provider = path.file_name().unwrap().to_str().unwrap().to_owned();
        let runtime = runtime();
        // Its worker runs on the same provider and the default account.
        let launch = |shared: &Shared| {
            let mut workers = shared.workers.lock();
            let launch = workers.get_mut("s").unwrap().launch.as_mut().unwrap();
            launch.provider.clone_from(&provider);
        };
        launch(&runtime.shared);
        let mut prompt = prompt("s", &format!("shipped-{provider}"));
        prompt.provider.clone_from(&provider);
        let (wire, outcome) = written(&runtime, prompt, open_gate()).await;
        if outcome == Outcome::Unknown {
            handed_over.push(provider);
        } else {
            assert!(wire.is_empty(), "{provider}");
            refused.push(provider);
        }
    }
    assert_eq!(handed_over, ["codex"]);
    for claude in ["claude-code", "claude-deepseek", "matrix-pi-anthropic"] {
        assert!(refused.iter().any(|it| it == claude), "{claude}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_prompt_does_not_hold_up_the_next_one_for_ever() {
    let runtime = runtime();
    let shared = &runtime.shared;
    let mut line = Attached::new(shared);
    let mut wire = Vec::new();
    let silent = runtime.hand_off(prompt("s", "unanswered"), open_gate());
    let taken = line.next().await.unwrap();
    write(shared, &mut wire, taken).await.unwrap();
    assert_eq!(silent.outcome().await.outcome, Outcome::Unknown);
    // Nobody waits for this one, and it is over all the same.
    for id in ["next", "after-next"] {
        let next = runtime.hand_off(prompt("s", id), open_gate());
        let taken = line.next().await.unwrap();
        wire.clear();
        write(shared, &mut wire, taken).await.unwrap();
        assert_eq!(next_prompt(&mut wire.as_slice()).await.unwrap(), id);
        drop(next);
        // The worker may have it, so until its time is over nothing else is written.
        tokio::time::advance(LIMIT.mul_f64(0.9)).await;
        let early = runtime.hand_off(prompt("s", &format!("early-{id}")), open_gate());
        let taken = line.next().await.unwrap();
        wire.clear();
        write(shared, &mut wire, taken).await.unwrap();
        assert!(wire.is_empty());
        let busy = NotWritten::Worker("another command is on its way");
        assert_eq!(early.outcome().await.outcome, Outcome::NotWritten(busy));
        tokio::time::advance(LIMIT.mul_f64(0.1)).await;
    }
    // Its late answer settles neither itself nor the one that waits now.
    let waits = runtime.hand_off(prompt("s", "waits"), open_gate());
    let taken = line.next().await.unwrap();
    write(shared, &mut wire, taken).await.unwrap();
    let late = |id: &str| {
        shared
            .handoff
            .ack("s", &format!("{ID_PREFIX}{id}"), true, None)
    };
    assert!(late("unanswered") && late("next"));
    assert!(shared.handoff.live.lock().open.contains_key("s"));
    assert!(late("waits"));
    assert_eq!(waits.outcome().await.outcome, Outcome::Delivered);
}

/// Whoever waits for the answer settles the prompt at the end of its time.
#[tokio::test(start_paused = true)]
async fn a_write_ends_with_the_time_of_its_prompt() {
    let runtime = runtime();
    let mut line = Attached::new(&runtime.shared);
    let start = Instant::now();
    let awaiting = runtime.hand_off(prompt("s", "late"), open_gate());
    let taken = line.next().await.unwrap();
    tokio::time::advance(LIMIT.checked_sub(Duration::from_secs(5)).unwrap()).await;
    let (mut writer, _machine) = tokio::io::duplex(16);
    let wrote = write(&runtime.shared, &mut writer, taken).await;
    assert!(wrote.is_err());
    let took = start.elapsed();
    assert!(took < LIMIT + Duration::from_millis(10), "{took:?}");
    assert_eq!(awaiting.outcome().await.outcome, Outcome::Unknown);
}

/// Its time is over while the gate still thinks, and then the gate agrees.
#[tokio::test(start_paused = true)]
async fn a_gate_that_agrees_too_late_begins_no_write() {
    let runtime = runtime();
    let mut line = Attached::new(&runtime.shared);
    let (asked, mut was_asked) = mpsc::unbounded_channel();
    let (agree, agreed) = std::sync::mpsc::channel::<()>();
    let gate = Box::new(move || {
        asked.send(()).unwrap();
        let _ = agreed.recv_timeout(Duration::from_secs(5));
        Ok(())
    });
    let awaiting = runtime.hand_off(prompt("s", "agreed-late"), gate);
    let taken = line.next().await.unwrap();
    let mut wire = Vec::new();
    let late = async {
        was_asked.recv().await.unwrap();
        tokio::time::advance(BROKER_FRAME_SEND_TIMEOUT).await;
        let _ = agree.send(());
    };
    let (wrote, ()) = tokio::join!(write(&runtime.shared, &mut wire, taken), late);
    // The connection stays, since nothing was begun on it.
    wrote.unwrap();
    assert!(wire.is_empty());
    let late = Outcome::NotWritten(NotWritten::TooLate);
    assert_eq!(awaiting.outcome().await.outcome, late);
}

#[tokio::test]
async fn a_gate_that_panics_begins_no_write() {
    let runtime = runtime();
    let gate = Box::new(|| panic!("a broken gate"));
    let (wire, outcome) = written(&runtime, prompt("s", "panics"), gate).await;
    assert!(wire.is_empty());
    let none = NotWritten::Gate(NO_ANSWER.into());
    assert_eq!(outcome, Outcome::NotWritten(none));
}

/// Takes nothing until `ready`, and then everything.
struct ReadyAt {
    ready: Instant,
    took: usize,
}

impl tokio::io::AsyncWrite for ReadyAt {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if Instant::now() < self.ready {
            return Poll::Pending;
        }
        self.took += bytes.len();
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(
        self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// The Machine reads again in the moment in which the time ends.
#[tokio::test(start_paused = true)]
async fn a_writer_that_is_ready_when_the_time_is_over_gets_nothing() {
    let runtime = runtime();
    let mut line = Attached::new(&runtime.shared);
    let awaiting = runtime.hand_off(prompt("s", "ready-late"), open_gate());
    let taken = line.next().await.unwrap();
    let left = Duration::from_secs(5);
    tokio::time::advance(LIMIT.checked_sub(left).unwrap()).await;
    let mut writer = ReadyAt {
        ready: Instant::now() + left,
        took: 0,
    };
    // Nothing was begun, so the connection stays.
    write(&runtime.shared, &mut writer, taken).await.unwrap();
    assert_eq!(writer.took, 0);
    let late = Outcome::NotWritten(NotWritten::TooLate);
    assert_eq!(awaiting.outcome().await.outcome, late);
}

/// Takes `first` bytes, and nothing more until it is opened. It says when it is asked for
/// more.
struct Shut {
    first: usize,
    open: Arc<std::sync::atomic::AtomicBool>,
    asked: mpsc::UnboundedSender<std::task::Waker>,
    took: usize,
}

impl Shut {
    fn new(first: usize) -> (Self, mpsc::UnboundedReceiver<std::task::Waker>) {
        let (asked, was_asked) = mpsc::unbounded_channel();
        let open = Arc::default();
        let took = 0;
        let shut = Self {
            first,
            open,
            asked,
            took,
        };
        (shut, was_asked)
    }
}

impl tokio::io::AsyncWrite for Shut {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let mut takes = bytes.len();
        if !self.open.load(Ordering::Acquire) {
            takes = takes.min(self.first - self.took);
            if takes == 0 {
                let _ = self.asked.send(cx.waker().clone());
                return Poll::Pending;
            }
        }
        self.took += takes;
        Poll::Ready(Ok(takes))
    }

    fn poll_flush(
        self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// The Machine takes nothing at first, so nothing was begun and it can still go.
#[tokio::test]
async fn who_leaves_before_the_first_byte_takes_the_prompt_back() {
    let runtime = runtime();
    let mut line = Attached::new(&runtime.shared);
    let awaiting = runtime.hand_off(prompt("s", "left-early"), open_gate());
    let taken = line.next().await.unwrap();
    let (mut writer, mut was_asked) = Shut::new(0);
    let open = Arc::clone(&writer.open);
    let leaves = async {
        let waker = was_asked.recv().await.unwrap();
        drop(awaiting);
        open.store(true, Ordering::Release);
        waker.wake();
    };
    let (wrote, ()) = tokio::join!(write(&runtime.shared, &mut writer, taken), leaves);
    wrote.unwrap();
    assert_eq!(writer.took, 0);
    assert!(runtime.shared.handoff.live.lock().open.is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_time_runs_from_the_handoff_on() {
    let runtime = runtime();
    let shared = &runtime.shared;
    let mut line = Attached::new(shared);
    let mut wire = Vec::new();
    let queued = runtime.hand_off(prompt("s", "queued-long"), open_gate());
    tokio::time::advance(LIMIT).await;
    let taken = line.next().await.unwrap();
    write(shared, &mut wire, taken).await.unwrap();
    assert!(wire.is_empty());
    let late = Outcome::NotWritten(NotWritten::TooLate);
    assert_eq!(queued.outcome().await.outcome, late);

    let answered = runtime.hand_off(prompt("s", "answered-late"), open_gate());
    let taken = line.next().await.unwrap();
    write(shared, &mut wire, taken).await.unwrap();
    tokio::time::advance(LIMIT).await;
    let answer = answer("s", "answered-late", true, None);
    handle_frame(shared, answer, &mut Vec::new()).await.unwrap();
    assert_eq!(answered.outcome().await.outcome, Outcome::Unknown);
}

/// The answers to the commands of the Hub arrive on the same connection.
#[tokio::test]
async fn an_answer_to_the_hub_reaches_the_hub() {
    let runtime = runtime();
    let shared = &runtime.shared;
    let hubs = |id: &str| {
        let command = CoreCommand::Cancel {
            session_id: "s".into(),
            command_id: id.into(),
        };
        shared.pending.lock().insert(id.into(), command);
    };
    // Its ID cannot be taken by a handoff, whatever the caller says.
    let mut taken = prompt("s", "hub");
    taken.command_id = "cmd-hub".into();
    let (wire, outcome) = written(&runtime, taken, open_gate()).await;
    assert!(wire.is_empty() && matches!(outcome, Outcome::NotWritten(_)));
    // Nor by one that was refused, is for another session, or left another runtime.
    let elsewhere = self::runtime();
    let (_, sent) = written(&elsewhere, prompt("s", "elsewhere-1"), open_gate()).await;
    assert_eq!(sent, Outcome::Unknown);
    let refuse = Box::new(|| Err("held".to_owned()));
    let _ = written(&runtime, prompt("s", "refused-1"), refuse).await;
    let _ = written(&runtime, prompt("other", "other-1"), open_gate()).await;
    for id in [
        "cmd-hub",
        "handoff:elsewhere-1",
        "handoff:refused-1",
        "handoff:other-1",
    ] {
        hubs(id);
        let answer = raw_answer("s", id, true, None);
        handle_frame(shared, answer, &mut Vec::new()).await.unwrap();
        assert!(!shared.pending.lock().contains_key(id), "{id}");
    }
    // And one of its own does not touch what the Hub waits for.
    hubs("handoff:other-1");
    let own = answer("other", "other-1", true, None);
    handle_frame(shared, own, &mut Vec::new()).await.unwrap();
    assert!(shared.pending.lock().contains_key("handoff:other-1"));
}
