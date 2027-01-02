//! What a copy of the ledger cannot know by itself about a session: the main
//! reads much of it from its own memory, such as what an account allows now.
//! The main sends the finished rows, and the copy only shows them.
use super::*;
use aside::Mutex;
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

/// A session as its person sees it, in the list and opened.
#[derive(Serialize, Deserialize)]
pub(crate) struct Fact {
    pub(super) list: Summary,
    /// None when only the main can show it.
    pub(super) page: Option<Summary>,
    /// Its account is on hold, so a waiting prompt says so.
    held: bool,
}

impl Joined {
    /// None when the session is gone. Bounded like one row of the list and one
    /// opened conversation without its messages.
    pub(crate) fn fact(&self, person: &str, session: &str) -> Result<Option<Vec<u8>>> {
        let owner = Principal::Person(person.to_owned());
        let reg = match self.find_registration(session) {
            Ok(None) => return Ok(None),
            Err(e) if !self.unreadable(session) => return Err(e),
            found => found.ok().flatten(),
        };
        let row = vec![(0, session.to_owned(), reg.clone())];
        let mut list = self.rows(&owner, row)?.pop().context("a row")?;
        let service = reg.as_ref().map(|reg| (reg, self.reader(reg)));
        let mut page = service.as_ref().and_then(|(reg, service)| {
            let mut page = service.summary(session, reg).ok()?;
            service.manage(&owner, reg, &mut page).ok()?;
            Some(page)
        });
        // The copy reads these from the ledger, and its own number.
        for row in [Some(&mut list), page.as_mut()].into_iter().flatten() {
            (row.last, row.changed_ms, row.created_ms) = (0, 0, 0);
            (row.context, row.order) = (None, None);
        }
        Ok(Some(serde_json::to_vec(&Fact {
            list,
            page,
            held: service.is_some_and(|(_, service)| {
                matches!((service.gate)(session), StartGate::AccountHold)
            }),
        })?))
    }

    pub(crate) fn sessions(&self) -> Result<Vec<String>> {
        self.db.read_with(|tx| {
            let mut all = tx.prepare("SELECT session FROM service_sessions")?;
            let all = all.query_map([], |r| r.get(0))?;
            Ok(all.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The same reads as on the main, from a copy and the rows that came with it.
    pub(crate) fn from_copy(mut self, facts: Arc<Store>) -> Self {
        let held = facts.clone();
        self.notices = order::Notices::copied(facts.order());
        self.copied = Some(facts);
        self.with_admission(move |session| match held.fact(session) {
            Ok(fact) if fact.held => StartGate::AccountHold,
            _ => StartGate::Open,
        })
    }
}

/// On the disk of a copy, beside its ledger: the rows, and the last answers of
/// the main that no copy can give.
pub(crate) struct Store(Mutex<Connection>);

/// What the last message of the main said.
pub(crate) struct News {
    pub(crate) order: u64,
    /// When it came, by the clock of this host.
    pub(crate) at_ms: u64,
    pub(crate) facts: Vec<(String, Option<Vec<u8>>)>,
}

const ANSWERS: u64 = 64 << 20;

impl Store {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-1024;
             CREATE TABLE IF NOT EXISTS facts(key TEXT PRIMARY KEY, value BLOB NOT NULL) STRICT;
             CREATE TABLE IF NOT EXISTS answers(key TEXT PRIMARY KEY, at_ms INTEGER NOT NULL, value BLOB NOT NULL) STRICT;
             CREATE TABLE IF NOT EXISTS stands(one INTEGER PRIMARY KEY CHECK(one=1), at_ms INTEGER NOT NULL, state INTEGER NOT NULL) STRICT;
             INSERT OR IGNORE INTO stands VALUES(1,0,0);",
        )?;
        Ok(Self(Mutex::new(db)))
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn order(&self) -> u64 {
        self.stands().map_or(0, |s| s.0)
    }

    /// The number of the state that is here, and when the main last spoke.
    pub(crate) fn stands(&self) -> Result<(u64, u64)> {
        Ok(self
            .db()
            .query_row("SELECT state,at_ms FROM stands", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?)
    }

    pub(crate) fn fact(&self, session: &str) -> Result<Fact> {
        let value = self.value(&format!("s/{session}"))?;
        Ok(serde_json::from_slice(
            &value.context("only the main knows")?,
        )?)
    }

    fn value(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let db = self.db();
        let mut one = db.prepare_cached("SELECT value FROM facts WHERE key=?")?;
        Ok(one.query_row([key], |r| r.get(0)).optional()?)
    }

    /// Every key with its value, for a comparison with the main.
    pub(crate) fn all<T>(&self, each: impl Fn(&str, &[u8]) -> T) -> Result<Vec<(String, T)>> {
        let db = self.db();
        let mut all = db.prepare("SELECT key,value FROM facts ORDER BY key")?;
        let all = all.query_map([], |r| {
            let key: String = r.get(0)?;
            let one = each(&key, r.get_ref(1)?.as_blob()?);
            Ok((key, one))
        })?;
        Ok(all.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn put(&self, news: &News) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        for (key, value) in &news.facts {
            match value {
                Some(value) => tx
                    .prepare_cached(
                        "INSERT INTO facts VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=?2",
                    )?
                    .execute((key, value))?,
                None => tx.execute("DELETE FROM facts WHERE key=?", [key])?,
            };
        }
        tx.execute(
            "UPDATE stands SET at_ms=?, state=max(state,?)",
            (news.at_ms, news.order),
        )?;
        Ok(tx.commit()?)
    }

    pub(crate) fn answer(&self, key: &str) -> Result<Option<(u64, Vec<u8>)>> {
        let db = self.db();
        let mut one = db.prepare_cached("SELECT at_ms,value FROM answers WHERE key=?")?;
        Ok(one
            .query_row([key], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    pub(crate) fn keep(&self, key: &str, at_ms: u64, value: &[u8]) -> Result<()> {
        let db = self.db();
        db.execute(
            "INSERT INTO answers VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET at_ms=?2,value=?3",
            (key, at_ms, value),
        )?;
        let size: u64 = db.query_row(
            "SELECT coalesce(sum(length(value)),0) FROM answers",
            [],
            |r| r.get(0),
        )?;
        if size > ANSWERS {
            db.execute(
                "DELETE FROM answers WHERE key IN(SELECT key FROM answers ORDER BY at_ms LIMIT max(8,(SELECT count(*)/4 FROM answers)))",
                [],
            )?;
        }
        Ok(())
    }
}
