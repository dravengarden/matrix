//! Every session of a Store to its actor and back, and a report without
//! anything that belongs to one session. `tools/rehearse-session-move.sh` runs
//! it on a private copy of a real Store; without one it uses made-up data.
//!
//! A transcript that is in the ledger already is read from the copy of it. The
//! others are written as if they had moved.
use std::{collections::BTreeMap, panic::AssertUnwindSafe, path::Path, time::Instant};

use futures::FutureExt as _;

use super::{tests::*, *};
use crate::{
    actor_ledger::{Connection, CoreTx, WriteClass},
    model::{QueuedMessage, settings_keys as keys},
    remote_runtime::RemoteRuntime,
    server::peer_notices::tests::worker,
    session_folders::FolderActor,
    session_import::StoredSession,
    transcript::sqlite::TranscriptTables,
};

/// A directory with the copy, `main.sqlite`, and `ledger` with that of the Home.
const COPY: &str = "MATRIX_REHEARSAL_DIR";
const TRANSCRIPT: &str = "transcript_ledger:session:";

/// Made up, and in the Trash.
const TRASHED: &str = "sess-4";

type Counts = BTreeMap<&'static str, usize>;

/// Of all moves in one direction, in microseconds.
#[derive(Debug, Default, serde::Serialize)]
struct Times {
    median: u128,
    ninety_ninth: u128,
    longest: u128,
}

impl Times {
    fn of(mut all: Vec<u128>) -> Self {
        all.sort_unstable();
        let at = |percent: usize| {
            let rank = (all.len() * percent).div_ceil(100).max(1);
            all.get(rank - 1).copied().unwrap_or_default()
        };
        Self {
            median: at(50),
            ninety_ninth: at(99),
            longest: at(100),
        }
    }
}

/// A start with the whole Store.
#[derive(Debug, Default, serde::Serialize)]
pub(super) struct Start {
    pub ms: u128,
    /// Of these, to bring the sessions back from the main Store.
    pub restore_ms: u128,
    /// Of these, to read every actor and to show it.
    pub actors_ms: u128,
    /// Shown by their actors, with their queues.
    pub with_actors: usize,
    pub unavailable: usize,
}

#[derive(Debug, Default, serde::Serialize)]
struct Provider {
    sessions: usize,
    moved_and_returned: usize,
    /// Of these, the ones in the Trash.
    moved_in_trash: usize,
    transcript_in_ledger: usize,
    /// Why sessions stay, as they are stored. One can have several reasons.
    /// Without the reason that the transcript has not moved.
    stay: Counts,
    /// What only a move that was tried has found.
    stay_when_tried: Counts,
}

#[derive(Debug, Default, serde::Serialize)]
pub(in crate::server) struct Report {
    pub sessions: usize,
    pub moved_and_returned: usize,
    /// With a mark that the transcript is in the ledger.
    pub transcript_in_ledger: usize,
    /// These have the mark, but there is no copy of the ledger. They are left
    /// out, and are in none of the counts below.
    pub left_out_without_ledger: usize,
    /// They would stay today, because their transcripts have not moved.
    transcript_not_moved: usize,
    /// By the first Provider of the session.
    providers: BTreeMap<String, Provider>,
    queued: usize,
    drafts: usize,
    timers: usize,
    message_ids: usize,
    /// Rows and values that were compared after the return.
    compared: Counts,
    /// Lists whose text changed, but not what it means: old rows have another order
    /// of their fields, or leave out empty ones.
    form_changed: usize,
    /// Those that differ. It has to be empty.
    differ: Counts,
    /// Failures without a reason. It has to be empty as well.
    failed: Counts,
    prompts_sent: usize,
    to_actor_us: Times,
    to_hub_us: Times,
    start_with_the_hub: Start,
    /// The next four come one after the other, see [`starts_in_turn`].
    start_with_the_hub_at_the_end: Start,
    /// With every session that can move at its actor.
    start_with_actors: Start,
    start_with_the_hub_again: Start,
    start_with_actors_again: Start,
    /// How much longer the start with actors took, in the worse of the two pairs.
    worse_pair_ms: u128,
    whole_ms: u128,
    #[serde(skip)]
    took: [Vec<u128>; 2],
    #[serde(skip)]
    movable: Vec<String>,
}

impl Report {
    pub fn is_good(&self) -> bool {
        self.differ.is_empty() && self.failed.is_empty() && self.prompts_sent == 0
    }
}

/// The step that failed. Only its name goes into the report.
struct Failed {
    step: &'static str,
    cause: Option<anyhow::Error>,
}

