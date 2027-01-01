use super::*;

fn worker(broker: &Broker, name: &str) -> mpsc::UnboundedReceiver<Frame> {
    let (source, _, mut rx) = reconnecting_worker_fixture();
    let mut peer = source.workers.lock().remove("sess-1").unwrap();
    peer.snapshot.session_id = name.into();
    peer.snapshot.current_turn_id = None;
    peer.snapshot.state = WorkerState::Running;
    peer.snapshot.launch.as_mut().unwrap().session_id = name.into();
    peer.welcomed = true;
    broker.workers.lock().insert(name.into(), peer);
    while rx.try_recv().is_ok() {}
    rx
}

fn sleep(name: &str) -> CoreCommand {
    CoreCommand::HibernateSession {
        session_id: name.into(),
        command_id: format!("sleep-{name}"),
        expected_worker_epoch: Some("epoch-1".into()),
    }
}

fn prompt(name: &str, id: &str) -> CoreCommand {
    CoreCommand::Prompt {
        session_id: name.into(),
        command_id: id.into(),
        turn_id: format!("turn-{id}"),
        content: vec![],
        cmid: None,
        trace: None,
        echo_artifacts: false,
        observe_subagents: false,
        expected_worker_epoch: None,
        acknowledged_uncertain_sequence: Some(0),
    }
}

async fn next(rx: &mut mpsc::UnboundedReceiver<Frame>) -> WorkerCommand {
    let Frame::WorkerCommand { command, .. } =
        tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .expect("unrelated command blocked by sleep")
            .unwrap()
    else {
        panic!("expected command")
    };
    command
}

fn finish(b: &Broker, name: &str) {
    b.remove_worker(name, 1).unwrap();
    b.direct_worker_pids.lock().remove(name);
}

#[tokio::test(start_paused = true)]
async fn two_slow_exits_allow_an_unrelated_notice_once() {
    let (b, _, _) = reconnecting_worker_fixture();
    let b = Arc::new(b);
    let mut one = worker(&b, "one");
    let mut two = worker(&b, "two");
    let mut other = worker(&b, "other");
    for name in ["one", "two"] {
        b.direct_worker_pids.lock().insert(name.into(), u32::MAX);
    }
    let (tx, mut replies) = mpsc::unbounded_channel();
    let lease = b.install_controller(tx);
    let (q, task) = wrap_up::spawn_core_command_loop(b.clone());
    for command in [sleep("one"), sleep("two"), prompt("other", "notice")] {
        wrap_up::enqueue_leased_core_command(&b, lease, &q, command).unwrap();
    }
    assert!(matches!(next(&mut one).await, WorkerCommand::Stop { .. }));
    assert!(matches!(next(&mut two).await, WorkerCommand::Stop { .. }));
    assert!(
        matches!(next(&mut other).await,WorkerCommand::Prompt{command_id,..} if command_id=="notice")
    );
    while let Ok(frame) = replies.try_recv() {
        assert!(!matches!(frame, Frame::CommandAck { accepted: true, .. }));
    }
    finish(&b, "two");
    finish(&b, "one");
    let mut done = Vec::new();
    while done.len() < 2 {
        if let Frame::CommandAck {
            accepted: true,
            command_id,
            ..
        } = tokio::time::timeout(Duration::from_secs(1), replies.recv())
            .await
            .unwrap()
            .unwrap()
        {
            done.push(command_id);
        }
    }
    done.sort();
    assert_eq!(done, ["sleep-one", "sleep-two"]);
    assert!(other.try_recv().is_err());
    task.abort();
}

