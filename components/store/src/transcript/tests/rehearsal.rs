//! A move of real transcripts, there and back, on a private copy.
//!
//! It needs `MATRIX_REHEARSAL_FROM`, the file of a main Store, which it only reads,
//! and `MATRIX_REHEARSAL_DIR`, an empty private directory, which the caller deletes.
//! It prints counts, sizes and times, and nothing of a session: no ID, no text and
//! no error message, only its [`kind`].

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use rusqlite::Connection;
use rusqlite::config::DbConfig;
use sha2::{Digest as _, Sha256};

use super::import::{Old, small};
use super::lineage::edge;
use super::{directory, text};
use crate::model::Envelope;
use crate::store::Store;
use crate::store::fixtures::TranscriptHome;
use crate::store::transcript_source::MOVABLE;
use crate::store::transcripts::{Find, Transcript};
use crate::transcript::import::{
    Gate, Handover, Moving, Pace, Returning, copies, drop_copy, is_moved,
};
use crate::transcript_anchors::BACKFILL_SENTINEL;

/// The parts of our own messages that say why something failed.
const KNOWN: &[&str] = &[
    "transcript_stays",
    "never given out",
    "content of row",
    "event of row",
    "copy differs",
    "were compared",
    "changed during the move",
    "is being made",
    "is changing its agent",
    "rows of the transcript are gone",
    "shows rows from before a Clear",
    "has applied the events before",
    "decisions of the ledger are not applied",
    "differ from the ledger",
    "transcript_unavailable",
    "deadline has elapsed",
    "reads no rows of",
    "no transcript of",
    "is being cleared",
    "an import is unfinished",
    "the ledger already keeps",
    "the ledger is not open yet",
    "the ledger is not located",
    "the ledger does not hold",
    "the Hub keeps the transcript",
    "the session is deleted",
    "no such session",
    "has not moved",
    "has no position",
    "has no content",
    "Object of row",
    "pool timed out",
    "database is locked",
    "disk is full",
    "malformed",
    "constraint failed",
    "busy",
];

/// Why something failed, without its message. A message that is not in [`KNOWN`] gets a
/// digest of its words, without those that can name something, so that two kinds never
/// count as one.
fn kind(error: &anyhow::Error) -> String {
    let error = format!("{error:#}");
    if let Some(known) = KNOWN.iter().find(|known| error.contains(**known)) {
        return (*known).to_owned();
    }
    let plain = |word: &&str| word.bytes().all(|c| c.is_ascii_alphabetic() || c == b':');
    let words: Vec<_> = error.split_whitespace().filter(plain).collect();
    let digest = Sha256::digest(words.join(" "));
    format!(
        "unknown {:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2]
    )
}
/// What the session gets while it is copied, and is left for the gate.
const NEW_ROWS: usize = 20;
/// As the Controller allows it.
const AT_GATE: usize = 256 * 1024;

fn say(line: &str) {
    // The harness has begun a line of its own.
    println!("\nrehearsal: {line}");
}

#[derive(Default)]
struct Seen {
    times: BTreeMap<&'static str, Vec<Duration>>,
    last: BTreeMap<&'static str, Duration>,
    failures: BTreeMap<(&'static str, String), usize>,
    compared: BTreeMap<(&'static str, &'static str), usize>,
    unequal: BTreeMap<(&'static str, &'static str), usize>,
}

impl Seen {
    async fn timed<T>(&mut self, what: &'static str, work: impl Future<Output = T>) -> T {
        let began = Instant::now();
        let done = work.await;
        self.last.insert(what, began.elapsed());
        self.times.entry(what).or_default().push(began.elapsed());
        done
    }

    fn failed(&mut self, stage: &'static str, error: &anyhow::Error) {
        *self.failures.entry((stage, kind(error))).or_default() += 1;
    }

    fn done<T, E: Into<anyhow::Error>>(
        &mut self,
        stage: &'static str,
        result: Result<T, E>,
    ) -> Option<T> {
        result
            .map_err(|error| self.failed(stage, &error.into()))
            .ok()
    }

