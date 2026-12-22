mod fixtures;

use super::*;
use AdmissionOrigin::LocalLoopback;
use fixtures::{DAY, home_now, map, pins};
use matrix_server_auth::netmap::{NetmapFloorState, NodeRevocation};
use tempfile::tempdir;

const EMPTY: RecoveryEvidence<'static> = RecoveryEvidence {
    deleted: &[],
    revoked: &[],
};

fn config(id: &str) -> HomeAdmissionConfig {
    HomeAdmissionConfig {
        home_id: id.to_owned(),
        role: NodeRole::SessionHome,
        daily_budget_cap_minor: 10,
        wal_cap_frames: 1024,
    }
}

fn verifier() -> NetmapVerifier {
    NetmapVerifier::new(pins(), NetmapFloorState::default(), |_| Ok(()))
}

fn open(path: &Path) -> HomeAdmissionService {
    let mut home =
        HomeAdmissionService::open(config("local"), path, Startup::Live, EMPTY, verifier())
            .unwrap();
    home.netmap()
        .apply_authenticated(map(1), home_now())
        .unwrap();
    home
}

fn request(id: &str, cost: i64) -> SessionCreateRequest<'_> {
    SessionCreateRequest {
        create_request_id: id,
        actor_id: id,
        workspace: "project",
        day_key: "day-one",
        budget_minor: cost,
        created_at_ms: home_now(),
    }
}

fn remote(id: &str, generation: u64) -> AdmissionOrigin<'_> {
    AdmissionOrigin::RemotePeer {
        peer_node_id: id,
        presentation_generation: generation,
    }
}

#[test]
fn homes_with_no_map_can_each_reserve_the_full_cap() {
    let now = home_now();
    let req = request("same-id", 10);
    for id in ["one", "two"] {
        let dir = tempdir().unwrap();
        let mut home =
            HomeAdmissionService::open(config(id), dir.path(), Startup::Live, EMPTY, verifier())
                .unwrap();
        let receipt = home.admit_session(&req, LocalLoopback, now).unwrap();
        assert_eq!(receipt.home_id, id);
        assert!(!receipt.replayed);
        assert!(matches!(
            home.admit_session(&req, remote("phone", 3), now),
            Err(AdmissionError::RemoteAuthStale)
        ));
    }
}

#[test]
fn non_homes_never_open_a_writer() {
    for role in [NodeRole::RuntimeOnly, NodeRole::Client] {
        let dir = tempdir().unwrap();
        let config = HomeAdmissionConfig {
            role,
            ..config("local")
        };
        assert!(matches!(
            HomeAdmissionService::open(config, dir.path(), Startup::Live, EMPTY, verifier()),
            Err(AdmissionError::NotSessionHome)
        ));
        assert!(!dir.path().join("home.sqlite3").exists());
    }
}

#[test]
fn expiry_and_clock_rollback_fence_remote_access_even_for_replays() {
    let now = home_now();
    let dir = tempdir().unwrap();
    let mut home = open(dir.path());
    let req = request("original", 1);
    home.admit_session(&req, remote("phone", 3), now + DAY)
        .unwrap();
    for (id, now) in [("rollback", now + 1), ("expired", now + DAY + 1)] {
        home.admit_session(&request(id, 1), LocalLoopback, now)
            .unwrap();
        assert!(matches!(
            home.admit_session(&req, remote("phone", 3), now),
            Err(AdmissionError::RemoteAuthStale)
        ));
        assert!(matches!(
            home.resolve_target_home("other", now),
            Err(AdmissionError::HomeUnavailable { .. })
        ));
        assert_eq!(
            home.resolve_target_home("local", now).unwrap(),
            TargetHomeDecision::Local
        );
    }
}

