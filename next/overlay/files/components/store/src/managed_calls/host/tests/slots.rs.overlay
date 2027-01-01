use super::*;

fn parent() -> Grant {
    Grant {
        grant_id: format!("g-{:064x}-{:032x}", 1, 2),
        parent_session_id: "n-parent".into(),
        agent_api: true,
        agent_actions: true,
        mcp: false,
    }
}
#[tokio::test]
async fn five_parallel_programs_on_a_healthy_line() {
    let root = tempfile::tempdir().unwrap();
    let host = CallHost::new(root.path()).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _line = host.attach(tx.clone());
    host.install_on(&parent(), &tx).unwrap();
    let mut tasks = Vec::new();
    for _ in 0..5 {
        let path = host.context_path("n-parent").unwrap();
        tasks.push(tokio::spawn(async move {
            request(&path, json!({"kind":"agent_read","code":"return 1"})).await
        }));
    }
    let mut ids = Vec::new();
    for _ in 0..5 {
        let Some(MachineEvent::ManagedCall { request_id, .. }) =
            tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .expect("all five forwarded before any answer")
        else {
            panic!()
        };
        ids.push(request_id);
    }
    for id in ids {
        host.reply(&id, json!({"schema":1,"state":"ok"}));
    }
    for t in tasks {
        assert_eq!(t.await.unwrap()["state"], "ok");
    }
}

#[tokio::test]
async fn old_client_leaves_after_fifteen_seconds() {
    let root = tempfile::tempdir().unwrap();
    let host = CallHost::new(root.path()).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let line = host.attach(tx.clone());
    host.install_on(&parent(), &tx).unwrap();
    let path = host.context_path("n-parent").unwrap();
    let client = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(15),request(&path,json!({"kind":"agent_invoke","action":"calls.wait","operation":"oldwait","arguments":{"timeout_ms":60000}}))).await
    });
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap(),
        Some(MachineEvent::ManagedCall { .. })
    ));
    drop(line);
    assert!(client.await.unwrap().is_err());
    tokio::time::timeout(Duration::from_secs(1), async {
        while !host.reads.empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("old client released its place");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _new = host.attach(tx.clone());
    host.install_on(&parent(), &tx).unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(250), rx.recv())
            .await
            .is_err(),
        "disconnected client sent again"
    );
}

#[tokio::test(start_paused = true)]
async fn cut_limits_only_waiters_and_releases_places() {
    let root = tempfile::tempdir().unwrap();
    let host = CallHost::new(root.path()).unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let line = host.attach(tx.clone());
    host.install_on(&parent(), &tx).unwrap();
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..17 {
        let h = host.clone();
        tasks.spawn(async move { h.forward(parent(), Action::AgentStatus {}).await });
    }
    tokio::task::yield_now().await;
    assert_eq!(rx.len(), 17);
    drop(line);
    let excess = tasks.join_next().await.unwrap().unwrap();
    assert_eq!(excess["error"]["code"], "read_resume_limit");
    let (tx, mut next) = mpsc::unbounded_channel();
    let new = host.attach(tx.clone());
    host.install_on(&parent(), &tx).unwrap();
    for _ in 0..16 {
        let Some(MachineEvent::ManagedCall { request_id, .. }) = next.recv().await else {
            panic!()
        };
        host.reply(&request_id, json!({"schema":1,"state":"ok"}));
    }
    while let Some(t) = tasks.join_next().await {
        assert_eq!(t.unwrap()["state"], "ok");
    }
    drop(new);
    assert!(host.reads.empty());
    assert!(host.pending.lock().is_empty());
}

#[tokio::test(start_paused = true)]
async fn machine_budget_recovers_after_a_client_drops_its_wait() {
    let root = tempfile::tempdir().unwrap();
    let host = CallHost::new(root.path()).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let line = host.attach(tx.clone());
    let parents = [1, 2, 3].map(|i| Grant {
        parent_session_id: format!("n-parent-{i}"),
        grant_id: format!("g-{i:064x}-{:032x}", 2),
        ..parent()
    });
    for g in &parents {
        host.install_on(g, &tx).unwrap();
    }
    drop(line);
    let mut jobs = tokio::task::JoinSet::new();
    let wait = |g: Grant| {
        let h = host.clone();
        async move { h.forward(g, Action::AgentStatus {}).await }
    };
    for g in &parents[..2] {
        for _ in 0..16 {
            jobs.spawn(wait(g.clone()));
        }
    }
    tokio::time::sleep(Duration::from_millis(1)).await;
    let excess = wait(parents[2].clone()).await;
    assert_eq!(excess["error"]["code"], "read_resume_limit");
    assert_eq!(excess["error"]["admission"], "not_submitted");
    jobs.shutdown().await;
    let new = tokio::spawn(wait(parents[2].clone()));
    tokio::task::yield_now().await;
    assert!(!new.is_finished());
    host.read_stops().cancel("n-parent-3");
    assert_eq!(new.await.unwrap()["error"]["code"], "gateway_unavailable");
}

#[tokio::test]
async fn program_cancel_on_socket_loss_and_turn_stop() {
    let root = tempfile::tempdir().unwrap();
    let host = CallHost::new(root.path()).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _line = host.attach(tx.clone());
    host.install_on(&parent(), &tx).unwrap();
    for stop in [false, true] {
        let path = host.context_path("n-parent").unwrap();
        let task = tokio::spawn(async move {
            request(&path, json!({"kind":"agent_read","code":"while(true){}"})).await
        });
        let Some(MachineEvent::ManagedCall { request_id, .. }) = rx.recv().await else {
            panic!()
        };
        if stop {
            host.read_stops().cancel("n-parent");
            assert_eq!(task.await.unwrap()["state"], "error");
        } else {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        }
        let Some(MachineEvent::ManagedCall {
            request_id: cancel,
            grant,
            action,
        }) = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("program cancellation")
        else {
            panic!()
        };
        assert_eq!(grant.grant_id, parent().grant_id);
        assert_eq!(cancel, format!("cancel-program-{request_id}"));
        assert!(matches!(*action,Action::AgentInvoke{action,..} if action=="programs.cancel"));
        assert!(host.pending.lock().is_empty());
    }
}
