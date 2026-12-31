use super::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

struct Line {
    store: Store,
    link: Link<Store>,
    time: Arc<AtomicU64>,
}

impl Line {
    fn new() -> Self {
        let (store, old) = setup(Some("w"));
        drop(old);
        let time = Arc::new(AtomicU64::new(0));
        let clock = time.clone();
        let base = Instant::now();
        let link = Link::with_clock("node".into(), store.clone(), store.clone(), move || {
            base + Duration::from_millis(clock.load(Ordering::SeqCst))
        });
        Self { store, link, time }
    }

    fn advance(&self, ms: u64) {
        self.time.fetch_add(ms, Ordering::SeqCst);
        self.link.check_silence().unwrap();
    }
    fn now(&self) -> i64 {
        self.time.load(Ordering::SeqCst) as i64
    }
    fn dial(&self, id: &str) -> (Machine, Connection) {
        let peer = Machine::new(&self.store, None);
        let c = self
            .link
            .connect(
                peer.clone(),
                Challenge {
                    expires_at_ms: self.now() + 15_000,
                    ..challenge(id)
                },
                self.now(),
            )
            .unwrap();
        (peer, c)
    }
    fn round_trip(&self, peer: &Machine, c: Connection, text: &str) {
        self.advance(100);
        peer.deliver(&self.link, c, text, self.now()).unwrap();
        self.advance(100);
    }
    fn open(&self, id: &str, seq: u64) -> (Machine, Connection) {
        let (peer, c) = self.dial(id);
        self.round_trip(&peer, c, &hello(id).to_string());
        self.round_trip(&peer, c, &inventory(vec![worker(seq)]));
        (peer, c)
    }
}
fn heartbeat() -> String {
    json!({"type":"heartbeat","sent_at_ms":-1}).to_string()
}

#[test]
fn inbound_frames_only_extend_the_silence_deadline() {
    let line = Line::new();
    let (peer, c) = line.open("initial", 0);
    line.advance(29_899);
    line.link.receive(c, &heartbeat(), line.now()).unwrap();
    line.advance(29_999);
    assert!(peer.attached());
    let outgoing = commit(&line.store, "outgoing", Action::Prompt("text".into()));
    unknown(run(line.link.write(&outgoing, "text")));
    assert_eq!(peer.commands().len(), 1);
    let (_other, _pending) = line.dial("unproven");
    line.advance(1);
    assert!(!peer.attached());
    assert_eq!(
        line.link.receive(c, &heartbeat(), line.now()),
        Err(Error::Closed)
    );
    let a = commit(&line.store, "offline", Action::Prompt("wait".into()));
    waiting(run(line.link.write(&a, "wait")), "waiting-offline");
}

#[test]
fn only_a_proven_replacement_can_retire_the_active_socket() {
    let line = Line::new();
    let (peer, c) = line.open("initial", 0);
    for field in ["machine_id", "challenge_signature"] {
        let (candidate, trial) = line.dial(field);
        line.round_trip(&peer, c, &heartbeat());
        let mut bad = hello(field);
        bad["hello"][field] = json!("wrong");
        assert_eq!(
            line.link.receive(trial, &bad.to_string(), line.now()),
            Err(Error::Untrusted)
        );
        assert!(!candidate.attached());
        line.round_trip(&peer, c, &heartbeat());
    }
    let (next, new) = line.open("next", 0);
    assert!(!peer.attached());
    assert_eq!(line.link.disconnect(c), Err(Error::Stale));
    assert_eq!(
        line.link.receive(c, &heartbeat(), line.now()),
        Err(Error::Stale)
    );
    line.round_trip(&next, new, &heartbeat());
}

