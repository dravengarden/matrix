use super::*;
use crate::{join::skills, preferences::Skill};

pub const SDK: &str = r#"
export type SkillId="review"|"prepare-delegation"|"dispatch-plan"|"perf"|"upgrade";
export type SkillGroup="review"|"delegation"|"perf"|"upgrade";
export type Skill={uri:string;frontmatter:{name:SkillId;description:string};resources:{uri:string;digest:string;size:number}[]};
export type SkillPromptMeta={name:SkillId;description:string;arguments:{name:string;description:string;required:boolean}[]};
export type SkillCache={ttlMs:number;cacheScope:"private"};
export type SkillCandidate={provider:"codex"|"claude-code"|"antigravity";family:string;effort:"default"|"low"|"medium"|"high"|"xhigh"|"max"|"*"};
export type ReviewSkillConfig={tiers:Record<"routine"|"high"|"design"|"analysis",SkillCandidate[]>;quota_conserve_threshold_percent:number;quota_conserve_tiers:{routine:SkillCandidate[]};avoid_same_family:boolean;explicit_only:SkillCandidate[];availability_fallback_order:string[];rounds:{high_max:number};default_skip_categories:string[];default_high_risk_areas:string[]};
export type DelegationSkillConfig={executors:Record<"simple"|"standard"|"complex",SkillCandidate[]>;explicit_only:SkillCandidate[];keep_in_planner:string[];keep?:string[];quota_min_remaining_percent:number;default_max_parallel:number;availability_fallback:"switch_executor_then_planner"|"planner"|"stop";post_delivery_review:"off"|"routine"|"high_risk";codex?:{memory_recall?:boolean;web_search?:"disabled"|"cached"|"live";fast_mode?:boolean;service_tier?:"default"|"fast"|"flex";goal_token_budget?:number}};
export type PerfSkillConfig={default_window:"24h";default_surface:"all";include_lab_checks:true};
export type UpgradeSkillConfig={default_mode:"dry_run_first";canary_strategy:"controller_host_first_then_registry";preserve_busy_workers:true;include_session_drift:true};
export type SkillConfig={group:SkillGroup;revision:number;migrated:boolean;routing_source:"skills"|"legacy_tools";read_only?:true;config:ReviewSkillConfig|DelegationSkillConfig|PerfSkillConfig|UpgradeSkillConfig};
export type SkillLoad={id:SkillId;slash_command:string;legacy_slash_commands:string[];uri:string;digest:string;skill_md:string;config_group:SkillGroup;config_revision:number;migrated:boolean;routing_source:"skills"|"legacy_tools";config:SkillConfig["config"];here:string};
export interface Cowboy{skills:{
  list():Promise<SkillCache&{skills:Skill[];prompts:SkillPromptMeta[]}>;
  get(uriOrId:string):Promise<SkillCache&{skill:Skill}>;
  read(uriOrId:string):Promise<{uri:string;mimeType:string;text:string}>;
  config(groupOrId:SkillGroup|SkillId):Promise<SkillConfig>;
  load(id:SkillId):Promise<SkillLoad>;
  prompt(name:SkillId,args?:{request?:string}):Promise<{description:string;messages:{role:"user";content:{type:"text";text:string}}[]}>;
}}
// Explicit invocation only. load returns immutable skill text and live owner config together; reuse it.
// If read loaded only Markdown, read config separately; preferences_unavailable means stop, not guess.
// Config is owner-only through Settings > Matrix Integration. Controller admission rules still apply.
"#;
family!(
    "skills",
    [
        "skills.list",
        "skills.get",
        "skills.read",
        "skills.config",
        "skills.load",
        "skills.prompt"
    ],
    |d: &Door| d.root.settings_integration,
    SDK
);
pub(in crate::host::mcp) const TTL_MS: u64 = 300_000;
pub(in crate::host::mcp) const MAX_LOAD_BYTES: usize = 14_336;

fn string_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(|| {
            format!("invalid_argument: {key} must be a nonempty string of at most 256 bytes")
        })
}