impl From<&'static str> for Failed {
    fn from(step: &'static str) -> Self {
        Self { step, cause: None }
    }
}

fn at<E: Into<anyhow::Error>>(step: &'static str) -> impl FnOnce(E) -> Failed {
    move |cause| Failed {
        step,
        cause: Some(cause.into()),
    }
}

/// A panic is a failed step as well. Otherwise there would be no report, and the
/// script shows nothing else.
async fn caught<T>(step: &'static str, work: impl Future<Output = T>) -> Result<T, Failed> {
    let done = AssertUnwindSafe(work).catch_unwind().await;
    done.map_err(|panic| {
        let text = panic.downcast_ref::<String>().map(String::as_str);
        let text = text.or_else(|| panic.downcast_ref::<&str>().copied());
        at(step)(anyhow::anyhow!(
            "{}",
            text.unwrap_or("panic without a text")
        ))
    })
}

/// Only letters, so that the script knows the form of every line.
fn plain(provider: &str) -> String {
    let letter = |c: char| if c.is_ascii_lowercase() { c } else { '_' };
    provider.chars().map(letter).collect()
}

fn count(into: &mut Counts, name: &'static str) {
    *into.entry(name).or_default() += 1;
}

/// How many values of two maps there are, and how many are not the same.
fn maps(before: &BTreeMap<String, Value>, after: &BTreeMap<String, Value>) -> (usize, usize) {
    let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let other = keys
        .iter()
        .filter(|key| before.get(**key) != after.get(**key));
    (keys.len(), other.count())
}

/// The same of two lists, whose order counts.
fn lists<T: PartialEq>(before: &[T], after: &[T]) -> (usize, usize) {
    let pairs = before.iter().zip(after);
    let other = pairs.filter(|(before, after)| before != after).count();
    let longer = before.len().max(after.len());
    (longer, other + before.len().abs_diff(after.len()))
}

/// A list of messages as it is stored, and with each message as the release reads
/// it. One that cannot be read stays as it is.
fn messages(stored: &StoredSession, column: &str) -> [Vec<Value>; 2] {
    let text = stored.columns.get(column).and_then(Value::as_str);
    let raw: Vec<Value> = text
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let read = |row: &Value| {
        let row = QueuedMessage::deserialize(row).ok()?;
        serde_json::to_value(row).ok()
    };
    let meant = raw
        .iter()
        .map(|row| read(row).unwrap_or_else(|| row.clone()));
    let meant = meant.collect();
    [raw, meant]
}

/// How many fields say something, and this release does not know them.
fn unknown_fields([raw, meant]: &[Vec<Value>; 2]) -> usize {
    let empty = |value: &Value| match value {
        Value::Null | Value::Bool(false) => true,
        Value::String(text) => text.is_empty(),
        Value::Array(all) => all.is_empty(),
        Value::Object(all) => all.is_empty(),
        _ => false,
    };
    let rows = raw.iter().zip(meant);
    rows.map(|(raw, meant)| {
        let fields = raw.as_object().into_iter().flatten();
        fields
            .filter(|(name, value)| !empty(value) && meant.get(name).is_none())
            .count()
    })
    .sum()
}

/// Count what was compared and what is not the same. Records that the Hub had
/// only in memory may be there in addition.
fn compare(before: &StoredSession, after: &StoredSession, report: &mut Report) {
    let sent = before.dispatches.iter();
    let lost = sent.filter(|one| !after.dispatches.contains(one)).count();
    let other = usize::from(before.clear_generation != after.clear_generation);
    let mut columns = [before, after].map(|stored| stored.columns.clone());
    let mut rows = Vec::new();
    let mut unknown = 0;
    for name in ["queue", "drafts"] {
        let [left, right] = columns.each_mut().map(|columns| columns.remove(name));
        let was = messages(before, name);
        let is = messages(after, name);
        let mut same = lists(&was[1], &is[1]);
        // A column that is no list at all.
        if left != right && was[0].is_empty() && is[0].is_empty() {
            let text = left.as_ref().and_then(Value::as_str);
            let list = text.is_some_and(|text| serde_json::from_str::<Vec<Value>>(text).is_ok());
            same.1 += usize::from(!list);
        }
        unknown += unknown_fields(&was);
        report.form_changed += usize::from(left != right && same.1 == 0);
        rows.push((name, same));
    }
    let parts = [
        ("columns", maps(&columns[0], &columns[1])),
        ("unknown_fields", (0, unknown)),
        ("settings", maps(&before.settings, &after.settings)),
        ("transfers", lists(&before.transfers, &after.transfers)),
        ("providers", lists(&before.providers, &after.providers)),
        ("open_rows", lists(&before.open, &after.open)),
        ("dispatches", (before.dispatches.len(), lost)),
        ("clear_generation", (1, other)),
    ];
    for (name, (all, other)) in parts.into_iter().chain(rows) {
        *report.compared.entry(name).or_default() += all;
        if other > 0 {
            *report.differ.entry(name).or_default() += other;
        }
    }
}

