//! A launch the Machine refused, or of which it has no worker, is settled
//! without a person. Its prompt waits and goes out once with the next start.
use super::*;
use clock::Instant;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const LATER: u64 = 60_000;
const NO_PROGRAM: &str = "no worker executable registered for generation ";

struct Lost {
    lab: Lab,
    link: Line,
    peer: Machine,
    base: Instant,
    time: Arc<AtomicU64>,
    provider: &'static str,
    start: String,
}

impl Lost {
    /// A session whose start was written. Nobody has answered it yet.
    async fn new(provider: &'static str) -> Result<(Self, Connection)> {
        let (it, c, start) = Self::unsent(provider).await?;
        unknown(start.send(&it.link).await?);
        Ok((it, c))
    }
    /// The start of a new session, before its first byte.
    async fn unsent(
        provider: &'static str,
    ) -> Result<(Self, Connection, service::join::Reservation)> {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let cat = catalog_for(provider).await?;
        let service = fixture_service(db.clone(), cat.clone(), "fixture".into())
            .with_login_generation(|| Some(1));
        let lab = Lab {
            root,
            db,
            service,
            cat,
            store: Store::default(),
        };
        let peer = lab.peer();
        let (base, time) = (Instant::now(), Arc::new(AtomicU64::new(0)));
        let link = Self::line(&lab, base, &time);
        link.enroll(enrollment()).unwrap();
        let c = open(&link, &peer, "first", vec![]);
        peer.allow_google();
        link.bind(Self::launch(&lab, provider, 1)).unwrap();
        call(&lab.service, json!({"tag":"create","provider":provider,"session":SESSION,"operation":"one","first":"first"})).await?;
        let start = lab.service.reserve(SESSION)?.unwrap();
        let id = start.request().attempt.attempt_id.clone();
        let it = Self {
            lab,
            link,
            peer,
            base,
            time,
            provider,
            start: id,
        };
        Ok((it, c, start))
    }
    fn launch(lab: &Lab, provider: &str, epoch: u64) -> Session {
        let mut b = named(&lab.store);
        b.launch.provider = provider.into();
        b.epoch = epoch;
        lab.store.route(&b.launch);
        b
    }
    fn line(lab: &Lab, base: Instant, time: &Arc<AtomicU64>) -> Line {
        let t = time.clone();
        Link::with_clock(
            "node".into(),
            account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone()),
            lab.store.clone(),
            move || base + Duration::from_millis(t.load(Ordering::SeqCst)),
        )
    }
    /// The service ends without a word and comes back on the same ledger.
    fn restart(self) -> Self {
        let Self {
            lab,
            link,
            peer,
            base,
            time,
            provider,
            start,
        } = self;
        drop(link);
        let mut lab = lab.reopen();
        lab.service = lab.service.with_login_generation(|| Some(1));
        let link = Self::line(&lab, base, &time);
        Self {
            lab,
            link,
            peer,
            base,
            time,
            provider,
            start,
        }
    }
    /// A silent line ends after 30 s, so the Machine reports in between.
    fn beat(&self, c: Connection, after: u64) {
        let end = self.time.load(Ordering::SeqCst) + after;
        loop {
            let now = self.time.load(Ordering::SeqCst);
            self.peer
                .deliver(
                    &self.link,
                    c,
                    &json!({"type":"heartbeat","sent_at_ms":1}).to_string(),
                    9,
                )
                .unwrap();
            if now == end {
                return;
            }
            self.time.store(end.min(now + 10_000), Ordering::SeqCst);
        }
    }
    fn refuse(&self, c: Connection, reason: &str) {
        self.peer
            .deliver(
                &self.link,
                c,
                &ack("ensure:n-a", false).replace("provider package missing", reason),
                5,
            )
            .unwrap();
    }
    fn settled(&self) -> bool {
        match self.lab.receipt(&self.start) {
            Some(Outcome::NotWritten(_)) => true,
            Some(Outcome::Unknown(_)) | None => false,
            other => panic!("{other:?}"),
        }
    }
    fn prompts(&self) -> usize {
        self.peer
            .commands()
            .iter()
            .filter(|c| c["command"] == "prompt")
            .count()
    }
    /// One Resume of a person, one start, one prompt.
    async fn delivers_once(self) -> Result<()> {
        assert!(self.settled());
        assert_eq!(self.prompts(), 0);
        self.lab.service.recover(20).await?;
        let page = history(&self.lab.service).await?;
        assert_eq!(page["summary"]["start"]["tag"], "refused", "{page}");
        assert_eq!(page["summary"]["queued"], 1, "{page}");
        assert!(
            !page
                .to_string()
                .contains(&format!("\"reason\":\"{}", self.start)),
            "{page}"
        );
        assert!(
            self.lab.service.reserve(SESSION)?.is_none(),
            "started alone"
        );
        let it = self.restart();
        let c = open(&it.link, &it.peer, "resume", vec![]);
        it.lab.service.recover(21).await?;
        // A person presses Reload. Or sends another message, and the page
        // adds the same Resume.
        let more = it.provider == "codex";
        if more {
            call(
                &it.lab.service,
                json!({"tag":"prompt","operation":"second","session":SESSION,"text":"second"}),
            )
            .await?;
        }
        call(
            &it.lab.service,
            json!({"tag":"resume","operation":"resume","session":SESSION}),
        )
        .await?;
        it.link.bind(Self::launch(&it.lab, it.provider, 2)).unwrap();
        // After cut lines the account waits, and its brake holds for a while.
        for left in (0..20_000).rev() {
            let next = it.lab.service.reserve(SESSION)?.unwrap();
            assert!(next.request().action == Action::Start);
            assert_ne!(next.request().attempt.attempt_id, it.start);
            match next.send(&it.link).await? {
                Outcome::Unknown(_) => break,
                Outcome::NotWritten(n) if n.proof.starts_with("waiting-") => assert!(left > 0),
                other => panic!("{other:?}"),
            }
        }
        let mut w = worker(0);
        w["generation"] = json!("fixture");
        w["launch"] = serde_json::to_value(Self::launch(&it.lab, it.provider, 2).launch)?;
        // A late worker may have begun the conversation that this one goes on with.
        let ensured = it.peer.commands().pop().unwrap();
        w["launch"]["agent_session_id"] = ensured["session"]["agent_session_id"].clone();
        it.peer
            .deliver(
                &it.link,
                c,
                &frame(json!({"type":"snapshot","worker":w})),
                22,
            )
            .unwrap();
        it.peer
            .deliver(
                &it.link,
                c,
                &event(0, json!({"event":"status","state":"running"})),
                23,
            )
            .unwrap();
        it.lab.service.recover(24).await?;
        let prompt = it.lab.service.reserve(SESSION)?.unwrap();
        assert!(prompt.request().action == Action::Prompt("first".into()));
        unknown(prompt.send(&it.link).await?);
        assert_eq!(it.prompts(), 1);
        // A late word about the first start changes nothing and sends nothing.
        it.refuse(c, &format!("{NO_PROGRAM}fixture"));
        it.beat(c, LATER);
        let it = it.restart();
        open(&it.link, &it.peer, "again", vec![]);
        it.lab.service.recover(25).await?;
        assert!(it.lab.service.reserve(SESSION)?.is_none());
        assert_eq!(it.prompts(), 1);
        let page = history(&it.lab.service).await?;
        assert_eq!(page["summary"]["queued"], u64::from(more), "{page}");
        Ok(())
    }
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn refused_program_settles_at_once_and_delivers_once() -> Result<()> {
    for provider in ["codex", "antigravity"] {
        let (it, c) = Lost::new(provider).await?;
        it.refuse(c, &format!("{NO_PROGRAM}fixture"));
        it.delivers_once().await?;
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn another_refusal_settles_only_after_a_quiet_minute() -> Result<()> {
    let (it, c) = Lost::new("antigravity").await?;
    it.beat(c, LATER);
    assert!(!it.settled(), "no answer yet");
    // Of another program than the one this launch asked for.
    it.refuse(c, &format!("{NO_PROGRAM}other"));
    it.beat(c, LATER - 1);
    assert!(!it.settled());
    it.beat(c, 1);
    it.delivers_once().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn cut_start_settles_only_with_the_machine_there() -> Result<()> {
    let (it, c) = Lost::new("antigravity").await?;
    it.link.disconnect(c).unwrap();
    it.time.store(10 * LATER, Ordering::SeqCst);
    it.link.check_silence().unwrap();
    assert!(!it.settled(), "unreachable is not gone");
    let it = it.restart();
    let c = open(&it.link, &it.peer, "short", vec![]);
    it.beat(c, LATER - 1);
    it.link.disconnect(c).unwrap();
    // The time of an earlier line does not count.
    let c = open(&it.link, &it.peer, "long", vec![]);
    it.beat(c, LATER - 1);
    assert!(!it.settled());
    let it = it.restart();
    let c = open(&it.link, &it.peer, "after-kill", vec![]);
    it.beat(c, LATER);
    it.delivers_once().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn worker_or_launch_on_the_machine_keeps_the_start_open() -> Result<()> {
    let (it, c) = Lost::new("antigravity").await?;
    it.link.disconnect(c).unwrap();
    let launch = serde_json::to_value(Lost::launch(&it.lab, "antigravity", 1).launch)?;
    let snapshot = |epoch: &str, state: &str| {
        let mut w = worker(0);
        w["worker_epoch"] = json!(epoch);
        w["state"] = json!(state);
        w["generation"] = json!("fixture");
        w["launch"] = launch.clone();
        w
    };
    // The Machine still works on the launch, for longer than a minute.
    let c = open(
        &it.link,
        &it.peer,
        "launching",
        vec![snapshot("broker-n-a", "starting")],
    );
    it.beat(c, 3 * LATER);
    assert!(!it.settled());
    it.link.disconnect(c).unwrap();
    // A worker that outlived its Machine's restart attaches late.
    let c = open(&it.link, &it.peer, "late", vec![]);
    it.beat(c, LATER / 2);
    it.peer
        .deliver(
            &it.link,
            c,
            &frame(json!({"type":"snapshot","worker":snapshot("w","running")})),
            10,
        )
        .unwrap();
    it.beat(c, 3 * LATER);
    assert!(!it.settled());
    it.link.disconnect(c).unwrap();
    // Once bound, its absence proves nothing about what it was given.
    let c = open(&it.link, &it.peer, "gone", vec![]);
    it.beat(c, 3 * LATER);
    assert!(!it.settled());
    Ok(())
}

/// The line is older than a minute while the start still waits for a byte.
#[tasks::test]
#[ignore = "staged Pack"]
async fn start_being_written_is_not_settled() -> Result<()> {
    let (it, c, start) = Lost::unsent("antigravity").await?;
    it.beat(c, LATER);
    it.peer.stall_after(0);
    let (sent, ()) = tokio::join!(start.send(&it.link), async {
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        it.beat(c, 10_000);
        assert!(!it.settled(), "its frame still goes out");
        it.peer.resume();
        it.beat(c, 0);
    });
    unknown(sent?);
    let started = it.peer.commands();
    assert_eq!(started.last().unwrap()["command"], "ensure_session");
    let mut w = worker(0);
    w["generation"] = json!("fixture");
    w["launch"] = serde_json::to_value(Lost::launch(&it.lab, "antigravity", 1).launch)?;
    for frame in [
        frame(json!({"type":"snapshot","worker":w})),
        event(0, json!({"event":"status","state":"running"})),
    ] {
        it.peer.deliver(&it.link, c, &frame, 11).unwrap();
    }
    it.lab.service.recover(12).await?;
    let prompt = it.lab.service.reserve(SESSION)?.unwrap();
    assert!(prompt.request().action == Action::Prompt("first".into()));
    unknown(prompt.send(&it.link).await?);
    assert_eq!(it.prompts(), 1);
    Ok(())
}

/// The state of the session found on 2027-01-01: refused, line cut, End
/// pressed and answered, service updated.
#[tasks::test]
#[ignore = "staged Pack"]
async fn stored_end_of_a_refused_start_heals() -> Result<()> {
    let (it, c) = Lost::new("antigravity").await?;
    it.link.disconnect(c).unwrap();
    let c = open(&it.link, &it.peer, "ended", vec![]);
    call(
        &it.lab.service,
        json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":it.start}),
    )
    .await?;
    let end = it.lab.service.reserve(SESSION)?.unwrap();
    let id = end.request().attempt.attempt_id.clone();
    unknown(end.send(&it.link).await?);
    it.peer
        .deliver(
            &it.link,
            c,
            &ack(&id, false).replace("provider package missing", "session has no live worker"),
            7,
        )
        .unwrap();
    let page = history(&it.lab.service).await?;
    assert_eq!(
        page["summary"]["issue"]["input_id"],
        format!("worker:force:{id}")
    );
    let it = it.restart();
    let c = open(&it.link, &it.peer, "updated", vec![]);
    it.beat(c, LATER);
    it.delivers_once().await
}

fn late(frame: String) -> String {
    frame.replace("\"worker_epoch\":\"w\"", "\"worker_epoch\":\"late\"")
}

impl Lost {
    fn worker(&self, c: Connection, state: &str, seq: u64) {
        let mut w = worker(seq);
        w["state"] = json!(state);
        w["generation"] = json!("fixture");
        w["launch"] =
            serde_json::to_value(Self::launch(&self.lab, self.provider, 1).launch).unwrap();
        self.peer
            .deliver(
                &self.link,
                c,
                &late(frame(json!({"type":"snapshot","worker":w}))),
                30,
            )
            .unwrap();
    }
    /// The start is settled, then its worker attaches after all.
    async fn late(provider: &'static str) -> Result<(Self, Connection)> {
        let (it, c) = Self::new(provider).await?;
        it.link.disconnect(c).unwrap();
        let c = open(&it.link, &it.peer, "late", vec![]);
        it.beat(c, LATER);
        assert!(it.settled());
        it.lab.service.recover(20).await?;
        it.worker(c, "running", 0);
        it.peer
            .deliver(
                &it.link,
                c,
                &late(event(0, json!({"event":"status","state":"running"}))),
                31,
            )
            .unwrap();
        it.lab.service.recover(32).await?;
        assert!(it.lab.service.reserve(SESSION)?.is_none());
        let row = history(&it.lab.service).await?["summary"].clone();
        assert_eq!(
            row["issue"]["input_id"],
            format!("worker:late:{}", it.start),
            "{row}"
        );
        assert_eq!(row["worker"]["state"], "available", "{row}");
        assert_eq!(row["worker"]["attempt_id"], it.start, "{row}");
        assert_eq!(row["start"]["tag"], "refused", "{row}");
        assert_eq!(row["queued"], 1, "{row}");
        let early = json!({"tag":"resume","operation":"early","session":SESSION});
        let (_, no) = post_as::<Value>(&it.lab.service, early).await?;
        assert!(
            no["rule"].as_str().unwrap().contains("End it first"),
            "{no}"
        );
        Ok((it, c))
    }
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn late_worker_is_shown_and_ends_before_one_delivery() -> Result<()> {
    for provider in ["codex", "antigravity"] {
        for kill in [false, true] {
            let (mut it, mut c) = Lost::late(provider).await?;
            if kill {
                it = it.restart();
                c = open(&it.link, &it.peer, "killed", vec![]);
                it.worker(c, "running", 0);
                it.lab.service.recover(33).await?;
            }
            call(
                &it.lab.service,
                json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":it.start}),
            )
            .await?;
            let end = it.lab.service.reserve(SESSION)?.unwrap();
            assert!(end.request().action == Action::Hibernate);
            unknown(end.send(&it.link).await?);
            let sent = it.peer.commands().pop().unwrap();
            assert_eq!(sent["expected_worker_epoch"], "late", "{sent}");
            it.peer
                .deliver(
                    &it.link,
                    c,
                    &late(event(
                        1,
                        json!({"event":"status","state":"exited","detail":"hibernated"}),
                    )),
                    34,
                )
                .unwrap();
            it.link.disconnect(c).unwrap();
            it.delivers_once().await?;
        }
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn late_worker_that_is_gone_again_leaves_the_session_usable() -> Result<()> {
    for asked in [false, true] {
        let (it, c) = Lost::late("antigravity").await?;
        if asked {
            call(
                &it.lab.service,
                json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":it.start}),
            )
            .await?;
            let end = it.lab.service.reserve(SESSION)?.unwrap();
            unknown(end.send(&it.link).await?);
        }
        it.link.disconnect(c).unwrap();
        let c = open(&it.link, &it.peer, "gone", vec![]);
        it.beat(c, LATER - 1);
        let row = history(&it.lab.service).await?["summary"].clone();
        assert_eq!(row["worker"]["state"], "unknown", "{row}");
        it.beat(c, 1);
        it.delivers_once().await?;
    }
    Ok(())
}
