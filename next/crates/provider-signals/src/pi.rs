//! Paid API failures require review. No diagnostic text or reset time can
//! grant permission to resume work.
use super::{Decision, RuntimeEvent, UNKNOWN};
use machine_wire::WorkerState;

pub(super) fn matches(provider: &str) -> bool {
    matches!(
        provider,
        "matrix-pi-openai" | "matrix-pi-anthropic" | "matrix-pi-deepseek"
    )
}

pub(super) fn event(event: &RuntimeEvent) -> Option<Decision> {
    match event {
        RuntimeEvent::Error { .. }
        | RuntimeEvent::Status {
            state: WorkerState::Crashed,
            ..
        } => Some(UNKNOWN),
        RuntimeEvent::TurnEnded { stop_reason, .. } => match stop_reason.as_str() {
            "EndTurn" | "end_turn" | "Cancelled" | "cancelled" => None,
            _ => Some(UNKNOWN),
        },
        _ => None,
    }
}

#[test]
fn pi_failures_hold_the_account() {
    for provider in [
        "matrix-pi-openai",
        "matrix-pi-anthropic",
        "matrix-pi-deepseek",
    ] {
        assert_eq!(super::failure(provider, None), Some(UNKNOWN));
        for reason in [
            "401",
            "403",
            "429",
            "Refusal",
            "refusal",
            "region",
            "policy_violation",
            "unknown",
            "",
        ] {
            let error = RuntimeEvent::Error {
                message: reason.into(),
            };
            assert_eq!(super::event(provider, &error), Some(UNKNOWN));
            let end = |reason: &str| {
                serde_json::from_value(serde_json::json!({
                    "event":"turn_ended","turn_id":"t","stop_reason":reason
                }))
                .unwrap()
            };
            assert_eq!(super::event(provider, &end(reason)), Some(UNKNOWN));
            assert_eq!(super::event(provider, &end("end_turn")), None);
        }
    }
}