/// Give the ledger of this test the message IDs of a transcript, from the copy
/// of the ledger that has it, or from the main Store.
async fn echoes(desk: &Desk, session: &str, moved: bool) -> Result<(), Failed> {
    let ids = match &desk.ledger_copy {
        Some(copy) if moved => {
            let db = Connection::open(copy.join("home.sqlite3")).map_err(at("ledger"))?;
            let has = "SELECT EXISTS(SELECT 1 FROM core_transcript_sessions WHERE session_id=?)";
            let has = db.query_row(has, [session], |row| row.get::<_, bool>(0));
            if !has.map_err(at("ledger"))? {
                return Err("transcript_not_in_ledger".into());
            }
            let echoes = session_import::echoes(&db, session).map_err(at("ledger"))?;
            let ids = echoes.into_iter().map(|echo| (echo.cmid, echo.at_ms));
            ids.collect()
        }
        _ => desk.store.message_ids_for_test(session).await.unwrap(),
    };
    let session = session.to_owned();
    let stored = (desk.host.ledger()).core(
        WriteClass::Command,
        move |tx: &CoreTx<'_, TranscriptTables>| {
            tx.execute(
                "INSERT INTO core_transcript_sessions(session_id,next_seq,projection)
             VALUES(?,?,'{}')",
                (&session, i64::try_from(ids.len())?),
            )?;
            for (seq, (cmid, at_ms)) in ids.iter().enumerate() {
                tx.execute(
                    "INSERT INTO core_transcript_rows(session_id,seq,event_kind,cmid,payload,
                     created_at_ms,updated_at_ms) VALUES(?1,?2,'update',?3,'{}',?4,?4)",
                    (&session, i64::try_from(seq)?, cmid, at_ms),
                )?;
            }
            Ok(())
        },
    );
    stored.await.unwrap();
    Ok(())
}

async fn one(desk: &Desk, session: &str, report: &mut Report) -> Result<(), Failed> {
    let stored = desk.main_of(session).await;
    let provider = stored.providers.first().map_or("none", String::as_str);
    let mut provider = report
        .providers
        .remove(&plain(provider))
        .unwrap_or_default();
    provider.sessions += 1;
    let done = tried(desk, session, &stored, &mut provider, report).await;
    let name = stored.providers.first().map_or("none", String::as_str);
    report.providers.insert(plain(name), provider);
    done
}

async fn tried(
    desk: &Desk,
    session: &str,
    stored: &StoredSession,
    provider: &mut Provider,
    report: &mut Report,
) -> Result<(), Failed> {
    let in_ledger = stored.settings.contains_key(TRANSCRIPT);
    if in_ledger {
        report.transcript_in_ledger += 1;
        provider.transcript_in_ledger += 1;
        if desk.ledger_copy.is_none() {
            report.left_out_without_ledger += 1;
            return Ok(());
        }
    }
    // The transcripts move before the sessions do.
    let (transcript, others): (Vec<_>, Vec<_>) = (session_import::refusals(stored).into_iter())
        .partition(|reason| *reason == Refusal::Transcript);
    report.transcript_not_moved += transcript.len();
    for reason in &others {
        count(&mut provider.stay, reason.name());
    }
    if !others.is_empty() {
        return Ok(());
    }
    let resident = desk.hub.ensure_resident(session, "rehearsal").await;
    if !resident.map_err(at("load"))? {
        return Err("not_resident".into());
    }
    echoes(desk, session, in_ledger).await?;
    desk.setting_of(session, TRANSCRIPT, &serde_json::json!("moved"))
        .await;
    desk.hub.keep_output_in_ledger(session);
    desk.hub.learn_durable_output(session, []);
    let info = desk.hub.session_info(session).ok_or("no_session")?;
    if !desk.router.connected(&info.meta.machine_id) {
        let runtime = RemoteRuntime::for_test(desk.hub.clone(), Vec::new());
        desk.router.install(info.meta.machine_id.clone(), runtime);
    }

    let before = desk.main_of(session).await;
    let trash = desk.hub.trash_facts(session);
    let clock = Instant::now();
    if let Err(error) = desk.moves().to_actor(session).await {
        let stays = error.downcast_ref::<Stays>().ok_or("move")?;
        for reason in &stays.0 {
            count(&mut provider.stay_when_tried, reason.name());
        }
        return Ok(());
    }
    report.took[0].push(clock.elapsed().as_micros());
    let state = desk.state_of(session);
    report.queued += state.queue.len();
    report.drafts += state.drafts.len();
    report.timers += (state.drafts.iter())
        .filter(|draft| draft.schedule.is_some())
        .count();
    let ids = "SELECT count(DISTINCT id) FROM (
        SELECT cmid AS id FROM core_session_prompts WHERE session_id=?1
        UNION SELECT id FROM core_session_commands WHERE session_id=?1)";
    let ids: usize = (desk.host.ledger())
        .read(|db| Ok(db.query_row(ids, [session], |row| row.get(0))?))
        .map_err(at("count"))?;
    report.message_ids += ids;

    let clock = Instant::now();
    desk.moves().to_hub(session).await.map_err(at("return"))?;
    report.took[1].push(clock.elapsed().as_micros());
    compare(&before, &desk.main_of(session).await, report);
    if desk.hub.trash_facts(session) != trash {
        *report.differ.entry("trash").or_default() += 1;
    }
    let trashed = trash.is_some_and(|trash| trash.trashed.is_some());
    provider.moved_in_trash += usize::from(trashed);
    report.moved_and_returned += 1;
    provider.moved_and_returned += 1;
    report.movable.push(session.to_owned());
    if !in_ledger {
        desk.forget_setting(session, TRANSCRIPT).await;
    }
    Ok(())
}

