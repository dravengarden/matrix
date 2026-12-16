use super::{Policy, Refusal, Vendor, VerifiedEgress};
use crate::{machine_transport::RetirementFence, project_placement::observation::*};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

const REFRESH: Duration = Duration::from_secs(30);
// Never reuse evidence after a route notification. Request a fresh signed
// observation promptly, with a delay to bound work during route churn.
const RECHECK: Duration = Duration::from_millis(250);
const TTL: Duration = Duration::from_secs(90);
struct Entry {
    token: Arc<RetirementFence>,
    enrollment: String,
    issued: Instant,
    facts: Facts,
}
static CURRENT: LazyLock<Mutex<HashMap<String, Entry>>> = LazyLock::new(Mutex::default);

pub(super) fn verify(policy: &Policy, vendor: Vendor, machine: &str) -> Result<(), Refusal> {
    let entries = CURRENT.lock();
    let proof = entries
        .get(machine)
        .filter(|e| !e.token.is_retired() && e.issued.elapsed() < TTL)
        .map(|e| VerifiedEgress {
            enrollment: &e.enrollment,
            address: e.facts.ipv4_egress,
            digest: &e.facts.floor_file_digest,
            ipv4_only: e.facts.confinement_capable,
            authorized: e.facts.authorized,
        });
    policy.verify(vendor, proof.as_ref())
}

/// A ping is backwards compatible with residents predating this extension.
/// Only a signed, domain-separated text response can supply evidence.
pub struct EgressConnection {
    machine: String,
    epoch: String,
    token: Arc<RetirementFence>,
    key: String,
    pending: Option<(String, Instant)>,
    cap_announced: bool,
    google_refresh_requested: bool,
    boot: Option<String>,
    refresh: tokio::time::Interval,
}
impl EgressConnection {
    pub fn new(machine: &str, epoch: &str, token: Arc<RetirementFence>, key: String) -> Self {
        let mut refresh = tokio::time::interval(REFRESH);
        refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        Self {
            machine: machine.into(),
            epoch: epoch.into(),
            token,
            key,
            pending: None,
            cap_announced: false,
            google_refresh_requested: false,
            boot: None,
            refresh,
        }
    }
    /// One-shot capability ping advertising [`GOOGLE_REFRESH_CAP`] so upgraded
    /// Machines know they may send [`GOOGLE_REFRESH`] without breaking older
    /// Controllers; older Machines ignore non-nonce pings.
    pub fn take_capability_ping(&mut self) -> Option<Vec<u8>> {
        if self.cap_announced {
            None
        } else {
            self.cap_announced = true;
            Some(GOOGLE_REFRESH_CAP.as_bytes().to_vec())
        }
    }
    pub async fn challenge(&mut self) -> Vec<u8> {
        self.refresh.tick().await;
        self.issue_now()
    }
    pub fn issue_now(&mut self) -> Vec<u8> {
        self.refresh.reset();
        self.google_refresh_requested = false;
        let nonce = format!("{:032x}", rand::random::<u128>());
        self.pending = Some((nonce.clone(), Instant::now()));
        format!("{PREFIX}{nonce}").into_bytes()
    }
    pub fn consume(&mut self, text: &str, now_ms: i64) -> bool {
        let Some(raw) = text.strip_prefix(PREFIX) else {
            return false;
        };
        // A hint can only accelerate a challenge, never grant or extend evidence.
        if text == GOOGLE_REFRESH {
            if self.boot.is_some() && !self.token.is_retired() {
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|(_, issued)| issued.elapsed() < REFRESH)
                {
                    // Defer recheck until the in-flight challenge completes so a
                    // crossing refresh hint never causes a nonce mismatch that
                    // drops Anthropic evidence.
                    self.google_refresh_requested = true;
                } else {
                    self.google_refresh_requested = false;
                    self.refresh.reset_after(RECHECK);
                }
            }
            return true;
        }
        // Keep the last valid observation visible through signature verification.
        let replacement = self.validate(raw, now_ms);
        self.publish(replacement);
        // The resident sends an empty frame when its route monitor fires.
        // Only accelerate recovery on a connection that proved its identity.
        // Malformed replies and legacy residents keep the normal cadence.
        let deferred_refresh = std::mem::take(&mut self.google_refresh_requested);
        if (raw.is_empty() || deferred_refresh) && self.boot.is_some() && !self.token.is_retired() {
            self.refresh.reset_after(RECHECK);
        }
        true
    }

    fn validate(&mut self, raw: &str, now_ms: i64) -> Option<Entry> {
        if let Some((challenge, issued)) = self.pending.take()
            && issued.elapsed() < REFRESH
            && !self.token.is_retired()
            && raw.len() < 8192
            && let Ok(reply) = serde_json::from_str::<Reply>(raw)
            && reply.challenge == challenge
            && reply.facts.observed_at_ms.abs_diff(now_ms) < 30_000
            && uuid::Uuid::parse_str(&reply.facts.boot_id).is_ok_and(|id| !id.is_nil())
            && let Ok(proof) = reply.facts.proof(&self.epoch, &challenge)
            && crate::machine_auth::verify(&self.key, &proof, &reply.signature).unwrap_or(false)
            && let Ok(enrollment) = enrollment(&self.key)
            && self.boot.get_or_insert_with(|| reply.facts.boot_id.clone()) == &reply.facts.boot_id
        {
            Some(Entry {
                token: self.token.clone(),
                enrollment,
                issued,
                facts: reply.facts,
            })
        } else {
            None
        }
    }

    fn publish(&self, replacement: Option<Entry>) {
        let mut entries = CURRENT.lock();
        if entries
            .get(&self.machine)
            .is_some_and(|old| !Arc::ptr_eq(&old.token, &self.token) && !old.token.is_retired())
        {
            return;
        }
        if let Some(entry) = replacement
            && !self.token.is_retired()
        {
            entries.insert(self.machine.clone(), entry);
        } else if entries
            .get(&self.machine)
            .is_some_and(|old| Arc::ptr_eq(&old.token, &self.token))
        {
            entries.remove(&self.machine);
        }
    }
}
impl Drop for EgressConnection {
    fn drop(&mut self) {
        self.publish(None);
    }
}