#[test]
fn verified_peers_require_an_allowed_role_and_exact_live_generation() {
    let now = home_now();
    let dir = tempdir().unwrap();
    let mut home = open(dir.path());
    let req = request("first", 10);
    for generation in [0, 2, 4] {
        assert!(matches!(
            home.admit_session(&req, remote("phone", generation), now),
            Err(AdmissionError::PeerRevoked)
        ));
    }
    for id in ["worker", "unknown-role"] {
        assert!(matches!(
            home.admit_session(&req, remote(id, 1), now),
            Err(AdmissionError::PeerRoleDenied)
        ));
    }
    assert!(matches!(
        home.admit_session(&req, remote("missing", 1), now),
        Err(AdmissionError::PeerUnknown)
    ));
    let mut next = map(2);
    next.revocations.push(NodeRevocation {
        node_id: "phone".into(),
        revoked_generation: 2,
    });
    home.netmap().apply_authenticated(next, now).unwrap();
    assert!(
        !home
            .admit_session(&req, remote("phone", 3), now)
            .unwrap()
            .replayed
    );
    for peer in [remote("other", 2), remote("browser", 1)] {
        assert!(home.admit_session(&req, peer, now).unwrap().replayed);
    }
    let mut revoke = map(3);
    revoke.revocations.push(NodeRevocation {
        node_id: "phone".into(),
        revoked_generation: 3,
    });
    home.netmap().apply_authenticated(revoke, now).unwrap();
    home.netmap().apply_authenticated(map(4), now).unwrap();
    assert!(matches!(
        home.admit_session(&req, remote("phone", 3), now),
        Err(AdmissionError::PeerRevoked)
    ));
}

#[test]
fn target_is_explicit_and_requires_a_verified_reachable_home() {
    let now = home_now();
    let dir = tempdir().unwrap();
    let mut home = open(dir.path());
    assert_eq!(
        home.resolve_target_home("local", now).unwrap(),
        TargetHomeDecision::Local
    );
    assert_eq!(
        home.resolve_target_home("other", now).unwrap(),
        TargetHomeDecision::Remote {
            node_id: "other".into()
        }
    );
    let unavailable = |home: &mut HomeAdmissionService, id: &str| {
        assert!(
            matches!(home.resolve_target_home(id, now), Err(AdmissionError::HomeUnavailable { home_id }) if home_id == id)
        );
    };
    for id in ["missing", "worker", "phone", "browser", ""] {
        unavailable(&mut home, id);
    }
    let mut altered = map(2);
    altered.entries[0].hints_signature.clear();
    home.netmap().apply_authenticated(altered, now).unwrap();
    unavailable(&mut home, "other");
    let mut revoke = map(3);
    revoke.revocations.push(NodeRevocation {
        node_id: "other".into(),
        revoked_generation: 2,
    });
    home.netmap().apply_authenticated(revoke, now).unwrap();
    unavailable(&mut home, "other");
}