/// How much longer a start with all actors may take than one without, on real data.
const LIMIT_MS: u128 = 3_000;

/// Move everything that can move at once, there or back.
async fn everything(desk: &Desk, to_actors: bool, report: &mut Report) {
    for session in report.movable.clone() {
        let mark = desk.main_of(&session).await.settings.remove(TRANSCRIPT);
        desk.setting_of(&session, TRANSCRIPT, &serde_json::json!("moved"))
            .await;
        let done = if to_actors {
            desk.moves().to_actor(&session).await
        } else {
            desk.moves().to_hub(&session).await
        };
        if done.is_err() {
            count(&mut report.failed, "second_move");
        }
        // The rest of its transcript is still in the main Store.
        if mark.is_none() {
            desk.forget_setting(&session, TRANSCRIPT).await;
        }
    }
}

/// Start without actors and with all of them, twice in turn. Both of a pair find the
/// same host and nearly the same files in memory. The worse pair counts.
async fn starts_in_turn(desk: &Desk, copy: &Path, report: &mut Report) {
    let mut all = Vec::new();
    for (round, steps) in [
        ["hub_start", "actor_start"],
        ["hub_start_again", "actor_start_again"],
    ]
    .into_iter()
    .enumerate()
    {
        if round > 0 {
            everything(desk, false, report).await;
        }
        for (step, actors) in steps.into_iter().zip([false, true]) {
            if actors {
                everything(desk, true, report).await;
            }
            let start = match caught(step, desk.start(copy)).await {
                Ok(start) => start,
                Err(failed) => {
                    count(&mut report.failed, failed.step);
                    Start::default()
                }
            };
            let expected = if actors { report.movable.len() } else { 0 };
            if (start.with_actors, start.unavailable) != (expected, 0) {
                count(&mut report.failed, "start_with_actors");
            }
            all.push(start);
        }
    }
    let longer = |pair: &[Start]| pair[1].ms.saturating_sub(pair[0].ms);
    report.worse_pair_ms = all.chunks(2).map(longer).max().unwrap_or_default();
    if report.worse_pair_ms > LIMIT_MS {
        count(&mut report.failed, "start_limit");
    }
    let all: Result<[Start; 4], _> = all.try_into();
    if let Ok([hub, actors, hub_again, actors_again]) = all {
        report.start_with_the_hub_at_the_end = hub;
        report.start_with_actors = actors;
        report.start_with_the_hub_again = hub_again;
        report.start_with_actors_again = actors_again;
    }
}

