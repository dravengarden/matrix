//! Additional service-side admission for Antigravity. A connection owns
//! its evidence. Never copy a verdict into a session or carry it across sockets.
mod immutable;
mod observation;
mod policy;
mod signature;
#[cfg(test)]
mod tests;

use clock::Instant;
use observation::{PREFIX, Reply};
use policy::Policy;
pub use policy::Vendor;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

pub const REFRESH: Duration = Duration::from_secs(30);
const TTL: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("Missing or invalid Machine floor policy")]
    Policy,
    #[error("The Machine key does not match the floor policy")]
    Key,
    #[error("The floor digest does not match the configured file")]
    Digest,
    #[error("The Machine connection is no longer current")]
    Retired,
    #[error("Could not issue a floor challenge")]
    Challenge,
    #[error("Waiting for a signed floor observation")]
    Waiting,
    #[error("The Machine withdrew its floor observation")]
    Revoked,
    #[error("Malformed floor observation")]
    Malformed,
    #[error("Unexpected floor challenge response")]
    Nonce,
    #[error("The floor observation is stale or the clocks disagree")]
    Stale,
    #[error("Invalid floor signature for this connection")]
    Signature,
    #[error("Missing or changed Machine boot identity")]
    Boot,
    #[error("The IPv4 route does not match the floor policy")]
    Route,
    #[error("The Machine did not confirm the required vendor permissions")]
    Authorization,
    #[error("The Machine could not confirm confinement")]
    Confinement,
}

pub struct Connection {
    path: PathBuf,
    target: PathBuf,
    core: Core,
}

impl Connection {
    /// Use the authenticated hello's key and challenge ID. The digest
    /// comes from private configuration, independently of the observation.
    pub fn open(path: &Path, digest: &str, key: &str, challenge_id: &str) -> Result<Self, Refusal> {
        let target = immutable::immutable_target(path).map_err(|_| Refusal::Policy)?;
        let text = std::fs::read_to_string(&target).map_err(|_| Refusal::Policy)?;
        let policy = Policy::parse(&text, key, digest)?;
        Ok(Self {
            path: path.into(),
            target,
            core: Core::new(policy, challenge_id)?,
        })
    }

    /// Send the returned bytes as a WebSocket Ping on this connection only.
    pub fn ping(&mut self, now: Instant) -> Result<Vec<u8>, Refusal> {
        let mut bytes = [0; 16];
        self.core.issue(
            now,
            getrandom::fill(&mut bytes)
                .map(|()| u128::from_be_bytes(bytes))
                .map_err(|_| Refusal::Challenge),
        )
    }

    /// True consumes this Text frame, including revocations and bad replies.
    /// Only check() grants permission.
    pub fn consume(&mut self, text: &str, now: Instant, unix_ms: i64) -> bool {
        self.core.consume(text, now, unix_ms)
    }

    /// Recheck before each protected action, while holding the live connection.
    pub fn check(&self, vendor: Vendor, now: Instant) -> Result<(), Refusal> {
        self.core.check(vendor, now)?;
        if immutable::immutable_target(&self.path).as_ref().ok() != Some(&self.target)
            || std::fs::File::open(&self.target).is_err()
        {
            return Err(Refusal::Policy);
        }
        Ok(())
    }

    pub fn retire(&mut self) {
        self.core.pending = None;
        self.core.evidence = Err(Refusal::Retired);
    }
}

// No clock reads, randomness, file or socket access below this line.
struct Core {
    policy: Policy,
    epoch: String,
    pending: Option<(String, Instant)>,
    boot: Option<Uuid>,
    address: Option<std::net::Ipv4Addr>,
    evidence: Result<(Instant, observation::Authorization), Refusal>,
}

impl Core {
    fn new(policy: Policy, epoch: &str) -> Result<Self, Refusal> {
        if epoch.trim().is_empty() {
            return Err(Refusal::Challenge);
        }
        Ok(Self {
            policy,
            epoch: epoch.into(),
            pending: None,
            boot: None,
            address: None,
            evidence: Err(Refusal::Waiting),
        })
    }

    fn issue(&mut self, now: Instant, random: Result<u128, Refusal>) -> Result<Vec<u8>, Refusal> {
        if self.evidence == Err(Refusal::Retired) {
            return Err(Refusal::Retired);
        }
        self.pending = None;
        let nonce = match random {
            Ok(n) => format!("{n:032x}"),
            Err(reason) => {
                self.evidence = Err(reason);
                return Err(reason);
            }
        };
        self.pending = Some((nonce.clone(), now));
        Ok(format!("{PREFIX}{nonce}").into_bytes())
    }

    fn consume(&mut self, text: &str, now: Instant, unix_ms: i64) -> bool {
        let Some(raw) = text.strip_prefix(PREFIX) else {
            return false;
        };
        if self.evidence != Err(Refusal::Retired) {
            self.evidence = self.validate(raw, now, unix_ms);
        }
        true
    }

    fn validate(
        &mut self,
        raw: &str,
        now: Instant,
        unix_ms: i64,
    ) -> Result<(Instant, observation::Authorization), Refusal> {
        let pending = self.pending.take();
        if raw.is_empty() {
            return Err(Refusal::Revoked);
        }
        let (nonce, issued) = pending.ok_or(Refusal::Nonce)?;
        if raw.len() >= 8192 {
            return Err(Refusal::Malformed);
        }
        if now
            .checked_duration_since(issued)
            .is_none_or(|elapsed| elapsed >= REFRESH)
        {
            return Err(Refusal::Stale);
        }
        let reply: Reply = serde_json::from_str(raw).map_err(|_| Refusal::Malformed)?;
        if reply.challenge != nonce {
            return Err(Refusal::Nonce);
        }
        let facts = reply.facts;
        let proof = facts
            .proof(&self.epoch, &nonce)
            .map_err(|_| Refusal::Malformed)?;
        self.policy.key.verify(&proof, &reply.signature)?;
        if facts.observed_at_ms.abs_diff(unix_ms) >= 30_000 {
            return Err(Refusal::Stale);
        }
        let boot = Uuid::parse_str(&facts.boot_id).map_err(|_| Refusal::Boot)?;
        if boot.is_nil()
            || boot.to_string() != facts.boot_id
            || *self.boot.get_or_insert(boot) != boot
        {
            return Err(Refusal::Boot);
        }
        let allowed = self.policy.check(&facts)?;
        if *self.address.get_or_insert(facts.ipv4_egress) != facts.ipv4_egress {
            return Err(Refusal::Route);
        }
        Ok((issued, allowed))
    }

    fn check(&self, vendor: Vendor, now: Instant) -> Result<(), Refusal> {
        let (issued, allowed) = self.evidence?;
        if now
            .checked_duration_since(issued)
            .is_none_or(|age| age >= TTL)
        {
            return Err(Refusal::Stale);
        }
        let granted = match vendor {
            Vendor::Google => allowed.google,
            Vendor::Anthropic => allowed.anthropic,
        };
        if granted {
            Ok(())
        } else {
            Err(Refusal::Authorization)
        }
    }
}

/// Verify the resident challenge with the same SSHSIG format used for
/// signed observations. The public key comes from the enrollment registry.
pub fn verify_machine(key: &str, pin: &str, proof: &[u8], signature: &str) -> Result<(), Refusal> {
    signature::Key::pinned(key, pin)?.verify(proof, signature)
}
