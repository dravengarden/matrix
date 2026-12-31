use super::*;

fn snapshot(epoch: &str, state: &str) -> Value {
    let mut w = worker(0);
    w["launch"] = json!(session("n-a", None).launch);
    w["worker_epoch"] = json!(epoch);
    w["state"] = json!(state);
    w
}

#[test]
fn only_a_live_new_worker_can_take_a_start() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "first", vec![snapshot("w", "running")]).unwrap();
    peer.deliver(
        &link,
        c,
        &event(1, json!({"event":"status","state":"exited"})),
        3,
    )
    .unwrap();
    link.disconnect(c).unwrap();
    let mut next = session("n-a", None);
    next.epoch += 1;
    link.bind(next.clone()).unwrap();
    open(&link, &peer, "second", vec![]).unwrap();
    let a = store.approve(Request {
        attempt: Attempt {
            number: 0,
            session: "n-a".into(),
            epoch: 3,
            attempt_id: "again".into(),
        },
        action: Action::Start,
    });
    unknown(run(link.start(&a)));
    let link = store.link();
    for (epoch, state) in [
        ("broker-n-a", "starting"),
        ("w", "exited"),
        ("w", "running"),
        ("gone", "crashed"),
    ] {
        let c = open(
            &link,
            &peer,
            &format!("{epoch}-{state}"),
            vec![snapshot(epoch, state)],
        )
        .unwrap();
        let view = store.view("n-a").unwrap().unwrap();
        assert!(view.binding.worker.is_none() && !view.exited);
        link.disconnect(c).unwrap();
    }
    let mut new = snapshot("new", "running");
    new["launch"] = peer.commands()[0]["session"].clone();
    let c = open(&link, &peer, "last", vec![new]).unwrap();
    assert_eq!(
        store
            .view("n-a")
            .unwrap()
            .unwrap()
            .binding
            .worker
            .as_deref(),
        Some("new")
    );
    peer.deliver(
        &link,
        c,
        &event(0, json!({"event":"status","state":"running"})).replace("\"w\"", "\"new\""),
        5,
    )
    .unwrap();
    written(run(link.lookup("again")));
    assert_eq!(peer.commands().len(), 1);
}

#[test]
fn launch_is_pinned_until_exit_and_account_is_pinned_across_epochs() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "first", vec![snapshot("w", "running")]).unwrap();
    let mut fresh = session("n-a", None);
    fresh.launch.generation = "build2".into();
    fresh.launch.provider_version = "2".into();
    fresh.launch.provider_generation_digest = "new".into();
    fresh.launch.provider_auth_generation = Some(2);
    fresh.launch.cwd = "/updated".into();
    assert!(link.bind(fresh.clone()).is_err());
    fresh.epoch += 1;
    assert!(link.bind(fresh.clone()).is_err());
    peer.deliver(
        &link,
        c,
        &event(1, json!({"event":"status","state":"exited"})),
        3,
    )
    .unwrap();
    let mut foreign = fresh.clone();
    foreign.account = "other".into();
    assert!(link.bind(foreign).is_err());
    let mut foreign = fresh.clone();
    foreign.launch.provider_account_id = "00000000-0000-0000-0000-000000000001"
        .to_string()
        .try_into()
        .unwrap();
    assert!(link.bind(foreign).is_err());
    link.bind(fresh.clone()).unwrap();
    fresh.launch.cwd = "/changed".into();
    fresh.worker = Some("new".into());
    assert!(link.bind(fresh).is_err());
}

#[test]
fn bad_worker_frames_do_not_close_the_machine_or_advance_the_worker() {
    for raw in [
        started(1, "x").replace("\"w\"", "\"other\""),
        frame(json!({"type":"snapshot","worker":snapshot("other","running")})),
        frame(json!({"type":"snapshot","worker":snapshot("","running")})),
        {
            let mut s = snapshot("w", "running");
            s["last_runtime_seq"] = json!(0);
            frame(json!({"type":"snapshot","worker":s}))
        },
    ] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "first", vec![snapshot("w", "running")]).unwrap();
        let before = peer.sent().len();
        peer.deliver(&link, c, &raw, 3).unwrap();
        assert_eq!(peer.sent().len(), before);
        assert_eq!(store.view("n-a").unwrap().unwrap().position, 1);
        peer.deliver(&link, c, &frame(json!({"type":"heartbeat"})), 4)
            .unwrap();
    }
}
