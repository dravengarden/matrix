//! A ledger with sessions in the Trash, for the tests of every crate.
use super::*;

pub struct Shelf {
    pub(super) _dir: tempfile::TempDir,
    pub(super) path: std::path::PathBuf,
    pub(super) joined: Joined,
    pub(super) now: Arc<std::sync::atomic::AtomicU64>,
    pub(super) steady: std::sync::atomic::AtomicU64,
}
impl Shelf {
    pub fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("ledger");
        let db = Journal::create(&path, &dir.path().join("witness"))?;
        Joined::install_events(&db)?;
        db.write_with(project::install_cleanup)?;
        db.write_with(|tx| {
            tx.execute_batch(crate::tables::LOGIN)?;
            tx.execute_batch(crate::tables::RESETS)?;
            super::super::renewal::install(tx)?;
            crate::tables::install_reader(tx)?;
            Ok(tx.execute_batch(session_push::SCHEMA)?)
        })?;
        Ok(Self::from_db(dir, path, db))
    }

    pub fn close(self) -> tempfile::TempDir {
        drop(self.joined);
        self._dir
    }

    // Only copy a closed fixture. Each case owns its database, witness,
    // owner counter, locks, clock and subsequent transactions.
    pub fn copy_from(seed: &tempfile::TempDir) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("ledger");
        std::fs::create_dir(&path)?;
        for entry in std::fs::read_dir(seed.path().join("ledger"))? {
            let entry = entry?;
            std::fs::copy(entry.path(), path.join(entry.file_name()))?;
        }
        for name in ["witness", "witness.lock"] {
            std::fs::copy(seed.path().join(name), dir.path().join(name))?;
        }
        let db = Journal::open(&path, &dir.path().join("witness"))?;
        ensure!(!db.needs_review(), "fixture did not reopen cleanly");
        // The content counters and triggers live only on the connection.
        content::install(&db)?;
        Ok(Self::from_db(dir, path, db))
    }

    pub(super) fn from_db(dir: tempfile::TempDir, path: std::path::PathBuf, db: Journal) -> Self {
        let now = Arc::new(std::sync::atomic::AtomicU64::new(DAY_MS));
        let clock = now.clone();
        let joined = Joined::new(db, Arc::new(Catalog::default()), "scope".into())
            .with_clock(move || clock.load(std::sync::atomic::Ordering::Relaxed))
            .with_offers(manage::Offers {
                trash: true,
                delete_permanently: true,
                empty_trash: true,
                ..Default::default()
            });
        Self {
            _dir: dir,
            path,
            joined,
            now,
            steady: Default::default(),
        }
    }
    /// A quiet session with this queue, in Trash since the first moment.
    pub fn add(&self, s: &str, queue: &Value, effects: &Value) -> Result<()> {
        let reg = Registration {
            delegation: None,
            scope: None,
            owner: Principal::Person("owner".into()),
            provider: "fixture".into(),
            digest: "digest".into(),
            creation: "first".into(),
            idle_restart: false,
        };
        let mut db = self.joined.db.clone();
        let input = serde_json::from_value(json!({"tag":"message","payload":s}))?;
        db.accept(&key(s), "one", &input)?;
        let state = json!({"cursor":{"phase":"idle","queue":queue,"current":null}});
        db.commit(serde_json::from_value(json!({
            "actor":key(s),"input_id":"one","source_pos":1,"expected_rev":0,
            "proposal":{"state":state.to_string(),"log":[],"messages":[],"timers":[],"effects":effects}
        }))?)?;
        db.write_with(|tx| {
            tx.execute(
                "INSERT INTO service_sessions VALUES(?,?)",
                (s, serde_json::to_vec(&reg)?),
            )?;
            tx.execute("INSERT INTO service_trash VALUES(?,1)", [s])?;
            moved(tx, s, 1, s)
        })
    }
    pub fn db(&self) -> Journal {
        self.joined.db.clone()
    }
    pub fn texts(&self, sql: &str) -> Result<Vec<String>> {
        self.joined.db.read_with(|tx| {
            Ok(tx
                .prepare(sql)?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
    }
    /// What the page is told of it: how many days it waited.
    pub(super) fn shown(&self, s: &str) -> Result<Option<u64>> {
        let cursor = json!({"phase":"idle","queue":[],"current":null});
        let (_, _, ms) = self
            .joined
            .db
            .read_with(|tx| self.joined.describe_trash(tx, s, &cursor))?;
        Ok(ms.map(|ms| ms / DAY_MS))
    }
    pub fn run(&self, sql: &str) -> Result<()> {
        self.joined.db.write_with(|tx| Ok(tx.execute_batch(sql)?))
    }
    pub fn service(&self) -> &Joined {
        &self.joined
    }
    pub fn with(mut self, change: impl FnOnce(Joined) -> Result<Joined>) -> Result<Self> {
        self.joined = change(self.joined)?;
        Ok(self)
    }
    /// Out of the Trash, with nothing else changed.
    pub fn lift(&self, s: &str) -> Result<()> {
        self.joined.db.write_with(|tx| {
            tx.execute("DELETE FROM service_trash WHERE session=?", [s])?;
            back(tx, s, (self.joined.now)())
        })
    }
    pub(super) fn call(&self, caller: &str, child: &str, notice: &str) -> Result<()> {
        self.run(&format!(
            "INSERT INTO agent_calls VALUES('{caller}-{child}','{caller}','{child}','d',NULL,NULL,'task',
             'scope','{child}','{caller}','t',1,'finished',2,'done','{notice}')"
        ))
    }
    pub fn plan(&self, sessions: &[&str]) -> Result<Vec<Value>> {
        sessions
            .iter()
            .map(|s| {
                self.joined.db.read_with(|tx| {
                    let (version, content) = (version(tx, s)?, content::version(tx, s)?);
                    Ok(json!({"session":s,"version":version.unwrap_or(0),"content":content.unwrap_or(0)}))
                })
            })
            .collect()
    }
    pub(super) fn ask(&self, ask: &Value) -> Result<TrashState> {
        let who = Caller::Person {
            subject: "owner".into(),
        };
        self.joined
            .trash_change(&who, &serde_json::from_value(ask.clone())?)
    }
    pub fn erase_as(&self, operation: &str, plan: &[Value]) -> Result<TrashState> {
        self.ask(&json!({"tag":"erase","operation":operation,"sessions":plan}))
    }
    pub fn erase(&self, sessions: &[&str]) -> Result<Vec<String>> {
        let state = self.erase_as(&format!("e-{}", sessions.join("-")), &self.plan(sessions)?)?;
        ensure!(state.kept.is_empty(), "{:?}", state.kept[0].reason);
        Ok(state.gone.iter().map(|g| g.session.to_string()).collect())
    }
    pub(super) fn refusal(&self, s: &str) -> Result<String> {
        Ok(self.erase(&[s]).err().context("was deleted")?.to_string())
    }
    /// Back and to the Trash again, at the same moment as before.
    pub(super) fn replace(&self, s: &str) -> Result<()> {
        self.joined.db.write_with(|tx| {
            back(tx, s, (self.joined.now)())?;
            moved(tx, s, 1, "again")
        })
    }
    pub(super) fn waited(&self, s: &str, days: u64) -> Result<()> {
        self.run(&format!(
            "UPDATE service_trash_moves SET waited={} WHERE session='{s}'",
            days * DAY_MS
        ))
    }
    /// One look after both clocks went on by a minute.
    pub(super) fn look(&self) -> Result<Vec<String>> {
        self.jump(60_000, 60_000)
    }
    pub(super) fn jump(&self, day: i64, steady: u64) -> Result<Vec<String>> {
        use std::sync::atomic::Ordering::Relaxed;
        self.now
            .store(self.now.load(Relaxed).saturating_add_signed(day), Relaxed);
        self.joined
            .expire_trash(|| self.steady.fetch_add(steady, Relaxed) + steady)
    }
    pub(super) fn count(&self, table: &str) -> Result<u64> {
        self.joined.db.read_with(|tx| {
            Ok(tx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?)
        })
    }
    pub fn left(&self) -> Result<Vec<String>> {
        self.joined.db.read_with(|tx| {
            Ok(tx
                .prepare("SELECT session FROM service_sessions ORDER BY session")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
    }
}
