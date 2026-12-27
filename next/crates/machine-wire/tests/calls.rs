// Synthetic protocol 81 cases following components/wire at 68e580ad7ad79c634f211474a3e522253b27a265.
use machine_wire::*;
#[test]
fn private_call() {
    let text = r#"{"type":"event","event":{"event":"managed_call","request_id":"r","grant":{"grant_id":"g","parent_session_id":"n-p","agent_api":true,"agent_actions":true},"action":{"kind":"agent_status"}}}"#;
    let frame = decode_from(FromPeer::Machine, text).unwrap();
    assert!(matches!(&frame,MachineFrame::Event{event} if event.private_reply()));
    assert_eq!(encode(&frame).unwrap(), text);
}
#[test]
fn controls() {
    for text in [
        r#"{"type":"command","command":{"command":"managed_call_reply","request_id":"r","response":{"ok":true}}}"#,
        r#"{"type":"runtime","frame":{"type":"core_command","command":{"command":"steer","session_id":"n-p","command_id":"s","worker_epoch":"e","turn_id":"t","content":[],"cmid":"c","next_checkpoint":false}}}"#,
    ] {
        assert_eq!(
            encode(&decode_from(FromPeer::Controller, text).unwrap()).unwrap(),
            text
        );
    }
}
#[test]
fn gateway() {
    for (peer, text) in [
        (
            FromPeer::Controller,
            r#"{"type":"command","command":{"command":"execution","request_id":"i","request":{"service_id":"s","machine_id":"m","action":{"kind":"install_call_gateway","grant":{"grant_id":"g","parent_session_id":"n-p","agent_api":true,"agent_actions":true}}}}}"#,
        ),
        (
            FromPeer::Machine,
            r#"{"type":"event","event":{"event":"execution_response","request_id":"i","response":{"kind":"call_gateway"}}}"#,
        ),
    ] {
        assert_eq!(
            execution::Frame::decode(peer, text)
                .unwrap()
                .encode()
                .unwrap(),
            text
        );
    }
}