#[test]
fn outage_mid_prompt_never_finishes_on_another_socket() {
    for gap in [1_000, 60_000, 600_000] {
        let line = Line::new();
        let (peer, c) = line.open("initial", 0);
        let a = commit(&line.store, "p", Action::Prompt("hello".into()));
        peer.stall_after(1);
        run(async {
            let mut send = std::pin::pin!(line.link.write(&a, "hello"));
            std::future::poll_fn(|cx| {
                assert!(send.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            line.advance(gap);
            assert_eq!(peer.attached(), gap < 30_000);
            let (new, conn) = line.open("resume", 0);
            assert_eq!(line.link.disconnect(c), Err(Error::Stale));
            peer.resume();
            unknown(send.await);
            unknown(line.link.lookup("p").await);
            unknown(line.link.write(&a, "hello").await);
            assert_eq!(peer.bytes(), 1);
            assert_eq!(new.bytes(), 0);
            assert!(new.commands().is_empty());
            assert!(
                line.store.receipt("p").unwrap().unwrap().request.action
                    == Action::Prompt("hello".into())
            );
            line.round_trip(&new, conn, &heartbeat());
        });
    }
}

#[test]
fn outage_mid_answer_resumes_at_first_missing_event() {
    for gap in [1_000, 60_000, 600_000] {
        let line = Line::new();
        let (peer, c) = line.open("initial", 0);
        let a = commit(&line.store, "p", Action::Prompt("hello".into()));
        unknown(run(line.link.write(&a, "hello")));
        line.round_trip(&peer, c, &started(1, "p"));
        let first = event(2, json!({"event":"update","update":{"text":"first"}}));
        let second = event(3, json!({"event":"update","update":{"text":"second"}}));
        let end = event(
            4,
            json!({"event":"turn_ended","turn_id":"p","stop_reason":"EndTurn"}),
        );
        line.round_trip(&peer, c, &first);
        line.advance(gap);
        assert_eq!(peer.attached(), gap < 30_000);
        let (new, conn) = line.open("resume", 4);
        assert_eq!(new.sent().last().unwrap()["frame"]["after_runtime_seq"], 3);
        assert_eq!(line.link.receive(c, &second, line.now()), Err(Error::Stale));
        for text in [&first, &second, &end] {
            line.round_trip(&new, conn, text);
        }
        let page = run(line.link.follow("n-a", "2")).unwrap();
        assert_eq!(
            page.events
                .iter()
                .map(|e| e.payload.clone())
                .collect::<Vec<_>>(),
            [displayed(&first), displayed(&second), displayed(&end)]
        );
        assert_eq!(new.sent().last().unwrap()["frame"]["runtime_seq"], 5);
        written(run(line.link.write(&a, "hello")));
        assert_eq!(peer.commands().len(), 1);
        assert!(new.commands().is_empty());
    }
}

#[test]
fn watchdog_drops_a_silent_socket_without_another_link_call() {
    let line = Line::new();
    let (peer, _) = line.open("initial", 0);
    line.advance(29_899);
    // Dial wakes the watchdog to recompute its earliest deadline, one ms
    // away. Advance only the clock, without driving check_silence.
    let (candidate, _) = line.dial("next");
    line.time.fetch_add(1, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(2);
    while peer.attached() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!peer.attached());
    assert!(candidate.attached());
}

#[test]
fn permission_answer_with_a_lost_receipt_is_never_sent_twice() {
    for gap in [1_000, 60_000, 600_000] {
        let line = Line::new();
        let (peer, c) = line.open("initial", 0);
        let a = commit(&line.store, "p", Action::Prompt("hello".into()));
        unknown(run(line.link.write(&a, "hello")));
        line.round_trip(&peer, c, &started(1, "p"));
        line.round_trip(&peer,c,&event(2,json!({"event":"permission_request","request_id":"request","tool_call":{},"options":[]})));
        let answer = permission(&line.store);
        unknown(run(line.link.answer(&answer)));
        line.advance(gap);
        let (new, conn) = line.open("resume", 3);
        unknown(run(line.link.answer(&answer)));
        let resolved = event(
            3,
            json!({"event":"permission_resolved","request_id":"request","option_id":"yes"}),
        );
        line.round_trip(&new, conn, &resolved);
        line.round_trip(&new, conn, &resolved);
        assert_eq!(run(line.link.follow("n-a", "3")).unwrap().events.len(), 1);
        assert_eq!(
            peer.commands()
                .iter()
                .filter(|v| v["command"] == "permission")
                .count(),
            1
        );
        assert!(new.commands().is_empty());
    }
}

#[test]
fn heartbeat_behind_a_slow_commit() {
    let line = Line::new();
    let (peer, c) = line.open("initial", 0);
    let barrier = line.store.hold_one_commit();
    let delay = Duration::from_millis(200);
    line.advance(100);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            peer.deliver(
                &line.link,
                c,
                &event(1, json!({"event":"update","update":{}})),
                line.now(),
            )
            .unwrap()
        });
        barrier.wait();
        // Measure actual lock contention. The two network legs use fake time.
        scope.spawn(|| {
            std::thread::sleep(delay);
            barrier.wait();
        });
        let start = Instant::now();
        line.link.receive(c, &heartbeat(), line.now()).unwrap();
        eprintln!(
            "heartbeat lock wait {:?} at simulated 200 ms RTT",
            start.elapsed()
        );
    });
    line.advance(100);
    assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 2);
}
