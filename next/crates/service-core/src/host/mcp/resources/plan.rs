//! Accept exactly the read-only plans supported by gui/automations.ts.
use serde::Deserialize;
use serde_json::{Value, json};

macro_rules! fields {
    ($name:ident {$($key:ident:$ty:ty),*})=>{
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $name{$($key:$ty),*}
    }
}
fields!(Spec {
    schema: String,
    slug: String,
    title: String,
    agent: Agent,
    trigger: Trigger,
    prompt: Prompt,
    target: Target
});
fields!(Agent {
    provider: String,
    preset: Option<String>,
    execution_profile: String
});
fields!(Trigger{kind:String,every:Option<String>,expr:Option<String>,timezone:Option<String>,misfire:Option<Missed>});
fields!(Missed{policy:String,window:Option<String>});
fields!(Prompt { file: String });
fields!(Target {
    machine: String,
    workspace: Workspace
});
fields!(Workspace {
    mode: String,
    project: String
});

fn duration(s: &str) -> Option<u64> {
    let (n, unit) = s.split_at_checked(s.len().checked_sub(1)?)?;
    if !n.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    n.parse::<u64>().ok()?.checked_mul(match unit {
        "s" => 1000,
        "m" => 60000,
        "h" => 3600000,
        "d" => 86400000,
        _ => return None,
    })
}
const BUNDLE: &str = "Only a read-only Codex plan on this Machine with one prompt and an isolated worktree is possible. Read help for automations.";

/// The code of a refusal is that of the old Matrix where it has a plain one.
pub(super) fn parse(args: &Value, machine: &str, check: bool) -> Result<Value, (String, String)> {
    unused(args)?;
    let cmd = bundle(args, machine, check)
        .ok_or_else(|| ("invalid_automation_bundle".into(), BUNDLE.into()))?;
    if let (Some(expr), Some(zone)) = (
        cmd["plan"]["cron"].as_str(),
        cmd["plan"]["timezone"].as_str(),
    ) {
        cron::check(expr, zone).map_err(|no| (no.code().into(), no.said().into()))?;
    }
    if matches!(cmd["plan"]["every_ms"].as_u64(), Some(1..300_000)) {
        let no = cron::Refusal::TooOften;
        return Err((no.code().into(), no.said().into()));
    }
    if let Some(id) = cmd["plan"]["preset"].as_str() {
        crate::join::plan_preset(id)?;
    }
    Ok(cmd)
}
/// Two things of an old plan that no run ever had: the old Matrix refused
/// them with these codes, or its Machine did at every start.
fn unused(args: &Value) -> Result<(), (String, String)> {
    let file = args["files"]["automation.jsonc"].as_str();
    let file = file.and_then(|text| serde_json::from_str::<Value>(text).ok());
    let spec = file.as_ref().unwrap_or(&args["spec"]);
    let scopes = &spec["agent"]["cowboy_read_scopes"];
    for (asked, code, why) in [
        (
            !scopes.is_null() && *scopes != json!([]),
            "incompatible_mcp_scopes",
            "A run has no Matrix tools, so it can read nothing of Matrix. Leave cowboy_read_scopes out.",
        ),
        (
            !spec["preflight"].is_null(),
            "preflight_runtime_not_pinned",
            "No script runs before a run here, and none did in the old Matrix. Leave preflight out.",
        ),
    ] {
        if asked {
            return Err((code.into(), why.into()));
        }
    }
    Ok(())
}
fn bundle(args: &Value, machine: &str, check: bool) -> Option<Value> {
    let fields = args.as_object()?;
    if fields.keys().any(|k| {
        !matches!(
            k.as_str(),
            "spec" | "files" | "agent_id" | "prompt_text" | "automation"
        )
    }) {
        return None;
    }
    let (spec, text): (Spec, _) = if let Some(files) = args.get("files") {
        if args.get("spec").is_some()
            || args.get("prompt_text").is_some()
            || files.as_object()?.len() != 2
        {
            return None;
        }
        let spec: Spec = serde_json::from_str(files["automation.jsonc"].as_str()?).ok()?;
        let text = files[&spec.prompt.file].as_str()?;
        (spec, text)
    } else {
        (
            serde_json::from_value(args["spec"].clone()).ok()?,
            if check {
                "check"
            } else {
                args["prompt_text"].as_str()?
            },
        )
    };
    if spec.schema != "cowboy.automation/v1"
        || spec.slug.is_empty()
        || !spec
            .slug
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || args.get("automation").is_some_and(|id| *id != spec.slug)
        || spec.title.trim().is_empty()
        || spec.agent.provider != "codex"
        || spec.agent.execution_profile != "read_only_offline"
        || spec.target.machine != machine
        || spec.target.workspace.mode != "isolated_worktree"
        || spec.prompt.file == "automation.jsonc"
        || spec.prompt.file.is_empty()
        || text.trim().is_empty()
        || text.trim_start().starts_with('/')
    {
        return None;
    }
    let t = spec.trigger;
    let (every, cron) = match (t.kind.as_str(), t.every, t.expr, t.timezone) {
        ("manual", None, None, None) => (0, None),
        ("interval", Some(s), None, None) => {
            let every = duration(&s).filter(|v| (60000..=31536000000).contains(v))?;
            (every, None)
        }
        ("cron", None, Some(expr), Some(zone)) => (0, Some((expr, zone))),
        _ => return None,
    };
    let window = match t.misfire {
        None => 0,
        Some(m) if m.policy == "skip" && m.window.is_none() => 0,
        Some(m) if m.policy == "run_once_within" => {
            duration(&m.window?).filter(|v| *v <= 604800000)?
        }
        _ => return None,
    };
    let account = if check {
        "check"
    } else {
        args["agent_id"].as_str()?.strip_prefix("service:codex:")?
    };
    let mut cmd = json!({"action":"stage","id":spec.slug,"plan":{"title":spec.title,"account":account,"machine":machine,"project":spec.target.workspace.project,"text":text,"every_ms":every,"window_ms":window}});
    if let Some(id) = spec.agent.preset {
        cmd["plan"]["preset"] = json!(id);
    }
    if let Some((expr, zone)) = cron {
        cmd["plan"]["cron"] = json!(expr);
        cmd["plan"]["timezone"] = json!(zone);
    }
    serde_json::from_value::<crate::generated::AutomationCommand>(cmd.clone()).ok()?;
    Some(cmd)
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
