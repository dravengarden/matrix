//! Which Machines' native logins may serve an account's usage, and why none can.
use super::{Purpose, SIGNED_IN_USAGE_UNSUPPORTED};
use crate::store::MachineRecord;

/// The Machines in the order in which their logins are tried.
pub(super) fn ranked(
    machines: &[MachineRecord],
    purpose: Purpose,
    resets_on: impl Fn(&str) -> bool,
    refuses_account: impl Fn(&str) -> bool,
    protocol: impl Fn(&str) -> Option<u16>,
    allowed: impl Fn(&str) -> bool,
) -> Vec<&MachineRecord> {
    let mut machines: Vec<_> = machines
        .iter()
        .filter(|machine| !machine.revoked)
        // A reset considers only logins whose Machine can spend one under
        // host policy, before ranking: an old or disallowed login never
        // masks an eligible one.
        .filter(|machine| {
            purpose == Purpose::Usage || resets_on(&machine.id) || refuses_account(&machine.id)
        })
        .collect();
    // Prefer the login whose Machine can serve every named-usage operation
    // (reads and resets) under host policy, so an old or disallowed login
    // never masks an eligible one; the order is deterministic.
    machines.sort_by_key(|machine| {
        let protocol = protocol(&machine.id);
        (
            login_rank(protocol, allowed(&machine.id)),
            machine.id.clone(),
        )
    });
    machines
}

/// Placement rank of a native login's Machine: allowed by host policy and
/// reset-capable first, then usage-capable, then connected, then offline.
fn login_rank(protocol: Option<u16>, allowed: bool) -> (bool, u8) {
    use crate::machine_protocol::{
        NATIVE_RESET_SPACING_PROTOCOL_VERSION, NATIVE_USAGE_PROTOCOL_VERSION,
    };
    let capability = match protocol {
        Some(version) if version >= NATIVE_RESET_SPACING_PROTOCOL_VERSION => 0,
        Some(version) if version >= NATIVE_USAGE_PROTOCOL_VERSION => 1,
        Some(_) => 2,
        None => 3,
    };
    (!allowed || protocol.is_none(), capability)
}

/// Why logins were passed over.
#[derive(Clone, Copy, Default)]
pub(super) struct Skipped {
    pub(super) capability_missing: bool,
    pub(super) read_only: bool,
    pub(super) pending: bool,
    pub(super) outdated: bool,
    pub(super) unsupported: bool,
}

impl Skipped {
    /// The refusal once no login is left.
    pub(super) fn refusal(self, purpose: Purpose) -> &'static str {
        if self.capability_missing {
            "broker_capability_missing"
        } else if purpose == Purpose::Reset && self.read_only {
            // Verified logins exist, but none can spend a reset.
            "account_reset_unsupported"
        } else if self.pending {
            "native_login_pending"
        } else if self.outdated {
            "native_login_outdated"
        } else if self.unsupported {
            SIGNED_IN_USAGE_UNSUPPORTED
        } else {
            "native_login_required"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::native_target_tests::Rng;
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn an_old_or_disallowed_login_never_masks_an_eligible_one() {
        use crate::machine_protocol::{
            NATIVE_RESET_PROTOCOL_VERSION, NATIVE_RESET_SPACING_PROTOCOL_VERSION,
            NATIVE_USAGE_PROTOCOL_VERSION,
        };
        let eligible = login_rank(Some(NATIVE_RESET_SPACING_PROTOCOL_VERSION), true);
        for worse in [
            // A Machine that cannot enforce the reset spacing never ranks
            // as reset-capable.
            login_rank(Some(NATIVE_RESET_PROTOCOL_VERSION), true),
            login_rank(Some(NATIVE_USAGE_PROTOCOL_VERSION), true),
            login_rank(Some(NATIVE_RESET_SPACING_PROTOCOL_VERSION), false),
            login_rank(Some(1), true),
            login_rank(None, true),
        ] {
            assert!(eligible < worse, "{worse:?}");
        }
        assert!(
            login_rank(Some(NATIVE_USAGE_PROTOCOL_VERSION), true)
                < login_rank(Some(NATIVE_RESET_SPACING_PROTOCOL_VERSION), false)
        );
    }

    /// The ranking and the refusal as they stood in the account target, with
    /// their reads as arguments.
    fn old_ranked(
        machines: &[MachineRecord],
        purpose: Purpose,
        resets_on: impl Fn(&str) -> bool,
        refuses_account: impl Fn(&str) -> bool,
        protocol: impl Fn(&str) -> Option<u16>,
        allowed: impl Fn(&str) -> bool,
    ) -> Vec<&MachineRecord> {
        let mut machines: Vec<_> = machines
            .iter()
            .filter(|machine| !machine.revoked)
            .filter(|machine| {
                purpose == Purpose::Usage || resets_on(&machine.id) || refuses_account(&machine.id)
            })
            .collect();
        let machine_rank = |id: &str| login_rank(protocol(id), allowed(id));
        machines.sort_by_key(|machine| (machine_rank(&machine.id), machine.id.clone()));
        machines
    }

    #[allow(clippy::fn_params_excessive_bools)]
    fn old_refusal(
        purpose: Purpose,
        capability_missing: bool,
        read_only: bool,
        pending: bool,
        outdated: bool,
        unsupported: bool,
    ) -> &'static str {
        if capability_missing {
            "broker_capability_missing"
        } else if purpose == Purpose::Reset && read_only {
            "account_reset_unsupported"
        } else if pending {
            "native_login_pending"
        } else if outdated {
            "native_login_outdated"
        } else if unsupported {
            SIGNED_IN_USAGE_UNSUPPORTED
        } else {
            "native_login_required"
        }
    }