#[test]
fn replay_survives_restart_and_binds_every_request_parameter() {
    let now = home_now();
    let dir = tempdir().unwrap();
    let req = request("original", 6);
    let first = open(dir.path())
        .admit_session(&req, remote("phone", 3), now)
        .unwrap();
    assert!(!first.replayed);
    assert_eq!(first.op_id, "session-create:original");
    let mut home = open(dir.path());
    let replay = home.admit_session(&req, LocalLoopback, now + 1).unwrap();
    assert_eq!(
        replay,
        SessionAdmissionReceipt {
            replayed: true,
            ..first
        }
    );
    for changed in [
        SessionCreateRequest {
            actor_id: "different",
            ..req
        },
        SessionCreateRequest {
            workspace: "different",
            ..req
        },
        SessionCreateRequest {
            budget_minor: 11,
            ..req
        },
        SessionCreateRequest {
            day_key: "day-two",
            ..req
        },
        SessionCreateRequest {
            created_at_ms: req.created_at_ms - 1,
            ..req
        },
    ] {
        assert!(matches!(
            home.admit_session(&changed, LocalLoopback, now + 1),
            Err(AdmissionError::IdempotencyConflict)
        ));
    }
    home.admit_session(&request("different", 4), LocalLoopback, now + 1)
        .unwrap();
    home.writer()
        .checkpoints()
        .with_reader(|db| {
            let (digest, state): (Vec<u8>, Vec<u8>) = db.query_row(
                "SELECT request_digest,state FROM seen_ops JOIN history USING(receipt)
                 WHERE op_id=? AND receipt=?",
                (&replay.op_id, replay.receipt_id),
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let (logged, fields): (Vec<u8>, serde_json::Value) = serde_json::from_slice(&state)?;
            assert_eq!(logged, digest);
            assert_eq!(fields, serde_json::to_value(&req)?);
            Ok(())
        })
        .unwrap();
}

#[test]
fn budget_failure_rolls_back_the_whole_transition_even_with_a_new_day_label() {
    let now = home_now();
    let dir = tempdir().unwrap();
    let mut home = open(dir.path());
    home.admit_session(&request("first", 7), LocalLoopback, now)
        .unwrap();
    let mut second = request("second", 4);
    second.day_key = "day-two";
    assert!(matches!(
        home.admit_session(&second, LocalLoopback, now),
        Err(AdmissionError::DailyBudgetExceeded)
    ));
    home.writer()
        .checkpoints()
        .with_reader(|db| {
            for table in ["actors", "seen_ops", "log", "effects"] {
                let count: i64 =
                    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
                assert_eq!(count, 1, "{table}");
            }
            let reserved: i64 =
                db.query_row("SELECT sum(reserved) FROM budget", [], |r| r.get(0))?;
            assert_eq!(reserved, 7);
            Ok(())
        })
        .unwrap();
    second.budget_minor = 3;
    assert!(
        !home
            .admit_session(&second, LocalLoopback, now)
            .unwrap()
            .replayed
    );
    assert!(matches!(
        home.admit_session(&request("third", 1), LocalLoopback, now),
        Err(AdmissionError::DailyBudgetExceeded)
    ));
    drop(home);
    let changed = HomeAdmissionConfig {
        daily_budget_cap_minor: 11,
        ..config("local")
    };
    assert!(matches!(
        HomeAdmissionService::open(changed, dir.path(), Startup::Live, EMPTY, verifier()),
        Err(AdmissionError::Ledger(_))
    ));
}

#[test]
fn invalid_request_cannot_consume_identity_or_funds() {
    let now = home_now();
    let dir = tempdir().unwrap();
    let mut home = open(dir.path());
    let req = request("original", 10);
    for invalid in [
        SessionCreateRequest {
            create_request_id: " ",
            ..req
        },
        SessionCreateRequest {
            actor_id: "",
            ..req
        },
        SessionCreateRequest {
            workspace: "\t",
            ..req
        },
        SessionCreateRequest { day_key: "", ..req },
        SessionCreateRequest {
            budget_minor: -1,
            ..req
        },
        SessionCreateRequest {
            created_at_ms: 0,
            ..req
        },
    ] {
        assert!(matches!(
            home.admit_session(&invalid, LocalLoopback, now),
            Err(AdmissionError::InvalidRequest)
        ));
    }
    assert!(
        !home
            .admit_session(&req, LocalLoopback, now)
            .unwrap()
            .replayed
    );
}

#[test]
fn ledger_revocation_and_deletion_still_fence_replays() {
    let now = home_now();
    let dir = tempdir().unwrap();
    let mut home = open(dir.path());
    let req = request("first", 1);
    home.admit_session(&req, remote("phone", 3), now).unwrap();
    home.writer()
        .replay_journal(RecoveryEvidence {
            revoked: &[("phone", 3)],
            ..EMPTY
        })
        .unwrap();
    assert!(matches!(
        home.admit_session(&req, remote("phone", 3), now),
        Err(AdmissionError::PeerRevoked)
    ));
    home.writer()
        .replay_journal(RecoveryEvidence {
            deleted: &["first"],
            ..EMPTY
        })
        .unwrap();
    assert!(matches!(
        home.admit_session(&req, LocalLoopback, now),
        Err(AdmissionError::Ledger(_))
    ));
}

#[test]
fn clock_floor_persistence_failure_fences_remote_access_until_reapplied() {
    let now = home_now();
    let dir = tempdir().unwrap();
    let mut failed = false;
    let verifier = NetmapVerifier::new(pins(), NetmapFloorState::default(), move |floor| {
        if floor.highest_observed_ms > now && !failed {
            failed = true;
            anyhow::bail!("floor unavailable");
        }
        Ok(())
    });
    let mut home =
        HomeAdmissionService::open(config("local"), dir.path(), Startup::Live, EMPTY, verifier)
            .unwrap();
    home.netmap().apply_authenticated(map(1), now).unwrap();
    let req = request("first", 1);
    home.admit_session(&req, LocalLoopback, now + 1).unwrap();
    assert!(matches!(
        home.admit_session(&req, remote("phone", 3), now + 1),
        Err(AdmissionError::RemoteAuthStale)
    ));
    home.netmap().apply_authenticated(map(1), now + 1).unwrap();
    assert!(
        home.admit_session(&req, remote("phone", 3), now + 1)
            .unwrap()
            .replayed
    );
}

#[test]
fn revocation_survives_a_failed_floor_write_and_is_delivered_once() {
    let mut failed = false;
    let mut verifier = NetmapVerifier::new(pins(), NetmapFloorState::default(), move |floor| {
        if floor.highest_seq == 2 && !failed {
            failed = true;
            anyhow::bail!("floor unavailable");
        }
        Ok(())
    });
    let now = home_now();
    verifier.apply_authenticated(map(1), now).unwrap();
    verifier.authenticate(remote("phone", 3), now).unwrap();
    let mut revoke = map(2);
    revoke.revocations.push(NodeRevocation {
        node_id: "phone".into(),
        revoked_generation: 3,
    });
    assert!(verifier.apply_authenticated(revoke.clone(), now).is_err());
    assert!(verifier.apply_authenticated(map(1), now).is_err());
    assert!(matches!(
        verifier.authenticate(remote("other", 2), now),
        Err(AdmissionError::RemoteAuthStale)
    ));
    assert_eq!(
        verifier.apply_authenticated(revoke.clone(), now).unwrap(),
        ["phone"]
    );
    assert!(matches!(
        verifier.authenticate(remote("phone", 3), now),
        Err(AdmissionError::PeerRevoked)
    ));
    verifier.authenticate(remote("other", 2), now).unwrap();
    assert!(
        verifier
            .apply_authenticated(revoke, now)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn future_skew_at_the_limit_preserves_the_original_replay_identity() {
    let dir = tempdir().unwrap();
    let mut home = open(dir.path());
    let now = home_now();
    let mut req = request("ahead", 10);
    req.created_at_ms = now + 5 * 60 * 1000;
    let first = home.admit_session(&req, remote("phone", 3), now).unwrap();
    assert!(!first.replayed);
    let replay = home
        .admit_session(&req, remote("phone", 3), now + 1)
        .unwrap();
    assert_eq!(
        replay,
        SessionAdmissionReceipt {
            replayed: true,
            ..first
        }
    );

    // Both timestamps clamp to the same K1 time, but the requests differ.
    req.created_at_ms -= 1;
    assert!(matches!(
        home.admit_session(&req, remote("phone", 3), now + 1),
        Err(AdmissionError::IdempotencyConflict)
    ));
}

#[test]
fn excessive_future_skew_is_rejected_before_reservation() {
    let dir = tempdir().unwrap();
    let mut home = open(dir.path());
    let now = home_now();
    let mut req = request("ahead", 10);
    for timestamp in [now + 5 * 60 * 1000 + 1, i64::MAX] {
        req.created_at_ms = timestamp;
        assert!(matches!(
            home.admit_session(&req, remote("phone", 3), now),
            Err(AdmissionError::ClockSkewExceeded)
        ));
    }
    req.created_at_ms = now + 30_000;
    assert!(
        !home
            .admit_session(&req, remote("phone", 3), now)
            .unwrap()
            .replayed
    );
}
