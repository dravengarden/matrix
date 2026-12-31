//! Event inventory and native login shapes from 68e580ad7ad79c634f211474a3e522253b27a265.
use machine_wire::{
    Frame, FromPeer, MachineEvent, MachineFrame, Rule, RuntimeEvent, decode_from, encode,
};
use serde_json::{Value, json};

fn worker(event: Value) -> Value {
    json!({"type":"runtime","frame":{"type":"worker_event","session_id":"n-test","worker_epoch":"epoch","runtime_seq":17,"event":event}})
}

fn machine(event: Value) -> Value {
    json!({"type":"event","event":event})
}

fn round_trip(peer: FromPeer, input: &Value) {
    let text = input.to_string();
    let frame = decode_from(peer, &text).unwrap();
    assert!(!matches!(
        &frame,
        MachineFrame::Event {
            event: MachineEvent::Unknown { .. }
        } | MachineFrame::Runtime {
            frame: Frame::WorkerEvent {
                event: RuntimeEvent::Unknown { .. },
                ..
            }
        }
    ));
    assert_eq!(
        *input,
        serde_json::from_str::<Value>(&encode(&frame).unwrap()).unwrap()
    );
}

fn observations() -> [Value; 4] {
    [
        json!({"event":"inventory","components":[],"observed_at_ms":1}),
        json!({"event":"provider_usage_batch","producer_id":"fixture","first_sequence":1,"last_sequence":1,"events":[]}),
        json!({"event":"background_command_capability","capability":{"ready":false,"max_concurrent":0},"observed_at_ms":1}),
        json!({"event":"host_resources","observed_at_ms":1,"resources":{"memory_total_bytes":1,"memory_available_bytes":0,"swap_total_bytes":0,"swap_free_bytes":0,"load_1m_milli":0,"cpu_count":1,"disk_total_bytes":1,"disk_available_bytes":0,"uptime_seconds":3}}),
    ]
}

#[test]
fn routine_machine_events() {
    for event in observations() {
        round_trip(FromPeer::Machine, &machine(event));
    }
}

fn updates() -> [Value; 3] {
    [
        json!({"event":"config_options","options":[]}),
        json!({"event":"context_usage","used":1,"size":2,"raw":null,"observed_at_ms":3}),
        json!({"event":"schedule_wakeup","delay_seconds":10,"prompt":"fixture"}),
    ]
}

#[test]
fn ordinary_worker_updates() {
    for event in updates() {
        round_trip(FromPeer::Machine, &worker(event));
    }
}

#[test]
fn unknown_events_keep_their_position() {
    for frame in [
        machine(json!({"event":"future","opaque":true})),
        worker(json!({"event":"future","opaque":true})),
    ] {
        let text = format!(" {frame}  ");
        let mut got = decode_from(FromPeer::Machine, &text).unwrap();
        assert_eq!(encode(&got).unwrap(), text);
        match &mut got {
            MachineFrame::Event {
                event: MachineEvent::Unknown { kind, raw },
            } => {
                assert_eq!(kind, "future");
                assert_eq!(raw, &text);
                *kind = "changed".into();
            }
            MachineFrame::Runtime {
                frame:
                    Frame::WorkerEvent {
                        session_id,
                        worker_epoch,
                        runtime_seq,
                        event: RuntimeEvent::Unknown { kind, raw },
                        ..
                    },
            } => {
                assert_eq!(kind, "future");
                assert_eq!(raw, &text);
                assert_eq!(session_id, "n-test");
                assert_eq!(worker_epoch, "epoch");
                assert_eq!(*runtime_seq, 17);
                *runtime_seq += 1;
            }
            _ => panic!("unexpected event"),
        }
        assert_eq!(encode(&got), Err(Rule::Shape));
        assert!(decode_from(FromPeer::Controller, &text).is_err());
    }
}

fn profiles() -> [Value; 3] {
    let account = "11111111-1111-4111-8111-111111111111";
    let spec = json!({"generation":1,"method":"device","provider_version":"1","generation_digest":"fixture"});
    let mut profile = spec.clone();
    profile["request_id"] = json!("login");
    profile["provider_id"] = json!("sample");
    profile["account_id"] = json!(account);
    profile["auth_contract_fingerprint"] = json!("auth");
    profile["identity"] = json!({"authority":"issuer","subject":"subject","tenant":null});
    [
        json!({"event":"native_profile_completed","profile":profile}),
        json!({"event":"native_profile_observed","request_id":"query","profile":profile}),
        json!({"event":"native_profile_observed","request_id":"query","profile":null}),
    ]
}

