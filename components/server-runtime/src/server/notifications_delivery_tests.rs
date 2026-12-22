//! What one delivery pass sends and records, against a push service that
//! answers as told. The same expectations hold wherever deliveries are kept.
use std::collections::VecDeque;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
use crate::server::{
    capability_exposure::test_support::{Fixture, OWNER_ID},
    peer_notices::tests::fixture,
};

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
}
use Answer::{RetryAfter, Silence, Status};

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
            while let Ok((mut stream, _)) = listener.accept().await {
                let push = read_push(&mut stream).await;
                arrived.lock().push(push);
                let answer = answers.lock().pop_front().unwrap_or(Status(201));
                let (status, more) = match answer {
                    Status(status) => (status, String::new()),
                    RetryAfter(seconds) => (429, format!("retry-after: {seconds}\r\n")),
                    Silence => continue,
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
}

impl Rig {
    async fn new() -> Self {
        let fixture = fixture().await;
        fixture.add("s", "codex", false).await;
        Self {
            fixture,
            push: PushService::start().await,
        }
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
        tick(self.state(), self.store(), now_ms() + ahead)
            .await
            .unwrap();
        assert!(self.push.answers.lock().is_empty(), "too few pushes");
        let mut arrived: Vec<String> = std::mem::take(&mut *self.push.arrived.lock())
            .into_iter()
            .map(|(device, topic, urgency)| format!("{device} {} {urgency}", self.name(&topic)))
            .collect();
        arrived.sort();
        arrived
    }

    fn name(&self, topic: &str) -> String {
        let input = |key: &str| format!("cowboy-input-{}", &endpoint_sha256(key)[..16]);
        let tags = [
            ("failures", "cowboy-s-failure".to_owned()),
            ("completions", "cowboy-s-completion".to_owned()),
            ("ask-1", input("ask-1")),
            ("ask-2", input("ask-2")),
        ];
        let found = tags.iter().find(|(_, tag)| push_topic(tag) == topic);
        found
            .unwrap_or_else(|| panic!("unknown topic {topic}"))
            .0
            .to_owned()
    }

    /// Every delivery as `key device state attempts`.
    async fn deliveries(&self) -> Vec<String> {
        let path = self.fixture._root.path().join("capabilities.sqlite");
        let db = crate::actor_ledger::Connection::open(path).unwrap();
        let mut query = db
            .prepare(
                "SELECT dedupe_key,endpoint_sha256,state,attempts FROM notification_deliveries",
            )
            .unwrap();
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
    let rig = Rig::new().await;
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
}

/// At least once: an answer that never came is repeated like a refusal, under
/// the same topic, so that the device replaces the first banner.
#[tokio::test]
async fn a_push_is_repeated_until_it_is_accepted() {
    let rig = Rig::new().await;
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
}

#[tokio::test]
async fn attempts_end_and_retry_after_is_honored() {
    let rig = Rig::new().await;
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
}

#[tokio::test]
async fn a_refusal_and_a_gone_device_are_final() {
    let rig = Rig::new().await;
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
}

/// Each attempt asks again whether the push is still wanted.
#[tokio::test]
async fn what_was_seen_or_removed_meanwhile_is_not_pushed_again() {
    let rig = Rig::new().await;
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
}

#[tokio::test]
async fn presence_defers_tasks_without_an_attempt_and_never_input() {
    let rig = Rig::new().await;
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
}
