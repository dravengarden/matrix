//! One ordered stream per authenticated binding. The caller owns the ledger
//! transaction and must roll it back on error. Only a committed position may
//! be acknowledged. Arrival alone never authorizes an effect.
use machine_wire::{Frame, FromPeer, MachineFrame, RuntimeEvent};
use rusqlite::{OptionalExtension, Transaction, params};

const MAX_PENDING: u64 = 8192;
const MAX_BYTES: u64 = 64 << 20;
const PAGE_BYTES: usize = 1 << 20;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Foreign,
    Conflict,
    Limit,
    OutOfOrder,
    Damaged,
    Storage,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "transcript {self:?}")
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy)]
pub struct Stream<'a> {
    session: &'a str,
    epoch: &'a str,
}

/// A complete, validated frame. Preserve original bytes on replay.
pub struct Event {
    sequence: u64,
    number: Option<u64>,
    opaque: bool,
    raw: String,
}

impl Event {
    /// Machine position for replay and raw page cursors only.
    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    /// Committed session number on a page. Link-only frames have none.
    pub fn session_sequence(&self) -> Option<u64> {
        self.number
    }

    /// Unknown at ingestion. Keep as history only, even after an upgrade.
    pub fn is_opaque(&self) -> bool {
        self.opaque
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Position {
    /// Contiguous prefix committed together with its effects.
    pub through: u64,
    /// Contiguous frames on disk, including unapplied ones.
    pub received: u64,
    /// A higher value means replay is required from received + 1.
    pub observed: u64,
}

impl Position {
    fn checked(self) -> Result<Self> {
        if self.through > self.received
            || self.received > self.observed
            || self.received - self.through > MAX_PENDING
        {
            return Err(Error::Damaged);
        }
        Ok(self)
    }
}

pub struct Page {
    pub events: Vec<Event>,
    pub position: Position,
}

pub fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(include_str!("schema.sql"))?;
    Ok(())
}

impl<'a> Stream<'a> {
    pub fn new(session: &'a str, epoch: &'a str) -> Result<Self> {
        if [session, epoch]
            .iter()
            .any(|s| s.is_empty() || s.len() > 256 || s.contains('\0'))
        {
            return Err(Error::Invalid);
        }
        Ok(Self { session, epoch })
    }

    pub fn decode(self, raw: String) -> Result<Event> {
        self.decode_inner(raw, false)
    }

    fn decode_inner(self, raw: String, report: bool) -> Result<Event> {
        let frame = if report {
            machine_wire::decode_report(&raw)
        } else {
            machine_wire::decode_from(FromPeer::Machine, &raw)
        };
        let Ok(MachineFrame::Runtime {
            frame:
                Frame::WorkerEvent {
                    session_id,
                    worker_epoch,
                    runtime_seq,
                    event,
                    ..
                },
        }) = frame
        else {
            return Err(Error::Invalid);
        };
        let opaque = matches!(
            event,
            RuntimeEvent::Unknown { .. } | RuntimeEvent::Malformed
        );
        if session_id != self.session || worker_epoch != self.epoch {
            return Err(Error::Foreign);
        }
        if i64::try_from(runtime_seq).is_err() {
            return Err(Error::Limit);
        }
        Ok(Event {
            sequence: runtime_seq,
            number: None,
            opaque,
            raw,
        })
    }

    pub fn position(self, tx: &Transaction<'_>) -> Result<Position> {
        let pos = tx.query_row(
            "SELECT applied,received,observed FROM transcript_heads WHERE session=? AND epoch=?",
            [self.session, self.epoch],
            |row| Ok(Position {
                through: row.get(0)?,
                received: row.get(1)?,
                observed: row.get(2)?,
            }),
        ).optional()?.unwrap_or_default();
        pos.checked()
    }

    /// Remember a snapshot or replay request even if no frame came with it.
    /// Older snapshots cannot close a hole.
    pub fn observe(self, tx: &Transaction<'_>, sequence: u64) -> Result<()> {
        if i64::try_from(sequence).is_err() {
            return Err(Error::Limit);
        }
        tx.execute(
            "INSERT INTO transcript_heads(session,epoch,received,observed,bytes) VALUES(?,?,0,?,0)
             ON CONFLICT(session,epoch) DO UPDATE SET observed=excluded.observed
             WHERE observed<excluded.observed",
            params![self.session, self.epoch, sequence],
        )?;
        self.register(tx)
    }

    fn register(self, tx: &Transaction<'_>) -> Result<()> {
        tx.execute(
            "INSERT OR IGNORE INTO transcript_streams(session,epoch) VALUES(?,?)",
            [self.session, self.epoch],
        )?;
        Ok(())
    }