    #[test]
    fn logins_are_tried_and_read_in_the_same_order() {
        let mut rng = Rng(21);
        for _ in 0..200_000 {
            let facts: Vec<_> = (0..rng.below(6))
                .map(|index| {
                    let protocol = [None, Some(1), Some(30), Some(60), Some(500)];
                    (
                        format!("m{}", (index * 5) % 7),
                        protocol[usize::try_from(rng.below(5)).unwrap()],
                        rng.below(2) > 0,
                        rng.below(2) > 0,
                        rng.below(4) == 0,
                    )
                })
                .collect();
            let machines: Vec<_> = facts
                .iter()
                .map(|(id, ..)| MachineRecord {
                    id: id.clone(),
                    display_name: id.clone(),
                    connection_mode: "outbound_wss".into(),
                    platform: "linux".into(),
                    architecture: "x86_64".into(),
                    status: "online".into(),
                    inventory: serde_json::Value::Null,
                    last_seen_at_ms: None,
                    revoked: rng.below(5) == 0,
                    fingerprint: None,
                })
                .collect();
            let purpose = [Purpose::Usage, Purpose::Reset][usize::try_from(rng.below(2)).unwrap()];
            let decide = |old: bool| {
                let reads = RefCell::new(Vec::new());
                let fact = |what: &str, id: &str| {
                    reads.borrow_mut().push(format!("{what} {id}"));
                    facts.iter().find(|fact| fact.0 == id).unwrap().clone()
                };
                let resets = |id: &str| fact("resets", id).3;
                let refuses = |id: &str| fact("refuses", id).4;
                let protocol = |id: &str| fact("protocol", id).1;
                let allowed = |id: &str| fact("allowed", id).2;
                let ranked = if old {
                    old_ranked(&machines, purpose, resets, refuses, protocol, allowed)
                } else {
                    ranked(&machines, purpose, resets, refuses, protocol, allowed)
                };
                let ids: Vec<_> = ranked.iter().map(|machine| machine.id.clone()).collect();
                (ids, reads.into_inner())
            };
            assert_eq!(decide(false), decide(true));
        }
        for bits in 0..64_u8 {
            let bit = |index: u8| bits >> index & 1 == 1;
            let purpose = [Purpose::Usage, Purpose::Reset][usize::from(bit(5))];
            let skipped = Skipped {
                capability_missing: bit(0),
                read_only: bit(1),
                pending: bit(2),
                outdated: bit(3),
                unsupported: bit(4),
            };
            assert_eq!(
                skipped.refusal(purpose),
                old_refusal(purpose, bit(0), bit(1), bit(2), bit(3), bit(4))
            );
        }
    }
}
