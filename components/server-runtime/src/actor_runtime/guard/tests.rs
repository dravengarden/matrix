//! The receiver is a fake. Nothing leaves the test.
use std::sync::mpsc;

use futures::future::BoxFuture;
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::account_controls::test_home,
};

/// A session that must never be seen outside.
const SESSION: &str = "sess-secret";

#[derive(Clone, Copy)]
enum Does {
    Says(Answer),
    /// It takes the alarm, and its answer is lost.
    TakesAndHangs,
}

const UNREACHABLE: Does = Does::Says(Answer::Retry(NotNow::Unreachable));

#[derive(Default)]
pub(in crate::actor_runtime) struct Fake {
    /// Once it is empty, everything is accepted.
    script: Mutex<VecDeque<Does>>,
    /// Every alarm that was offered.
    got: Mutex<Vec<Value>>,
}

impl Fake {
    fn new(script: impl IntoIterator<Item = Does>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into_iter().collect()),
            got: Mutex::default(),
        })
    }

    pub(in crate::actor_runtime) fn got(&self) -> Vec<Value> {
        self.got.lock().clone()
    }

    fn ids(&self) -> Vec<Value> {
        self.got().iter().map(|alarm| alarm["id"].clone()).collect()
    }
}

impl Receiver for Fake {
    fn deliver<'a>(&'a self, alarm: &'a Alarm) -> BoxFuture<'a, Answer> {
        Box::pin(async move {
            self.got.lock().push(serde_json::to_value(alarm).unwrap());
            let next = self.script.lock().pop_front();
            match next.unwrap_or(Does::Says(Answer::Accepted)) {
                Does::Says(answer) => answer,
                Does::TakesAndHangs => std::future::pending().await,
            }
        })
    }
}

struct Home {
    ledger: Ledger,
    _dir: tempfile::TempDir,
}

/// An alarm of the messages between a session and its notices.
fn row() -> OwedAlarm {
    OwedAlarm {
        id: 0,
        reason: "lane".into(),
        operation: "notices>session".into(),
        session_id: Some(SESSION.into()),
        count: 600,
        pending: 14,
        held_at_ms: 1_766_600_000_000,
        enforced: true,
        waits: true,
        ended_at_ms: None,
    }
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let writer = HomeWriter::open(dir.path(), 10, 1 << 20, Startup::Live, evidence).unwrap();
        Self {
            ledger: Ledger::start(writer),
            _dir: dir,
        }
    }

    fn raise(&self, row: &OwedAlarm) -> i64 {
        let row = row.clone();
        self.ledger
            .write(WriteClass::Control, move |home| home.raise_alarm(&row))
            .unwrap()
    }

    /// The writer answers first and notes after that that it has written.
    async fn noted(&self) {
        let noted = async {
            while !self.ledger.has_written() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        tokio::time::timeout(LIMIT, noted).await.unwrap();
    }

    fn owed(&self) -> Vec<i64> {
        let owed = self.ledger.read(|db| owed_alarms(db, OWED)).unwrap();
        owed.iter().map(|alarm| alarm.id).collect()
    }

    /// The task as a start of the process makes it.
    fn teller(&self, fake: &Arc<Fake>) -> Teller {
        let receiver: Arc<dyn Receiver> = fake.clone();
        Teller::new(self.ledger.clone(), Some(receiver), "home-1", nowhere())
    }

    fn watchdog(&self, fake: &Arc<Fake>) -> Watchdog {
        let receiver: Arc<dyn Receiver> = fake.clone();
        Watchdog {
            stuck: Duration::from_millis(50),
            ..Watchdog::new(self.ledger.clone(), Some(receiver), "home-1", nowhere())
        }
    }

    /// The writer does nothing until the sender is dropped.
    fn block(&self) -> mpsc::Sender<()> {
        let (go, wait) = mpsc::channel::<()>();
        let (begun, begins) = mpsc::channel();
        let ledger = self.ledger.clone();
        std::thread::spawn(move || {
            ledger.write(WriteClass::Control, move |_| {
                begun.send(()).ok();
                wait.recv().ok();
                Ok(())
            })
        });
        begins.recv().unwrap();
        go
    }
}

