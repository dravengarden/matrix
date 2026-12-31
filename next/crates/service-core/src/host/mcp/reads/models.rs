//! Advisory only. No profile scan, write, launch, or grant.
use super::*;
use crate::host::mcp::calls::input::{RoutingMetadata, absolute_root, valid_base};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
family!(
    "models",
    ["models.resolve"],
    |_: &Door| true,
    r#"
export type RoutingIntent = {role:string;risk?:"routine"|"elevated"|"critical"|"high";category?:"security_compromise"|"irreversible_destruction"|"blast_radius";reason?:string;root?:string;workspace?:string;base?:string;paths?:string[];traits?:string[];provider?:string;preset?:string;complexity?:"simple"|"standard"|"complex";child_session_id?:string;escalated_from?:string;escalation_trigger?:string};
export interface Cowboy { models: { resolve(q:{intents:RoutingIntent[];root?:string;base?:string}):Promise<{revision:string;resolutions:unknown[]}>; }; }
"#
);
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    pub role: String,
    pub risk: Option<String>,
    pub category: Option<String>,
    pub reason: Option<String>,
    pub root: Option<String>,
    pub workspace: Option<String>,
    pub base: Option<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub traits: Vec<String>,
    pub provider: Option<String>,
    pub preset: Option<String>,
    pub complexity: Option<String>,
    pub child_session_id: Option<String>,
    pub escalated_from: Option<String>,
    pub escalation_trigger: Option<String>,
}

impl Intent {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.category.as_deref().is_some_and(|v| {
            !matches!(
                v,
                "security_compromise" | "irreversible_destruction" | "blast_radius"
            )
        }) {
            return Err("invalid_argument");
        }
        RoutingMetadata {
            role: Some(self.role.clone()),
            category: self.category.clone(),
            paths: Some(self.paths.clone()),
            traits: Some(self.traits.clone()),
            escalated_from: self.escalated_from.clone(),
            escalation_trigger: self.escalation_trigger.clone(),
        }
        .validate(self.risk.as_deref(), self.reason.as_deref())?;
        if self
            .root
            .as_deref()
            .is_some_and(|r| r == "/" || !absolute_root(r))
            || self.base.as_deref().is_some_and(|b| !valid_base(b))
            || self
                .complexity
                .as_deref()
                .is_some_and(|c| !matches!(c, "simple" | "standard" | "complex"))
        {
            return Err("invalid routing intent");
        }
        Ok(())
    }
}
fn read(r: &Reader, _: &str, args: &Value) -> Read {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Batch {
        intents: Vec<Intent>,
        root: Option<String>,
        base: Option<String>,
    }
    let batch: Batch = serde_json::from_value(args.clone()).map_err(|_| "invalid_argument")?;
    if batch.intents.is_empty() || batch.intents.len() > 16 {
        return Err("invalid_argument".into());
    }
    let root = batch.root.or_else(|| batch.intents[0].root.clone());
    let workspace = batch.intents[0].workspace.as_deref();
    let base = batch.base.or_else(|| batch.intents[0].base.clone());
    for intent in &batch.intents {
        intent.validate()?;
        if intent
            .workspace
            .as_deref()
            .is_some_and(|w| Some(w) != workspace)
            || intent
                .root
                .as_ref()
                .is_some_and(|r| Some(r) != root.as_ref())
            || intent
                .base
                .as_ref()
                .is_some_and(|b| Some(b) != base.as_ref())
        {
            return Err("invalid_argument".into());
        }
    }
    let d = r.door;
    let session = &d.binding.launch.session_id;
    let caller = &d.binding.launch.provider;
    let policy = d
        .root
        .call_policy(r.tx, session, r.owner, caller, d.policy.limits.open)
        .map_err(|_| "unavailable")?;
    let (revision, configs) =
        crate::join::skills::read(r.tx, r.owner).map_err(|_| "preferences_unavailable")?;
    let key = json!([
        policy,
        revision,
        configs.review,
        d.root.review_routing,
        d.root.session_tiers
    ]);
    let revision_id = format!("{:x}", Sha256::digest(key.to_string()));
    let resolutions=batch.intents.iter().map(|q|{
 let review=matches!(q.role.as_str(),"reviewer"|"design-reviewer");
 let risk=q.risk.as_deref().unwrap_or("routine");
 let mut result=json!({"binding":null,"class":if risk=="high"{"elevated"}else{risk},"why":[],"escalate_to":null,
 "escalate_when":["verify_failed_repeat","blocked","review_conflict","low_confidence"],"profile":"unavailable",
 "input_revisions":{"routing":revision_id,"skills":revision,"tools":format!("{:x}",Sha256::digest(policy.to_string()))}});
 if q.child_session_id.is_some(){result["refusal"]=json!({"step":"continuation","code":"conversation_unavailable"});}
 else if q.escalated_from.is_some(){result["refusal"]=json!({"step":"escalation","code":"route_receipt_unavailable"});}
 else if policy["enabled"]!=true || (review && d.policy.mode!=Mode::Reviews){result["refusal"]=json!({"step":"tools","code":"capability_disabled"});}
 else{
 let request=crate::generated::CallStart{
 provider:q.provider.clone().unwrap_or_else(||"auto".into()),account:None,project:None,
 purpose:if review{crate::generated::CallPurpose::Review}else{crate::generated::CallPurpose::Task},
 preset:q.preset.clone(),risk:q.risk.as_ref().map(|_|if matches!(risk,"critical"|"high"){"high"}else{"routine"}.into()),reason:q.reason.clone(),
 title:String::new(),text:String::new(),commit:None,base:None};
 match d.root.forecast_binding(r.tx,session,r.owner,caller,&policy,&request){
 Ok(binding)=>result["binding"]=binding,
 Err(_)=>result["refusal"]=json!({"step":"class_candidates","code":if q.preset.is_some(){"preset_outside_class"}else{"preset_unavailable"}}),
 }
 }
 result
 }).collect::<Vec<_>>();
    Ok(json!({"revision":revision_id,"resolutions":resolutions}))
}