#[test]
fn native_login_and_profile() {
    let account = "11111111-1111-4111-8111-111111111111";
    let spec = json!({"generation":1,"method":"device","provider_version":"1","generation_digest":"fixture"});
    for cmd in [
        json!({"command":"begin_native_login","request_id":"login","provider":"sample","account_id":account,"spec":spec}),
        json!({"command":"query_native_profile","request_id":"query","provider":"sample","account_id":account,"generation":1,"login_request_id":"login"}),
        json!({"command":"collect_native_usage","request_id":"usage","profile":profiles()[0]["profile"]}),
    ] {
        round_trip(
            FromPeer::Controller,
            &json!({"type":"command","command":cmd}),
        );
    }
    let [mut completed, ..] = profiles();
    completed["profile"]["identity"]
        .as_object_mut()
        .unwrap()
        .remove("tenant");
    assert!(matches!(
        decode_from(FromPeer::Machine, &machine(completed).to_string()),
        Ok(MachineFrame::Event {
            event: MachineEvent::NativeProfileCompleted { .. }
        })
    ));
    for event in profiles() {
        round_trip(FromPeer::Machine, &machine(event));
    }
}

#[test]
fn invalid_known_events_and_envelopes_never_become_opaque() {
    let mut bad_sequence = worker(json!({"event":"future"}));
    bad_sequence["frame"]["runtime_seq"] = json!(0);
    let mut missing_epoch = worker(json!({"event":"future"}));
    missing_epoch["frame"]["worker_epoch"] = json!("");
    let mut extra = worker(json!({"event":"future"}));
    extra["frame"]["extra"] = json!(true);
    for input in [
        machine(json!({"event":"native_profile_completed","profile":null})),
        machine(json!({"event":"inventory","components":"wrong"})),
        machine(json!({"event":"login_state"})),
        machine(json!({"event":"provider_usage_batch","events":[]})),
        machine(json!({"event":42})),
        worker(json!({"event":"context_usage","size":4})),
        worker(json!({"event":"schedule_wakeup","delay_seconds":1})),
        worker(json!({"event":"turn_started","command_id":"x"})),
        worker(json!({"event":"config_options","option":[]})),
        extra,
        json!({"type":"runtime","frame":{"type":"future","event":{"event":"future"}}}),
        bad_sequence,
        missing_epoch,
    ] {
        assert!(decode_from(FromPeer::Machine, &input.to_string()).is_err());
    }
}

#[test]
fn only_the_workspace_adapter_can_be_requested() {
    let mut frame = json!({"type":"command","command":{
        "command":"adapter_request","adapter":"workspace","request_id":"workspace-1",
        "payload":{"root":"/source","session_id":"n-test","base_session_id":null}
    }});
    round_trip(FromPeer::Controller, &frame);
    frame["command"]["adapter"] = json!("other");
    assert!(decode_from(FromPeer::Controller, &frame.to_string()).is_err());
}

// As components/wire/src/machine_protocol/machine_browser.rs writes them.
fn browsers() -> [Value; 3] {
    [
        json!({"event":"browser","browser":{"kind":"state","network":"ipv4_only_v1","policy_variant":"guarded",
            "request_id":"browser-1","instance":{"account_id":"00000000-0000-0000-0000-000000000001","instance_id":"b-1","incarnation":2},
            "state":"attached","reason":"grace","geometry":{"width":1280,"height":800},"scale":1,"deadline_ms":9,"attachment_id":"att-1",
            "snapshot_generation":3,"snapshot_at_ms":4,"profile_revision":5,"unsaved_state_lost":true,"observed_at_ms":6}}),
        json!({"event":"browser","browser":{"kind":"capability","supports_ipv4_only":true,"guarded_policy":true,
            "plugin_id":"machine-browser","plugin_version":"1","generation_digest":"d","available":true,"max_instances":2}}),
        json!({"event":"browser","browser":{"kind":"capability_lost"}}),
    ]
}
#[test]
fn browser_commands_keep_their_shape() {
    let one = json!({"account_id":"00000000-0000-0000-0000-000000000001","instance_id":"b-1","incarnation":2});
    let size = json!({"width":1280,"height":800,"scale":1});
    for browser in [
        json!({"kind":"open","account_id":one["account_id"],"instance_id":"b-1","purpose":{"kind":"tab"},"viewport":size,"network":"ipv4_only_v1","policy_variant":"guarded"}),
        json!({"kind":"attach","instance":one,"attachment_id":"a","stream_token":"t","viewport":size}),
        json!({"kind":"lease","instance":one,"attachment_id":"a","expires_at_ms":7}),
        json!({"kind":"detach","instance":one,"attachment_id":"a"}),
        json!({"kind":"resize","instance":one,"attachment_id":"a","width":720,"height":1280}),
        json!({"kind":"navigate","instance":one,"url":"https://a.test/","attachment_id":"a"}),
        json!({"kind":"snapshot","instance":one}),
        json!({"kind":"hibernate","instance":one}),
        json!({"kind":"reset","account_id":one["account_id"],"expected_profile_revision":3}),
        json!({"kind":"query","account_id":one["account_id"]}),
    ] {
        round_trip(
            FromPeer::Controller,
            &json!({"type":"command","command":{"command":"browser","request_id":"browser-1","browser":browser}}),
        );
    }
}

