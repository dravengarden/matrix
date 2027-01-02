//! The text of one assistant message. The ledger is held for one short slice
//! of the transcript at a time, and the slices are looked at after that.
//! Nothing from before the person cleared the conversation is read.
use super::*;

/// The most events and bytes of a transcript read for one message.
const EVENTS: usize = 8192;
const BYTES: usize = 16 << 20;
/// The same of one slice. A single longer event is a slice of its own.
const SLICE: (usize, usize) = (256, 256 << 10);
/// What can have come since the message was not found a moment ago.
const LATE: usize = 512;

/// One walk through the transcript, back from its end or on from an event.
struct Walk<'a> {
    service: &'a Joined,
    session: &'a str,
    back: bool,
    at: u64,
    cleared: Option<u64>,
    events: usize,
    bytes: usize,
}

impl<'a> Walk<'a> {
    fn new(service: &'a Joined, session: &'a str, back: bool, at: u64) -> Self {
        Self {
            service,
            session,
            back,
            at,
            cleared: None,
            events: 0,
            bytes: 0,
        }
    }

    /// The next events, none at the end. A Clear in between ends the walk
    /// with an error, because what was read before it is gone.
    fn next(&mut self) -> Result<Vec<(u64, String)>> {
        let (session, at) = (self.session, self.at);
        let sql = if self.back {
            "SELECT position,frame FROM service_frames JOIN transcript_events USING(session,epoch,seq)
             WHERE session=?1 AND position>?2 AND position<=?3 ORDER BY position DESC LIMIT ?4"
        } else {
            "SELECT position,frame FROM service_frames JOIN transcript_events USING(session,epoch,seq)
             WHERE session=?1 AND position>?2 AND position>=?3 ORDER BY position LIMIT ?4"
        };
        let (cleared, rows) = self.service.db.read_with(|tx| {
            let cleared = clearing::position(tx, session)?;
            let mut stmt = tx.prepare_cached(sql)?;
            let mut found = stmt.query((session, cleared, at, SLICE.0))?;
            let (mut rows, mut bytes) = (Vec::new(), 0);
            while bytes < SLICE.1
                && let Some(row) = found.next()?
            {
                let frame: String = row.get(1)?;
                bytes += frame.len();
                rows.push((row.get(0)?, frame));
            }
            Ok((cleared, rows))
        })?;
        ensure!(
            *self.cleared.get_or_insert(cleared) == cleared,
            Failure("not_found", MISSING)
        );
        self.events += rows.len();
        self.bytes += rows.iter().map(|(_, frame)| frame.len()).sum::<usize>();
        if let Some((last, _)) = rows.last() {
            self.at = if self.back { last - 1 } else { last + 1 };
        }
        Ok(rows)
    }
}

impl Joined {
    /// Also while its turn still runs, and then whether anything follows it. A
    /// place in the transcript names a message that has no ID of its own.
    /// `again` only looks at what may be new since it was not found.
    pub(super) fn said_in_message(
        &self,
        s: &str,
        id: &str,
        again: bool,
    ) -> Result<Option<(String, bool)>> {
        let first = match id.strip_prefix(s).and_then(|tail| tail.strip_prefix(':')) {
            Some(position) => position.parse().ok(),
            None => self.beginning(s, id, if again { LATE } else { EVENTS })?,
        };
        let Some(first) = first else { return Ok(None) };
        let mut walk = Walk::new(self, s, false, first);
        let (mut text, mut name) = (String::new(), None);
        while walk.events < EVENTS && walk.bytes < BYTES {
            let rows = walk.next()?;
            if rows.is_empty() {
                break;
            }
            for (position, raw) in rows {
                let start = position == first;
                match body::Body::said(&raw)? {
                    body::Said::Text(chunk, id) if start || (id == name && !text.is_empty()) => {
                        name = id;
                        text.push_str(&chunk);
                        ensure!(
                            text.len() <= 1_048_576,
                            Failure::invalid("The message is too large to present")
                        );
                    }
                    body::Said::Aside
                        if !start
                            && matches!(body::Body::decode(&raw)?, body::Body::Observation) => {}
                    _ => return Ok((!text.trim().is_empty()).then_some((text, true))),
                }
            }
        }
        Ok((!text.trim().is_empty()).then_some((text, false)))
    }

    /// The first event of the message with this ID, newest events first.
    fn beginning(&self, s: &str, id: &str, most: usize) -> Result<Option<u64>> {
        let quoted = json!(id).to_string();
        let mut walk = Walk::new(self, s, true, i64::MAX as u64);
        let mut found = None;
        while walk.events < most {
            let rows = walk.next()?;
            if rows.is_empty() {
                return Ok(found);
            }
            if walk.bytes > BYTES {
                return Ok(None);
            }
            for (position, raw) in rows {
                if raw.contains(&quoted)
                    && let body::Body::Text(_, Some(Value::String(name))) =
                        body::Body::decode(&raw)?
                    && name == id
                {
                    found = Some(position);
                } else if found.is_some() && !matches!(body::Body::said(&raw)?, body::Said::Aside) {
                    return Ok(found);
                }
            }
        }
        // With more events before these the message may have begun earlier.
        Ok(None)
    }
}
