//! Read-only translation of pre-cutover state. P0 (chg-x6anpd) inventory
//! grouped by the local boundary that will need a permit in B.
//!
//! * Launch: session_api, execution/sessions and recovery, Supervisor,
//!   session_context switch, fork and duplicate, managed calls and reviews,
//!   delegation, subagents (including native children), Automations and evals.
//! * Apply/Project: account login, portable delivery, Supervisor projection,
//!   native login, Machine plugins custody and portable refresh.
//! * Browse: browser family launch, viewer, shared/retained attach and reuse,
//!   standalone browser lifecycle and destination redirects.
//! * Connect: native and portable usage, reset collectors and local fallback,
//!   remote logout/revocation, Pi and Provider HTTP including transit.
//! * Local wipe, hibernate, stop and tombstone cleanup need no network authority.
//!
//! All aliases resolve through the same signed registration. No adapters are
//! installed here. Existing guards remain authoritative on every path.
mod translate;
use super::*;
pub use translate::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    Agreement,
    Divergence,
    Quarantine,
}
impl AdmissionDecision {
    pub fn compare(&self, legacy: Option<Decision>) -> Comparison {
        match legacy {
            None => Comparison::Quarantine,
            Some(d) if d == self.explain.decision => Comparison::Agreement,
            Some(_) => Comparison::Divergence,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservationKey {
    pub owner: String,
    pub operation: String,
    pub effect: String,
    pub intent_digest: String,
    pub revision: u64,
    pub pricing_revision: u64,
    pub epoch: u64,
    pub demand: Demand,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Receipt {
    Prepared,
    Dispatched,
    Unknown,
    NonDispatch(String),
    Final { reference: String, charged: u64 },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exposure {
    pub held: u64,
    pub settled: u64,
    pub uncertain: bool,
}
/// Fold one dimension's receipts in ledger order. Both store readers supply
/// the same shape. No wall-clock release, retry, settlement or new hold here.
pub fn exposure<'a>(
    expected: &ReservationKey,
    records: impl IntoIterator<Item = (&'a ReservationKey, &'a Receipt)>,
) -> Result<Exposure, Refusal> {
    if expected.revision == 0
        || expected.pricing_revision == 0
        || expected.epoch == 0
        || [
            &expected.owner,
            &expected.operation,
            &expected.effect,
            &expected.intent_digest,
            &expected.demand.pool,
            &expected.demand.window,
        ]
        .iter()
        .any(|v| v.is_empty())
    {
        return Err(Refusal::Binding);
    }
    let bound = expected.demand.bound;
    let mut last = None;
    let mut dispatched = false;
    for (key, event) in records {
        if key != expected {
            return Err(Refusal::Binding);
        }
        if last == Some(event) {
            continue;
        }
        match (last, event) {
            (None, Receipt::Prepared) => {}
            (Some(Receipt::Prepared | Receipt::Unknown), Receipt::Dispatched) => dispatched = true,
            (Some(Receipt::Prepared | Receipt::Dispatched), Receipt::Unknown) => {}
            (Some(Receipt::Prepared | Receipt::Unknown), Receipt::NonDispatch(id))
                if !dispatched && !id.is_empty() => {}
            (
                Some(Receipt::Dispatched | Receipt::Unknown),
                Receipt::Final { reference, charged },
            ) if !reference.is_empty() && *charged <= bound => {}
            _ => return Err(Refusal::Budget),
        }
        last = Some(event);
    }
    let (held, settled, uncertain) = match last.ok_or(Refusal::Binding)? {
        Receipt::NonDispatch(_) => (0, 0, false),
        Receipt::Final { charged, .. } => (0, *charged, false),
        Receipt::Unknown => (bound, 0, true),
        Receipt::Prepared | Receipt::Dispatched => (bound, 0, false),
    };
    Ok(Exposure {
        held,
        settled,
        uncertain,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_holds_survive_unknown_dispatch_and_replay_once() {
        let key = ReservationKey {
            owner: "alice".into(),
            operation: "operation".into(),
            effect: "effect".into(),
            intent_digest: "digest".into(),
            revision: 1,
            pricing_revision: 2,
            epoch: 3,
            demand: Demand {
                pool: "pool".into(),
                window: "w".into(),
                kind: HardKind::UsdMicros,
                bound: 100,
                checked_total: 100,
            },
        };
        let prepared = Receipt::Prepared;
        let sent = Receipt::Dispatched;
        let timeout = Receipt::Unknown;
        let final_usage = Receipt::Final {
            reference: "receipt".into(),
            charged: 42,
        };
        let mut rows = vec![(&key, &prepared), (&key, &sent), (&key, &timeout)];
        assert_eq!(
            exposure(&key, rows.clone()).unwrap(),
            Exposure {
                held: 100,
                settled: 0,
                uncertain: true
            }
        );
        let mut other = key.clone();
        other.revision += 1;
        assert_eq!(exposure(&other, rows.clone()), Err(Refusal::Binding));
        rows.push((&key, &final_usage));
        rows.push((&key, &final_usage));
        assert_eq!(
            exposure(&key, rows.clone()).unwrap(),
            Exposure {
                held: 0,
                settled: 42,
                uncertain: false
            }
        );
        let cancel = Receipt::NonDispatch("rollback".into());
        rows.push((&key, &cancel));
        assert_eq!(exposure(&key, rows), Err(Refusal::Budget));
        assert_eq!(
            exposure(&key, [(&key, &prepared), (&key, &cancel)])
                .unwrap()
                .held,
            0
        );
    }
}