// Frozen variant inventories from the two release enums. The typed cases
// use their full payloads in the exchange fixtures and the tests above.
// Unused kinds need no payload knowledge to keep their exact bytes.
#[test]
fn all_release_event_tags_have_a_path() {
    let mut machine_tags = std::collections::BTreeSet::new();
    let mut runtime_tags = std::collections::BTreeSet::new();
    for file in [
        include_str!("../../../fixtures/machine-wire/turn.tsv"),
        include_str!("../../../fixtures/machine-wire/refusal.tsv"),
        include_str!("../../../fixtures/machine-wire/installation.tsv"),
        include_str!("../../../fixtures/machine-wire/account.tsv"),
    ] {
        for line in file.lines() {
            let (_, text) = line.split_once('\t').unwrap();
            let v: Value = serde_json::from_str(text).unwrap();
            for (path, tags) in [
                ("/event/event", &mut machine_tags),
                ("/frame/event/event", &mut runtime_tags),
            ] {
                if let Some(tag) = v.pointer(path) {
                    round_trip(FromPeer::Machine, &v);
                    tags.insert(tag.as_str().unwrap().to_owned());
                }
            }
        }
    }
    let workspace = json!({"event":"adapter_response","request_id":"workspace-1","accepted":true,
        "payload":{"path":"/sessions/n-test","source_path":"/source","isolated":true,
        "revision":"abc","created":true,"upstream_ref":null}});
    for event in observations()
        .into_iter()
        .chain(profiles())
        .chain([json!({"event":"plugin_uninstall_step","request_id":"remove-1","observation":{"admission_enabled":true,"result":{"state":"unavailable","reason":"slot_fenced"}}})])
        .chain([json!({"event":"plugin_host_response","request_id":"usage-1","accepted":false,"started":false,"detail":"native_usage_busy"})])
        .chain([json!({"event":"native_logout_observed","request_id":"logout-1","observation":null})])
        .chain([json!({"event":"memory_relay_request","request_id":"r","session_id":"n-p","request":{"path":"/v1/context","body":"{}"}}),json!({"event":"memory_relay_response","request_id":"r","response":{"status":503,"body":"{}"}})])
        .chain(browsers())
        .chain(background_events())
        .chain([workspace, json!({"event":"managed_call","request_id":"r","grant":{"grant_id":"g","parent_session_id":"n-p","agent_api":true,"agent_actions":true},"action":{"kind":"agent_status"}})])
    {
        machine_tags.insert(event["event"].as_str().unwrap().to_owned());
        round_trip(FromPeer::Machine, &machine(event));
    }
    for event in updates() {
        runtime_tags.insert(event["event"].as_str().unwrap().to_owned());
        round_trip(FromPeer::Machine, &worker(event));
    }
    let old_machine = include_str!("../../../fixtures/machine-wire/machine-events.txt");
    let old_runtime = include_str!("../../../fixtures/machine-wire/runtime-events.txt");
    assert_eq!(old_machine.lines().count(), 49);
    assert_eq!(old_runtime.lines().count(), 14);
    assert!(
        runtime_tags
            .iter()
            .map(String::as_str)
            .eq(old_runtime.lines())
    );
    for tag in old_machine.lines() {
        if machine_tags.contains(tag) {
            continue;
        }
        let text = machine(json!({"event":tag,"unused":[1,2]})).to_string();
        let got = decode_from(FromPeer::Machine, &text).unwrap();
        assert!(
            matches!(got, MachineFrame::Event{event:MachineEvent::Unknown{kind,raw}} if kind==tag && raw==text)
        );
        machine_tags.insert(tag.to_owned());
    }
    assert!(
        machine_tags
            .iter()
            .map(String::as_str)
            .eq(old_machine.lines())
    );
}

fn background_events() -> [Value; 3] {
    [
        json!({"event":"background_command_response","request_id":"r","response":{"kind":"read","command_id":"bg-1","running":true,"output":"private","offset":0,"total_bytes":7,"truncated":false}}),
        json!({"event":"background_command_progress","command_id":"bg-1","session_id":"s","total_bytes":7,"output_evicted":false}),
        json!({"event":"background_command_terminal","report":{"command_id":"bg-1","session_id":"s","status":"completed","exit_code":0,"cleanup_confirmed":true,"output_tail":"private","output_total_bytes":7,"output_truncated":false,"finished_at_ms":42}}),
    ]
}

#[test]
fn background_output_never_enters_the_opaque_journal() {
    for event in background_events() {
        let text = machine(event).to_string();
        assert!(decode_from(FromPeer::Controller, &text).is_err());
        let frame = decode_from(FromPeer::Machine, &text).unwrap();
        assert!(matches!(frame, MachineFrame::Event { event } if event.private_reply()));
    }
}