/// A floor that enrolls `machine`, and the step that proves its egress. The
/// evidence lasts as long as the returned connection.
#[cfg(test)]
pub(crate) fn test_host(machine: &str) -> (String, impl FnOnce() -> EgressConnection + use<>) {
    let dir = tempfile::tempdir().unwrap();
    let id = crate::machine_auth::MachineIdentity::load_or_create(dir.path()).unwrap();
    let key = id.public_key().to_owned();
    let text = super::tests::multi_host().replace(&"a".repeat(64), &enrollment(&key).unwrap());
    let machine = machine.to_owned();
    let prove = move || {
        // Signing reads the key files.
        let _dir = dir;
        let mut link = EgressConnection::new(&machine, "epoch", RetirementFence::new(), key);
        let nonce = String::from_utf8(link.issue_now()).unwrap();
        let challenge = nonce.strip_prefix(PREFIX).unwrap().to_owned();
        let facts = Facts {
            authorized: Authorization {
                anthropic: true,
                google: true,
            },
            ipv4_egress: "40.160.141.233".parse().unwrap(),
            global_ipv6_route: true,
            confinement_capable: true,
            floor_file_digest: "b".repeat(64),
            boot_id: uuid::Uuid::new_v4().to_string(),
            observed_at_ms: 1000,
        };
        let signature = id.sign(&facts.proof("epoch", &challenge).unwrap()).unwrap();
        let reply = serde_json::to_string(&Reply {
            facts,
            challenge,
            signature,
        })
        .unwrap();
        assert!(link.consume(&format!("{PREFIX}{reply}"), 1000));
        link
    };
    (text, prove)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_auth::MachineIdentity;
    #[tokio::test]
    async fn antigravity_requires_fresh_signed_authorized_host_and_confinement() {
        for (machine, slot, digest, address) in [
            ("test-floor-ovh", "a", "b", "40.160.141.233"),
            ("test-floor-hawk", "c", "d", "192.168.0.96"),
            ("test-floor-falcon", "e", "f", "192.168.0.57"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let id = MachineIdentity::load_or_create(dir.path()).unwrap();
            let key = id.public_key();
            let original = super::super::tests::multi_host();
            let text = original.replace(&slot.repeat(64), &enrollment(key).unwrap());
            let policy = Policy::parse(&text).unwrap();
            let mut link =
                EgressConnection::new(machine, "epoch", RetirementFence::new(), key.into());
            let allowed = |vendor| verify(&policy, vendor, machine).is_ok();
            let facts = Facts {
                authorized: Authorization {
                    anthropic: true,
                    google: true,
                },
                ipv4_egress: address.parse().unwrap(),
                global_ipv6_route: true,
                confinement_capable: true,
                floor_file_digest: digest.repeat(64),
                boot_id: uuid::Uuid::new_v4().to_string(),
                observed_at_ms: 1000,
            };
            let submit = |facts: Facts| {
                let challenge = uuid::Uuid::new_v4().to_string();
                let signature = id.sign(&facts.proof("epoch", &challenge).unwrap()).unwrap();
                let response = format!(
                    "{PREFIX}{}",
                    serde_json::to_string(&Reply {
                        facts,
                        challenge: challenge.clone(),
                        signature,
                    })
                    .unwrap()
                );
                (challenge, response)
            };
            for (observation, valid) in [
                (facts.clone(), true),
                // A deny-only floor can have a perfectly valid pinned digest and probe.
                (
                    Facts {
                        authorized: Authorization {
                            anthropic: false,
                            google: false,
                        },
                        ..facts.clone()
                    },
                    false,
                ),
                (
                    Facts {
                        confinement_capable: false,
                        ..facts.clone()
                    },
                    false,
                ),
                (
                    Facts {
                        floor_file_digest: "0".repeat(64),
                        ..facts.clone()
                    },
                    false,
                ),
                (
                    Facts {
                        ipv4_egress: Ipv4Addr::LOCALHOST,
                        ..facts.clone()
                    },
                    false,
                ),
                (
                    Facts {
                        ipv4_egress: "192.168.0.99".parse().unwrap(),
                        ..facts.clone()
                    },
                    slot != "a",
                ),
            ] {
                let (nonce, response) = submit(observation);
                link.pending = Some((nonce.clone(), Instant::now()));
                assert!(link.consume(&response, 1000));
                assert_eq!(allowed(Vendor::Antigravity), valid);
                assert_eq!(allowed(Vendor::Anthropic), valid && slot == "a");
                assert!(
                    verify(
                        &Policy::parse(&original).unwrap(),
                        Vendor::Antigravity,
                        machine
                    )
                    .is_err()
                );
                if valid {
                    link.refresh.reset();
                    assert!(link.consume(PREFIX, 1000));
                    assert!(!allowed(Vendor::Antigravity));
                    let ping = tokio::time::timeout(Duration::from_secs(3), link.challenge())
                        .await
                        .expect("route invalidation must not wait for the periodic refresh");
                    let challenge = std::str::from_utf8(&ping)
                        .unwrap()
                        .strip_prefix(PREFIX)
                        .unwrap();
                    assert_ne!(challenge, nonce);
                    assert!(!allowed(Vendor::Antigravity));
                    let signature = id.sign(&facts.proof("epoch", challenge).unwrap()).unwrap();
                    let reply = Reply {
                        challenge: challenge.to_owned(),
                        facts: facts.clone(),
                        signature,
                    };
                    let fresh = format!("{PREFIX}{}", serde_json::to_string(&reply).unwrap());
                    assert!(link.consume(&fresh, 1000));
                    assert!(allowed(Vendor::Antigravity));
                }
                CURRENT.lock().get_mut(machine).unwrap().issued -= TTL;
                assert!(!allowed(Vendor::Antigravity));
                link.consume(&response, 1000);
                assert!(!allowed(Vendor::Antigravity));
            }
        }
    }

    #[tokio::test]
    async fn signed_machine_floor_freshness_replay_rotation_and_disconnect() {
        let root = tempfile::tempdir().unwrap();
        let id = MachineIdentity::load_or_create(root.path()).unwrap();
        let key = id.public_key();
        let machine = "test-egress-ovh";
        let token = RetirementFence::new();
        let mut link = EgressConnection::new(machine, "epoch", token.clone(), key.into());
        let policy = Policy::parse(
            &super::super::tests::fixture().replace(&"a".repeat(64), &enrollment(key).unwrap()),
        )
        .unwrap();
        let allowed = || verify(&policy, Vendor::Anthropic, machine).is_ok();
        assert!(!allowed());
        let facts = Facts {
            authorized: Authorization {
                anthropic: true,
                google: true,
            },
            ipv4_egress: "192.0.2.42".parse().unwrap(),
            global_ipv6_route: true,
            confinement_capable: true,
            floor_file_digest: "b".repeat(64),
            boot_id: uuid::Uuid::new_v4().to_string(),
            observed_at_ms: 1000,
        };
        let sign = |facts: Facts, epoch: &str, nonce: String| {
            let signature = id.sign(&facts.proof(epoch, &nonce).unwrap()).unwrap();
            format!(
                "{PREFIX}{}",
                serde_json::to_string(&Reply {
                    facts,
                    challenge: nonce,
                    signature
                })
                .unwrap()
            )
        };
        let nonce = String::from_utf8(link.challenge().await).unwrap();
        let response = sign(facts.clone(), "epoch", nonce[PREFIX.len()..].into());
        assert!(link.consume(&response, 1000));
        assert!(allowed());
        assert!(link.consume(GOOGLE_REFRESH, 1000));
        assert!(allowed());
        let n1 = String::from_utf8(
            tokio::time::timeout(Duration::from_secs(2), link.challenge())
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(allowed());
        // A GOOGLE_REFRESH arriving while N1 is still pending must NOT issue N2
        // early and clobber N1; it must defer recheck until after N1 is consumed.
        assert!(link.consume(GOOGLE_REFRESH, 1000));
        assert!(
            tokio::time::timeout(Duration::from_millis(400), link.challenge())
                .await
                .is_err(),
            "crossing GOOGLE_REFRESH must not replace pending challenge N1"
        );
        let n1_reply = sign(facts.clone(), "epoch", n1[PREFIX.len()..].into());
        assert!(link.consume(&n1_reply, 1000));
        assert!(allowed());
        // Deferred recheck now fires promptly after N1 is consumed.
        tokio::time::timeout(Duration::from_secs(2), link.challenge())
            .await
            .unwrap();
        assert!(allowed());
        // Simulate admission between verification and publication of a refresh.
        let nonce = "fresh".to_string();
        link.pending = Some((nonce.clone(), Instant::now()));
        let fresh = sign(facts.clone(), "epoch", nonce);
        let replacement = link.validate(fresh.strip_prefix(PREFIX).unwrap(), 1000);
        assert!(replacement.is_some());
        assert!(allowed());
        link.publish(replacement);
        assert!(allowed());
        let mut stale = EgressConnection::new(machine, "stale", RetirementFence::new(), key.into());
        stale.token.retire();
        stale.consume(PREFIX, 1000);
        assert!(allowed());
        assert!(
            verify(
                &Policy::parse(&super::super::tests::fixture()).unwrap(),
                Vendor::Anthropic,
                machine
            )
            .is_err()
        );
        link.consume(&response, 1000);
        assert!(!allowed());
        let submit = |link: &mut EgressConnection, f: Facts, epoch: &str, age: Duration, now| {
            let nonce = uuid::Uuid::new_v4().to_string();
            link.pending = Some((nonce.clone(), Instant::now() - age));
            link.consume(&sign(f, epoch, nonce), now);
        };
        for (anthropic, google) in [(true, false), (false, true), (false, false)] {
            let observed = Facts {
                authorized: Authorization { anthropic, google },
                ..facts.clone()
            };
            submit(&mut link, observed, "epoch", Duration::ZERO, 1000);
            assert_eq!(allowed(), anthropic);
            assert_eq!(
                verify(&policy, Vendor::Antigravity, machine).is_ok(),
                google
            );
        }
        submit(&mut link, facts.clone(), "epoch", REFRESH, 1000);
        assert!(!allowed());
        submit(&mut link, facts.clone(), "wrong", Duration::ZERO, 1000);
        assert!(!allowed());
        submit(&mut link, facts.clone(), "epoch", Duration::ZERO, 32000);
        assert!(!allowed());
        for invalid in [
            Facts {
                confinement_capable: false,
                ..facts.clone()
            },
            Facts {
                floor_file_digest: "c".repeat(64),
                ..facts.clone()
            },
            Facts {
                ipv4_egress: Ipv4Addr::LOCALHOST,
                ..facts.clone()
            },
            Facts {
                boot_id: uuid::Uuid::new_v4().to_string(),
                ..facts.clone()
            },
        ] {
            submit(&mut link, invalid, "epoch", Duration::ZERO, 1000);
            assert!(!allowed());
        }
        submit(&mut link, facts.clone(), "epoch", Duration::ZERO, 1000);
        assert!(allowed());
        CURRENT.lock().get_mut(machine).unwrap().issued -= TTL;
        assert!(!allowed());
        submit(&mut link, facts.clone(), "epoch", Duration::ZERO, 1000);
        assert!(allowed());
        link.consume(PREFIX, 1000);
        assert!(!allowed());
        submit(&mut link, facts, "epoch", Duration::ZERO, 1000);
        assert!(allowed());
        token.retire();
        assert!(!allowed());
        drop(link);
        assert!(!allowed());
    }
    use std::net::Ipv4Addr;
}
