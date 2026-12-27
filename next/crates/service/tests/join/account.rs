//! Fixture policy and clock adapted from machine-fake at 9362e1cecc.
//! Exercise account authority on the very same ledger as the session.
use account_authority::{Authority, Carried, Clock, Login, Now, Place, Policy, Signal, Step};
use ledger::Journal;
use machine_fake::{Guard, Store};
use machine_link::{Admission, Error, Ledger, Request};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

const ACCOUNT: &str = "fixture";
const WRITE_MS: u64 = 40;
#[derive(Clone)]
pub struct Time(Arc<AtomicU64>);
impl Clock for Time {
    fn now(&self) -> Now {
        let ms = self.0.fetch_add(1, Ordering::SeqCst);
        Now {
            up_ms: ms,
            day_ms: ms,
            boot: Some("boot".into()),
        }
    }
}
pub fn place() -> Place {
    Place {
        machine: "node".into(),
        exit: "exit".into(),
        network: "network".into(),
    }
}
fn policy() -> Policy {
    Policy {
        start_gap_ms: 1,
        first_start_ms: 1,
        recovered_ms: 1000,
        brake_crashes: 3,
        brake_window_ms: 10000,
        brake_lets_person: false,
        limits: account_authority::Limits {
            sessions_at_once: 8,
            turns_at_once: 2,
            starts_per_hour: 16,
            sessions_kept: 16,
        },
        alone: account_authority::Alone {
            account: account_authority::Points {
                full: 8,
                back_ms: 100,
            },
            session: account_authority::Points {
                full: 4,
                back_ms: 100,
            },
            recovery_gap_ms: 1,
            unasked_gap_ms: 1,
            unasked_in_row: 2,
            restarts: 1,
        },
        aside: account_authority::Aside {
            gap_ms: 1,
            after_failure_ms: 1,
            per_hour: 1,
        },
        admission_needed: true,
        confirm_needed: false,
        places: Default::default(),
        signals: Default::default(),
        unlisted_signal_holds: true,
        longest_hold_ms: 10000,
        own_login_allowed: false,
        lease_ms: 1000,
        write_ms: WRITE_MS,
        cut_ms: 5,
    }
}
pub struct Adapter {
    db: Journal,
    transport: Store,
    authority: Arc<Authority<Journal, Time>>,
}
impl Adapter {
    pub fn new(db: Journal, transport: Store) -> Self {
        let time = Time(Arc::new(AtomicU64::new(1000)));
        let authority = Authority::new(db.clone(), time.clone());
        let private = service::join::PrivatePlacement {
            places: [place()].into(),
            own_login_allowed: false,
        };
        let effective =
            service::join::account_policy(policy(), &Default::default(), Some(private)).unwrap();
        authority
            .open(ACCOUNT, effective, &[], db.older(ACCOUNT).unwrap())
            .unwrap();
        if authority.state(ACCOUNT).unwrap().steps.is_empty() {
            let carried = Carried {
                holds: Some(vec![]),
                usage_limits: Some(vec![]),
                verification_open: Some(false),
                admitted: Some(true),
                stops_open: Some(false),
                logins: vec![Login {
                    machine: "node".into(),
                    generation: 1,
                }],
                starts_last_hour: Some(0),
                points_used: Some(0),
                asides_last_hour: Some(0),
                aside_unclear: Some(false),
                sessions: Some(Default::default()),
            };
            for step in [
                Step::Disabled {
                    proof: "fixture".into(),
                },
                Step::TurnsEnded {
                    proof: "fixture".into(),
                },
                Step::Uncertain { items: vec![] },
                Step::Recorded { carried },
                Step::Enabled,
            ] {
                authority.handover(ACCOUNT, 1, step).unwrap();
            }
        }
        Self {
            db,
            transport,
            authority: Arc::new(authority),
        }
    }
}
pub fn stored(db: &Journal) -> anyhow::Result<Option<Vec<u8>>> {
    use rusqlite::OptionalExtension;
    db.read_with(|tx| {
        Ok(tx
            .query_row(
                "SELECT state FROM snapshots WHERE scope=?",
                [ACCOUNT],
                |r| r.get(0),
            )
            .optional()?)
    })
}
pub fn state(db: &Journal) -> anyhow::Result<account_authority::State> {
    Ok(account_authority::State::read(&stored(db)?.unwrap()).unwrap())
}

use actor_contract::{Attempt, Outcome, Page};
use machine_link::{PendingReport, Receipt, Session, Source, View};
impl Ledger for Adapter {
    type Guard = Guard;
    type Accounts = Journal;
    type Time = Time;
    fn authority(&self) -> Arc<Authority<Journal, Time>> {
        self.authority.clone()
    }

    fn accounts(&self, machine: &str) -> Result<Vec<String>, Error> {
        self.transport.accounts(machine)
    }
    fn admission(&self, request: &Request) -> Result<Admission, Error> {
        self.transport.admission(request)
    }
    fn refusal(
        &self,
        machine: &str,
        frame: &machine_wire::MachineFrame,
    ) -> Result<Option<(String, Signal)>, Error> {
        let Some(report) = service::join::account_refusal(self, ACCOUNT, "node", machine, frame)?
        else {
            return Ok(None);
        };
        if report.stop_workers {
            self.transport.pause();
        }
        Ok(Some((ACCOUNT.into(), report.signal)))
    }
    fn pending_report(&self) -> Result<Option<PendingReport>, Error> {
        self.transport.pending_report()
    }
    fn reported(&mut self, report: &PendingReport) -> Result<(), Error> {
        self.transport.reported(report)
    }
    fn bind(
        &mut self,
        next: &View,
        prior: Option<&View>,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        self.transport.bind(next, prior, report)
    }
    fn view(&self, session: &str) -> Result<Option<View>, Error> {
        self.transport.view(session)
    }
    fn receipt(&self, id: &str) -> Result<Option<Receipt>, Error> {
        self.transport.receipt(id)
    }
    fn start_for(&self, binding: &Session) -> Result<Option<Receipt>, Error> {
        self.transport.start_for(binding)
    }
    fn claim(&mut self, req: &Request, view: &View) -> Result<Guard, Error> {
        let (scope, attempt, outcome) = self
            .db
            .attempt(&req.attempt.attempt_id)
            .map_err(|_| Error::Storage)?
            .ok_or(Error::Untrusted)?;
        if scope != ACCOUNT || attempt != req.attempt || outcome.is_some() {
            return Err(Error::Untrusted);
        }
        self.transport.claim(req, view)
    }
    fn settle(
        &mut self,
        attempt: &Attempt,
        outcome: &Outcome,
        proof: &str,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        self.transport.settle(attempt, outcome, proof, report)
    }
    fn confirm_review(&mut self, attempt: &Attempt, report: PendingReport) -> Result<(), Error> {
        self.transport.confirm_review(attempt, report)
    }
    fn keep(&mut self, raw: &str) -> Result<(), Error> {
        self.transport.keep(raw)
    }
    fn duplicate(&self, source: &Source<'_>) -> Result<bool, Error> {
        self.transport.duplicate(source)
    }
    fn commit_with(
        &mut self,
        source: Source<'_>,
        prior: &View,
        next: &View,
        written: Option<&Attempt>,
        report: Option<PendingReport>,
    ) -> Result<(), Error> {
        service::join::Joined::receive(&self.db, &source).map_err(|_| Error::Storage)?;
        self.transport
            .commit_with(source, prior, next, written, report)
    }
    fn page(&self, session: &str, cursor: &str) -> Result<Page, Error> {
        self.transport.page(session, cursor)
    }
}
