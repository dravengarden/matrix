//! Fixture policy and clock adapted from machine-fake at 9362e1cecc.
//! Exercise account authority on the very same ledger as the session.
use account_authority::{Authority, Carried, Clock, Login, Now, Policy, Signal, Step};
use ledger::Journal;
use machine_fake::{Guard, Store};
use machine_link::{Admission, Error, Ledger, Request};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

const ACCOUNT: &str = "fixture";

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
#[path = "policy.rs"]
mod settings;
use settings::policy;
pub fn adapter(db: Journal, service: service::join::Joined, transport: Store) -> Adapter {
    // Each reopen advances the fixture clock on the same simulated boot.
    static START: AtomicU64 = AtomicU64::new(1000);
    let time = Time(Arc::new(AtomicU64::new(
        START.fetch_add(1000, Ordering::SeqCst),
    )));
    let authority = Authority::new(db.clone(), time.clone());
    authority
        .open(ACCOUNT, policy(), &[], db.older(ACCOUNT).unwrap())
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
    // A fresh process must re-establish admission even when its handover survived.
    authority.admission(ACCOUNT, Some(true)).unwrap();
    service::join::MachineJournal::new(service, Route { transport, time }, Arc::new(authority))
}

pub type Adapter = service::join::MachineJournal<Route>;
pub struct Route {
    transport: Store,
    time: Time,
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
impl service::join::MachineRoute for Route {
    type Time = Time;
    type Guard = Guard;
    fn policy(&self) -> Option<(Policy, Now)> {
        Some((policy(), self.time.now()))
    }
    fn machine(&self) -> &str {
        "node"
    }
    fn guard(&self, _: &Request) -> Result<Guard, Error> {
        self.transport.guard()
    }
    fn admission(&self, r: &Request) -> Result<Admission, Error> {
        self.transport.admission(r)
    }
    fn refusal(&self, frame: &machine_wire::MachineFrame) -> Result<Option<Signal>, Error> {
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
            return Ok(service::join::account_signal(name));
        }
        self.transport
            .refusal("node", frame)
            .map(|s| s.map(|(_, signal)| signal))
    }
}
