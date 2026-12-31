//! In-memory account storage and a deterministic clock for the real authority.
use account_authority::{Authority, Carried, Clock, Login, Now, Place, Policy, Step, Store, Taken};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

pub const ACCOUNT: &str = "fixture";
/// Real time: a busy build machine may leave a test alone for 40 ms.
pub const WRITE_MS: u64 = 400;

#[derive(Default)]
pub struct Disk {
    text: Mutex<Option<Vec<u8>>>,
    owner: Mutex<u64>,
    pub fail: std::sync::atomic::AtomicBool,
}
impl Store for ArcDisk {
    fn take(&self, account: &str) -> Result<Taken, String> {
        assert_eq!(account, ACCOUNT);
        let mut owner = self.0.owner.lock().unwrap();
        *owner += 1;
        Ok(Taken {
            owner: *owner,
            state: self.0.text.lock().unwrap().clone(),
        })
    }
    fn save(&self, account: &str, owner: u64, data: &[u8]) -> Result<(), String> {
        assert_eq!(account, ACCOUNT);
        let current = self.0.owner.lock().unwrap();
        if *current != owner || self.0.fail.swap(false, Ordering::SeqCst) {
            return Err("not stored".into());
        }
        *self.0.text.lock().unwrap() = Some(data.into());
        Ok(())
    }
    fn while_owned(&self, account: &str, owner: u64, write: &mut dyn FnMut()) -> bool {
        assert_eq!(account, ACCOUNT);
        let current = self.0.owner.lock().unwrap();
        if *current != owner {
            return false;
        }
        write();
        true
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
pub fn open(disk: ArcDisk, large: bool) -> Authority<ArcDisk, Time> {
    let authority = Authority::new(disk, Time(AtomicU64::new(1_000)));
    let mut policy = Policy {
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
    if large {
        policy.limits.starts_per_hour = 1000;
        policy.limits.sessions_kept = 1000;
        policy.alone.account.full = 1000;
        policy.alone.session.full = 1000;
    }
    authority.open(ACCOUNT, policy, &[], None).unwrap();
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
    authority
}
