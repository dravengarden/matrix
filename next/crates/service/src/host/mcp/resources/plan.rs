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
    execution_profile: String
});
fields!(Trigger{kind:String,every:Option<String>,misfire:Option<Missed>});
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
pub(super) fn parse(args: &Value, machine: &str, check: bool) -> Option<Value> {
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
    let every = match (spec.trigger.kind.as_str(), spec.trigger.every) {
        ("manual", None) => 0,
        ("interval", Some(s)) => duration(&s).filter(|v| (60000..=31536000000).contains(v))?,
        _ => return None,
    };
    let window = match spec.trigger.misfire {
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
    let cmd = json!({"action":"stage","id":spec.slug,"plan":{"title":spec.title,"account":account,"machine":machine,"project":spec.target.workspace.project,"text":text,"every_ms":every,"window_ms":window}});
    serde_json::from_value::<crate::generated::AutomationCommand>(cmd.clone()).ok()?;
    Some(cmd)
}

#[test]
fn keeps_every_restriction_and_never_infers_a_wider_profile() {
    let spec = json!({"schema":"cowboy.automation/v1","slug":"demo","title":"Read","agent":{"provider":"codex","execution_profile":"read_only_offline"},"trigger":{"kind":"interval","every":"3m"},"prompt":{"file":"task"},"target":{"machine":"local","workspace":{"mode":"isolated_worktree","project":"demo"}}});
    let mut args = json!({"spec":spec,"prompt_text":"test","agent_id":"service:codex:one"});
    let plan = parse(&args, "local", false).unwrap();
    assert_eq!(plan["plan"]["every_ms"], 180000);
    assert_eq!(
        Some(plan),
        parse(
            &json!({"agent_id":"service:codex:one","files":{"automation.jsonc":spec.to_string(),"task":"test"}}),
            "local",
            false
        )
    );
    assert!(parse(&args, "remote", false).is_none());
    args["spec"]["agent"]["execution_profile"] = json!("full");
    assert!(parse(&args, "local", false).is_none());
    args["spec"] = spec;
    args["spec"]["preflight"] = json!(true);
    assert!(parse(&args, "local", false).is_none());
}
