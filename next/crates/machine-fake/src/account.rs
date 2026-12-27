//! In-memory account storage and a deterministic clock for the real authority.
use account_authority::{Authority, Carried, Clock, Login, Now, Place, Policy, State, Step, Store};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

pub const ACCOUNT: &str = "fixture";
pub const WRITE_MS: u64 = 40;

#[derive(Default)]
pub struct Disk {
    text: Mutex<Option<Vec<u8>>>,
    pub fail: std::sync::atomic::AtomicBool,
}
impl Store for ArcDisk {
    fn load(&self, _: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.text.lock().unwrap().clone())
    }
    fn save(&self, _: &str, was: u64, data: &[u8]) -> Result<(), String> {
        let mut text = self.0.text.lock().unwrap();
        if self.0.fail.swap(false, Ordering::SeqCst)
            || text
                .as_ref()
                .is_some_and(|bytes| State::read(bytes).unwrap().rev != was)
        {
            return Err("not stored".into());
        }
        *text = Some(data.into());
        Ok(())
    }
}
#[derive(Default, Clone)]
pub struct ArcDisk(pub Arc<Disk>);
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
pub fn open(disk: ArcDisk) -> Authority<ArcDisk, Time> {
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
