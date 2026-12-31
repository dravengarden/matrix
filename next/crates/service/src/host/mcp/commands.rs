//! The old commands.* fallback requires split Antigravity. No such route
//! exists here, so there is no command family to register or execute.
use super::{
    Door,
    answer::{no, refused},
    calls::input::valid_id,
};
use serde_json::Value;

pub(super) fn start(door: &Door, operation: Option<&str>) -> Value {
    let Some(id) = operation.filter(|s| valid_id(s)) else {
        return no("invalid_operation");
    };
    if id.starts_with("sa-") {
        return no("reserved_operation_prefix");
    }
    refusal(door)
}

pub(super) fn refusal(door: &Door) -> Value {
    let launch = &door.binding.launch;
    response(&launch.provider, launch.split_binding().is_some())
}

fn response(provider: &str, split: bool) -> Value {
    match provider {
        "codex" => refused(
            "native_background_preferred",
            "Use your native exec_command tool (poll it with write_stdin) for background shell commands.",
        ),
        "antigravity" if !split => refused(
            "native_background_preferred",
            "Use the native Antigravity run_command tool for background shell commands.",
        ),
        _ => refused(
            "capability_disabled",
            "Matrix background commands are disabled for this session.",
        ),
    }
}

#[test]
fn background_commands_never_fall_back_to_the_service() {
    let native = response("antigravity", false);
    assert_eq!(native["error"]["code"], "native_background_preferred");
    assert_eq!(
        native["error"]["message"],
        "Use the native Antigravity run_command tool for background shell commands."
    );
    assert_eq!(response("codex", true), response("codex", false));
    for provider in ["antigravity", "unknown"] {
        let reply = response(provider, true);
        assert_eq!(reply["error"]["code"], "capability_disabled");
        assert_eq!(reply["error"]["admission"], "not_submitted");
    }
}
