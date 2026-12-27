//! Fixture policy and handover from machine-fake/src/account.rs at
//! f5ea5aa25504b250a99d7f5315229877752baadc. Keep this fake account across
//! endpoint deaths so an existing worker can still receive its next turn.
use account_authority::{Authority, Carried, Clock, Login, Now, Place, Policy, Step, Store, Taken};
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
};
const ACCOUNT: &str = "fixture";
const WRITE_MS: u64 = 40;

// The supervisor waits for SIGKILL before reopening the trial. Also
// exclude concurrent opens for the entire lifetime of this test authority.
pub struct File {
    _exclusive: fs::File,
    owner: u64,
}
impl Store for File {
    fn take(&self, account: &str) -> Result<Taken, String> {
        assert_eq!(account, ACCOUNT);
        let state = match fs::read("account") {
            Ok(data) => Some(data),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        Ok(Taken {
            owner: self.owner,
            state,
        })
    }
    fn save(&self, account: &str, owner: u64, data: &[u8]) -> Result<(), String> {
        assert_eq!((account, owner), (ACCOUNT, self.owner));
        fs::write("account.new", data)
            .and_then(|()| fs::rename("account.new", "account"))
            .map_err(|e| e.to_string())
    }
    fn while_owned(&self, account: &str, owner: u64, write: &mut dyn FnMut()) -> bool {
        assert_eq!((account, owner), (ACCOUNT, self.owner));
        write();
        true
    }
}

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
pub fn open() -> Authority<File, Time> {
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open("exclusive")
        .unwrap();
    lock.try_lock().unwrap();
    let restart = std::path::Path::new("account").exists();
    let owner = if restart { 2 } else { 1 }; // One kill per fresh trial.

    let authority = Authority::new(
        File {
            _exclusive: lock,
            owner,
        },
        Time(AtomicU64::new(if restart { 2_000 } else { 1_000 })),
    );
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
    authority.open(ACCOUNT, policy, &[], None).unwrap();
    if restart {
        authority.admission(ACCOUNT, Some(true)).unwrap();
        return authority;
    }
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