    fn compare<T: PartialEq>(&mut self, stage: &'static str, one: &T, other: &T) {
        self.count((stage, ""), one != other);
    }

    fn compare_shown(&mut self, stage: &'static str, one: &Shown, other: &Shown) {
        for (part, (one, other)) in PARTS.iter().zip(one.iter().zip(other)) {
            self.count((stage, part), one != other);
        }
    }

    fn count(&mut self, what: (&'static str, &'static str), unequal: bool) {
        *self.compared.entry(what).or_default() += 1;
        *self.unequal.entry(what).or_default() += usize::from(unequal);
    }

    fn is_clean(&self) -> bool {
        self.failures.is_empty() && self.unequal.values().all(|count| *count == 0)
    }

    fn report(&mut self) {
        for (what, times) in &mut self.times {
            times.sort_unstable();
            let at = |part: usize| times[(times.len() - 1) * part / 100].as_micros() as f64 / 1e3;
            let sum: Duration = times.iter().sum();
            say(&format!(
                "time {what}: n {}, p50 {:.1} ms, p90 {:.1} ms, p99 {:.1} ms, max {:.1} ms, sum {:.1} s",
                times.len(),
                at(50),
                at(90),
                at(99),
                at(100),
                sum.as_secs_f64(),
            ));
        }
        // Sessions come the smallest first.
        for (what, times) in &self.last {
            say(&format!(
                "the largest session, {what}: {:.1} ms",
                times.as_secs_f64() * 1e3
            ));
        }
        for ((stage, part), count) in &self.unequal {
            let of = self.compared[&(*stage, *part)];
            say(&format!("unequal {stage}, {part}: {count} of {of}"));
        }
        say(&format!(
            "failures: {}",
            self.failures.values().sum::<usize>()
        ));
        for ((stage, why), count) in &self.failures {
            say(&format!("failure at {stage}, {why}: {count}"));
        }
    }
}

struct Session {
    id: String,
    rows: u64,
    bytes: u64,
    forks: Vec<String>,
    /// In the Trash, or deleted and not purged yet.
    gone: bool,
}

/// The Provider whose sessions take part. None with an Anthropic account may.
fn provider() -> String {
    let provider = std::env::var("MATRIX_REHEARSAL_PROVIDER");
    let provider = provider.unwrap_or_else(|_| "codex".to_owned());
    assert!(["codex", "antigravity"].contains(&provider.as_str()));
    provider
}

/// Copy the sessions that used nothing but this Provider. The columns with names, paths,
/// titles, accounts, drafts and native IDs stay empty.
fn copy_sessions(from: &str, provider: &str, to: &Path, limit: usize) -> Result<Vec<Session>> {
    let db = Connection::open(to)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
    db.pragma_update(None, "foreign_keys", false)?;
    db.busy_timeout(Duration::from_secs(10))?;
    db.execute("ATTACH ?1 AS live", [format!("file:{from}?mode=ro")])?;
    ensure!(db.is_readonly("live")?, "the source is not read-only");
    let mut query = db.prepare(
        "SELECT s.id, count(*), sum(octet_length(e.payload))
         FROM live.sessions s JOIN live.events e ON e.session_id=s.id
         WHERE s.provider=?2 AND NOT EXISTS (SELECT 1 FROM live.session_agents a
             WHERE a.session_id=s.id AND a.provider<>?2)
         GROUP BY s.id ORDER BY 3 LIMIT ?1",
    )?;
    let found = query.query_map((i64::try_from(limit)?, provider), |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    let found: Vec<(String, i64, i64)> = found.collect::<Result<_, _>>()?;
    drop(query);
    let mut sessions = Vec::new();
    for (id, ..) in found {
        // One short read of the live database for each session.
        let tx = db.unchecked_transaction()?;
        for copy in [
            "INSERT INTO main.sessions(id,provider,machine_id,cwd,title,origin,status,next_seq,
                 created_at_ms,updated_at_ms,deleted_at_ms,trashed_at_ms)
             SELECT id,provider,'rehearsal','/','',origin,status,next_seq,
                 created_at_ms,updated_at_ms,deleted_at_ms,trashed_at_ms
             FROM live.sessions WHERE id=?1",
            "INSERT INTO main.session_agents(session_id,agent_no,state,provider,
                 provider_account_id,provider_version,provider_generation_digest,
                 config_preferences,created_at_ms,retired_at_ms)
             SELECT session_id,agent_no,state,provider,'default','','','{}',
                 created_at_ms,retired_at_ms
             FROM live.session_agents WHERE session_id=?1",
            "INSERT INTO main.events(session_id,seq,ts_ms,payload)
             SELECT session_id,seq,ts_ms,payload FROM live.events WHERE session_id=?1",
            "INSERT INTO main.transcript_anchors(session_id,anchor_key,seq,created_at_ms,agent_no)
             SELECT session_id,anchor_key,seq,created_at_ms,agent_no
             FROM live.transcript_anchors WHERE session_id=?1",
            "INSERT INTO main.session_lineage_edges(child_session_id,hop_order,parent_session_id,
                 parent_is_root,kind,before_seq,segment_id,display_detached,edge_version,
                 created_at_ms)
             SELECT child_session_id,hop_order,parent_session_id,parent_is_root,kind,before_seq,
                 segment_id,display_detached,edge_version,created_at_ms
             FROM live.session_lineage_edges WHERE parent_session_id=?1",
        ] {
            tx.execute(copy, [&id])?;
        }
        // It may have grown since it was counted.
        let sql = "SELECT count(*),coalesce(sum(octet_length(payload)),0) FROM main.events
                   WHERE session_id=?1";
        let (rows, bytes): (i64, i64) =
            tx.query_row(sql, [&id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let sql = "SELECT trashed_at_ms IS NOT NULL OR deleted_at_ms IS NOT NULL
                   FROM main.sessions WHERE id=?1";
        let gone = tx.query_row(sql, [&id], |row| row.get(0))?;
        tx.commit()?;
        sessions.push(Session {
            id,
            rows: u64::try_from(rows)?,
            bytes: u64::try_from(bytes)?,
            forks: Vec::new(),
            gone,
        });
    }
    // A fork that takes no part still keeps the rows that it shows.
    db.execute(
        "INSERT INTO main.sessions(id,provider,machine_id,cwd,title,origin,status,next_seq,
             created_at_ms,updated_at_ms)
         SELECT id,'elsewhere','rehearsal','/','',origin,'exited',0,created_at_ms,updated_at_ms
         FROM live.sessions WHERE deleted_at_ms IS NULL
           AND id IN (SELECT child_session_id FROM main.session_lineage_edges)
           AND id NOT IN (SELECT id FROM main.sessions)",
        [],
    )?;
    db.execute("DETACH live", [])?;
    Ok(sessions)
}

