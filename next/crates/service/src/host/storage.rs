//! Native receive path. There is no approved outbound account binding here.
use super::now;
use account_authority::{Authority, Clock, Now, Signal};
use ledger::Journal;
use machine_link::{Admission, Error, Gate, History, Ledger, Request, Source};
use machine_wire::MachineFrame;
use rusqlite::OptionalExtension;
use std::{sync::Arc, time::Instant};

pub(super) struct Time(Instant);
impl Clock for Time {
    fn now(&self) -> Now {
        Now {
            boot: None,
            up_ms: self.0.elapsed().as_millis() as u64,
            day_ms: now(),
        }
    }
}

pub(super) struct Receive {
    machine: String,
    db: Journal,
    authority: Arc<Authority<Journal, Time>>,
}
pub(super) struct Closed;
impl Gate for Closed {
    fn valid(&self) -> bool {
        false
    }
}

impl Receive {
    pub fn install(db: &Journal) -> anyhow::Result<()> {
        db.write_with(|tx|{
            tx.execute_batch("CREATE TABLE IF NOT EXISTS host_links(machine TEXT PRIMARY KEY,revision INTEGER NOT NULL,history BLOB NOT NULL) STRICT;
                CREATE TABLE IF NOT EXISTS host_frames(machine TEXT NOT NULL,frame TEXT NOT NULL) STRICT;")?;
            Ok(())
        })
    }

    pub fn new(machine: &str, db: Journal) -> Self {
        Self {
            machine: machine.to_owned(),
            authority: Arc::new(Authority::new(db.clone(), Time(Instant::now()))),
            db,
        }
    }
    fn save(&self, next: &History, source: Option<Source<'_>>) -> Result<Closed, Error> {
        self.db.write_with(|tx|{
            let old=tx.query_row("SELECT revision FROM host_links WHERE machine=?1",[&self.machine],|r|r.get::<_,u64>(0)).optional()?.unwrap_or_default();
            anyhow::ensure!(old.checked_add(1)==Some(next.revision()),"stale Machine revision");
            if let Some(source)=source {
                if source.event.is_some(){
                    let stream=transcript::Stream::new(source.session,source.epoch)?;
                    anyhow::ensure!(stream.decode(source.raw.into())?.sequence()==source.position,"wrong source position");
                    stream.receive(tx,source.raw.into())?;
                } else {
                    tx.execute("INSERT INTO host_frames VALUES(?1,?2)",[self.machine.as_str(),source.raw])?;
                }
            }
            tx.execute("INSERT INTO host_links VALUES(?1,?2,?3) ON CONFLICT(machine) DO UPDATE SET revision=excluded.revision,history=excluded.history",rusqlite::params![self.machine,next.revision(),serde_json::to_vec(next)?])?;
            Ok(Closed)
        }).map_err(|_|Error::Storage)
    }
}

impl Ledger for Receive {
    type Guard = Closed;
    type Accounts = Journal;
    type Time = Time;
    fn authority(&self) -> Arc<Authority<Journal, Time>> {
        self.authority.clone()
    }
    fn accounts(&self, _: &str) -> Result<Vec<String>, Error> {
        Ok(Vec::new())
    }
    fn admission(&self, _: &Request) -> Result<Admission, Error> {
        Err(Error::Untrusted)
    }
    fn refusal(&self, _: &str, _: &MachineFrame) -> Result<Option<(String, Signal)>, Error> {
        Ok(None)
    }
    fn load(&self) -> Result<History, Error> {
        self.db
            .read_with(|tx| {
                let row = tx
                    .query_row(
                        "SELECT history FROM host_links WHERE machine=?1",
                        [&self.machine],
                        |r| r.get::<_, Vec<u8>>(0),
                    )
                    .optional()?;
                Ok(match row {
                    Some(bytes) => serde_json::from_slice(&bytes)?,
                    None => History::default(),
                })
            })
            .map_err(|_| Error::Storage)
    }
    fn keep(&mut self, raw: &str) -> Result<(), Error> {
        self.db
            .write_with(|tx| {
                tx.execute(
                    "INSERT INTO host_frames VALUES(?1,?2)",
                    [self.machine.as_str(), raw],
                )?;
                Ok(())
            })
            .map_err(|_| Error::Storage)
    }
    fn commit_event(&mut self, next: &History, source: Source<'_>) -> Result<(), Error> {
        self.save(next, Some(source)).map(drop)
    }
    fn commit(&mut self, next: &History, request: Option<&Request>) -> Result<Closed, Error> {
        if request.is_some() {
            return Err(Error::Untrusted);
        }
        self.save(next, None)
    }
}
