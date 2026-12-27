//! Fixture policy and clock adapted from machine-fake at 9362e1cecc.
//! Exercise account authority on the very same ledger as the session.
use account_authority::{Authority, Carried, Clock, Login, Now, Place, Policy, Signal, Step};
use ledger::Journal;
use machine_fake::{Guard, Store};
use machine_link::{Admission, Error, History, Ledger, Request};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

const ACCOUNT: &str = "fixture";
const WRITE_MS: u64 = 40;
pub struct Time(AtomicU64);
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
fn open(disk: Journal) -> Authority<Journal, Time> {
    let authority = Authority::new(disk, Time(AtomicU64::new(1_000)));
    let policy = Policy {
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
        places: [place()].into(),
        signals: Default::default(),
        unlisted_signal_holds: true,
        longest_hold_ms: 10000,
        own_login_allowed: false,
        lease_ms: 1000,
        write_ms: WRITE_MS,
        cut_ms: 5,
    };
    authority.open(ACCOUNT, policy, &[], false).unwrap();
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
        authority.handover(ACCOUNT, step).unwrap();
    }
    authority
}

pub struct Adapter {
    db: Journal,
    transport: Store,
    authority: Arc<Authority<Journal, Time>>,
}
impl Adapter {
    pub fn new(db: Journal, transport: Store) -> Self {
        Self {
            authority: Arc::new(open(db.clone())),
            db,
            transport,
        }
    }
}

pub fn state(db: &Journal) -> anyhow::Result<account_authority::State> {
    let bytes = account_authority::Store::load(db, ACCOUNT)
        .map_err(anyhow::Error::msg)?
        .unwrap();
    Ok(account_authority::State::read(&bytes).unwrap())
}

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
        if let machine_wire::MachineFrame::Runtime {
            frame:
                machine_wire::Frame::WorkerEvent {
                    event: machine_wire::RuntimeEvent::Update { update, .. },
                    ..
                },
        } = frame
            && let Some(signal) = update.get("signal")
        {
            let name = signal.as_str().unwrap_or("unknown");
            return Ok(service::join::account_signal(name).map(|signal| (ACCOUNT.into(), signal)));
        }
        self.transport.refusal(machine, frame)
    }
    fn load(&self) -> Result<History, Error> {
        self.transport.load()
    }
    fn keep(&mut self, raw: &str) -> Result<(), Error> {
        self.transport.keep(raw)
    }
    fn commit_event(
        &mut self,
        next: &History,
        source: machine_link::Source<'_>,
    ) -> Result<(), Error> {
        service::join::Joined::receive(&self.db, &source).map_err(|_| Error::Storage)?;
        self.transport.commit_event(next, source)
    }
    fn commit(&mut self, next: &History, request: Option<&Request>) -> Result<Guard, Error> {
        if let Some(req) = request {
            let (scope, attempt, outcome) = self
                .db
                .attempt(&req.attempt.attempt_id)
                .map_err(|_| Error::Storage)?
                .ok_or(Error::Untrusted)?;
            if scope != ACCOUNT || attempt != req.attempt || outcome.is_some() {
                return Err(Error::Untrusted);
            }
        }
        self.transport.commit(next, request)
    }
}
