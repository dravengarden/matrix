use machine_wire::{FromPeer, decode_from, encode};
use serde_json::{Value, json};

#[test]
fn background_commands_only_travel_toward_the_machine() {
    for request in [
        json!({"action":"start","command_id":"bg-1","session_id":"s","account_id":"a","workspace_root":"/work","command":"echo hi","deadline_ms":1800000000000_i64}),
        json!({"action":"read","command_id":"bg-1","offset":0,"max_bytes":65536,"wait_ms":30000}),
        json!({"action":"stop","command_id":"bg-1","reason":"stopped_by_caller"}),
        json!({"action":"stop_scope","scope":{"kind":"session","id":"s"},"reason":"clear"}),
        json!({"action":"reconcile","expected_ids":["bg-1"],"include_all_manifests":false}),
        json!({"action":"watch_progress","command_id":"bg-1","session_id":"s"}),
        json!({"action":"purge","command_id":"bg-1"}),
    ] {
        let packet = json!({"type":"command","command":{"command":"background_command","request_id":"r","request":request}});
        let text = packet.to_string();
        assert!(decode_from(FromPeer::Machine, &text).is_err());
        let frame = decode_from(FromPeer::Controller, &text).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&encode(&frame).unwrap()).unwrap(),
            packet
        );
    }
}
