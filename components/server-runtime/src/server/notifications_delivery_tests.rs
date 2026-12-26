//! What one delivery pass sends and records, against a push service that
//! answers as told. The same expectations hold wherever deliveries are kept.
use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::AtomicBool;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
use crate::ledger_format::{ACKNOWLEDGEMENTS, NOTIFICATIONS};
use crate::server::{
    capability_exposure::test_support::{Fixture, OWNER_ID},
    home_admission_http::startup::OpenedHomeAdmission,
    peer_notices::tests::fixture,
    principal::{
        self,
        tests::{open, state as home_state},
    },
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
    /// Accept the message after a moment.
    Late,
}
use Answer::{Hang, Late, RetryAfter, Silence, Status};

/// Device, topic and urgency of each push that arrived in full.
type Arrived = Vec<(String, String, String)>;

struct PushService {
    address: std::net::SocketAddr,
    answers: Arc<Mutex<VecDeque<Answer>>>,
    arrived: Arc<Mutex<Arrived>>,
    /// Without told answers, each push has its own.
    varied: Arc<AtomicBool>,
}

/// What the host writes once it refuses every reader older than `reader`.
fn floor_text(reader: u32) -> String {
    format!(r#"{{"schema":1,"readerSchema":{reader}}}"#)
}

/// Some pushes are accepted at once, some later, some never. The answer does
/// not depend on what else is sent.
fn varied(push: &(String, String, String), earlier: usize) -> Answer {
    let kind: usize = push.0.bytes().chain(push.1.bytes()).map(usize::from).sum();
    match (kind % 11, earlier) {
        (0, _) => Status(400),
        (1, _) | (2 | 3, 0) => Status(503),
        (4, 0 | 1) => Silence,
        _ => Status(201),
    }
}

impl PushService {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = Self {
            address: listener.local_addr().unwrap(),
            answers: Arc::default(),
            arrived: Arc::default(),
            varied: Arc::default(),
        };
        let (answers, arrived) = (service.answers.clone(), service.arrived.clone());
        let vary = service.varied.clone();
        tokio::spawn(async move {
            let mut hanging = Vec::new();
            while let Ok((mut stream, _)) = listener.accept().await {
                let push = read_push(&mut stream).await;
                let earlier = arrived
                    .lock()
                    .iter()
                    .filter(|other| **other == push)
                    .count();
                let own = if vary.load(Ordering::Relaxed) {
                    varied(&push, earlier)
                } else {
                    Status(201)
                };
                arrived.lock().push(push);
                let answer = answers.lock().pop_front().unwrap_or(own);
                let (status, more) = match answer {
                    Status(status) => (status, String::new()),
                    RetryAfter(seconds) => (429, format!("retry-after: {seconds}\r\n")),
                    Silence => continue,
                    Late => {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        (201, String::new())
                    }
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

    /// Start a Home and delivery like a Controller. With `switch` a person then
    /// moves the deliveries, with a later release.
    async fn start(&mut self, switch: bool) {
        // An effect that the last stop cut off still records that, beside the
        // runtime, and holds the ledger until then.
        if let Ok(lease) = std::fs::File::open(home_state(self.dir())) {
            for _ in 0..500 {
                if lease.try_lock().is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let home = open(self.dir()).await;
        if switch {
            connect(self.state(), Some(&home.service)).await;
            self.move_to(&home).await.unwrap();
        } else {
            connect(self.state(), Some(&home.service)).await;
        }
        let (stop, stopped) = watch::channel(false);
        let handlers = handlers(Default::default(), self.state());
        home.service.start_actors(handlers, stopped).await;
        self.home = Some((home, stop));
    }

    async fn move_to(&self, home: &OpenedHomeAdmission) -> anyhow::Result<()> {
        let floor = self.dir().join("floor.json");
        std::fs::write(&floor, floor_text(NOTIFICATIONS)).unwrap();
        let ledger = home.service.ledger().await.unwrap();
        let (deliveries, store) = (&self.state().notifications.deliveries, self.store());
        let moving = store.move_notifications_for_test(&ledger, &floor);
        deliveries.move_there(store, &home.service, moving).await
    }

    /// End the process's Home while a push may be on its way.
    async fn stop(&mut self) {
        let (home, stop) = self.home.take().unwrap();
        stop.send_replace(true);
        self.state()
            .notifications
            .deliveries
            .place
            .send_replace(None);
        COUNTERS.place.store(0, Ordering::Relaxed);
        home.shutdown().await.unwrap();
        let runtime = Arc::downgrade(&home.runtime().unwrap());
        drop(home);
        while runtime.strong_count() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn place(&self) -> Arc<Place> {
        self.state()
            .notifications
            .deliveries
            .place
            .borrow()
            .clone()
            .unwrap()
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

    /// Pass until nothing waits.
    async fn drain(&self) {
        for _ in 0..200 {
            self.tick(10 * MINUTE).await;
            if self.is_moved() {
                self.settled().await;
            }
            let rows = self.deliveries().await;
            if !rows.iter().any(|row| row.contains(" pending ")) {
                return;
            }
        }
        panic!("deliveries still wait");
    }

    async fn expire(&self, key: &str) {
        let (db, table) = if self.is_moved() {
            (self.ledger(), "core_notifications_intents")
        } else {
            let path = self.dir().join("capabilities.sqlite");
            let db = crate::actor_ledger::Connection::open(path).unwrap();
            (db, "notification_intents")
        };
        let query = format!("UPDATE {table} SET expires_at_ms=1 WHERE dedupe_key=?");
        assert_eq!(db.execute(&query, [key]).unwrap(), 1);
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

/// What a start does with the acknowledgements, with or without its Home.
async fn start_acknowledgements(rig: &Rig, with_home: bool) {
    let home = with_home.then(|| home_state(rig.dir()));
    rig.store().locate_acknowledgements(home).await.unwrap();
    let service = &rig.home.as_ref().unwrap().0.service;
    let store = rig.state().store.as_ref();
    principal::connect_acknowledgements(store, with_home.then_some(service)).await;
}

/// The move of a later release.
async fn move_acknowledgements(rig: &Rig, reader: u32) -> anyhow::Result<()> {
    let floor = rig.dir().join("floor.json");
    std::fs::write(&floor, floor_text(reader)).unwrap();
    let service = &rig.home.as_ref().unwrap().0.service;
    let ledger = service.ledger().await.unwrap();
    rig.store()
        .move_acknowledgements_for_test(&home_state(rig.dir()), &ledger, &floor)
        .await
}

fn seen_in_ledger(rig: &Rig) -> i64 {
    let query = "SELECT count(*) FROM core_acknowledgements_seen";
    rig.ledger().query_row(query, [], |row| row.get(0)).unwrap()
}

#[tokio::test]
async fn acknowledgements_answer_alike_in_the_ledger() {
    let mut rig = Rig::new(false).await;
    start_acknowledgements(&rig, true).await;
    move_acknowledgements(&rig, ACKNOWLEDGEMENTS).await.unwrap();
    super::tests::acknowledgement_contract(rig.store(), OWNER_ID, "s").await;
    assert_eq!(seen_in_ledger(&rig), 3);
    rig.stop().await;
}

/// A failure that was seen before the move, or after it, is not pushed again,
/// and never reported from the rows a move left behind.
#[tokio::test]
async fn what_was_seen_stays_seen_when_acknowledgements_move() {
    let mut rig = Rig::new(false).await;
    rig.enroll("phone", false).await;
    let see = async |rig: &Rig, task: &str| {
        let store = rig.store();
        store.acknowledge_task(OWNER_ID, "s", task, "1", 1).await
    };
    let seen = async |rig: &Rig, task: &str| {
        let store = rig.store();
        store.task_acknowledged(OWNER_ID, "s", task, "1").await
    };
    see(&rig, "task:fail-1").await.unwrap();

    // Neither this release nor a host without the floor moves anything.
    start_acknowledgements(&rig, true).await;
    let refused = move_acknowledgements(&rig, ACKNOWLEDGEMENTS - 1)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("rollback_release_unverified"));
    let tables = "SELECT count(*) FROM sqlite_schema WHERE name LIKE 'core_acknowledgements%'";
    let tables: i64 = rig
        .ledger()
        .query_row(tables, [], |row| row.get(0))
        .unwrap();
    assert_eq!(tables, 0);
    assert!(seen(&rig, "task:fail-1").await.unwrap());

    move_acknowledgements(&rig, ACKNOWLEDGEMENTS).await.unwrap();
    see(&rig, "task:fail-2").await.unwrap();
    for id in ["fail-1", "fail-2", "fail-3"] {
        rig.occur(id, Category::Failure, 0).await;
    }
    assert_eq!(rig.pass(&[], 0).await.len(), 1);
    assert_eq!(rig.deliveries().await, ["fail-3 phone sent 0"]);

    // A later start of this release finds them, one without a Home refuses.
    start_acknowledgements(&rig, true).await;
    assert!(seen(&rig, "task:fail-2").await.unwrap());
    start_acknowledgements(&rig, false).await;
    assert!(seen(&rig, "task:fail-1").await.is_err());
    assert!(see(&rig, "task:fail-4").await.is_err());

    // They go away with their session.
    start_acknowledgements(&rig, true).await;
    rig.store().delete_session("s").await.unwrap();
    rig.store()
        .forget_acknowledgements_of_purged_sessions()
        .await
        .unwrap();
    assert_eq!(seen_in_ledger(&rig), 2);
    assert_eq!(rig.store().purge_deleted(-1).await.unwrap(), 1);
    // Without the note of the purge, the main Store could be an older copy.
    let hide = "UPDATE session_purges SET session_id='other'";
    rig.store().execute_for_test(hide).await.unwrap();
    rig.store()
        .forget_acknowledgements_of_purged_sessions()
        .await
        .unwrap();
    assert_eq!(seen_in_ledger(&rig), 2);
    let show = "UPDATE session_purges SET session_id='s'";
    rig.store().execute_for_test(show).await.unwrap();
    rig.store()
        .forget_acknowledgements_of_purged_sessions()
        .await
        .unwrap();
    assert_eq!(seen_in_ledger(&rig), 0);
    rig.stop().await;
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

/// An orderly stop waits for a push on its way.
#[tokio::test]
async fn a_push_that_ends_during_a_stop_is_not_repeated() {
    let mut rig = Rig::new(true).await;
    rig.enroll("phone", false).await;
    rig.occur("ask-1", Category::Input, 0).await;
    rig.push.answers.lock().push_back(Late);
    rig.tick(0).await;
    while rig.push.arrived.lock().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.stop().await;
    rig.push.arrived.lock().clear();

    // Its actor takes the report at the next start.
    rig.start(false).await;
    rig.settled().await;
    assert_eq!(rig.deliveries().await, ["ask-1 phone sent 0"]);
    assert!(rig.pass(&[], 30 * MINUTE).await.is_empty());
    rig.stop().await;
}

/// A report that the actor cannot take is parked. It must not use up a place.
#[tokio::test]
async fn a_reported_push_needs_no_place() {
    let mut rig = Rig::new(true).await;
    rig.enroll("phone", false).await;
    rig.occur("ask-1", Category::Input, 0).await;
    rig.push.answers.lock().push_back(Hang);
    rig.tick(0).await;
    assert_eq!(home_rows::open_pushes(&rig.ledger()).unwrap(), 1);
    rig.stop().await;

    let db = rig.ledger();
    let push: String = db
        .query_row(
            "SELECT push FROM core_notifications_deliveries WHERE push IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    db.execute(
        "INSERT INTO effect_schedule(effect_id,reported) VALUES(?,1)
         ON CONFLICT(effect_id) DO UPDATE SET reported=1",
        [&push],
    )
    .unwrap();
    assert_eq!(home_rows::open_pushes(&db).unwrap(), 0);
    let claimed = home_rows::claimed(&db, &push).unwrap();
    assert_eq!(claimed.len(), 1, "its delivery stays claimed");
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

/// A person moves them while the task that delivers runs.
#[tokio::test]
async fn a_move_between_two_passes_sends_each_push_once() {
    let mut rig = Rig::new(false).await;
    rig.enroll("phone", false).await;
    let (stop, stopped) = watch::channel(false);
    let running = tokio::spawn(run(Arc::clone(rig.state()), stopped));
    let arrived = async |count: usize| {
        while rig.push.arrived.lock().len() < count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    // The first pass is still sending when the move is asked for.
    rig.push.answers.lock().extend([Late, Late, Late]);
    for number in 0..3 {
        let key = format!("ask-{number}");
        rig.occur(&key, Category::Input, 0).await;
    }
    arrived(1).await;
    let (home, _) = rig.home.as_ref().unwrap();
    rig.move_to(home).await.unwrap();
    assert!(rig.is_moved());
    rig.occur("ask-3", Category::Input, 0).await;
    arrived(4).await;
    rig.settled().await;
    // Two more passes find nothing.
    tokio::time::sleep(TICK * 5 / 2).await;
    let mut topics: Vec<_> = rig.push.arrived.lock().clone();
    topics.sort_unstable();
    topics.dedup();
    assert_eq!((topics.len(), rig.push.arrived.lock().len()), (4, 4));
    stop.send_replace(true);
    running.await.unwrap();
    rig.stop().await;
}

#[tokio::test]
async fn nothing_moves_without_the_floor() {
    let mut rig = Rig::new(false).await;
    let floor = rig.dir().join("floor.json");
    for text in [String::new(), floor_text(NOTIFICATIONS - 1)] {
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

/// Once the deliveries have moved, a start that cannot ask the ledger sends
/// nothing. What stayed in the main Store was sent since.
#[tokio::test]
async fn without_its_ledger_a_moved_store_delivers_nothing() {
    let mut rig = Rig::new(false).await;
    rig.enroll("phone", false).await;
    rig.occur("ask-1", Category::Input, 0).await;
    rig.pass(&[Status(503)], 0).await;
    rig.stop().await;

    connect(rig.state(), None).await;
    assert!(!rig.is_moved(), "nothing has moved yet");
    rig.state()
        .notifications
        .deliveries
        .place
        .send_replace(None);

    rig.start(true).await;
    assert_eq!(rig.pass(&[], 10 * MINUTE).await, ["phone ask-1 high"]);
    rig.stop().await;
    connect(rig.state(), None).await;
    assert!(
        rig.state()
            .notifications
            .deliveries
            .place
            .borrow()
            .is_none()
    );
    let place = COUNTERS.prometheus();
    assert!(place.contains("notification_place 0\n"), "{place}");

    rig.start(false).await;
    assert!(rig.is_moved());
    assert!(rig.pass(&[], 30 * MINUTE).await.is_empty());
    rig.stop().await;
}

/// A new ledger, or one from before the move, does not have the deliveries either.
/// That says nothing about the rows of the main Store: they were perhaps sent.
#[tokio::test]
async fn another_ledger_in_the_place_of_its_own_delivers_nothing() {
    let mut rig = Rig::new(false).await;
    rig.enroll("phone", false).await;
    rig.occur("ask-1", Category::Input, 0).await;
    rig.pass(&[Status(503)], 0).await;
    rig.stop().await;
    let (home, own) = (home_state(rig.dir()), rig.dir().join("own"));
    let older = rig.dir().join("older");
    copy_dir(&home, &older);

    rig.start(true).await;
    assert_eq!(rig.pass(&[], 10 * MINUTE).await, ["phone ask-1 high"]);
    rig.stop().await;
    std::fs::rename(&home, &own).unwrap();
    let sent = rig.push.arrived.lock().len();
    for (why, other) in [("a new one", None), ("an older one", Some(&older))] {
        if let Some(other) = other {
            copy_dir(other, &home);
        }
        // The second start finds what the first one left.
        for _ in 0..2 {
            rig.start(false).await;
            let place = rig.state().notifications.deliveries.domain_place();
            assert_eq!(place, crate::store::DomainPlace::Unreadable, "{why}");
            // The old rows do not go into it either.
            let (opened, _) = rig.home.as_ref().unwrap();
            assert!(rig.move_to(opened).await.is_err(), "{why}");
            let there = opened.service.ledger().await.unwrap().read(|db| {
                let query = "SELECT EXISTS(SELECT 1 FROM sqlite_schema
                    WHERE name='core_notifications_deliveries')";
                if !db.query_row(query, [], |row| row.get::<_, bool>(0))? {
                    return Ok(0);
                }
                let query = "SELECT count(*) FROM core_notifications_deliveries";
                Ok(db.query_row(query, [], |row| row.get::<_, i64>(0))?)
            });
            assert_eq!(there.unwrap(), 0, "{why}");
            rig.stop().await;
        }
        assert_eq!(rig.push.arrived.lock().len(), sent, "{why}");
        std::fs::remove_dir_all(&home).unwrap();
    }

    // Its own ledger comes back, and nothing is pushed twice.
    std::fs::rename(&own, &home).unwrap();
    rig.start(false).await;
    assert!(rig.is_moved());
    assert!(rig.pass(&[], 30 * MINUTE).await.is_empty());
    rig.stop().await;
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir(to).unwrap();
    // A Home opens only with the private modes of its directories.
    std::fs::set_permissions(to, std::fs::metadata(from).unwrap().permissions()).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// A move that failed leaves the deliveries where they are.
#[tokio::test]
async fn a_refused_move_does_not_stop_delivery() {
    let mut rig = Rig::new(false).await;
    rig.store().note_notifications_moving().await.unwrap();
    rig.stop().await;
    rig.start(false).await;
    assert!(!rig.is_moved());
    assert!(!rig.store().notifications_may_have_moved().await.unwrap());
    rig.stop().await;
}

#[tokio::test]
async fn late_expired_and_repeated_pushes_are_counted() {
    for moved in [false, true] {
        let mut rig = Rig::new(moved).await;
        rig.enroll("phone", false).await;
        let late = async |rig: &Rig, on, ahead| {
            let now = now_ms() + ahead;
            let place = rig.place();
            measure(rig.store(), &place, on, now).await.unwrap();
            COUNTERS.overdue_seconds.load(Ordering::Relaxed)
        };
        assert_eq!(late(&rig, true, 0).await, 0);
        // In the outbox, and then as a delivery that waits for its retry.
        rig.occur("fail-1", Category::Failure, 20 * MINUTE).await;
        assert!((1_200..1_260).contains(&late(&rig, true, 0).await));
        rig.pass(&[Status(503)], 0).await;
        assert_eq!(late(&rig, true, 0).await, 0);
        assert!((500..=600).contains(&late(&rig, true, 10 * MINUTE).await));
        assert_eq!(late(&rig, false, 10 * MINUTE).await, 0);

        // Its time ends before the retry.
        let expired = COUNTERS.expired.load(Ordering::Relaxed);
        rig.expire("fail-1").await;
        assert!(rig.pass(&[], 10 * MINUTE).await.is_empty());
        assert_eq!(rig.deliveries().await, ["fail-1 phone dropped 1"]);
        assert_eq!(COUNTERS.expired.load(Ordering::Relaxed), expired + 1);
        assert_eq!(late(&rig, true, 30 * MINUTE).await, 0);
        rig.stop().await;
    }

    assert_eq!(COUNTERS.repeated.load(Ordering::Relaxed), 0);
    let mut rig = Rig::new(true).await;
    rig.enroll("phone", false).await;
    rig.occur("ask-1", Category::Input, 0).await;
    rig.push.answers.lock().push_back(Hang);
    rig.tick(0).await;
    while rig.push.arrived.lock().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.stop().await;
    rig.start(false).await;
    rig.settled().await;
    assert_eq!(COUNTERS.repeated.load(Ordering::Relaxed), 1);
    rig.stop().await;
}

/// An occurrence of a run: key, session, category, destination, marker and
/// when it was due.
type Recorded = (String, String, String, String, String, i64);

/// Occurrences like those of a day, or the ones recorded in a file.
fn recorded() -> Vec<Recorded> {
    let file = std::env::var("MATRIX_NOTIFICATION_REPLAY").unwrap_or_default();
    if !file.is_empty() {
        return serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    }
    let one = |index: i64| {
        let (kind, category) = [
            ("exec", "completion"),
            ("replay", "input"),
            ("incident", "failure"),
        ][usize::try_from(index % 3).unwrap()];
        (
            format!("{kind}:{index}"),
            format!("s{}", index % 4),
            category.to_owned(),
            format!("call:{index}"),
            "1".to_owned(),
            index * 2 * MINUTE,
        )
    };
    (0..45).map(one).collect()
}

/// Both places send the same pushes for the same occurrences and end with the
/// same rows, also when the switch falls between two attempts.
#[tokio::test]
async fn a_replay_is_delivered_alike_in_both_places() {
    let recorded = recorded();
    let mut windows: Vec<Vec<&Recorded>> = Vec::new();
    for row in &recorded {
        match windows.last_mut() {
            Some(window) if row.5 - window[0].5 < 10 * MINUTE => window.push(row),
            _ => windows.push(vec![row]),
        }
    }
    let mut results = Vec::new();
    for (from_start, switch) in [
        (false, None),
        (true, None),
        (false, Some(windows.len() / 2)),
    ] {
        let mut rig = Rig::new(from_start).await;
        rig.push.varied.store(true, Ordering::Relaxed);
        rig.enroll("phone", false).await;
        rig.enroll("tablet", true).await;
        let sessions: BTreeSet<&str> = recorded.iter().map(|row| row.1.as_str()).collect();
        for session in sessions {
            rig.fixture.add(session, "codex", false).await;
        }
        let mut left = Vec::new();
        for (index, window) in windows.iter().enumerate() {
            for (key, session, category, destination, marker, _) in window {
                let occurrence = Occurrence {
                    session_id: session.clone(),
                    dedupe_key: key.clone(),
                    category: Category::parse(category).unwrap(),
                    destination: destination.clone(),
                    marker: marker.clone(),
                };
                let at = now_ms() - occurrence.category.delay_ms();
                let store = rig.store();
                store.record_occurrence(&occurrence, at).await.unwrap();
            }
            if switch == Some(index) {
                rig.tick(0).await;
                let before = rig.deliveries().await;
                left = before
                    .into_iter()
                    .filter(|row| !row.contains(" pending "))
                    .collect();
                rig.stop().await;
                rig.start(true).await;
                assert!(rig.is_moved());
            }
            rig.drain().await;
        }
        let mut rows = rig.deliveries().await;
        rows.extend(left);
        rows.sort();
        let mut pushes = std::mem::take(&mut *rig.push.arrived.lock());
        pushes.sort();
        results.push((pushes, rows));
        rig.stop().await;
    }
    let (pushes, rows) = &results[0];
    println!(
        "{} occurrences, {} deliveries, {} pushes",
        recorded.len(),
        rows.len(),
        pushes.len()
    );
    assert!(pushes.len() >= recorded.len() / 2);
    assert_eq!(results[0], results[1]);
    assert_eq!(results[0], results[2]);
}