    fn stored(self, tx: &Transaction<'_>, sequence: u64) -> Result<Option<String>> {
        Ok(tx
            .query_row(
                "SELECT frame FROM transcript_events WHERE session=? AND epoch=? AND seq=?",
                params![self.session, self.epoch, sequence],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Buffer a frame without consuming it. Equal replays do nothing.
    pub fn receive(self, tx: &Transaction<'_>, raw: String) -> Result<Position> {
        self.buffer(tx, self.decode(raw)?)
    }

    /// Preserve a validated worker envelope with a broken body as opaque
    /// evidence. The caller records a session issue in this transaction.
    pub fn receive_report(
        self,
        tx: &Transaction<'_>,
        raw: String,
        position: u64,
        invalid: bool,
    ) -> Result<Position> {
        let mut event = self.decode_inner(raw, true)?;
        if event.sequence != position {
            return Err(Error::Invalid);
        }
        event.opaque |= invalid;
        self.buffer(tx, event)
    }

    fn buffer(self, tx: &Transaction<'_>, event: Event) -> Result<Position> {
        let seq = event.sequence;
        let mut pos = self.position(tx)?;
        if let Some(old) = self.stored(tx, seq)? {
            if old != event.raw {
                return Err(Error::Conflict);
            }
            return Ok(pos);
        }
        if seq <= pos.received {
            return Err(Error::Damaged);
        }
        if seq - pos.through > MAX_PENDING {
            return Err(Error::Limit);
        }
        // Reserve room to fill the first hole even under out-of-order load.
        let budget = if seq == pos.through + 1 {
            MAX_BYTES
        } else {
            MAX_BYTES - machine_wire::MAX_FRAME_BYTES as u64
        };
        pos.observed = pos.observed.max(seq);
        if seq == pos.received + 1 {
            pos.received = seq;
            if seq < pos.observed {
                let mut stmt = tx.prepare(
                    "SELECT seq FROM transcript_events WHERE session=? AND epoch=? AND seq>? ORDER BY seq"
                )?;
                let mut rows = stmt.query(params![self.session, self.epoch, seq])?;
                while let Some(row) = rows.next()? {
                    let n: u64 = row.get(0)?;
                    if n != pos.received + 1 {
                        break;
                    }
                    pos.received = n;
                }
            }
        }
        if tx.execute(
            "INSERT INTO transcript_heads(session,epoch,received,observed,bytes) VALUES(?,?,?,?,?)
             ON CONFLICT(session,epoch) DO UPDATE SET received=excluded.received,
             observed=excluded.observed, bytes=bytes+excluded.bytes WHERE bytes+excluded.bytes<=?",
            params![
                self.session,
                self.epoch,
                pos.received,
                pos.observed,
                event.raw.len(),
                budget
            ],
        )? != 1
        {
            return Err(Error::Limit);
        }
        self.register(tx)?;
        tx.execute(
            "INSERT INTO transcript_events(session,epoch,seq,frame) VALUES(?,?,?,?)",
            params![self.session, self.epoch, seq, event.raw],
        )?;
        if event.opaque {
            tx.execute(
                "INSERT INTO transcript_opaque(session,epoch,seq) VALUES(?,?,?)",
                params![self.session, self.epoch, seq],
            )?;
        }
        Ok(pos)
    }

    fn was_opaque(self, tx: &Transaction<'_>, sequence: u64) -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM transcript_opaque WHERE session=? AND epoch=? AND seq=?)",
            params![self.session, self.epoch, sequence],
            |r| r.get::<_, bool>(0),
        )?)
    }

    fn checked(self, was_opaque: bool, sequence: u64, raw: String) -> Result<Event> {
        let mut event = self
            .decode_inner(raw, was_opaque)
            .map_err(|_| Error::Damaged)?;
        if event.sequence != sequence {
            return Err(Error::Damaged);
        }
        event.opaque |= was_opaque;
        Ok(event)
    }

    /// Compute the proposal outside the writer from this immutable input.
    pub fn next(self, tx: &Transaction<'_>) -> Result<Option<Event>> {
        let pos = self.position(tx)?;
        if pos.through == pos.received {
            return Ok(None);
        }
        let seq = pos.through + 1;
        let raw = self.stored(tx, seq)?.ok_or(Error::Damaged)?;
        self.checked(self.was_opaque(tx, seq)?, seq, raw).map(Some)
    }

    /// Read with next() in one snapshot. The candidate is provisional
    /// until advance_accepted commits with this event's turn and effects.
    pub fn candidate(self, tx: &Transaction<'_>) -> Result<u64> {
        let last: u64 = tx.query_row(
            "SELECT coalesce(max(number),0) FROM transcript_numbers WHERE session=?",
            [self.session],
            |row| row.get(0),
        )?;
        if last >= 9_007_199_254_740_991 {
            return Err(Error::Limit);
        }
        Ok(last + 1)
    }

    /// Accept exactly the event and number evaluated by the session.
    /// Return every error to the ledger so that the whole turn rolls back.
    pub fn advance_accepted(self, tx: &Transaction<'_>, event: &Event, number: u64) -> Result<()> {
        if event.opaque || self.was_opaque(tx, event.sequence)? {
            return Err(Error::Invalid);
        }
        if self.candidate(tx)? != number {
            return Err(Error::OutOfOrder);
        }
        self.advance(tx, event)?;
        tx.execute(
            "INSERT INTO transcript_numbers(session,epoch,seq,number) VALUES(?,?,?,?)",
            params![self.session, self.epoch, event.sequence, number],
        )?;
        Ok(())
    }

    /// Advance a link-only frame without consuming a session number.
    pub fn advance(self, tx: &Transaction<'_>, event: &Event) -> Result<()> {
        if tx.execute(
            "UPDATE transcript_heads SET applied=?3,bytes=bytes-?5 WHERE session=?1 AND epoch=?2
             AND applied=?3-1 AND received>=?3 AND EXISTS (
                SELECT 1 FROM transcript_events
                WHERE session=?1 AND epoch=?2 AND seq=?3 AND frame=?4
             )",
            params![
                self.session,
                self.epoch,
                event.sequence,
                event.raw,
                event.raw.len()
            ],
        )? != 1
        {
            return Err(Error::OutOfOrder);
        }
        Ok(())
    }

    /// Read after an exclusive position within this stream. A single large
    /// frame is returned alone so a byte boundary never strands the reader.
    pub fn page(self, tx: &Transaction<'_>, after: u64, limit: u16) -> Result<Page> {
        let position = self.position(tx)?;
        if after > position.through || !(1..=128).contains(&limit) {
            return Err(Error::Invalid);
        }
        let mut stmt = tx.prepare(
            "SELECT seq,frame,number,o.seq IS NOT NULL FROM transcript_events
             LEFT JOIN transcript_opaque o USING(session,epoch,seq)
             LEFT JOIN transcript_numbers USING(session,epoch,seq)
             WHERE session=? AND epoch=? AND seq>? AND seq<=?
             ORDER BY seq LIMIT ?",
        )?;
        let mut rows = stmt.query(params![
            self.session,
            self.epoch,
            after,
            position.through,
            limit
        ])?;
        let mut events = Vec::new();
        let mut bytes = 0;
        for sequence in (after + 1..=position.through).take(usize::from(limit)) {
            let row = rows.next()?.ok_or(Error::Damaged)?;
            if row.get::<_, u64>(0)? != sequence {
                return Err(Error::Damaged);
            }
            let raw = row.get_ref(1)?.as_str().map_err(|_| Error::Damaged)?;
            if !events.is_empty() && bytes + raw.len() > PAGE_BYTES {
                break;
            }
            bytes += raw.len();
            let mut event = self.checked(row.get(3)?, sequence, raw.to_owned())?;
            event.number = row.get(2)?;
            events.push(event);
        }
        Ok(Page { events, position })
    }
}

pub enum Streams<'a> {
    All,
    Pending,
    Session(&'a str),
}

#[derive(Debug)]
pub struct StreamEntry {
    pub ordinal: u64,
    pub session: String,
    pub epoch: String,
    pub position: Position,
}

impl StreamEntry {
    pub fn stream(&self) -> Result<Stream<'_>> {
        Stream::new(&self.session, &self.epoch)
    }

