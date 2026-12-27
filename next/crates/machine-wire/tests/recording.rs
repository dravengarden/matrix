//! In-process recording adapted from the Controller handshake, machine_cli and
//! server/claude_safety_tests/machine.rs at 68e580ad7ad79c634f211474a3e522253b27a265.
//! This fake uses literal JSON so changing the decoder cannot change its answers.
use serde_json::{Value, json};
use std::fmt::Write;

#[derive(Default)]
struct Worker {
    events: Vec<Value>,
    seq: u64,
    transcript: String,
}

impl Worker {
    fn send(&mut self, direction: &str, frame: &Value) {
        writeln!(self.transcript, "{direction}\t{frame}").unwrap();
    }

    fn reply(&mut self, frame: Value) {
        self.send("machine", &json!({"type":"runtime","frame":frame}));
    }

    fn event(&mut self, event: Value) {
        self.seq += 1;
        let frame = json!({"type":"worker_event","session_id":"n-1","worker_epoch":"worker-1",
            "runtime_seq":self.seq,"event":event});
        self.events.push(frame.clone());
        self.reply(frame);
    }

    fn receive(&mut self, frame: Value) {
        self.send("controller", &json!({"type":"runtime","frame":frame}));
        match frame["type"].as_str().unwrap() {
            "hello" => self
                .reply(json!({"type":"welcome","protocol":13,"controller_epoch":1,"workers":[]})),
            "heartbeat" => self.reply(json!({"type":"heartbeat"})),
            "core_command" => self.command(&frame["command"]),
            "ack" => self
                .events
                .retain(|event| event["runtime_seq"].as_u64() > frame["runtime_seq"].as_u64()),
            "replay" => {
                for event in self.events.clone() {
                    if event["runtime_seq"].as_u64() > frame["after_runtime_seq"].as_u64() {
                        self.reply(event);
                    }
                }
            }
            _ => panic!("unexpected controller frame"),
        }
    }

    fn command(&mut self, command: &Value) {
        let kind = command["command"].as_str().unwrap();
        if kind == "ensure_session" {
            self.reply(json!({"type":"snapshot","worker":{
                "session_id":"n-1","worker_epoch":"worker-1","generation":"fixture",
                "executable":null,"launch":command["session"],"state":"running","agent_session_id":null,
                "current_turn_id":null,"supports_current_turn":true,
                "delivery_controls":{"version":1,"next_checkpoint":false},
                "last_runtime_seq":0,"pending_permissions":[],"config_options":null,
                "context_used":null,"context_size":null,"pending_prompt_count":0,"drain_requested":false
            }}));
        }
        let id = command["command_id"].as_str().unwrap_or("ensure:n-1");
        self.reply(json!({"type":"command_ack","session_id":"n-1","command_id":id,"accepted":true,"reason":null}));
        match kind {
            "ensure_session" => {
                self.event(json!({"event":"ready","agent_session_id":null}));
                self.event(json!({"event":"status","state":"running","detail":null}));
                self.event(json!({"event":"agent_session_id","agent_session_id":"thread-1","materialized":true}));
            }
            "prompt" => {
                self.event(json!({"event":"turn_started","turn_id":command["turn_id"],"command_id":id}));
                self.event(json!({"event":"update","cmid":command["cmid"],"update":{
                    "sessionUpdate":"user_message_chunk","content":command["content"][0]}}));
                self.event(json!({"event":"permission_request","request_id":"ask-1",
                    "tool_call":{"title":"Read fixture"},"options":[{"optionId":"once","kind":"allow_once"}]}));
            }
            "permission" => self.event(json!({"event":"permission_resolved","request_id":command["request_id"],"option_id":command["option_id"]})),
            "cancel_turn" => self.event(json!({"event":"turn_ended","turn_id":command["target"]["turn_id"],"stop_reason":"Cancelled"})),
            "stop_session" | "hibernate_session" => {}
            _ => panic!("unexpected command"),
        }
    }
}

#[test]
fn record_fake_exchange() {
    let mut worker = Worker::default();
    worker.send("controller",&json!({"type":"challenge","proof_version":3,"nonce":"fake","challenge_id":"c","expires_at_ms":100}));
    worker.send("machine",&json!({"type":"hello","hello":{
        "machine_id":"fixture","display_name":"Test","platform":"linux","arch":"test","connection_mode":"outbound_tls",
        "min_protocol":1,"max_protocol":81,"min_runtime_protocol":1,"max_runtime_protocol":13,"host_build":"test",
        "challenge_id":"c","challenge_signature":"fake-signature","encryption_public_key":"fake-key",
        "components":[],"plugins":[],"workspaces":[],"workspace_identities":[],
        "capacity":{"max_sessions":1,"draining":false}
    },"device_report":{"body":"schema = 1\n","signature":"fake-report"}}));
    worker.send("controller",&json!({"type":"welcome","protocol":81,"controller_epoch":1,"heartbeat_interval_ms":1000,"desired_components":[]}));
    worker.send("machine", &json!({"type":"heartbeat","sent_at_ms":1}));
    worker.receive(
        json!({"type":"hello","role":"core","min_protocol":5,"max_protocol":13,
        "build":"test","session_id":null,"worker_epoch":null,"generation":null,"executable":null,
        "fallback_for":null,"outer_machine_protocol":81}),
    );
    worker.receive(json!({"type":"heartbeat"}));
    worker.receive(json!({"type":"core_command","command":{"command":"ensure_session","session":{
        "session_id":"n-1","provider":"fixture","provider_account_id":"default","provider_version":"1",
        "provider_generation_digest":"fake","cwd":"/test","agent_session_id":null,"system":false,
        "generation":"fixture","fallback_for":null,"adopt_only":false}}}));
    worker.receive(
        json!({"type":"core_command","command":{"command":"prompt","session_id":"n-1",
        "command_id":"a","turn_id":"a","cmid":"a","content":[{"type":"text","text":"Hello 🦊"}],
        "expected_worker_epoch":"worker-1"}}),
    );
    worker.receive(
        json!({"type":"ack","session_id":"n-1","worker_epoch":"worker-1","runtime_seq":5}),
    );
    worker.receive(
        json!({"type":"replay","session_id":"n-1","worker_epoch":"worker-1","after_runtime_seq":5}),
    );
    worker.receive(
        json!({"type":"core_command","command":{"command":"permission","session_id":"n-1",
        "command_id":"b","request_id":"ask-1","option_id":"once"}}),
    );
    worker.receive(
        json!({"type":"core_command","command":{"command":"cancel_turn","session_id":"n-1",
        "command_id":"c","cmid":"a","target":{"worker_epoch":"worker-1","turn_id":"a"}}}),
    );
    worker.receive(
        json!({"type":"core_command","command":{"command":"hibernate_session","session_id":"n-1",
        "command_id":"d","expected_worker_epoch":"worker-1"}}),
    );
    worker.receive(json!({"type":"core_command","command":{"command":"stop_session","session_id":"n-1","command_id":"e"}}));
    assert_eq!(
        worker.transcript,
        include_str!("../../../fixtures/machine-wire/turn.tsv")
    );
}
