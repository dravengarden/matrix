use super::*;
use crate::store::policy_profiles::{Sandbox, legacy_defaults_policy};
use agent_tools::{AgentTools, SessionTools};

#[test]
fn policy_profiles_shadow_legacy_sessions() {
    let builtin = AgentTools::builtin("codex");
    for (name, kind, partial) in [
        ("owner", Input::Session, json!({"memory":{"recall":false}})),
        (
            "managed_child",
            Input::Parent,
            json!({"calls":{"enabled":false}}),
        ),
        ("review", Input::Call, json!({"calls":{"targets":[]}})),
        (
            "automation",
            Input::Trigger,
            json!({"memory":{"tools":false},"calls":{"max_per_turn":1}}),
        ),
    ] {
        let mut document = json!(builtin);
        if name == "review" {
            document["calls"].as_object_mut().unwrap().remove("review");
        }
        let update:SessionTools=serde_json::from_value(json!({"schema":1,"memory":partial.get("memory").cloned().unwrap_or(json!({})),"calls":partial.get("calls").cloned().unwrap_or(json!({}))})).unwrap();
        for raw in [document, Value::Null] {
            let group =
                agent_tools::previous_group("codex", [raw.clone(), Value::Null, Value::Null]);
            let migrated = legacy_defaults_policy(&group).unwrap();
            let original: AgentTools =
                serde_json::from_value(raw).unwrap_or_else(|_| builtin.clone());
            let original = original.for_caller("codex");
            let mut legacy = tool_policy(&original);
            assert_eq!(migrated, legacy, "{name}");
            let mut overlay = tool_policy(&original.overlay(&update).for_caller("codex"));
            overlay.restrict(&legacy);
            if matches!(kind, Input::Parent | Input::Trigger) {
                overlay.sandboxes = Some([Sandbox::ReadOnly].into());
            }
            legacy.restrict(&overlay);
            let mut rows = [
                Input::Vendor,
                Input::Identity,
                Input::Credential,
                Input::Grant,
                Input::RuntimeMachine,
                Input::WorkspaceMachine,
                Input::RuntimeCapabilities,
                Input::WorkspaceCapabilities,
                Input::Runtime,
                Input::User,
                Input::Agent,
                Input::Workspace,
            ]
            .map(|k| floor(k, name, 1, EffectivePolicy::default()))
            .to_vec();
            rows.push(floor(Input::Global, name, 1, migrated));
            rows.push(floor(kind, name, 1, overlay));
            assert_eq!(EffectivePolicy::resolve(&rows).unwrap(), legacy, "{name}");
        }
    }
}
