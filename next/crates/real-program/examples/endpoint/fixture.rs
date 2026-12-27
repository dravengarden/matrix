//! Restart adapter for machine-fake only. Replay the fake's committed
//! operations into a fresh Store, never the link or a Machine socket.
use super::{account, checkpoint};
use account_authority::{Authority, Signal};
use actor_contract::{Attempt, Outcome, Page};
use machine_fake::Store;
use machine_link::{
    Admission, Error, Ledger, PendingReport, Receipt, Request, Session, Source, View,
};
use machine_wire::{Frame, MachineFrame};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    sync::{Arc, Mutex},
};

#[derive(Serialize, Deserialize)]
#[serde(remote = "View")]
struct SavedView {
    binding: Session,
    position: u64,
    turn: Option<String>,
    permissions: BTreeSet<String>,
    exited: bool,
    held: bool,
    ready: Option<u64>,
}

#[derive(Serialize, Deserialize)]
enum Operation {
    Bind(#[serde(with = "SavedView")] View, Option<PendingReport>),
    Claim(Request),
    Event {
        raw: String,
        #[serde(with = "SavedView")]
        next: View,
        written: Option<Attempt>,
        report: Option<PendingReport>,
    },
    Settle(Attempt, Outcome, String, Option<PendingReport>),
    Reported(PendingReport),
}
impl Operation {
    fn advances_story(&self) -> bool {
        matches!(self, Self::Bind(..) | Self::Claim(_) | Self::Event { .. })
    }
    fn restore(self, store: &mut Store) -> Result<(), Error> {
        let view = store.view("n-test")?;
        match self {
            Self::Bind(next, report) => store.bind(&next, view.as_ref(), report),
            Self::Claim(req) => {
                assert_eq!(store.approve(req.clone()), req.attempt);
                drop(store.claim(&req, &view.unwrap())?);
                Ok(())
            }
            Self::Event {
                raw,
                next,
                written,
                report,
            } => {
                let MachineFrame::Runtime {
                    frame:
                        Frame::WorkerEvent {
                            session_id,
                            worker_epoch,
                            runtime_seq,
                            event,
                            ..
                        },
                } = machine_wire::decode(&raw).unwrap()
                else {
                    return Err(Error::Protocol);
                };
                store.commit_with(
                    Source {
                        session: &session_id,
                        epoch: &worker_epoch,
                        position: runtime_seq,
                        raw: &raw,
                        event: Some(&event),
                    },
                    &view.unwrap(),
                    &next,
                    written.as_ref(),
                    report,
                )
            }
            Self::Settle(a, outcome, proof, report) => store.settle(&a, &outcome, &proof, report),
            Self::Reported(report) => store.reported(&report),
        }
    }
}

#[derive(Default)]
struct Position {
    file: u64,
    story: u64,
}

#[derive(Clone)]
pub(super) struct Disk {
    store: Store,
    authority: Arc<Authority<account::File, account::Time>>,
    position: Arc<Mutex<Position>>,
}

impl Disk {
    pub(super) fn open() -> Self {
        let authority = Arc::new(account::open());
        let mut store = Store::default();
        let mut pos = Position::default();
        loop {
            let bytes = match fs::read(format!("step-{}", pos.file)) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => panic!("{e}"),
            };
            let op: Operation = serde_json::from_slice(&bytes).unwrap();
            pos.story += u64::from(op.advances_story());
            op.restore(&mut store).unwrap();
            pos.file += 1;
        }
        Self {
            store,
            authority,
            position: Arc::new(Mutex::new(pos)),
        }
    }
    pub(super) fn revision(&self) -> u64 {
        self.position.lock().unwrap().story
    }
    fn save(&self, op: Operation) {
        let mut pos = self.position.lock().unwrap();
        fs::write("pending", serde_json::to_vec(&op).unwrap()).unwrap();
        if op.advances_story() {
            pos.story += 1;
            checkpoint("before", pos.story);
        }
        fs::rename("pending", format!("step-{}", pos.file)).unwrap();
        pos.file += 1;
        if op.advances_story() {
            checkpoint("after", pos.story);
        }
    }
}

impl Ledger for Disk {
    type Guard = <Store as Ledger>::Guard;
    type Accounts = account::File;
    type Time = account::Time;
    fn authority(&self) -> Arc<Authority<Self::Accounts, Self::Time>> {
        self.authority.clone()
    }
    fn accounts(&self, m: &str) -> Result<Vec<String>, Error> {
        self.store.accounts(m)
    }
    fn admission(&self, req: &Request) -> Result<Admission, Error> {
        self.store.admission(req)
    }
    fn refusal(&self, m: &str, f: &MachineFrame) -> Result<Option<(String, Signal)>, Error> {
        self.store.refusal(m, f)
    }
    fn pending_report(&self) -> Result<Option<PendingReport>, Error> {
        self.store.pending_report()
    }
    fn reported(&mut self, r: &PendingReport) -> Result<(), Error> {
        self.store.reported(r)?;
        self.save(Operation::Reported(r.clone()));
        Ok(())
    }
    fn bind(
        &mut self,
        next: &View,
        prior: Option<&View>,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        self.store.bind(next, prior, report.clone())?;
        self.save(Operation::Bind(next.clone(), report));
        Ok(())
    }
    fn view(&self, s: &str) -> Result<Option<View>, Error> {
        self.store.view(s)
    }
    fn receipt(&self, id: &str) -> Result<Option<Receipt>, Error> {
        self.store.receipt(id)
    }
    fn start_for(&self, b: &Session) -> Result<Option<Receipt>, Error> {
        self.store.start_for(b)
    }
    fn claim(&mut self, req: &Request, view: &View) -> Result<Self::Guard, Error> {
        assert_eq!(self.store.approve(req.clone()), req.attempt);
        let guard = self.store.claim(req, view)?;
        self.save(Operation::Claim(req.clone()));
        Ok(guard)
    }
    fn settle(
        &mut self,
        a: &Attempt,
        outcome: &Outcome,
        proof: &str,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        self.store.settle(a, outcome, proof, report.clone())?;
        self.save(Operation::Settle(
            a.clone(),
            outcome.clone(),
            proof.into(),
            report,
        ));
        Ok(())
    }
    fn confirm_review(&mut self, _: &Attempt, _: PendingReport) -> Result<(), Error> {
        Err(Error::Untrusted)
    }
    fn keep(&mut self, raw: &str) -> Result<(), Error> {
        use std::io::Write;
        let mut log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("observations")
            .map_err(|_| Error::Storage)?;
        writeln!(log, "{raw}").map_err(|_| Error::Storage)
    }
    fn duplicate(&self, s: &Source<'_>) -> Result<bool, Error> {
        self.store.duplicate(s)
    }
    fn commit_with(
        &mut self,
        s: Source<'_>,
        prior: &View,
        next: &View,
        written: Option<&Attempt>,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        assert!(s.event.is_some(), "unexpected opaque fixture input");
        let raw = s.raw.to_owned();
        self.store
            .commit_with(s, prior, next, written, report.clone())?;
        self.save(Operation::Event {
            raw,
            next: next.clone(),
            written: written.cloned(),
            report,
        });
        Ok(())
    }
    fn page(&self, s: &str, cursor: &str) -> Result<Page, Error> {
        self.store.page(s, cursor)
    }
}