fn nowhere() -> Incidents {
    Incidents {
        store: None,
        server: Handle::current(),
    }
}

async fn marked(teller: &mut Teller, now: Instant) {
    while !teller.unmarked.is_empty() {
        teller.mark(now).await;
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn an_alarm_is_handed_over_once_and_says_no_name() {
    let (home, fake) = (Home::new(), Fake::new([]));
    home.raise(&row());
    let mut teller = home.teller(&fake);
    let now = Instant::now();
    teller.pass(now).await;
    marked(&mut teller, now).await;
    teller.pass(now + HOUR).await;
    assert!(home.owed().is_empty());
    let got = fake.got();
    assert_eq!(got.len(), 1);
    let mut alarm = got[0].clone();
    assert!(!alarm.to_string().contains(SESSION));
    for id in ["id", "incident"] {
        let id = alarm.as_object_mut().unwrap().remove(id).unwrap();
        assert!(uuid::Uuid::parse_str(id.as_str().unwrap()).is_ok());
    }
    assert_eq!(
        alarm,
        json!({
            "v": 1, "home": "home-1", "priority": "P2", "kind": "work_held",
            "state": "opened", "target": {"type": "session", "alias": "1"},
            "reason": "lane", "work": "waits", "counts": {"pending": 14},
            "opened_at": "2025-12-24T18:13:20.000Z", "at": "2025-12-24T18:13:20.000Z",
        })
    );
}

#[test]
fn the_priority_says_whether_someone_has_to_act() {
    let of = |reason: &str, enforced, waits| {
        let row = OwedAlarm {
            reason: reason.into(),
            enforced,
            waits,
            ..row()
        };
        let alarm = Alarm::of(&row, "home-1");
        (alarm.priority, serde_json::to_value(alarm.work).unwrap())
    };
    assert_eq!(of("home", true, false), (Priority::P1, json!("slowed")));
    assert_eq!(of("lane", true, true), (Priority::P2, json!("waits")));
    assert_eq!(of("lane", true, false), (Priority::P3, json!("slowed")));
    for reason in ["new_actors", "prompts", "attempts", "failed_turns"] {
        assert_eq!(of(reason, true, true), (Priority::P2, json!("waits")));
    }
    for reason in ["home", "lane", "prompts"] {
        assert_eq!(of(reason, false, true), (Priority::P3, json!("counted")));
    }
}

#[tokio::test]
async fn an_alarm_is_offered_until_it_is_accepted_and_not_in_a_burst() {
    let (home, fake) = (Home::new(), Fake::new([UNREACHABLE; 9]));
    home.raise(&row());
    home.raise(&row());
    let mut teller = home.teller(&fake);
    let mut now = Instant::now();
    let mut waits = Vec::new();
    while !home.owed().is_empty() {
        let before = fake.got().len();
        teller.pass(now).await;
        marked(&mut teller, now).await;
        match &teller.again {
            Some(again) => {
                assert_eq!(fake.got().len(), before + 1, "one try, then a pause");
                teller.pass(again.at - Duration::from_millis(1)).await;
                assert_eq!(fake.got().len(), before + 1, "not before its time");
                waits.push(again_in(&teller, now));
                now = teller.again.as_ref().unwrap().at;
            }
            None => assert!(home.owed().is_empty()),
        }
    }
    assert_eq!(waits, [5, 10, 20, 40, 80, 160, 300, 300, 300]);
    assert_eq!(fake.got().len(), 11);
}

fn again_in(teller: &Teller, now: Instant) -> u64 {
    (teller.again.as_ref().unwrap().at - now).as_secs()
}

#[tokio::test]
async fn a_restart_offers_it_again_with_the_same_id() {
    let (home, fake) = (Home::new(), Fake::new([UNREACHABLE]));
    home.raise(&row());
    home.teller(&fake).pass(Instant::now()).await;
    assert_eq!(home.owed().len(), 1);

    // It is accepted, and the process dies before the ledger knows.
    let go = home.block();
    let mut teller = home.teller(&fake);
    let now = Instant::now();
    teller.pass(now).await;
    teller.pass(now + HOUR).await;
    assert_eq!(fake.got().len(), 2, "only the mark is tried again");
    teller.marking.take().unwrap().1.abort();
    drop(teller);
    drop(go);
    // The abandoned mark may have been stored; take it back, as if it was not.
    home.ledger
        .write(WriteClass::Control, |home| home.forget_alarms_told())
        .unwrap();

    let mut teller = home.teller(&fake);
    teller.pass(now).await;
    marked(&mut teller, now).await;
    assert!(home.owed().is_empty());
    let ids = fake.ids();
    assert_eq!(ids.len(), 3);
    assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
}

#[tokio::test(start_paused = true)]
async fn a_lost_answer_is_not_an_acceptance() {
    let fake = Fake::new([Does::TakesAndHangs]);
    let alarm = Alarm::of(&row(), "home-1");
    assert_eq!(
        offer(fake.as_ref(), &alarm).await,
        Answer::Retry(NotNow::Timeout)
    );
}

#[tokio::test]
async fn a_rejected_alarm_stays_and_does_not_hold_the_others_up() {
    let bad = Does::Says(Answer::Rejected(Never::Invalid));
    let (home, fake) = (Home::new(), Fake::new([bad]));
    let first = home.raise(&row());
    home.raise(&row());
    let mut teller = home.teller(&fake);
    let now = Instant::now();
    teller.pass(now).await;
    marked(&mut teller, now).await;
    assert_eq!(home.owed(), [first]);
    teller.pass(now + HOUR - Duration::from_secs(1)).await;
    assert_eq!(fake.got().len(), 2);
    teller.pass(now + HOUR).await;
    marked(&mut teller, now).await;
    assert!(home.owed().is_empty());
}

#[tokio::test]
async fn one_that_never_gets_an_answer_goes_behind_the_others() {
    let (home, fake) = (Home::new(), Fake::new([UNREACHABLE]));
    let first = home.raise(&row());
    let second = home.raise(&row());
    let mut teller = home.teller(&fake);
    let now = Instant::now();
    teller.pass(now).await;
    teller.pass(now + POLL).await;
    let order: Vec<_> = fake
        .got()
        .iter()
        .map(|alarm| alarm["target"]["alias"].clone())
        .collect();
    assert_eq!(
        order,
        [first, second, first].map(|id| json!(id.to_string()))
    );
}

#[tokio::test]
async fn an_hour_has_a_limit_and_the_most_urgent_goes_first() {
    let (home, fake) = (Home::new(), Fake::new([]));
    for _ in 0..CALLS + 3 {
        home.raise(&row());
    }
    let mut teller = home.teller(&fake);
    let now = Instant::now();
    teller.pass(now).await;
    marked(&mut teller, now).await;
    assert_eq!(home.owed().len(), 3, "they stay owed");
    home.raise(&OwedAlarm {
        reason: "home".into(),
        session_id: None,
        ..row()
    });
    teller.pass(now + POLL).await;
    marked(&mut teller, now).await;
    assert_eq!(fake.got().last().unwrap()["priority"], "P1");
    assert_eq!(home.owed().len(), 3);
    teller.pass(now + HOUR).await;
    marked(&mut teller, now).await;
    assert!(home.owed().is_empty());
}

#[tokio::test]
async fn without_a_receiver_everything_stays_owed() {
    let home = Home::new();
    home.raise(&row());
    let mut teller = Teller::new(home.ledger.clone(), None, "home-1", nowhere());
    teller.pass(Instant::now()).await;
    assert_eq!(home.owed().len(), 1);

    // A later start has one.
    let fake = Fake::new([]);
    let mut teller = home.teller(&fake);
    teller.pass(Instant::now()).await;
    assert_eq!(fake.got().len(), 1);
}

#[tokio::test]
async fn a_stuck_writer_is_told_without_the_ledger() {
    let (home, fake) = (Home::new(), Fake::new([UNREACHABLE]));
    let mut watchdog = home.watchdog(&fake);
    let now = Instant::now();
    watchdog.pass(now).await;
    assert!(fake.got().is_empty(), "an idle writer is not stuck");

    home.raise(&row());
    let go = home.block();
    tokio::time::sleep(Duration::from_millis(60)).await;
    // The task that reads and marks alarms does not get through, and does not hang.
    let mut teller = home.teller(&Fake::new([]));
    let pass = tokio::time::timeout(LIMIT * 2, teller.pass(now));
    pass.await.unwrap();
    assert!(!teller.unmarked.is_empty());

    watchdog.pass(now).await;
    watchdog.pass(now + Duration::from_secs(1)).await;
    assert_eq!(fake.got().len(), 1, "not before the next try");
    watchdog.pass(now + POLL).await;
    watchdog.pass(now + HOUR * 2).await;
    let got = fake.got();
    assert_eq!(got.len(), 2, "one stall is one alarm");
    assert_eq!(got[0], got[1]);
    assert_eq!(got[0]["kind"], "writer_stuck");
    assert_eq!(got[0]["priority"], "P1");

    // It ends after an hour without another stop, and only once.
    drop(go);
    home.raise(&row());
    let goes_on = now + HOUR * 2;
    watchdog.pass(goes_on + HOUR - POLL).await;
    assert_eq!(fake.got().len(), 2);
    watchdog.pass(goes_on + HOUR).await;
    watchdog.pass(goes_on + HOUR * 5).await;
    let got = fake.got();
    assert_eq!(got.len(), 3);
    assert_eq!(got[2]["state"], "resolved");
    assert_eq!(got[2]["incident"], got[0]["incident"]);
    assert_ne!(got[2]["id"], got[0]["id"]);
}

/// Both sides of the files, as the host makes them.
struct Files {
    directory: tempfile::TempDir,
    list: Arc<list::List>,
}

impl Files {
    fn new() -> Self {
        let files = Self::without_directories();
        for name in ["owed", "stored"] {
            std::fs::create_dir(files.directory.path().join(name)).unwrap();
        }
        files
    }

    fn without_directories() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let list = Arc::new(list::List::new(directory.path()));
        Self { directory, list }
    }

    fn teller(&self, home: &Home) -> Teller {
        let receiver: Arc<dyn Receiver> = self.list.clone();
        Teller::new(home.ledger.clone(), Some(receiver), "home-1", nowhere())
    }

    fn owed(&self) -> Value {
        let text = std::fs::read(self.directory.path().join("owed/list.json")).unwrap();
        serde_json::from_slice(&text).unwrap()
    }

    fn incidents(&self) -> Vec<(String, String)> {
        let owed = self.owed();
        let alarms = owed["alarms"].as_array().unwrap();
        let word = |value: &Value| value.as_str().unwrap().to_owned();
        alarms
            .iter()
            .map(|it| (word(&it["incident"]), word(&it["state"])))
            .collect()
    }

    fn store(&self, pairs: &[(String, String)]) {
        let pairs: Vec<_> = pairs
            .iter()
            .map(|(incident, state)| json!({"incident": incident, "state": state}))
            .collect();
        self.store_text(&json!({"v": 1, "takes": true, "stored": pairs}).to_string());
    }

    fn store_text(&self, text: &str) {
        std::fs::write(self.directory.path().join("stored/list.json"), text).unwrap();
    }
}

#[tokio::test]
async fn an_alarm_lies_ready_until_the_host_says_that_it_is_stored() {
    let (home, files) = (Home::new(), Files::new());
    let hold = home
        .ledger
        .write(WriteClass::Control, |home| {
            home.enforce_guard()?;
            home.use_up("automation:x", crate::actor_ledger::Source::Wakes)
        })
        .and_then(|()| home.ledger.read(crate::actor_ledger::holds))
        .unwrap()
        .remove(0);
    let mut teller = files.teller(&home);
    let now = Instant::now();
    // An hour of looks: it is no failure, so there is no pause and no limit.
    for step in 0..CALLS + 10 {
        teller.pass(now + POLL * u32::try_from(step).unwrap()).await;
        assert!(teller.again.is_none());
        assert_eq!(files.incidents().len(), 1);
    }
    let shown = files.owed();
    assert_eq!(shown["more"], 0);
    assert!(shown["read_at_ms"].is_i64() && shown["written_at_ms"].is_i64());
    assert_eq!(shown["alarms"][0]["priority"], "P2");
    assert_eq!(shown["alarms"][0]["work"], "waits");

    // A name that Matrix does not have, a state that has not come, and a broken file.
    let begun = files.incidents().remove(0);
    let resolved = (begun.0.clone(), "resolved".to_owned());
    files.store(&[("other".into(), "opened".into()), resolved.clone()]);
    teller.pass(now).await;
    files.store_text("{");
    teller.pass(now).await;
    teller.pass(now).await;
    assert_eq!(home.owed().len(), 1);

    files.store(std::slice::from_ref(&begun));
    teller.pass(now).await;
    teller.pass(now).await;
    marked(&mut teller, now).await;
    teller.pass(now).await;
    assert!(home.owed().is_empty() && files.incidents().is_empty());
    let holds = home.ledger.read(crate::actor_ledger::holds).unwrap();
    assert_eq!(holds.len(), 1, "it still waits for the owner");

    home.ledger
        .write(WriteClass::Control, move |home| home.release_hold(hold.id))
        .unwrap();
    // A restart: the end comes with the same incident.
    let mut teller = files.teller(&home);
    teller.pass(now).await;
    assert_eq!(files.incidents(), std::slice::from_ref(&resolved));
    files.store(&[resolved]);
    teller.pass(now).await;
    teller.pass(now).await;
    marked(&mut teller, now).await;
    teller.pass(now).await;
    assert!(home.owed().is_empty() && files.incidents().is_empty());
}

#[tokio::test]
async fn the_list_has_the_most_urgent_first_and_says_what_it_leaves_out() {
    let (home, files) = (Home::new(), Files::new());
    let of = |reason: &str, waits| OwedAlarm {
        reason: reason.into(),
        waits,
        ..row()
    };
    for _ in 0..110 {
        home.raise(&of("lane", false));
    }
    home.raise(&of("lane", true));
    home.raise(&of("home", false));
    files.teller(&home).pass(Instant::now()).await;
    let owed = files.owed();
    let alarms = owed["alarms"].as_array().unwrap();
    let priorities: Vec<_> = alarms[..3].iter().map(|it| &it["priority"]).collect();
    assert_eq!(priorities, ["P1", "P2", "P3"]);
    assert_eq!((alarms.len(), &owed["more"]), (100, &json!(12)));
    assert!(!owed.to_string().contains(SESSION));
}

/// Behind a hundred open ones, in either state. Nothing but the list knows it after a
/// restart.
#[test]
fn the_alarm_about_the_writer_always_has_a_place_in_the_list() {
    let writer = Alarm::writer_stuck("home-1", 1);
    for alarm in [writer.clone(), writer.ended(2)] {
        let files = Files::new();
        for id in 0..150 {
            let other = OwedAlarm { id, ..row() };
            drop(files.list.deliver(&Alarm::of(&other, "home-1")));
        }
        drop(files.list.deliver(&alarm));
        files.list.looked(Look::Ledger);
        let next = list::List::new(files.directory.path());
        assert_eq!(next.left().map(|it| it.id), Some(alarm.id));
    }
}

#[tokio::test]
async fn without_the_directories_alarms_stay_owed_and_come_later() {
    let (home, files) = (Home::new(), Files::without_directories());
    home.raise(&row());
    let mut teller = files.teller(&home);
    teller.pass(Instant::now()).await;
    assert_eq!(home.owed().len(), 1);
    assert_eq!(files.directory.path().read_dir().unwrap().count(), 0);
    std::fs::create_dir(files.directory.path().join("owed")).unwrap();
    teller.pass(Instant::now()).await;
    assert_eq!(files.incidents().len(), 1);
}

#[tokio::test]
async fn a_stuck_writer_is_in_the_list_while_the_ledger_is_not_read() {
    let (home, files) = (Home::new(), Files::new());
    let go = home.block();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let receiver: Arc<dyn Receiver> = files.list.clone();
    let mut watchdog = Watchdog {
        stuck: Duration::from_millis(50),
        ..Watchdog::new(home.ledger.clone(), Some(receiver), "home-1", nowhere())
    };
    watchdog.pass(Instant::now()).await;
    let owed = files.owed();
    assert_eq!(owed["read_at_ms"], Value::Null);
    assert_eq!(owed["alarms"][0]["kind"], "writer_stuck");
    assert_eq!(owed["writer_works"], false);
    files.store(&files.incidents());
    watchdog.pass(Instant::now()).await;
    watchdog.pass(Instant::now()).await;
    assert!(files.incidents().is_empty());
    // It goes on, but its own alarm is open for an hour more.
    drop(go);
    home.raise(&row());
    watchdog.pass(Instant::now()).await;
    assert_eq!(files.owed()["writer_works"], false);
}

/// The process ends before anybody has the alarm. The next one has it from the list, and
/// tells its end as well.
#[tokio::test]
async fn an_alarm_about_the_writer_outlives_its_process() {
    let (home, files) = (Home::new(), Files::new());
    let go = home.block();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let watches = |list: &Arc<list::List>| {
        let receiver: Arc<dyn Receiver> = list.clone();
        Watchdog::new(home.ledger.clone(), Some(receiver), "home-1", nowhere())
    };
    let mut before = Watchdog {
        stuck: Duration::from_millis(50),
        ..watches(&files.list)
    };
    before.pass(Instant::now()).await;
    let told = files.incidents();
    assert_eq!(told.len(), 1);
    drop(go);
    home.raise(&row());
    home.noted().await;
    // Twice: nobody took it from the second process either.
    for _ in 0..2 {
        list::List::new(files.directory.path()).looked(Look::Ledger);
    }
    assert_eq!(files.incidents(), told, "the first list of a process");
    let list = Arc::new(list::List::new(files.directory.path()));
    let mut after = watches(&list);
    after.pass(Instant::now()).await;
    assert_eq!(files.incidents(), told);
    assert_eq!(files.owed()["writer_works"], false);
    files.store(&told);
    for _ in 0..3 {
        after.pass(Instant::now()).await;
    }
    let ended = vec![(told[0].0.clone(), "resolved".to_owned())];
    assert_eq!(files.incidents(), ended);
    // An end is not lost either, and it is the last word.
    let mut after = watches(&Arc::new(list::List::new(files.directory.path())));
    after.pass(Instant::now()).await;
    assert_eq!(files.incidents(), ended);
    files.store(&ended);
    for _ in 0..4 {
        after.pass(Instant::now()).await;
    }
    assert!(files.incidents().is_empty());
    assert_eq!(files.owed()["writer_works"], true);
}

/// The new process has a writer that has not committed anything. That it does not stand
/// still says nothing, so the alarm of the process before stays open until it writes.
#[tokio::test]
async fn an_alarm_about_the_writer_does_not_end_before_the_next_process_writes() {
    let (home, files) = (Home::new(), Files::new());
    let go = home.block();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let receiver: Arc<dyn Receiver> = files.list.clone();
    let before = Watchdog::new(home.ledger.clone(), Some(receiver), "home-1", nowhere());
    let mut before = Watchdog {
        stuck: Duration::from_millis(50),
        ..before
    };
    before.pass(Instant::now()).await;
    drop(go);
    let told = files.incidents();
    assert_eq!(told.len(), 1);
    files.store(&told);

    let next = Home::new();
    let receiver: Arc<dyn Receiver> = Arc::new(list::List::new(files.directory.path()));
    let mut after = Watchdog::new(next.ledger.clone(), Some(receiver), "home-1", nowhere());
    // Somebody has it, so nothing is owed before its end.
    for _ in 0..2 {
        after.pass(Instant::now()).await;
    }
    for hours in 0..3 {
        after.pass(Instant::now() + HOUR * hours).await;
        assert_eq!(files.incidents(), [], "after {hours} hours");
    }
    next.raise(&row());
    let ended = vec![(told[0].0.clone(), "resolved".to_owned())];
    let written = async {
        while files.incidents() != ended {
            after.pass(Instant::now()).await;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    tokio::time::timeout(LIMIT, written).await.unwrap();
}

/// The alarm of the process before may still be open outside.
#[tokio::test]
async fn a_new_process_says_that_the_writer_works_only_after_a_write() {
    let (home, files) = (Home::new(), Files::new());
    let receiver: Arc<dyn Receiver> = files.list.clone();
    let mut watchdog = Watchdog::new(home.ledger.clone(), Some(receiver), "home-1", nowhere());
    let mut works = async || {
        watchdog.pass(Instant::now()).await;
        files.owed()["writer_works"].as_bool().unwrap()
    };
    assert!(!works().await, "it has only started");
    // What is refused, and what changes nothing.
    let refused = home
        .ledger
        .write::<()>(WriteClass::Control, |_| anyhow::bail!("refused"));
    assert!(refused.is_err());
    home.ledger
        .write(WriteClass::Control, |home| {
            home.alarms_told(&[(1, false)], 1)
        })
        .unwrap();
    assert!(!works().await);
    home.raise(&row());
    let written = async {
        while !works().await {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    tokio::time::timeout(LIMIT, written).await.unwrap();
}

/// Holds that a move took into a ledger that is not here. Nobody opens a Home.
async fn without_its_ledger(dir: &std::path::Path) -> Store {
    let store = start_of_store(dir).await;
    let mark = "INSERT OR REPLACE INTO agent_api_operations \
        (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms) \
        VALUES('matrix.moved','','holds','moved:gone',0)";
    store.execute_for_test(mark).await.unwrap();
    store.locate_holds(Some(dir.join("none"))).await.unwrap();
    store
}

async fn start_of_store(dir: &std::path::Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite3").display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

#[tokio::test]
async fn the_owner_is_told_of_unavailable_holds_without_a_home_and_once() {
    let (dir, files) = (tempfile::tempdir().unwrap(), Files::new());
    let doubts = |store: &Store| {
        let receiver: Arc<dyn Receiver> = Arc::new(list::List::new(files.directory.path()));
        doubts::Doubts::new(store.clone(), receiver, "home-1")
    };
    let store = without_its_ledger(dir.path()).await;
    let mut before = doubts(&store);
    let now = Instant::now();
    before.pass(now).await;
    let none_yet = !files.directory.path().join("owed/list.json").exists();
    assert!(none_yet, "a ledger may be back at the next look");
    before.pass(now + STUCK).await;
    let told = files.incidents();
    let owed = files.owed();
    assert_eq!(told.len(), 1);
    assert_eq!(
        owed["read_at_ms"],
        Value::Null,
        "nothing is said of a ledger"
    );
    let mut alarm = owed["alarms"][0].clone();
    for word in ["id", "incident", "opened_at", "at"] {
        alarm.as_object_mut().unwrap().remove(word).unwrap();
    }
    assert_eq!(
        alarm,
        json!({
            "v": 1, "home": "home-1", "priority": "P1", "kind": "domain_unavailable",
            "state": "opened", "target": {"type": "home", "alias": "1"},
            "reason": "holds_unavailable", "work": "waits", "counts": {"pending": 0},
        })
    );

    // Another start goes on with the incident, also once the host has stored it.
    drop((before, store));
    let store = without_its_ledger(dir.path()).await;
    let mut after = doubts(&store);
    after.pass(now).await;
    assert_eq!(files.incidents(), told);
    files.store(&told);
    for step in 1..4 {
        after.pass(now + STUCK * step).await;
    }
    assert!(files.incidents().is_empty());

    // A person has chosen. The end is told once, also after a start.
    let shown = store.holds_doubt().await.unwrap().unwrap();
    let accept = shown["accept"].as_str().unwrap();
    let settled = store.settle_holds(crate::store::Keep::Main, accept, &[], 1);
    settled.await.unwrap();
    after.pass(now).await;
    let ended = vec![(told[0].0.clone(), "resolved".to_owned())];
    assert_eq!(files.incidents(), ended);
    drop((after, store));
    let store = start_of_store(dir.path()).await;
    let mut last = doubts(&store);
    last.pass(now).await;
    assert_eq!(files.incidents(), ended);
    files.store(&ended);
    for step in 1..4 {
        last.pass(now + STUCK * step).await;
    }
    assert!(files.incidents().is_empty());
    let key = "unavailable_domain:holds";
    let kept = store.get_setting(key).await.unwrap();
    assert!(kept.is_none_or(|kept| kept.is_null()));
}

/// The next process would know nothing of it.
#[tokio::test]
async fn the_owner_is_told_of_holds_only_what_the_next_process_knows() {
    let (dir, files) = (tempfile::tempdir().unwrap(), Files::new());
    let store = without_its_ledger(dir.path()).await;
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON settings \
        WHEN NEW.key LIKE 'unavailable_domain:%' BEGIN SELECT RAISE(ABORT,'no'); END";
    let works = "DROP TRIGGER refuse";
    let receiver: Arc<dyn Receiver> = Arc::new(list::List::new(files.directory.path()));
    let mut doubts = doubts::Doubts::new(store.clone(), receiver, "home-1");
    let now = Instant::now();
    store.execute_for_test(refuse).await.unwrap();
    doubts.pass(now).await;
    doubts.pass(now + STUCK).await;
    let list = files.directory.path().join("owed/list.json");
    assert!(!list.exists(), "told, and not noted");
    store.execute_for_test(works).await.unwrap();
    doubts.pass(now + STUCK * 2).await;
    let told = files.incidents();
    assert_eq!(told.len(), 1);
    files.store(&told);
    // The first look finds that it is stored, and the next one takes it from the list.
    doubts.pass(now + STUCK * 3).await;
    doubts.pass(now + STUCK * 3).await;
    assert!(files.incidents().is_empty());

    let shown = store.holds_doubt().await.unwrap().unwrap();
    let accept = shown["accept"].as_str().unwrap();
    let settled = store.settle_holds(crate::store::Keep::Main, accept, &[], 1);
    settled.await.unwrap();
    store.execute_for_test(refuse).await.unwrap();
    doubts.pass(now + STUCK * 4).await;
    assert!(files.incidents().is_empty(), "the end is not noted");
    store.execute_for_test(works).await.unwrap();
    doubts.pass(now + STUCK * 5).await;
    let ended = vec![(told[0].0.clone(), "resolved".to_owned())];
    assert_eq!(files.incidents(), ended);
}

/// They were found, and the Home is open. Then the ledger is not the one of the move any
/// more.
#[tokio::test]
async fn the_owner_is_told_of_holds_that_fail_after_the_start() {
    let (dir, files) = (tempfile::tempdir().unwrap(), Files::new());
    let dir = dir.path();
    let store = start_of_store(dir).await;
    let ledger = test_home::open(dir);
    test_home::move_out(&store, &ledger, dir).await.unwrap();
    let receiver: Arc<dyn Receiver> = Arc::new(list::List::new(files.directory.path()));
    let mut doubts = doubts::Doubts::new(store.clone(), receiver, "home-1");
    let now = Instant::now();
    doubts.pass(now).await;
    let another = "UPDATE provider_account_moved SET generation='another'";
    test_home::execute(dir, another);
    doubts.pass(now + STUCK).await;
    doubts.pass(now + STUCK * 2).await;
    assert_eq!(files.incidents().len(), 1);
    assert!(store.holds_doubt().await.unwrap().is_some());
    assert!(store.account_controls().await.is_err());
}