    pub fn has_pending(&self) -> bool {
        self.position.through < self.position.received
    }
}

/// Start at zero, then pass the last ordinal returned. Pending selects
/// only contiguous work. Restart each new recovery pass at zero.
pub fn streams(
    tx: &Transaction<'_>,
    scope: Streams<'_>,
    after: u64,
    limit: u16,
) -> Result<Vec<StreamEntry>> {
    if !(1..=128).contains(&limit) || i64::try_from(after).is_err() {
        return Err(Error::Invalid);
    }
    let (filter, session) = match scope {
        Streams::All => ("", None),
        Streams::Pending => ("AND applied < received", None),
        Streams::Session(id) => ("AND session=?3", Some(id)),
    };
    let mut stmt = tx.prepare(&format!(
        "SELECT ordinal,session,epoch,applied,received,observed
         FROM transcript_streams JOIN transcript_heads USING(session,epoch)
         WHERE ordinal>?1 {filter} ORDER BY ordinal LIMIT ?2"
    ))?;
    stmt.raw_bind_parameter(1, after)?;
    stmt.raw_bind_parameter(2, limit)?;
    if let Some(id) = session {
        stmt.raw_bind_parameter(3, id)?;
    }
    let mut rows = stmt.raw_query();
    let mut entries = Vec::new();
    while let Some(row) = rows.next()? {
        entries.push(StreamEntry {
            ordinal: row.get(0)?,
            session: row.get(1)?,
            epoch: row.get(2)?,
            position: Position {
                through: row.get(3)?,
                received: row.get(4)?,
                observed: row.get(5)?,
            }
            .checked()?,
        });
    }
    Ok(entries)
}
