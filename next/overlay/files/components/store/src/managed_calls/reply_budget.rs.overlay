//! Reply budgets of the managed-call layers on one Machine.
//!
//! The Machine host waits for the Controller's admission, the local gateway
//! waits for the host, and gateway clients wait for the gateway. Each outer
//! layer must outlast the inner one; otherwise it reports `outcome_unknown`
//! for an effect (such as `review.start`, whose own wait is 0 ms) that the
//! Controller already admitted. Kept in the store crate so the shared wire
//! crate stays identical to the retained worker generation.

use super::protocol::Action;

/// Admission margin the Machine host grants beyond an action's own wait.
pub const HOST_MARGIN_MS: u64 = 10_000;
/// The gateway outlasts the host so the host's answer always arrives first.
pub const GATEWAY_MARGIN_MS: u64 = HOST_MARGIN_MS + 2_000;
/// Gateway clients outlast the gateway so they read its answer, not a timeout.
pub const CLIENT_MARGIN_MS: u64 = GATEWAY_MARGIN_MS + 3_000;

fn with_margin(action: &Action, margin: u64) -> u64 {
    let wait = action.peer_reply_budget_ms().map_or_else(
        || action_wait_ms(action),
        |budget| budget - super::protocol::PEER_WAIT_MARGIN_MS,
    );
    wait + margin
}

// These Agent API reads long-poll inside the Controller. Keep their limits
// aligned with command_actions and subagent_actions without changing the wire.
fn action_wait_ms(action: &Action) -> u64 {
    if let Action::AgentInvoke {
        action: name,
        arguments,
        ..
    } = action
    {
        let seconds = arguments["wait_seconds"].as_u64();
        match name.as_str() {
            "calls.wait" => {
                return arguments["timeout_ms"]
                    .as_u64()
                    .unwrap_or(30_000)
                    .min(60_000);
            }
            "commands.read" => {
                let wait = seconds.map_or_else(
                    || arguments["wait_ms"].as_u64().unwrap_or(0),
                    |secs| secs.saturating_mul(1_000),
                );
                // The Controller also allows ten seconds for the Machine RPC.
                return wait.min(30_000) + 10_000;
            }
            "subagents.read" => return seconds.unwrap_or(0).min(30) * 1_000,
            _ => {}
        }
    }
    action.wait_ms()
}

pub fn host_ms(action: &Action) -> u64 {
    with_margin(action, HOST_MARGIN_MS)
}

pub fn gateway_ms(action: &Action) -> u64 {
    with_margin(action, GATEWAY_MARGIN_MS)
}

pub fn client_ms(action: &Action) -> u64 {
    with_margin(action, CLIENT_MARGIN_MS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn agent_read_reply_budgets_outlast_controller_waits() {
        for (name, args, controller_ms) in [
            ("calls.wait", json!({}), 30_000),
            ("calls.wait", json!({"timeout_ms": 350}), 350),
            ("calls.wait", json!({"timeout_ms": 60_000}), 60_000),
            ("calls.wait", json!({"timeout_ms": u64::MAX}), 60_000),
            ("commands.read", json!({}), 10_000),
            ("commands.read", json!({"wait_seconds": 20}), 30_000),
            ("commands.read", json!({"wait_seconds": 60}), 40_000),
            ("commands.read", json!({"wait_seconds": u64::MAX}), 40_000),
            ("commands.read", json!({"wait_ms": 12_345}), 22_345),
            ("commands.read", json!({"wait_ms": 60_000}), 40_000),
            ("subagents.read", json!({}), 0),
            ("subagents.read", json!({"wait_seconds": 20}), 20_000),
            ("subagents.read", json!({"wait_seconds": 60}), 30_000),
        ] {
            let action: Action = serde_json::from_value(json!({
                "kind": "agent_invoke", "action": name, "arguments": args,
                "operation": "op"
            }))
            .unwrap();
            assert_eq!(host_ms(&action), controller_ms + HOST_MARGIN_MS);
            assert!(host_ms(&action) > controller_ms);
            assert!(gateway_ms(&action) > host_ms(&action));
            assert!(client_ms(&action) > gateway_ms(&action));
        }
    }

    #[test]
    fn peer_wait_deadline_round_trips_only_for_the_opted_in_action() {
        let mut wire = json!({
            "kind":"agent_invoke","action":"control.apply","operation":"op",
            "arguments":{"name":"queue.submit","input":{"notify":true,"wait_ms_before_async":120000}},
            "peer_wait_ms":60000
        });
        let action: Action = serde_json::from_value(wire.clone()).unwrap();
        action.validate().unwrap();
        assert_eq!(serde_json::to_value(&action).unwrap(), wire);
        assert_eq!(
            [host_ms(&action), gateway_ms(&action), client_ms(&action)],
            [70_000, 72_000, 75_000]
        );
        wire["peer_wait_ms"] = json!(60_001);
        assert!(
            serde_json::from_value::<Action>(wire.clone())
                .unwrap()
                .validate()
                .is_err()
        );
        wire["peer_wait_ms"] = json!(100);
        wire["arguments"]["name"] = json!("queue.remove");
        assert!(
            serde_json::from_value::<Action>(wire.clone())
                .unwrap()
                .validate()
                .is_err()
        );
        wire.as_object_mut().unwrap().remove("peer_wait_ms");
        let old: Action = serde_json::from_value(wire).unwrap();
        assert_eq!(
            [host_ms(&old), gateway_ms(&old), client_ms(&old)],
            [10_000, 12_000, 15_000]
        );
    }

    #[test]
    fn reply_budgets_nest_host_inside_gateway_inside_client() {
        let review: Action = serde_json::from_value(json!({
            "kind": "agent_invoke", "action": "review.start",
            "arguments": {"design": true}, "operation": "op-1"
        }))
        .unwrap();
        let wait: Action = serde_json::from_value(
            json!({"kind": "wait", "call_id": "call-1", "timeout_ms": 60000}),
        )
        .unwrap();
        for action in [review, wait] {
            assert!(host_ms(&action) >= action.wait_ms() + 10_000);
            assert!(gateway_ms(&action) > host_ms(&action));
            assert!(client_ms(&action) > gateway_ms(&action));
        }
    }
}
