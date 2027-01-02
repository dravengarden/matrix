//! A plan as an agent writes it. Exactly the read-only plans that
//! gui/automations.ts supports are accepted.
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

/// A number with `s`, `m`, `h` or `d`, in milliseconds.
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

/// Two things of an old plan that no run ever had: the old Matrix refused
/// them with these codes, or its Machine did at every start.
pub fn unused(args: &Value) -> Result<(), (String, String)> {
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

/// The command that stages the plan, or none if it asks for anything else.
#[must_use]
pub fn bundle(args: &Value, machine: &str, check: bool) -> Option<Value> {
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
    Some(cmd)
}
