//! Accept exactly the read-only plans supported by gui/automations.ts.
use crate::generated::AutomationCommand;
use cron::bundle::{bundle, unused};
use cron::plan::interval;
use serde_json::Value;
#[cfg(test)]
use serde_json::json;

const BUNDLE: &str = "Only a read-only Codex plan on this Machine with one prompt and an isolated worktree is possible. Read help for automations.";

/// The code of a refusal is that of the old Matrix where it has a plain one.
pub(super) fn parse(args: &Value, machine: &str, check: bool) -> Result<Value, (String, String)> {
    unused(args)?;
    let cmd = bundle(args, machine, check)
        .filter(|cmd| serde_json::from_value::<AutomationCommand>(cmd.clone()).is_ok())
        .ok_or_else(|| ("invalid_automation_bundle".into(), BUNDLE.into()))?;
    if let (Some(expr), Some(zone)) = (
        cmd["plan"]["cron"].as_str(),
        cmd["plan"]["timezone"].as_str(),
    ) {
        cron::check(expr, zone).map_err(|no| (no.code().into(), no.said().into()))?;
    }
    interval(cmd["plan"]["every_ms"].as_u64().unwrap_or(0))
        .map_err(|no| (no.code().into(), no.said().into()))?;
    if let Some(id) = cmd["plan"]["preset"].as_str() {
        crate::join::plan_preset(id)?;
    }
    Ok(cmd)
}
#[test]
fn keeps_every_restriction_and_never_infers_a_wider_profile() {
    let spec = json!({"schema":"cowboy.automation/v1","slug":"demo","title":"Read","agent":{"provider":"codex","execution_profile":"read_only_offline"},"trigger":{"kind":"interval","every":"5m"},"prompt":{"file":"task"},"target":{"machine":"local","workspace":{"mode":"isolated_worktree","project":"demo"}}});
    let mut args = json!({"spec":spec,"prompt_text":"test","agent_id":"service:codex:one"});
    let plan = parse(&args, "local", false).unwrap();
    assert_eq!(plan["plan"]["every_ms"], 300000);
    assert_eq!(
        Ok(plan),
        parse(
            &json!({"agent_id":"service:codex:one","files":{"automation.jsonc":spec.to_string(),"task":"test"}}),
            "local",
            false
        )
    );
    assert!(parse(&args, "remote", false).is_err());
    args["spec"]["agent"]["execution_profile"] = json!("full");
    assert!(parse(&args, "local", false).is_err());
    args["spec"] = spec;
    args["spec"]["preflight"] = json!(true);
    fn code(args: &Value) -> String {
        parse(args, "local", true).unwrap_err().0
    }
    assert_eq!(code(&args), "preflight_runtime_not_pinned");
    args["spec"].as_object_mut().unwrap().remove("preflight");
    args["spec"]["agent"]["cowboy_read_scopes"] = json!(["usage"]);
    assert_eq!(code(&args), "incompatible_mcp_scopes");
    let agent = args["spec"]["agent"].as_object_mut().unwrap();
    agent.remove("cowboy_read_scopes");
    args["spec"]["trigger"]["every"] = json!("4m");
    assert_eq!(code(&args), "below_min_interval");
    args["spec"]["trigger"] = json!({"kind":"cron","expr":"0 9 * * 1","timezone":"Asia/Shanghai"});
    let plan = parse(&args, "local", false).unwrap();
    assert_eq!(plan["plan"]["cron"], "0 9 * * 1");
    assert_eq!(plan["plan"]["every_ms"], 0);
    args["spec"]["trigger"]["expr"] = json!("* * * * *");
    assert_eq!(code(&args), "below_min_interval");
    args["spec"]["trigger"]["expr"] = json!("0 * * * *");
    for (preset, refused) in [
        ("astra-6-3-max", "astra_max_approval_required"),
        ("sol-6-2-medium", "model_retired"),
        ("nothing", "agent_not_found"),
    ] {
        args["spec"]["agent"]["preset"] = json!(preset);
        assert_eq!(code(&args), refused);
    }
    args["spec"]["agent"]["preset"] = json!("astra-6-3-high");
    let plan = parse(&args, "local", true).unwrap();
    assert_eq!(plan["plan"]["preset"], "astra-6-3-high");
    args["spec"]["trigger"]["every"] = json!("1h");
    assert_eq!(code(&args), "invalid_automation_bundle");
}