/// Digests of all that is shown of a session, itself and as the beginning of its
/// forks: the rows, what the anchors name, and the last part that a start loads.
type Shown = [[u8; 32]; 3];
const PARTS: [&str; 3] = ["rows", "anchors", "tail"];

async fn shown(store: &Store, session: &Session) -> Result<Shown> {
    let (mut rows, mut anchors) = (Sha256::new(), Sha256::new());
    let own = store.transcript(&session.id).await?;
    digest(own, &mut rows, &mut anchors).await?;
    // One after the other: the ledger has four connections for readers.
    for fork in &session.forks {
        let beginning = store.forked_transcript(&session.id, fork).await?;
        digest(beginning, &mut rows, &mut anchors).await?;
    }
    let count = store.transcript(&session.id).await?;
    let count = { count }.bounds(0..u64::MAX).await?.count;
    let tail = store.load_restore_tail(&session.id, count).await?;
    let tail = format!("{:?} {}", tail.events, tail.reached_start);
    Ok([rows, anchors, Sha256::new_with_prefix(tail)].map(|hash| hash.finalize().into()))
}

/// Only what one fork shows of the session.
async fn beginning(store: &Store, session: &str, fork: &str) -> Result<[[u8; 32]; 2]> {
    let (mut rows, mut anchors) = (Sha256::new(), Sha256::new());
    let beginning = store.forked_transcript(session, fork).await?;
    digest(beginning, &mut rows, &mut anchors).await?;
    Ok([rows, anchors].map(|hash| hash.finalize().into()))
}