async fn same_session(cut: bool) {
    let (b, _, _) = reconnecting_worker_fixture();
    let b = Arc::new(b);
    let mut one = worker(&b, "one");
    b.direct_worker_pids.lock().insert("one".into(), u32::MAX);
    let (tx, mut replies) = mpsc::unbounded_channel();
    let mut lease = b.install_controller(tx);
    let (mut q, mut task) = wrap_up::spawn_core_command_loop(b.clone());
    wrap_up::enqueue_leased_core_command(&b, lease, &q, sleep("one")).unwrap();
    assert!(matches!(next(&mut one).await, WorkerCommand::Stop { .. }));
    if cut {
        wrap_up::enqueue_leased_core_command(&b, lease, &q, prompt("one", "stale")).unwrap();
        task.abort();
        let _ = task.await;
        b.remove_controller(lease);
        let (fresh, rx) = mpsc::unbounded_channel();
        replies = rx;
        lease = b.install_controller(fresh);
        (q, task) = wrap_up::spawn_core_command_loop(b.clone());
    }
    wrap_up::enqueue_leased_core_command(&b, lease, &q, prompt("one", "fresh")).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(one.try_recv().is_err());
    assert_eq!(
        b.dispatched_prompts
            .lock()
            .queued_core_prompts_count("one", "fresh"),
        1
    );
    finish(&b, "one");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(one.try_recv().is_err());
    assert_eq!(
        b.dispatched_prompts
            .lock()
            .queued_core_prompts_count("one", "fresh"),
        0
    );
    let pending = b.pending_commands.lock();
    let waiting = pending.get("one").unwrap();
    assert_eq!(waiting.len(), 1);
    assert!(matches!(&waiting[0],WorkerCommand::Prompt{command_id,..} if command_id=="fresh"));
    drop(pending);
    while let Ok(frame) = replies.try_recv() {
        assert!(!matches!(frame,Frame::CommandAck{command_id,..} if command_id=="stale"));
    }
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn same_session_message_stays_behind_exit() {
    same_session(false).await
}

#[tokio::test(start_paused = true)]
async fn line_cut_drops_queued_work_but_not_exit_fence() {
    same_session(true).await
}

#[tokio::test(start_paused = true)]
async fn four_exits_maximum_and_generation_is_a_barrier() {
    four_exits(false).await;
}

#[tokio::test(start_paused = true)]
async fn a_message_cannot_pass_its_sessions_fifth_sleep() {
    four_exits(true).await;
}

async fn four_exits(with_message: bool) {
    let (b, _, _) = reconnecting_worker_fixture();
    let b = Arc::new(b);
    let names = ["a", "b", "c", "d", "e"];
    let mut workers = names.map(|id| worker(&b, id));
    let mut other = worker(&b, "other");
    let (tx, _rx) = mpsc::unbounded_channel();
    let lease = b.install_controller(tx);
    let (q, task) = wrap_up::spawn_core_command_loop(b.clone());
    for id in names {
        b.direct_worker_pids.lock().insert(id.into(), u32::MAX);
        wrap_up::enqueue_leased_core_command(&b, lease, &q, sleep(id)).unwrap();
    }
    if with_message {
        wrap_up::enqueue_leased_core_command(&b, lease, &q, prompt("e", "behind-fifth")).unwrap();
    }
    for cmd in [
        prompt("other", "notice"),
        CoreCommand::SetDesiredGeneration {
            generation: "gen-1".into(),
            worker_command: None,
        },
    ] {
        wrap_up::enqueue_leased_core_command(&b, lease, &q, cmd).unwrap();
    }
    for rx in &mut workers[..4] {
        assert!(matches!(next(rx).await, WorkerCommand::Stop { .. }));
    }
    assert!(matches!(
        next(&mut other).await,
        WorkerCommand::Prompt { .. }
    ));
    assert!(workers[4].try_recv().is_err());
    if with_message {
        assert_eq!(
            b.dispatched_prompts
                .lock()
                .queued_core_prompts_count("e", "behind-fifth"),
            1
        );
        task.abort();
        return;
    }
    finish(&b, "b");
    assert!(matches!(
        next(&mut workers[4]).await,
        WorkerCommand::Stop { .. }
    ));
    assert!(b.desired_generation.lock().is_empty());
    for id in ["a", "c", "d", "e"] {
        finish(&b, id);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(*b.desired_generation.lock(), "gen-1");
    task.abort();
}

fn deletion(id: &str) -> CoreCommand {
    CoreCommand::StopSession {
        session_id: id.into(),
        command_id: format!("delete-{id}"),
    }
}

#[tokio::test(start_paused = true)]
async fn ordinary_command_survives_a_cut_and_blocks_the_new_line() {
    let (b, _, _) = reconnecting_worker_fixture();
    let b = Arc::new(b);
    let mut other = worker(&b, "other");
    let gate = b.session_lifecycle_gate("one");
    let held = gate.lock().await;
    let (tx, _rx) = mpsc::unbounded_channel();
    let lease = b.install_controller(tx);
    let (q, task) = wrap_up::spawn_core_command_loop(b.clone());
    wrap_up::enqueue_leased_core_command(&b, lease, &q, deletion("one")).unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(Arc::strong_count(&gate) >= 3);
    task.abort();
    let _ = task.await;
    b.remove_controller(lease);
    let (tx, _rx) = mpsc::unbounded_channel();
    let lease = b.install_controller(tx);
    let (q, task) = wrap_up::spawn_core_command_loop(b.clone());
    wrap_up::enqueue_leased_core_command(&b, lease, &q, prompt("other", "later")).unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(other.try_recv().is_err());
    drop(held);
    assert!(matches!(
        next(&mut other).await,
        WorkerCommand::Prompt { .. }
    ));
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn barrier_keeps_later_work_back() {
    let (b, _, _) = reconnecting_worker_fixture();
    let b = Arc::new(b);
    let mut one = worker(&b, "one");
    let mut other = worker(&b, "other");
    b.direct_worker_pids.lock().insert("one".into(), u32::MAX);
    let (tx, _rx) = mpsc::unbounded_channel();
    let lease = b.install_controller(tx);
    let (q, task) = wrap_up::spawn_core_command_loop(b.clone());
    let send = |cmd| wrap_up::enqueue_leased_core_command(&b, lease, &q, cmd).unwrap();
    send(sleep("one"));
    next(&mut one).await;
    send(CoreCommand::SetDesiredGeneration {
        generation: "gen-1".into(),
        worker_command: None,
    });
    send(prompt("other", "later"));
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(other.try_recv().is_err());
    finish(&b, "one");
    assert!(matches!(
        next(&mut other).await,
        WorkerCommand::Prompt { .. }
    ));
    assert_eq!(*b.desired_generation.lock(), "gen-1");
    task.abort();
}

#[tokio::test]
async fn full_sleep_queue_leaves_room_for_other_session_and_deletion() {
    let (b, _, _) = reconnecting_worker_fixture();
    let b = Arc::new(b);
    let mut one = worker(&b, "one");
    let mut other = worker(&b, "other");
    let mut stopped = worker(&b, "stop");
    b.direct_worker_pids.lock().insert("one".into(), u32::MAX);
    let (tx, mut replies) = mpsc::unbounded_channel();
    let lease = b.install_controller(tx);
    let (q, task) = wrap_up::spawn_core_command_loop(b.clone());
    let send = |cmd| wrap_up::enqueue_leased_core_command(&b, lease, &q, cmd).unwrap();
    send(sleep("one"));
    next(&mut one).await;
    for i in 0..140 {
        send(prompt("one", &format!("p{i}")));
    }
    send(prompt("one", "p0")); // Cannot certify this duplicate as unhanded.
    send(prompt("other", "other"));
    send(deletion("stop"));
    assert!(matches!(
        next(&mut other).await,
        WorkerCommand::Prompt { .. }
    ));
    assert!(matches!(
        next(&mut stopped).await,
        WorkerCommand::Stop { .. }
    ));
    assert!(one.try_recv().is_err());
    let mut refused = Vec::new();
    let mut uncertain = Vec::new();
    while let Ok(frame) = replies.try_recv() {
        if let Frame::CommandAck {
            session_id,
            command_id,
            accepted: false,
            reason: Some(reason),
            ..
        } = frame
            && session_id == "one"
        {
            if reason.starts_with("delivery_ambiguous:") {
                uncertain.push(command_id);
                continue;
            }
            assert_eq!(reason, "unhanded: Machine is busy; retry shortly");
            refused.push(command_id);
        }
    }
    assert_eq!(uncertain, ["p0"]);
    let kept = 140 - refused.len();
    assert_eq!(kept, 61); // One of the 62 places is the sleep itself.
    assert_eq!(
        refused,
        (kept..140).map(|i| format!("p{i}")).collect::<Vec<_>>()
    );
    finish(&b, "one");
    tokio::time::timeout(Duration::from_secs(2), async {
        while b.has_pending_core_command("one") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let pending = b.pending_commands.lock();
    let ids = pending["one"]
        .iter()
        .map(|cmd| match cmd {
            WorkerCommand::Prompt { command_id, .. } => command_id.clone(),
            _ => panic!(),
        })
        .collect::<Vec<_>>();
    assert_eq!(ids, (0..kept).map(|i| format!("p{i}")).collect::<Vec<_>>());
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn only_sixty_four_can_leave_the_entrance_while_blocked() {
    let (b, _, _) = reconnecting_worker_fixture();
    let b = Arc::new(b);
    let mut one = worker(&b, "one");
    b.direct_worker_pids.lock().insert("one".into(), u32::MAX);
    let (tx, _rx) = mpsc::unbounded_channel();
    let lease = b.install_controller(tx);
    let (q, task) = wrap_up::spawn_core_command_loop(b.clone());
    wrap_up::enqueue_leased_core_command(&b, lease, &q, sleep("one")).unwrap();
    next(&mut one).await;
    for i in 0..65 {
        let command = CoreCommand::SetDesiredGeneration {
            generation: format!("gen-{i}"),
            worker_command: None,
        };
        wrap_up::enqueue_leased_core_command(&b, lease, &q, command).unwrap();
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(q.capacity(), 63, "65th stays at the entrance");
    task.abort();
}
