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
    pub(crate) fn with_copy(mut self, facts: Arc<Store>) -> Self {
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
    /// The position of the ledger that it belongs to.
    pub(crate) ledger: u64,
    /// The last change that is told without a session, such as one of a folder.
    pub(crate) general: u64,
    pub(crate) facts: Vec<(String, Option<Vec<u8>>)>,
}

const ANSWERS: u64 = 64 << 20;
/// No earlier answer is shown after so long.
const ANSWER_MS: u64 = 3 * 86_400_000;

impl Store {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-1024; PRAGMA secure_delete=ON;
             CREATE TABLE IF NOT EXISTS facts(key TEXT PRIMARY KEY, value BLOB NOT NULL) STRICT;
             CREATE TABLE IF NOT EXISTS answers(key TEXT PRIMARY KEY, at_ms INTEGER NOT NULL, state INTEGER NOT NULL, value BLOB NOT NULL) STRICT;
             CREATE TABLE IF NOT EXISTS stands(one INTEGER PRIMARY KEY CHECK(one=1), at_ms INTEGER NOT NULL, state INTEGER NOT NULL, ledger INTEGER NOT NULL, general INTEGER NOT NULL, changed_ms INTEGER NOT NULL) STRICT;
             INSERT OR IGNORE INTO stands VALUES(1,0,0,0,0,0);",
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

    /// The rows that are here belong to a ledger at least as new as this.
    pub(crate) fn ledger(&self) -> Result<u64> {
        let db = self.db();
        Ok(db.query_row("SELECT ledger FROM stands", [], |r| r.get(0))?)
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
                None => {
                    // No earlier answer may still tell of it.
                    if key.starts_with("s/") {
                        tx.execute("DELETE FROM answers", [])?;
                    }
                    tx.execute("DELETE FROM facts WHERE key=?", [key])?
                }
            };
        }
        tx.execute(
            "UPDATE stands SET at_ms=?, state=max(state,?), ledger=max(ledger,?), general=max(general,?)",
            (news.at_ms, news.order, news.ledger, news.general),
        )?;
        Ok(tx.commit()?)
    }

    /// Only an answer that has every change which is known here.
    pub(crate) fn answer(&self, key: &str, now_ms: u64) -> Result<Option<(u64, Vec<u8>)>> {
        let db = self.db();
        let mut one =
            db.prepare_cached("SELECT a.at_ms,a.value FROM answers a,stands s WHERE a.key=? AND a.at_ms>? AND a.state>=s.general AND a.at_ms>s.changed_ms")?;
        Ok(one
            .query_row((key, now_ms.saturating_sub(ANSWER_MS)), |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?)
    }

    /// A person changed something from here that no notice tells of.
    pub(crate) fn changed(&self, at_ms: u64) -> Result<()> {
        let db = self.db();
        db.execute("UPDATE stands SET changed_ms=max(changed_ms,?)", [at_ms])?;
        Ok(())
    }

    /// The main says now that there is no such answer. Whether there was one.
    pub(crate) fn forget(&self, key: &str) -> Result<bool> {
        Ok(self
            .db()
            .execute("DELETE FROM answers WHERE key=?", [key])?
            > 0)
    }

    /// What is too old goes, and what was deleted leaves the log file too.
    pub(crate) fn fold(&self, now_ms: u64) -> Result<()> {
        let db = self.db();
        db.execute(
            "DELETE FROM answers WHERE at_ms<=?",
            [now_ms.saturating_sub(ANSWER_MS)],
        )?;
        Ok(db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?)
    }

    /// `at_ms` and `state` are those of this host when it asked. What came later
    /// may be missing in the answer.
    pub(crate) fn keep(&self, key: &str, at_ms: u64, state: u64, value: &[u8]) -> Result<()> {
        let db = self.db();
        db.execute(
            "INSERT INTO answers VALUES(?1,?2,?3,?4) ON CONFLICT(key) DO UPDATE SET at_ms=?2,state=?3,value=?4 WHERE at_ms<=?2",
            (key, at_ms, state, value),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_earlier_answer_outlives_what_it_tells_of() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("node.sqlite");
        let store = Store::open(&file)?;
        let (day, text) = (86_400_000, b"text of a conversation");
        let news = |order, value: Option<&[u8]>| News {
            order,
            at_ms: 0,
            ledger: order,
            general: 0,
            facts: vec![("s/n-a".into(), value.map(<[u8]>::to_vec))],
        };
        store.put(&news(1, Some(text)))?;
        store.keep("list", day, 1, text)?;
        assert!(store.answer("list", 3 * day)?.is_some());
        assert!(store.answer("list", 5 * day)?.is_none(), "too old");
        assert!(store.forget("list")? && !store.forget("list")?);

        store.keep("list", day, 1, text)?;
        store.put(&news(2, None))?;
        assert!(store.answer("list", day)?.is_none());
        store.fold(day)?;
        for part in ["", "-wal"] {
            let bytes = std::fs::read(tmp.path().join(format!("node.sqlite{part}")))?;
            assert!(!bytes.windows(text.len()).any(|w| w == text), "{part}");
        }
        assert_eq!(store.ledger()?, 2);

        // A folder changed while an answer was under way, or a setting did.
        let usable = || Ok::<_, anyhow::Error>(store.answer("list", day)?.is_some());
        store.keep("list", day, 2, text)?;
        assert!(usable()?);
        store.put(&News {
            general: 3,
            ..news(3, None)
        })?;
        assert!(!usable()?);
        store.keep("list", day + 1, 2, text)?;
        assert!(!usable()?);
        store.keep("list", day + 2, 3, text)?;
        assert!(usable()?);
        store.changed(day + 3)?;
        assert!(!usable()?);
        Ok(())
    }
}
