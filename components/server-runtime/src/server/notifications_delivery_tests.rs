//! What one delivery pass sends and records, against a push service that
//! answers as told. The same expectations hold wherever deliveries are kept.
use std::collections::VecDeque;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
use crate::server::{
    capability_exposure::test_support::{Fixture, OWNER_ID},
    home_admission_http::startup::OpenedHomeAdmission,
    peer_notices::tests::fixture,
    principal::tests::{open, state as home_state},
};
use crate::store::task_notifications::ledger as home_rows;

/// The P-256 generator, a valid key whose secret nobody needs here.
const P256DH: &str =
    "BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU";
const MINUTE: i64 = 60_000;

#[derive(Clone, Copy)]
enum Answer {
    Status(u16),
    RetryAfter(u64),
    /// Take the message and close the connection without an answer.
    Silence,
    /// Take the message and never answer.
    Hang,
}
use Answer::{Hang, RetryAfter, Silence, Status};

/// Device, topic and urgency of each push that arrived in full.
type Arrived = Vec<(String, String, String)>;

struct PushService {
    address: std::net::SocketAddr,
    answers: Arc<Mutex<VecDeque<Answer>>>,
    arrived: Arc<Mutex<Arrived>>,
}

impl PushService {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = Self {
            address: listener.local_addr().unwrap(),
            answers: Arc::default(),
            arrived: Arc::default(),
        };
        let (answers, arrived) = (service.answers.clone(), service.arrived.clone());
        tokio::spawn(async move {
            let mut hanging = Vec::new();
            while let Ok((mut stream, _)) = listener.accept().await {
                let push = read_push(&mut stream).await;
                arrived.lock().push(push);
                let answer = answers.lock().pop_front().unwrap_or(Status(201));
                let (status, more) = match answer {
                    Status(status) => (status, String::new()),
                    RetryAfter(seconds) => (429, format!("retry-after: {seconds}\r\n")),
                    Silence => continue,
                    Hang => {
                        hanging.push(stream);
                        continue;
                    }
                };
                let head = format!(
                    "HTTP/1.1 {status} Answer\r\n{more}content-length: 0\r\nconnection: close\r\n\r\n"
                );
                stream.write_all(head.as_bytes()).await.unwrap();
            }
        });
        service
    }
}

