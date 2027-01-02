//! One native table for transport consumers and the generated page contract.
use crate::generated::{LinkBounds, LinkStep, LinkTable};

pub(super) fn table(bounds: &LinkBounds) -> LinkTable {
    LinkTable {
        min: bounds.min.unwrap_or(0),
        max: bounds.max.unwrap_or(2),
        weak: LinkStep {
            frames: 32,
            timeout_ms: 30_000,
        },
        ordinary: LinkStep {
            frames: 64,
            timeout_ms: 20_000,
        },
        fast: LinkStep {
            frames: 128,
            timeout_ms: 15_000,
        },
        weak_ms: 250,
        fast_ms: 80,
        weak_bps: 150_000,
        fast_bps: 1_000_000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_bounds() {
        let policy = table(&serde_json::from_str("{}").unwrap());
        assert_eq!((policy.min, policy.max), (0, 2));
        let encoded = serde_json::to_string(&policy).unwrap();
        assert_eq!(serde_json::from_str::<LinkTable>(&encoded).unwrap(), policy);
        assert!(serde_json::from_str::<LinkBounds>(r#"{"max":3}"#).is_err());
    }
}
