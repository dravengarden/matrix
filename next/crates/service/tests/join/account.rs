// Fixture policy and clock adapted from machine-fake at 9362e1cecc.
// Exercise account authority on the very same ledger as the session.
use account_authority::{Authority, Carried, Clock, Login, Now, Place, Policy, Step};
use ledger::Journal;
use machine_fake::{Guard, Store};
use machine_link::{Admission, Error, Ledger, Request};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

const ACCOUNT: &str = "fixture";
/// As on the live host. A test of this limit itself sets its own, see `slow.rs`:
/// a few milliseconds end a healthy line whenever the disk is busy.
const WRITE_MS: u64 = 15_000;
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
    let host = Policy {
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
        signals: [(
            "suspended".into(),
            vec![account_authority::SignalRule {
                reason: "end_account_workers".into(),
                lift: account_authority::Lift::Person,
                least_ms: 0,
                untold_ms: 0,
                by_group: false,
            }],
        )]
        .into(),
        unlisted_signal_holds: true,
        longest_hold_ms: 10000,
        own_login_allowed: false,
        lease_ms: 1000,
        write_ms: WRITE_MS,
        cut_ms: 5,
    };
    let private = service::join::PrivatePlacement {
        places: [place()].into(),
        own_login_allowed: false,
    };
    service::join::account_policy(host, &Default::default(), Some(private)).unwrap()
}
pub fn adapter(db: Journal, service: service::join::Joined, transport: Store) -> Adapter {
    adapter_by(db, service, transport, account_authority::By::Person)
}
pub fn adapter_by(
    db: Journal,
    service: service::join::Joined,
    transport: Store,
    by: account_authority::By,
) -> Adapter {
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
    service::join::MachineJournal::new(
        service,
        Route {
            transport,
            time,
            by,
        },
        Arc::new(authority),
    )
}

pub type Adapter = service::join::MachineJournal<Route>;
pub struct Route {
    by: account_authority::By,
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
        let mut info = self.transport.admission(r)?;
        info.by = self.by;
        Ok(info)
    }
    fn stop_workers(&self, account: &str) {
        assert_eq!(account, ACCOUNT);
        // The authority holds launches. The route must still admit cancellation and hibernation.
    }
}