async fn digest(
    mut transcript: Transcript<'_>,
    rows: &mut Sha256,
    anchors: &mut Sha256,
) -> Result<()> {
    for row in transcript.find(&Find::default()).await? {
        rows.update(row.seq.to_be_bytes());
        rows.update(row.at_ms.to_be_bytes());
        rows.update(row.payload.to_string());
    }
    for (key, row) in transcript.anchored("", 0, 1_000_000).await? {
        // Only a note of the main Store that its anchors are complete.
        if key != BACKFILL_SENTINEL {
            anchors.update(key);
            anchors.update(row.seq.to_be_bytes());
        }
    }
    let bounds = transcript.bounds(0..u64::MAX).await?;
    rows.update(format!("{:?}", (bounds.count, bounds.first, bounds.last)));
    Ok(())
}

/// What a start learns about each session, but for its content.
async fn index(store: &Store) -> Result<HashMap<String, String>> {
    let rows = store.load_restore_index().await?.into_iter();
    let rows = rows.map(|row| {
        let known = (
            (row.event_count, row.next_seq),
            (row.first_event_seq, row.last_event_seq),
            row.last_event_at_ms,
            &row.context_marker,
            (row.turn_control_evidence, row.awaiting_provider_recovery),
            row.unavailable.is_some(),
        );
        let known = format!("{known:?}");
        (row.meta.id, known)
    });
    Ok(rows.collect())
}

struct World {
    seen: Seen,
    file: PathBuf,
    store: Store,
    home: TranscriptHome,
    gate: Gate,
}

impl World {
    async fn connect(file: &Path) -> Result<Store> {
        let url = format!("sqlite://{}?mode=rwc", file.display());
        Store::connect(&url, file.with_extension("images")).await
    }

    /// Everything that a start does with the ledger before the Hub.
    async fn start(&mut self, what: &'static str) -> Result<HashMap<String, String>> {
        let (file, home) = (self.file.clone(), &self.home);
        let start = async {
            let store = Self::connect(&file).await?;
            store.locate_transcripts(home.path()).await?;
            store.settle_transcript_marks().await?;
            let index = index(&store).await?;
            store.hold_fork_rows_in(home.ledger.clone());
            anyhow::Ok((store, index))
        };
        let (store, index) = self.seen.timed(what, start).await?;
        self.store = store;
        Ok(index)
    }

    fn new_rows(id: &str, from: u64, count: usize) -> Vec<Envelope> {
        let rows = (from..).take(count).map(|seq| Envelope {
            session_id: id.to_owned(),
            seq,
            event: text(&"x".repeat(1_000)),
            cmid: None,
        });
        rows.collect()
    }

    async fn next_seq(&self, id: &str) -> Result<u64> {
        let head = self.store.transcript_head(id).await?;
        Ok(head.context("no such session")?.next_seq)
    }