/// What two forms of the same messages count as.
#[tokio::test]
async fn messages_are_compared_by_what_they_mean() {
    let desk = Desk::new(full()).await;
    let before = desk.main_of("sess-1").await;
    desk.end().await;
    let compared = |queue: &str, now: &str| {
        let (mut was, mut is) = (before.clone(), before.clone());
        was.columns.insert("queue".into(), queue.into());
        is.columns.insert("queue".into(), now.into());
        let mut report = Report::default();
        compare(&was, &is, &mut report);
        let differ: Vec<_> = report.differ.into_iter().collect();
        (report.form_changed, differ)
    };
    let now = r#"[{"id":"a","text":"x","content":[]}]"#;
    assert_eq!(compared(now, now), (0, vec![]));
    assert_eq!(compared(r#"[{"text":"x","id":"a"}]"#, now), (1, vec![]));
    let other = r#"[{"id":"a","text":"y"}]"#;
    assert_eq!(compared(other, now), (0, vec![("queue", 1)]));
    assert_eq!(compared("[]", now), (0, vec![("queue", 1)]));
    assert_eq!(compared("{", "[]"), (0, vec![("queue", 1)]));
    let more = r#"[{"id":"a","text":"x","new":1}]"#;
    assert_eq!(compared(more, now), (1, vec![("unknown_fields", 1)]));
}

async fn rehearse(desk: &mut Desk, copy: &Path) -> Report {
    let mut report = Report::default();
    let clock = Instant::now();
    match caught("first_start", desk.start(copy)).await {
        Ok(start) => report.start_with_the_hub = start,
        Err(failed) => count(&mut report.failed, failed.step),
    }
    for session in desk.store.session_ids().await.unwrap() {
        report.sessions += 1;
        let done = caught("panic", one(desk, &session, &mut report)).await;
        if let Err(Failed { step, cause }) = done.and_then(|done| done) {
            count(&mut report.failed, step);
            // Of real data the cause might say too much.
            if std::env::var_os(COPY).is_none() {
                eprintln!("{step}: {cause:?}");
            }
        }
    }
    // Then nothing was tried, and that proves nothing.
    if report.moved_and_returned == 0 {
        count(&mut report.failed, "nothing_moved");
    }
    let all = caught("second_moves", starts_in_turn(desk, copy, &mut report)).await;
    if let Err(failed) = all {
        count(&mut report.failed, failed.step);
    }
    report.prompts_sent = desk.sent();
    let [there, back] = std::mem::take(&mut report.took);
    (report.to_actor_us, report.to_hub_us) = (Times::of(there), Times::of(back));
    report.whole_ms = clock.elapsed().as_millis();
    report
}

/// Of a directory as [`COPY`] names it. It changes the copy.
pub(in crate::server) async fn rehearse_copy(copy: &Path) -> Report {
    let mut desk = match caught("open_copy", Desk::on_copy(copy)).await {
        Ok(desk) => desk,
        Err(failed) => {
            let mut report = Report::default();
            count(&mut report.failed, failed.step);
            return report;
        }
    };
    let report = rehearse(&mut desk, copy).await;
    desk.end().await;
    report
}

#[tokio::test]
async fn every_session_of_a_store_goes_out_and_in_again() {
    let report = if let Some(dir) = std::env::var_os(COPY) {
        // Its text might say something of a session. The report names the step.
        std::panic::set_hook(Box::new(|_| {}));
        rehearse_copy(Path::new(&dir)).await
    } else {
        let mut desk = Desk::new(full()).await;
        for (id, provider) in [
            ("sess-2", "claude-code"),
            ("sess-3", "codex"),
            (TRASHED, "codex"),
        ] {
            desk.create(id, provider).await;
        }
        let staging = serde_json::json!({"state": "staging"});
        desk.setting_of("sess-3", keys::SESSION_FORK_PREFIX, &staging)
            .await;
        let workers = ["sess-1", TRASHED].map(|id| worker(id, "running"));
        let runtime = RemoteRuntime::for_test(desk.hub.clone(), workers.into());
        desk.router.install("local".into(), runtime);
        let gone = [TRASHED.to_owned()];
        (desk.hub)
            .trash_items(&FolderActor::local(), &[], &gone, 7)
            .unwrap();
        // Its transcript is in the main Store.
        desk.forget_setting("sess-1", TRANSCRIPT).await;
        let dir = desk.directory();
        let report = rehearse(&mut desk, &dir).await;
        desk.end().await;
        assert_eq!((report.sessions, report.moved_and_returned), (4, 2));
        assert_eq!(report.providers["claude_code"].stay["provider"], 1);
        assert_eq!(report.providers["codex"].stay["fork_staging"], 1);
        assert_eq!(report.providers["codex"].moved_and_returned, 2);
        assert_eq!(report.providers["codex"].moved_in_trash, 1);
        assert_eq!((report.queued, report.drafts, report.timers), (3, 5, 2));
        assert_eq!(report.start_with_the_hub_at_the_end.with_actors, 0);
        assert_eq!(report.start_with_actors.with_actors, 2);
        assert_eq!(report.start_with_actors_again.with_actors, 2);
        report
    };
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    assert!(report.is_good(), "the report names what is wrong");
}