async fn read_push(stream: &mut tokio::net::TcpStream) -> (String, String, String) {
    let mut bytes = Vec::new();
    let head = loop {
        assert_ne!(stream.read_buf(&mut bytes).await.unwrap(), 0);
        if let Some(end) = bytes.windows(4).position(|four| four == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let text = String::from_utf8(bytes[..head].to_vec()).unwrap();
    let header = |name: &str| {
        text.lines()
            .filter_map(|line| line.split_once(": "))
            .find(|(found, _)| found.eq_ignore_ascii_case(name))
            .map_or(String::new(), |(_, value)| value.to_owned())
    };
    let length: usize = header("content-length").parse().unwrap();
    while bytes.len() < head + length {
        assert_ne!(stream.read_buf(&mut bytes).await.unwrap(), 0);
    }
    let path = text.split(' ').nth(1).unwrap();
    (
        path.trim_start_matches('/').to_owned(),
        header("topic"),
        header("urgency"),
    )
}

struct Rig {
    fixture: Fixture,
    push: PushService,
    home: Option<(OpenedHomeAdmission, watch::Sender<bool>)>,
}

impl Rig {
    async fn new(moved: bool) -> Self {
        let fixture = fixture().await;
        fixture.add("s", "codex", false).await;
        let mut rig = Self {
            fixture,
            push: PushService::start().await,
            home: None,
        };
        rig.start(moved).await;
        rig
    }

    fn dir(&self) -> &std::path::Path {
        self.fixture._root.path()
    }

    /// Start a Home and delivery like a Controller. With `switch` it is a
    /// later release, which moves the deliveries.
    async fn start(&mut self, switch: bool) {
        let home = open(self.dir()).await;
        if switch {
            connect(self.state(), Some(&home.service)).await;
            self.move_to(&home).await.unwrap();
        }
        connect(self.state(), Some(&home.service)).await;
        let (stop, stopped) = watch::channel(false);
        let handlers = handlers(Default::default(), self.state());
        home.service.start_actors(handlers, stopped).await;
        self.home = Some((home, stop));
    }

    async fn move_to(&self, home: &OpenedHomeAdmission) -> anyhow::Result<()> {
        let floor = self.dir().join("floor.json");
        std::fs::write(&floor, r#"{"schema":1,"readerSchema":4}"#).unwrap();
        let ledger = home.service.ledger().await.unwrap();
        self.store()
            .move_notifications_for_test(&ledger, &floor)
            .await
    }

    /// End the process's Home while a push may be on its way.
    async fn stop(&mut self) {
        let (home, stop) = self.home.take().unwrap();
        stop.send_replace(true);
        self.state().notifications.place.send_replace(None);
        home.shutdown().await.unwrap();
        let runtime = Arc::downgrade(&home.runtime().unwrap());
        drop(home);
        while runtime.strong_count() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn place(&self) -> Arc<Place> {
        self.state().notifications.place.borrow().clone().unwrap()
    }

    fn is_moved(&self) -> bool {
        matches!(*self.place(), Place::Home(_))
    }

    async fn tick(&self, ahead: i64) {
        let place = self.place();
        tick(self.state(), self.store(), &place, now_ms() + ahead)
            .await
            .unwrap();
    }

    fn ledger(&self) -> crate::actor_ledger::Connection {
        crate::actor_ledger::Connection::open(home_state(self.dir()).join("home.sqlite3")).unwrap()
    }

    /// Wait until each push has reported.
    async fn settled(&self) {
        let open = || -> i64 {
            let query = "SELECT count(*) FROM core_notifications_deliveries WHERE push IS NOT NULL";
            self.ledger()
                .query_row(query, [], |row| row.get(0))
                .unwrap()
        };
        let settled = async {
            while open() > 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(30), settled)
            .await
            .expect("a push never settled");
    }

    fn state(&self) -> &Arc<AppState> {
        &self.fixture.state
    }

    fn store(&self) -> &Store {
        self.state().store.as_ref().unwrap()
    }

    fn endpoint(&self, device: &str) -> String {
        format!("http://{}/{device}", self.push.address)
    }

    async fn enroll(&self, device: &str, input_only: bool) {
        let preferences = json!({
            "schema": 2, "showSessionNames": false, "mutedSessionIds": [],
            "categories": {
                "completed": !input_only, "input": true, "permission": true, "error": !input_only,
            },
        });
        let endpoint = self.endpoint(device);
        let row = StoredSubscription {
            endpoint_sha256: endpoint_sha256(&endpoint),
            endpoint,
            owner_user_id: OWNER_ID.into(),
            p256dh: P256DH.into(),
            auth: "AAAAAAAAAAAAAAAAAAAAAA".into(),
            preferences: preferences.to_string(),
        };
        self.store()
            .upsert_web_push_subscription(&row, None, 1)
            .await
            .unwrap();
    }

    /// An occurrence that became due just now, or `ago` milliseconds earlier.
    async fn occur(&self, key: &str, category: Category, ago: i64) {
        let occurrence = Occurrence {
            session_id: "s".into(),
            dedupe_key: key.into(),
            category,
            destination: format!("task:{key}"),
            marker: "1".into(),
        };
        let at = now_ms() - category.delay_ms() - ago;
        self.store()
            .record_occurrence(&occurrence, at)
            .await
            .unwrap();
    }

    /// One pass that finds everything due within `ahead` milliseconds. What
    /// arrived, sorted, because separate pushes have no order.
    async fn pass(&self, answers: &[Answer], ahead: i64) -> Vec<String> {
        self.push.answers.lock().extend(answers);
        self.tick(ahead).await;
        self.settled().await;
        assert!(self.push.answers.lock().is_empty(), "too few pushes");
        let mut arrived: Vec<String> = std::mem::take(&mut *self.push.arrived.lock())
            .into_iter()
            .map(|(device, topic, urgency)| format!("{device} {} {urgency}", self.name(&topic)))
            .collect();
        arrived.sort();
        arrived
    }

    /// The pushes these tests expect, by what the device shows them under.
    fn name(&self, topic: &str) -> &'static str {
        let known = [
            ("failures", "", Category::Failure),
            ("completions", "", Category::Completion),
            ("ask-1", "ask-1", Category::Input),
            ("ask-2", "ask-2", Category::Input),
        ];
        let is = |key: &str, category| {
            let delivery = Delivery {
                intent: Intent {
                    dedupe_key: key.into(),
                    owner_user_id: OWNER_ID.into(),
                    session_id: "s".into(),
                    category,
                    destination: String::new(),
                    marker: String::new(),
                    expires_at_ms: 0,
                },
                endpoint_sha256: String::new(),
                attempts: 0,
            };
            push_topic(&payload(&[delivery], false, "").1) == topic
        };
        let found = known.iter().find(|(_, key, category)| is(key, *category));
        found.unwrap_or_else(|| panic!("unknown topic {topic}")).0
    }

    /// Every delivery as `key device state attempts`.
    async fn deliveries(&self) -> Vec<String> {
        let (db, query) = if self.is_moved() {
            let query =
                "SELECT dedupe_key,endpoint,state,attempts FROM core_notifications_deliveries";
            (self.ledger(), query)
        } else {
            let path = self.dir().join("capabilities.sqlite");
            let query =
                "SELECT dedupe_key,endpoint_sha256,state,attempts FROM notification_deliveries";
            (crate::actor_ledger::Connection::open(path).unwrap(), query)
        };
        let mut query = db.prepare(query).unwrap();
        let mut rows: Vec<String> = query
            .query_map([], |row| {
                let (key, endpoint): (String, String) = (row.get(0)?, row.get(1)?);
                let (state, attempts): (String, i64) = (row.get(2)?, row.get(3)?);
                let device = ["phone", "tablet", "late"]
                    .into_iter()
                    .find(|device| endpoint_sha256(&self.endpoint(device)) == endpoint)
                    .unwrap();
                Ok(format!("{key} {device} {state} {attempts}"))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.sort();
        rows
    }
}

#[tokio::test]
async fn one_pass_groups_tasks_and_sends_each_request_alone() {
    for moved in [false, true] {
        let mut rig = Rig::new(moved).await;
        rig.enroll("phone", false).await;
        rig.enroll("tablet", true).await;
        for (key, category) in [
            ("fail-1", Category::Failure),
            ("fail-2", Category::Failure),
            ("done-1", Category::Completion),
            ("ask-1", Category::Input),
            ("ask-2", Category::Input),
        ] {
            rig.occur(key, category, 0).await;
            rig.occur(key, category, 0).await;
        }
        rig.occur("old", Category::Completion, 16 * MINUTE).await;
        assert_eq!(
            rig.pass(&[], 0).await,
            [
                "phone ask-1 high",
                "phone ask-2 high",
                "phone completions normal",
                "phone failures normal",
                "tablet ask-1 high",
                "tablet ask-2 high",
            ]
        );
        let sent = [
            "ask-1 phone sent 0",
            "ask-1 tablet sent 0",
            "ask-2 phone sent 0",
            "ask-2 tablet sent 0",
            "done-1 phone sent 0",
            "fail-1 phone sent 0",
            "fail-2 phone sent 0",
        ];
        assert_eq!(rig.deliveries().await, sent);

        // The audience is frozen, and nothing goes out twice.
        rig.enroll("late", false).await;
        rig.occur("ask-1", Category::Input, 0).await;
        assert!(rig.pass(&[], 60 * MINUTE).await.is_empty());
        assert_eq!(rig.deliveries().await, sent);
        rig.stop().await;
    }
}

/// At least once: an answer that never came is repeated like a refusal, under
/// the same topic, so that the device replaces the first banner.
#[tokio::test]
async fn a_push_is_repeated_until_it_is_accepted() {
    for moved in [false, true] {
        let mut rig = Rig::new(moved).await;
        rig.enroll("phone", false).await;
        rig.occur("ask-1", Category::Input, 0).await;
        for (attempt, answer) in [Status(503), Silence, Status(429), Status(408)]
            .into_iter()
            .enumerate()
        {
            assert_eq!(rig.pass(&[answer], 10 * MINUTE).await, ["phone ask-1 high"]);
            let row = format!("ask-1 phone pending {}", attempt + 1);
            assert_eq!(rig.deliveries().await, [row]);
            assert!(rig.pass(&[], 0).await.is_empty(), "it waits first");
        }
        assert_eq!(
            rig.pass(&[Status(201)], 10 * MINUTE).await,
            ["phone ask-1 high"]
        );
        assert_eq!(rig.deliveries().await, ["ask-1 phone sent 4"]);
        assert!(rig.pass(&[], 30 * MINUTE).await.is_empty());
        rig.stop().await;
    }
}

#[tokio::test]
async fn attempts_end_and_retry_after_is_honored() {
    for moved in [false, true] {
        let mut rig = Rig::new(moved).await;
        rig.enroll("phone", false).await;
        rig.occur("ask-1", Category::Input, 0).await;
        rig.pass(&[RetryAfter(1_200)], 0).await;
        assert!(rig.pass(&[], 19 * MINUTE).await.is_empty());
        for _ in 0..4 {
            assert_eq!(
                rig.pass(&[Silence], 21 * MINUTE).await,
                ["phone ask-1 high"]
            );
        }
        assert_eq!(rig.deliveries().await, ["ask-1 phone failed 4"]);
        assert!(rig.pass(&[], 30 * MINUTE).await.is_empty());
        rig.stop().await;
    }
}

#[tokio::test]
async fn a_refusal_and_a_gone_device_are_final() {
    for moved in [false, true] {
        let mut rig = Rig::new(moved).await;
        rig.enroll("phone", false).await;
        rig.enroll("tablet", true).await;
        rig.occur("ask-1", Category::Input, 0).await;
        rig.pass(&[Status(400), Status(400)], 0).await;
        assert_eq!(
            rig.deliveries().await,
            ["ask-1 phone failed 0", "ask-1 tablet failed 0"]
        );
        rig.occur("fail-1", Category::Failure, 0).await;
        rig.pass(&[Status(410)], 0).await;
        let left = rig.store().web_push_subscriptions(OWNER_ID).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].endpoint, rig.endpoint("tablet"));
        assert_eq!(rig.deliveries().await[2], "fail-1 phone dropped 0");
        rig.stop().await;
    }
}

/// Each attempt asks again whether the push is still wanted.
#[tokio::test]
async fn what_was_seen_or_removed_meanwhile_is_not_pushed_again() {
    for moved in [false, true] {
        let mut rig = Rig::new(moved).await;
        rig.enroll("phone", false).await;
        rig.enroll("tablet", true).await;
        rig.occur("fail-1", Category::Failure, 0).await;
        rig.occur("fail-2", Category::Failure, 0).await;
        rig.occur("ask-1", Category::Input, 0).await;
        let refused = [Status(503), Status(503), Status(503)];
        assert_eq!(rig.pass(&refused, 0).await.len(), 3);
        rig.store()
            .acknowledge_task(OWNER_ID, "s", "task:fail-1", "1", 1)
            .await
            .unwrap();
        rig.store()
            .remove_web_push_subscription(&endpoint_sha256(&rig.endpoint("tablet")))
            .await
            .unwrap();
        assert_eq!(
            rig.pass(&[], 10 * MINUTE).await,
            ["phone ask-1 high", "phone failures normal"]
        );
        assert_eq!(
            rig.deliveries().await,
            [
                "ask-1 phone sent 1",
                "ask-1 tablet dropped 1",
                "fail-1 phone dropped 1",
                "fail-2 phone sent 1",
            ]
        );
        rig.stop().await;
    }
}

#[tokio::test]
async fn presence_defers_tasks_without_an_attempt_and_never_input() {
    for moved in [false, true] {
        let mut rig = Rig::new(moved).await;
        rig.enroll("phone", false).await;
        rig.state()
            .notifications
            .renew(OWNER_ID, "browser", "s", now_ms());
        rig.occur("fail-1", Category::Failure, 0).await;
        rig.occur("ask-1", Category::Input, 0).await;
        assert_eq!(rig.pass(&[], 0).await, ["phone ask-1 high"]);
        assert_eq!(
            rig.deliveries().await,
            ["ask-1 phone sent 0", "fail-1 phone pending 0"]
        );
        rig.state().notifications.release(OWNER_ID, "browser");
        assert!(rig.pass(&[], 0).await.is_empty(), "until the lease ends");
        assert_eq!(rig.pass(&[], MINUTE).await, ["phone failures normal"]);
        rig.stop().await;
    }
}

fn rows(rig: &Rig, table: &str) -> i64 {
    let query = format!("SELECT count(*) FROM core_notifications_{table}");
    rig.ledger()
        .query_row(&query, [], |row| row.get(0))
        .unwrap()
}

/// The push service has the message, and the process ends before the answer.
#[tokio::test]
async fn a_push_cut_off_by_a_restart_is_repeated_under_its_topic() {
    let mut rig = Rig::new(true).await;
    rig.enroll("phone", false).await;
    rig.occur("ask-1", Category::Input, 0).await;
    rig.occur("fail-1", Category::Failure, 0).await;
    rig.push.answers.lock().extend([Hang, Hang]);
    rig.tick(0).await;
    while rig.push.arrived.lock().len() < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.push.arrived.lock().clear();
    rig.stop().await;

    // One of them is answered while nothing runs.
    rig.store()
        .acknowledge_task(OWNER_ID, "s", "task:fail-1", "1", 1)
        .await
        .unwrap();
    rig.start(false).await;
    assert!(rig.is_moved());
    assert_eq!(rig.pass(&[], 0).await, ["phone ask-1 high"]);
    assert_eq!(
        rig.deliveries().await,
        ["ask-1 phone sent 0", "fail-1 phone dropped 0"]
    );
    assert!(rig.pass(&[], 30 * MINUTE).await.is_empty());
    rig.stop().await;
}

#[tokio::test]
async fn a_silent_push_service_leaves_room_for_other_effects() {
    let mut rig = Rig::new(true).await;
    rig.enroll("phone", false).await;
    for request in 0..8 {
        rig.occur(&format!("ask-{request}"), Category::Input, 0)
            .await;
    }
    rig.push.answers.lock().extend([Hang; 8]);
    for _ in 0..3 {
        rig.tick(0).await;
        let open = rig.ledger();
        assert_eq!(home_rows::open_pushes(&open).unwrap(), place::MAX_OPEN);
    }
    rig.stop().await;
}

/// The actor has the occurrence, and the main Store does not know it yet.
#[tokio::test]
async fn an_occurrence_taken_twice_is_pushed_once() {
    let mut rig = Rig::new(true).await;
    rig.enroll("phone", false).await;
    rig.occur("ask-1", Category::Input, 0).await;
    let intent = rig
        .store()
        .due_intents(now_ms(), 1)
        .await
        .unwrap()
        .remove(0);
    let Place::Home(home) = &*rig.place() else {
        panic!("not moved")
    };
    let audience = vec![endpoint_sha256(&rig.endpoint("phone"))];
    home.take(intent, audience, now_ms()).await.unwrap();
    rig.enroll("late", false).await;
    assert_eq!(rig.pass(&[], 0).await, ["phone ask-1 high"]);
    assert!(rig.pass(&[], 30 * MINUTE).await.is_empty());
    assert_eq!(rig.deliveries().await, ["ask-1 phone sent 0"]);
    rig.stop().await;
}

#[tokio::test]
async fn the_switch_moves_pending_deliveries_with_their_attempts_once() {
    let mut rig = Rig::new(false).await;
    rig.enroll("phone", false).await;
    rig.enroll("tablet", true).await;
    rig.occur("ask-1", Category::Input, 0).await;
    rig.pass(&[Status(201), Status(503)], 0).await;
    rig.occur("ask-2", Category::Input, 0).await;
    rig.pass(&[Silence, Silence], 0).await;
    let before = rig.deliveries().await;
    let pending: Vec<_> = before
        .iter()
        .filter(|row| row.contains("pending"))
        .cloned()
        .collect();
    assert_eq!(pending.len(), 3, "{before:?}");
    assert!(pending.iter().all(|row| row.ends_with(" 1")));
    // Not taken yet: it stays in the outbox and is found there.
    rig.occur("fail-1", Category::Failure, 0).await;
    rig.stop().await;

    // This release does not move by itself.
    rig.start(false).await;
    assert!(!rig.is_moved());
    rig.stop().await;

    for _ in 0..2 {
        rig.start(true).await;
        assert!(rig.is_moved());
        assert_eq!(rig.deliveries().await, pending);
        assert_eq!((rows(&rig, "intents"), rows(&rig, "moved")), (2, 1));
        rig.stop().await;
    }
    rig.start(false).await;
    let arrived = rig.pass(&[], 10 * MINUTE).await;
    assert_eq!(arrived.len(), 4, "{arrived:?}");
    let now = rig.deliveries().await;
    assert!(now.iter().all(|row| row.contains(" sent ")), "{now:?}");
    assert_eq!(now.iter().filter(|row| row.ends_with(" 1")).count(), 3);
    assert!(rig.pass(&[], 30 * MINUTE).await.is_empty());

    // After their retention the ledger forgets them.
    let Place::Home(home) = &*rig.place() else {
        panic!("not moved")
    };
    home.prune(now_ms()).await.unwrap();
    assert_eq!(rows(&rig, "intents"), 3);
    home.prune(now_ms() + RETENTION_MS + 30 * MINUTE)
        .await
        .unwrap();
    assert_eq!((rows(&rig, "intents"), rows(&rig, "deliveries")), (0, 0));
    rig.stop().await;
}

#[tokio::test]
async fn nothing_moves_without_the_floor() {
    let mut rig = Rig::new(false).await;
    let floor = rig.dir().join("floor.json");
    for text in ["", r#"{"schema":1,"readerSchema":3}"#] {
        std::fs::write(&floor, text).unwrap();
        let (home, _) = rig.home.as_ref().unwrap();
        let ledger = home.service.ledger().await.unwrap();
        let refused = rig
            .store()
            .move_notifications_for_test(&ledger, &floor)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("rollback_release_unverified"));
        assert!(!ledger.read(home_rows::moved).unwrap());
    }
    rig.stop().await;
}

/// `notifications.delivery` stops a push that was already decided.
#[tokio::test]
async fn the_switch_off_holds_a_decided_push() {
    let mut rig = Rig::new(true).await;
    rig.enroll("phone", false).await;
    rig.occur("ask-1", Category::Input, 0).await;
    let set = |on: bool| {
        let text = format!("schema = 1\n[notifications]\ndelivery = {on}\n");
        let report = crate::config::check_text(crate::config::Scope::Service, &text, None);
        assert!(report.is_valid());
        let _ = rig.state().service_config.reload(&report);
    };
    set(false);
    assert!(rig.pass(&[], 0).await.is_empty());
    assert_eq!(rig.deliveries().await, ["ask-1 phone pending 0"]);
    set(true);
    assert_eq!(rig.pass(&[], 0).await, ["phone ask-1 high"]);
    rig.stop().await;
}