    /// As `Mover::to_ledger` does it. The Hub and its queue are not there.
    async fn there(&mut self, session: &Session) -> Option<Shown> {
        let id = session.id.as_str();
        let (gate, store) = (self.gate.clone(), self.store.clone());
        let ledger = self.home.ledger.clone();
        let copy = async {
            let moving = Moving::begin(&gate, &store, &ledger, id).await?;
            let mut moving = moving.context("moved before")?;
            moving.catch_up(None).await?;
            anyhow::Ok(moving)
        };
        let done = self.seen.timed("copy to the ledger", copy).await;
        let mut moving = self.seen.done("copy", done)?;
        let next = self.seen.done("more rows", self.next_seq(id).await)?;
        let rows = Self::new_rows(id, next, NEW_ROWS);
        let count = u64::try_from(NEW_ROWS).unwrap();
        let next = HashMap::from([(id.to_owned(), next + count)]);
        self.seen
            .done("more rows", store.upsert_event_batch(&rows, &next).await)?;
        let before = self
            .seen
            .done("read before", shown(&store, session).await)?;
        let seal = async {
            let all = moving.catch_up(Some(AT_GATE)).await?;
            ensure!(all, "too much is left");
            Ok(moving.seal(Handover::default(), 1).await?)
        };
        let done = self.seen.timed("gate to the ledger", seal).await;
        self.seen.done("gate", done)?;
        let after = shown(&store, session);
        let done = self.seen.timed("read all from the ledger", after).await;
        let after = self.seen.done("read after", done)?;
        self.seen.compare_shown("after the move", &before, &after);
        Some(after)
    }

    /// As `Mover::to_main` does it, with new rows in the ledger before and during
    /// the copy.
    async fn back(&mut self, session: &Session) -> Option<()> {
        let id = session.id.as_str();
        self.seen
            .done("new rows in the ledger", self.append(id).await)?;
        let (store, ledger) = (self.store.clone(), self.home.ledger.clone());
        let pace = Pace::default();
        let copy = async {
            let returning = Returning::begin(&pace, &store, &ledger, id).await?;
            let mut returning = returning.context("not in the ledger")?;
            returning.catch_up(None).await?;
            anyhow::Ok(returning)
        };
        let done = self.seen.timed("copy to the main Store", copy).await;
        let mut returning = self.seen.done("copy back", done)?;
        self.seen
            .done("new rows in the ledger", self.append(id).await)?;
        let before = self
            .seen
            .done("read before the return", shown(&store, session).await)?;
        let settle = async {
            let all = returning.catch_up(Some(AT_GATE)).await?;
            ensure!(all, "too much is left");
            Ok(returning.settle().await?)
        };
        let done = self.seen.timed("gate to the main Store", settle).await;
        self.seen.done("gate back", done)?;
        let after = self
            .seen
            .done("read after the return", shown(&store, session).await)?;
        self.seen.compare_shown("after the return", &before, &after);
        Some(())
    }

    /// New output in the ledger, and its effects in the main Store.
    async fn append(&self, id: &str) -> Result<()> {
        let rows = Self::new_rows(id, self.next_seq(id).await?, NEW_ROWS);
        self.home.append(id, rows).await;
        while let Some(new) = self.store.new_rows(id).await? {
            self.store.settle_new_rows(id, &new, &[], 1, false).await?;
        }
        Ok(())
    }