trait Resource {
    fn metadata(&self) -> Value;
    fn markdown_resource(&self) -> Value;
    fn prompt_meta(&self) -> Value;
    fn prompt(&self, args: &Value) -> Result<Value, &'static str>;
}
impl Resource for Skill {
    fn metadata(&self) -> Value {
        json!({
            "uri": skills::uri(self),
            "frontmatter": {"name": self.id, "description": self.description},
            "resources": [{"uri": skills::uri(self), "digest": self.digest, "size": self.skill_md.len()}],
        })
    }
    fn markdown_resource(&self) -> Value {
        json!({"uri":skills::uri(self), "mimeType":"text/markdown", "text":self.skill_md})
    }
    fn prompt_meta(&self) -> Value {
        json!({
            "name":self.id, "description":self.description,
            "arguments":[{"name":"request","description":"Explicit instructions (always override skill defaults)","required":false}],
        })
    }
    fn prompt(&self, args: &Value) -> Result<Value, &'static str> {
        let request = match args {
            Value::Null => "",
            Value::Object(map) if map.is_empty() => "",
            Value::Object(map) if map.len() == 1 => map
                .get("request")
                .and_then(Value::as_str)
                .ok_or("invalid_argument")?,
            _ => return Err("invalid_argument"),
        };
        let mut text = format!(
            "Use Matrix MCP skill \"{}\" (call matrix_read({{code:'return await matrix.skills.load(\"{}\")'}}) once and follow its instructions; my explicit requirements below always override defaults).",
            self.id, self.id
        );
        if !request.is_empty() {
            text.push_str("\n\n");
            text.push_str(request);
        }
        let response = json!({"description":self.description,
            "messages":[{"role":"user","content":{"type":"text","text":text}}]});
        fits_load_budget(&response)
            .then_some(response)
            .ok_or("invalid_argument")
    }
}
pub(in crate::host::mcp) fn fits_load_budget(value: &Value) -> bool {
    serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= MAX_LOAD_BYTES)
}

pub fn load(door: &Door, id: &str) -> Value {
    answer(
        door.clone(),
        Ask {
            action: "skills.load".into(),
            arguments: json!({"id":id}),
            operation: None,
        },
        read,
    )
}

fn read(r: &Reader, op: &str, args: &Value) -> Read {
    let items = skills::directory();
    let by_id = |id: &str| items.iter().find(|s| s.id == id).ok_or("skill_not_found");
    let settings = || skills::read(r.tx, r.owner).map_err(|_| "preferences_unavailable");
    let config = |id: &str| -> Read {
        let (revision, c) = settings()?;
        let group = by_id(id).map_or(id, |s| &s.config_group);
        let config = skills::configuration(&c, group).ok_or("skill_not_found")?;
        let mut view = json!({"group":group,"revision":revision,"migrated":true,"routing_source":"skills","config":config});
        if matches!(group, "perf" | "upgrade") {
            view["read_only"] = json!(true)
        }
        Ok(view)
    };
    match op {
        "skills.list" => {
            only_keys(args, &[])?;
            Ok(
                json!({"skills":items.iter().map(Resource::metadata).collect::<Vec<_>>(),"prompts":items.iter().map(Resource::prompt_meta).collect::<Vec<_>>(),"ttlMs":TTL_MS,"cacheScope":"private"}),
            )
        }
        "skills.get" | "skills.read" => {
            only_keys(args, &["uri"])?;
            let uri = string_arg(args, "uri")?;
            if op == "skills.read"
                && let Some(id) = uri
                    .strip_prefix("cowboy://skills/")
                    .and_then(|s| s.strip_suffix("/config"))
            {
                let view = config(&by_id(id)?.id)?;
                return Ok(
                    json!({"uri":uri,"mimeType":"application/json","text":view.to_string()}),
                );
            }
            let skill = items
                .iter()
                .find(|s| {
                    uri == s.id
                        || uri == format!("skill://{}/SKILL.md", s.id)
                        || uri == skills::uri(s)
                })
                .ok_or("skill_not_found")?;
            Ok(if op == "skills.get" {
                json!({"skill":skill.metadata(),"ttlMs":TTL_MS,"cacheScope":"private"})
            } else {
                skill.markdown_resource()
            })
        }
        "skills.config" => {
            only_keys(args, &["group"])?;
            config(string_arg(args, "group")?)
        }
        "skills.load" => {
            only_keys(args, &["id"])?;
            let skill = by_id(string_arg(args, "id")?)?;
            let (rev, c) = settings()?;
            Ok(skills::load(skill, rev, &c))
        }
        "skills.prompt" => {
            only_keys(args, &["name", "args"])?;
            Ok(by_id(string_arg(args, "name")?)?.prompt(&args["args"])?)
        }
        _ => Err("unknown_operation".into()),
    }
}
