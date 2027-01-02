//! Single messages of one conversation, each by its number. No read here walks
//! through the messages before them, however long the conversation is.
use super::*;
use ledger::Status;

/// What an agent got last is among as many: a queue holds fewer messages.
const SENT: usize = 256;

/// Messages with their numbers, and the number to go on with.
pub type Numbered = (Vec<(u64, Entry)>, Option<u64>);

/// The state in which a message was found that is to be repeated.
#[derive(Clone)]
pub struct Seen {
    newest: u64,
    cleared: u64,
}

impl Seen {
    fn read(tx: &Transaction<'_>, session: &str) -> Result<Self> {
        Ok(Self {
            newest: tx.query_row(
                "SELECT coalesce(max(rowid),0) FROM service_ops WHERE session=?",
                [session],
                |r| r.get(0),
            )?,
            cleared: clearing::position(tx, session)?,
        })
    }

    /// Nothing else came to the session before `own`, which is stored already.
    pub(super) fn holds(&self, tx: &Transaction<'_>, session: &str, own: &str) -> Result<()> {
        let other: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND rowid>? AND id<>?)",
            (session, self.newest, command(own)),
            |r| r.get(0),
        )?;
        ensure!(
            !other && clearing::position(tx, session)? == self.cleared,
            CHANGED
        );
        Ok(())
    }
}

impl Joined {
    fn page_after(&self, owner: &Principal, session: &str, after: u64) -> Result<RecordPage> {
        let read = Request::History(History {
            tag: HistoryTag::History,
            session: session.into(),
            after: (after > 0).then_some(PageCursor { position: after }),
        });
        match self.read(owner, &read)? {
            Response::RecordPage(page) => Ok(page),
            _ => bail!("no record"),
        }
    }

    fn row(&self, owner: &Principal, session: &str, number: u64) -> Result<Option<Entry>> {
        if i64::try_from(number).is_err() {
            return Ok(None);
        }
        let id: Option<String> = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT id FROM service_ops WHERE rowid=? AND session=?",
                    (number, session),
                    |r| r.get(0),
                )
                .optional()?)
        })?;
        let Some(id) = id else { return Ok(None) };
        let page = self.page_after(owner, session, number - 1)?;
        Ok(page.items.into_iter().find(|e| command(&e.prompt) == id))
    }

    /// The message with this number, as the page shows it to the owner of the
    /// session that asks.
    pub fn numbered(&self, caller: &str, session: &str, number: u64) -> Result<Option<Entry>> {
        let owner = Principal::Person(self.person(caller)?);
        self.registration(session)?;
        self.lane(session)?.row(&owner, session, number)
    }

    /// The newest messages before this number, and the number to go on with.
    /// It looks at `limit` commands, and not each of them is a message.
    pub fn numbered_before(
        &self,
        caller: &str,
        session: &str,
        before: Option<u64>,
        limit: usize,
    ) -> Result<Numbered> {
        let owner = Principal::Person(self.person(caller)?);
        self.registration(session)?;
        let service = self.lane(session)?;
        let mut rows = self.db.read_with(|tx| {
            let mut stmt = tx.prepare_cached(
                "SELECT rowid,id FROM service_ops WHERE session=? AND rowid<? ORDER BY rowid DESC LIMIT ?",
            )?;
            let before = before.map_or(i64::MAX, |n| i64::try_from(n).unwrap_or(i64::MAX));
            Ok(stmt
                .query_map((session, before, limit + 1), |r| {
                    Ok((r.get::<_, u64>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let more = rows.len() > limit;
        rows.truncate(limit);
        let (Some((last, _)), Some((first, _))) = (rows.first(), rows.last()) else {
            return Ok((Vec::new(), None));
        };
        let (last, next) = (*last, more.then_some(*first));
        let (mut after, mut found) = (first - 1, Vec::new());
        // Each page ends at least one row further.
        loop {
            let page = service.page_after(&owner, session, after)?;
            for entry in page.items {
                let id = command(&entry.prompt);
                if let Some((number, _)) = rows.iter().find(|(_, known)| *known == id) {
                    found.push((*number, entry));
                }
            }
            match page.next {
                Some(next) if next.position > after && next.position < last => {
                    after = next.position;
                }
                _ => break,
            }
        }
        found.reverse();
        Ok((found, next))
    }

    /// The last message that the agent itself got in this conversation, if its
    /// turn ended without an answer. One that never went out, or was taken out
    /// of the queue or changed there, is not one of them.
    pub(super) fn failed(&self, owner: &Principal, session: &str) -> Result<Option<(Entry, Seen)>> {
        let (seen, sent) = self.db.read_with(|tx| {
            let mut stmt = tx.prepare_cached(
                "SELECT n,id,ended FROM (SELECT o.rowid AS n,o.id,o.attempt,
                  (SELECT f.position FROM service_end e JOIN service_frames f
                   ON f.session=e.session AND f.epoch=e.worker AND f.seq=e.position
                   WHERE e.attempt=o.attempt AND e.session=o.session) AS ended
                  FROM service_ops o WHERE o.session=?1 AND o.attempt IS NOT NULL
                  AND NOT EXISTS(SELECT 1 FROM service_dropped d WHERE d.session=o.session AND d.id=o.id)
                  ORDER BY o.rowid DESC LIMIT ?2)
                 JOIN attempts a ON a.attempt_id=attempt ORDER BY a.number DESC",
            )?;
            let sent = stmt
                .query_map((session, SENT), |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<rusqlite::Result<Vec<(u64, String, Option<u64>)>>>()?;
            Ok((Seen::read(tx, session)?, sent))
        })?;
        for (number, id, ended) in sent {
            match self.prompt_status(session, &id)? {
                Status::Recorded(_, a::Outcome::NotWritten(_)) | Status::Waiting => continue,
                Status::Recorded(_, a::Outcome::Written(_)) => {}
                _ => return Ok(None),
            }
            // What the agent got before a reset is not its conversation now.
            if ended.is_none_or(|at| at <= seen.cleared) {
                return Ok(None);
            }
            let Some(entry) = self.row(owner, session, number)? else {
                continue;
            };
            let failed = entry.origin.is_none() && matches!(entry.state, Visible::Ended(_));
            return Ok(failed.then_some((entry, seen)));
        }
        Ok(None)
    }
}