    /// Move those of the Trash once more, restore them, and purge them then.
    async fn trash(&mut self, sessions: &[Session]) {
        let mut there = Vec::new();
        for session in sessions.iter().filter(|session| session.gone) {
            if let Some(digest) = self.there(session).await {
                there.push((session, digest));
            }
        }
        let ids: Vec<_> = there.iter().map(|(one, _)| one.id.clone()).collect();
        say(&format!("{} from the Trash moved again", ids.len()));
        // The main Store alone could not show them.
        let main = Connection::open(&self.file).unwrap();
        main.busy_timeout(Duration::from_secs(10)).unwrap();
        for id in &ids {
            for sql in [
                "DELETE FROM events WHERE session_id=?1",
                "UPDATE sessions SET deleted_at_ms=NULL WHERE id=?1",
            ] {
                main.execute(sql, [id]).unwrap();
            }
        }
        self.store.set_sessions_trashed(&ids, None).await.unwrap();
        self.start("start after the restore").await.unwrap();
        for (session, digest) in &there {
            match shown(&self.store, session).await {
                Ok(again) => self.seen.compare_shown("after a restore", digest, &again),
                Err(error) => self.seen.failed("read after a restore", &error),
            }
        }

        // The others show the same after the purge.
        let others: Vec<_> = sessions.iter().filter(|one| !one.gone).collect();
        let mut before = Vec::new();
        for other in &others {
            let shown = shown(&self.store, other).await;
            before.extend(self.seen.done("read before a purge", shown));
        }
        let mut beginnings = Vec::new();
        for (session, _) in &there {
            for fork in &session.forks {
                let shown = beginning(&self.store, &session.id, fork).await;
                if let Some(shown) = self.seen.done("read a fork before a purge", shown) {
                    beginnings.push((&session.id, fork, shown));
                }
            }
        }
        for id in &ids {
            self.store.delete_session(id).await.unwrap();
            let long_ago = "UPDATE sessions SET deleted_at_ms=1 WHERE id=?1";
            assert_eq!(main.execute(long_ago, [id]).unwrap(), 1);
        }
        let store = self.store.clone();
        let purge = async {
            let purged = store.purge_deleted(1).await?;
            anyhow::Ok((purged, store.forget_purged_transcripts().await?))
        };
        let purged = self.seen.timed("purge", purge).await;
        if let Some((purged, forgotten)) = self.seen.done("purge", purged) {
            say(&format!("{purged} purged, {forgotten} left the ledger"));
        }
        // A living fork keeps the rows that it shows.
        let forked = |id: &String| {
            let sql = "SELECT EXISTS(SELECT 1 FROM session_lineage_edges e JOIN sessions s
                       ON s.id=e.child_session_id WHERE e.parent_session_id=?1)";
            main.query_row(sql, [id], |row| row.get::<_, bool>(0))
                .unwrap()
        };
        let mut kept = 0;
        for id in &ids {
            if forked(id) {
                kept += 1;
                continue;
            }
            let count = |db: &Connection, tables: &[&str]| {
                let count = |table: &&str| -> i64 {
                    let sql = format!("SELECT count(*) FROM {table} WHERE session_id=?1");
                    db.query_row(&sql, [id], |row| row.get(0)).unwrap()
                };
                tables.iter().map(count).sum::<i64>()
            };
            let in_main = count(&main, &["events", "transcript_anchors", "session_agents"]);
            let home = Connection::open(self.home.path().join("home.sqlite3")).unwrap();
            let in_home = count(&home, &["core_transcript_rows", "core_transcript_sessions"]);
            let sql = "SELECT count(*) FROM settings WHERE key LIKE 'transcript_ledger:%:' || ?1";
            let notes: i64 = main.query_row(sql, [id], |row| row.get(0)).unwrap();
            let left = [in_main, in_home, notes];
            self.seen
                .compare("rows left after a purge", &left, &[0, 0, 0]);
        }
        say(&format!("{kept} purged sessions have a fork"));
        for (session, fork, before) in &beginnings {
            let shown = beginning(&self.store, session, fork).await;
            // One that was purged as well shows nothing any more.
            if ids.contains(fork) {
                let refused = shown.map_err(|error| kind(&error)).err();
                let expected = Some("reads no rows of".to_owned());
                self.seen
                    .compare("a fork purged with its parent", &refused, &expected);
                continue;
            }
            if let Some(after) = self.seen.done("read a fork after a purge", shown) {
                self.seen.compare("a fork after a purge", before, &after);
            }
        }
        let mut read = 0;
        for (other, before) in others.iter().zip(&before) {
            let shown = shown(&self.store, other).await;
            if let Some(after) = self.seen.done("read after a purge", shown) {
                self.seen
                    .compare_shown("the others after a purge", before, &after);
                read += 1;
            }
        }
        say(&format!("{read} others were read again"));
    }

    fn sizes(&self, when: &str) {
        fn size(path: &Path) -> u64 {
            let Ok(info) = std::fs::metadata(path) else {
                return 0;
            };
            if !info.is_dir() {
                return info.len();
            }
            let inside = std::fs::read_dir(path).unwrap();
            inside.map(|entry| size(&entry.unwrap().path())).sum()
        }
        let main = size(&self.file) + size(&self.file.with_extension("sqlite3-wal"));
        let home = self.home.path();
        let ledger = size(&home.join("home.sqlite3")) + size(&home.join("home.sqlite3-wal"));
        let objects = size(&home) - ledger;
        let mb = |bytes: u64| bytes / 1_000_000;
        say(&format!(
            "size {when}: main {} MB, ledger {} MB, Objects {} MB",
            mb(main),
            mb(ledger),
            mb(objects)
        ));
    }
}

async fn rehearse(from: String, dir: &Path, limit: usize) -> Seen {
    let file = dir.join("main.sqlite3");
    let store = World::connect(&file).await.unwrap();
    store.migrate().await.unwrap();
    let began = Instant::now();
    let (to, provider) = (file.clone(), provider());
    let only = provider.clone();
    let copied = tokio::task::spawn_blocking(move || copy_sessions(&from, &only, &to, limit));
    let mut sessions = copied.await.unwrap().unwrap();
    let sum = |of: fn(&Session) -> u64| sessions.iter().map(of).sum::<u64>();
    say(&format!(
        "{} {provider} sessions, {} rows, {} MB, the largest {} MB, copied in {:.1} s",
        sessions.len(),
        sum(|one| one.rows),
        sum(|one| one.bytes) / 1_000_000,
        sessions.last().map_or(0, |last| last.bytes) / 1_000_000,
        began.elapsed().as_secs_f64(),
    ));
    let mut forks = 0;
    for session in &mut sessions {
        let head = store.transcript_head(&session.id).await.unwrap().unwrap();
        assert_eq!(head.providers, [provider.as_str()]);
        session.forks = head.forks.into_iter().map(|(fork, _)| fork).collect();
        forks += session.forks.len();
    }
    say(&format!("{forks} forks read their beginning there"));

    let home = TranscriptHome::new(&store).await;
    // It writes the floor that this release asks for.
    let _ = home.gate();
    let gate = Gate::new(home.path().join("floor.json"));
    // Only this test may move one that the release does not.
    let gate = gate.moving(match provider.as_str() {
        "codex" => MOVABLE,
        _ => &["antigravity"],
    });
    let mut world = World {
        seen: Seen::default(),
        file,
        store,
        home,
        gate,
    };
    world.start("start before").await.unwrap();
    world.sizes("before");

    let began = Instant::now();
    let mut there = Vec::new();
    for session in sessions {
        if let Some(digest) = world.there(&session).await {
            there.push((session, digest));
        }
    }
    let took = began.elapsed().as_secs_f64();
    say(&format!("{} sessions moved in {took:.1} s", there.len()));
    world.sizes("after the move");

    // A start finds the same, and does not need the old rows.
    let moved_index = index(&world.store).await.unwrap();
    let found = world.start("start with all moved").await.unwrap();
    for (id, known) in &moved_index {
        world
            .seen
            .compare("in the index of a start", &Some(known), &found.get(id));
    }
    for (session, digest) in &there {
        match shown(&world.store, session).await {
            Ok(again) => world.seen.compare_shown("after a start", digest, &again),
            Err(error) => world.seen.failed("read after a start", &error),
        }
    }

    let began = Instant::now();
    let mut returned = 0;
    for (session, _) in &there {
        returned += usize::from(world.back(session).await.is_some());
    }
    let took = began.elapsed().as_secs_f64();
    say(&format!("{returned} sessions came back in {took:.1} s"));
    let mut in_ledger = 0;
    for (session, _) in &there {
        let ledger = &world.home.ledger;
        in_ledger += usize::from(ledger.read(|db| is_moved(db, &session.id)).unwrap());
    }
    say(&format!("{in_ledger} are still in the ledger"));
    let left = world.home.ledger.read(copies).unwrap();
    for id in left {
        let ledger = &world.home.ledger;
        let pace = Pace::default();
        let dropped = drop_copy(&pace, ledger, &id);
        if let Err(error) = world.seen.timed("drop a copy", dropped).await {
            world.seen.failed("drop a copy", &error);
        }
    }
    let here = index(&world.store).await.unwrap();
    let found = world.start("start with all back").await.unwrap();
    for (id, known) in &here {
        world.seen.compare(
            "in the index of the last start",
            &Some(known),
            &found.get(id),
        );
    }
    world.sizes("after the return");
    let sessions: Vec<_> = there.into_iter().map(|(session, _)| session).collect();
    world.trash(&sessions).await;
    world.seen.report();
    world.seen
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a Store to read, and a private directory"]
async fn real_transcripts_move_there_and_back() {
    let from = std::env::var("MATRIX_REHEARSAL_FROM").unwrap();
    let dir = PathBuf::from(std::env::var("MATRIX_REHEARSAL_DIR").unwrap());
    let limit = std::env::var("MATRIX_REHEARSAL_LIMIT");
    let limit = limit.map_or(1_000_000, |limit| limit.parse().unwrap());
    // The ledger goes to the temporary directory, which has to be private too.
    assert!(std::env::temp_dir().starts_with(&dir));
    let seen = rehearse(from, &dir, limit).await;
    assert!(seen.is_clean(), "see the lines above");
}

/// The same with a Store that is made up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rehearsal_takes_codex_only_and_finds_no_difference() {
    let old = Old::new().await;
    let taking_part = ["one", "two", "trashed", "deleted", "deleted-fork"];
    let others = [
        "claude",
        "was-claude",
        "fork-1",
        "fork-2",
        "fork-3",
        "fork-4",
    ];
    for id in taking_part.into_iter().chain(others) {
        small(&old, id).await;
    }
    let others = "UPDATE sessions SET provider='claude-code'
                  WHERE id='claude' OR id LIKE 'fork-%';
                  UPDATE session_agents SET provider='claude-code' WHERE session_id='was-claude';
                  UPDATE sessions SET trashed_at_ms=1 WHERE id='trashed';
                  UPDATE sessions SET deleted_at_ms=1 WHERE id LIKE 'deleted%'";
    old.db.execute_batch(others).unwrap();
    // More forks than the ledger has connections for readers. Those of another
    // Provider take no part.
    let forks = ["one", "claude", "fork-1", "fork-2", "fork-3"];
    for fork in forks {
        old.store.upsert_lineage_edge(&edge(fork, 2)).await.unwrap();
    }
    let parents = "UPDATE session_lineage_edges SET parent_session_id='two';
                   UPDATE session_lineage_edges SET parent_session_id='trashed'
                   WHERE child_session_id IN ('fork-4','deleted-fork')";
    // One that is purged together with its parent, and one that lives on.
    for fork in ["fork-4", "deleted-fork"] {
        old.store.upsert_lineage_edge(&edge(fork, 2)).await.unwrap();
    }
    old.db.execute_batch(parents).unwrap();
    let dir = directory();
    let from = old.db.path().unwrap().to_owned();
    let seen = rehearse(from, dir.path(), 10).await;
    assert!(seen.is_clean(), "{:?}", (&seen.unequal, &seen.failures));
    for what in ["gate to the ledger", "gate to the main Store"] {
        let again = if what == "gate to the ledger" { 3 } else { 0 };
        assert_eq!(seen.times[what].len(), 5 + again);
    }
    for (what, count) in [
        (("after a restore", "rows"), 3),
        // The third has a fork that lives on.
        (("rows left after a purge", ""), 2),
        (("a fork after a purge", ""), 1),
        (("a fork purged with its parent", ""), 1),
        (("the others after a purge", "rows"), 2),
    ] {
        assert_eq!(seen.compared.get(&what), Some(&count), "{what:?}");
    }
}
