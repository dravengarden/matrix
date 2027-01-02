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
    /// As declared. The paths of the change are not looked at.
    fn class(&self) -> &'static str {
        let named = self.category.is_some()
            && (self.reason.as_deref()).is_some_and(|r| !r.trim().is_empty());
        match self.risk.as_deref() {
            Some("critical" | "high") if named => "critical",
            Some("elevated" | "high" | "critical") => "elevated",
            _ => "routine",
        }
    }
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
    let about = Resolve {
        r,
        caller,
        policy: &policy,
        revisions: json!({"routing":revision_id,"skills":revision,"tools":format!("{:x}",Sha256::digest(policy.to_string()))}),
    };
    let resolutions = batch
        .intents
        .iter()
        .map(|q| about.one(q))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"revision":revision_id,"resolutions":resolutions}))
}

struct Resolve<'a> {
    r: &'a Reader<'a>,
    caller: &'a str,
    policy: &'a Value,
    revisions: Value,
}

impl Resolve<'_> {
    fn one(&self, q: &Intent) -> Result<Value, String> {
        let d = self.r.door;
        let session = &d.binding.launch.session_id;
        let review = matches!(q.role.as_str(), "reviewer" | "design-reviewer");
        let delegated = matches!(q.role.as_str(), "implementer" | "explorer" | "ui-designer");
        let class = q.class();
        let mut traits = q.traits.clone();
        traits.sort();
        traits.dedup();
        let mut result = json!({"binding":null,"class":class,"why":[],"escalate_to":null,
            "escalate_when":["verify_failed_repeat","blocked","review_conflict","low_confidence"],
            "profile":"unavailable","input_revisions":self.revisions});
        let mut refused = |step: &str, code: &str, why: Vec<Value>| {
            result["refusal"] = json!({"step":step,"code":code});
            result["why"] = json!(why);
            Ok(result.clone())
        };
        let off = self.policy["enabled"] != true || (review && d.policy.mode != Mode::Reviews);
        if off && !delegated {
            return refused("tools", "capability_disabled", vec![]);
        }
        let earlier = |id: &str| {
            crate::join::Joined::earlier(self.r.tx, session, id).map_err(|_| "unavailable")
        };
        // A conversation goes on with the agent and the preset it has.
        let locked = match &q.child_session_id {
            None => None,
            Some(child) => match earlier(child)? {
                Some(had) => Some(had),
                None => return refused("continuation", "conversation_unavailable", vec![]),
            },
        };
        let asked = q.provider.as_deref().unwrap_or("auto");
        if let Some(had) = &locked
            && ((asked != "auto" && had["provider"] != asked)
                || q.preset
                    .as_ref()
                    .is_some_and(|p| had["preset"] != *p.as_str()))
        {
            return refused("continuation", "conversation_unavailable", vec![]);
        }
        let high = class != "routine";
        let request = crate::generated::CallStart {
            preset: q.preset.clone(),
            reason: q.reason.clone(),
            risk: q.risk.as_ref().map(|_| {
                let high = matches!(q.risk.as_deref(), Some("critical" | "high"));
                if high { "high" } else { "routine" }.into()
            }),
            ..super::calls::sample(review, high, asked)
        };
        let mut choices = if let Some(had) = &locked {
            vec![had.clone()]
        } else if delegated {
            let all = d
                .root
                .executors(self.r.tx, self.r.owner, q.complexity.as_deref())
                .map_err(|_| "unavailable")?;
            all.into_iter()
                .filter(|b| asked == "auto" || b["provider"] == asked)
                .filter(|b| q.preset.as_ref().is_none_or(|p| b["preset"] == *p.as_str()))
                .collect()
        } else {
            let who = (&**session, self.r.owner, self.caller);
            let routes = d.root.routes(self.r.tx, who, self.policy, &request);
            // Without an automatic choice the call is refused, whatever else
            // could be named.
            if routes.automatic.is_empty() {
                vec![]
            } else {
                [routes.automatic, routes.named].concat()
            }
        };
        let agents = |all: &[Value]| {
            all.iter()
                .map(|b| b["provider"].clone())
                .collect::<Vec<_>>()
        };
        let targets = if delegated || locked.is_some() {
            agents(&choices)
        } else {
            let all = self.policy["targets"].as_array().into_iter().flatten();
            all.map(|t| t["agent"].clone())
                .filter(|agent| asked == "auto" || agent == asked)
                .collect()
        };
        let mut why = vec![
            json!({"step":"tools","targets":targets}),
            json!({"step":"continuation","locked":locked.is_some()}),
            json!({"step":"class","class":class,"traits":traits}),
        ];
        for b in &choices {
            why.push(json!({"step":"candidate_filter","provider":b["provider"],"eligible":[b["preset"]]}));
        }
        if let Some(id) = &q.escalated_from {
            let Some(had) = earlier(id)? else {
                return refused("escalation", "route_receipt_unavailable", why);
            };
            choices.retain(|b| step_up(&had, b).is_some());
            choices.sort_by_key(|b| step_up(&had, b));
        }
        why.push(json!({"step":"provider_order","providers":agents(&choices)}));
        let Some(first) = choices.first() else {
            let code = if q.preset.is_some() {
                "preset_outside_class"
            } else {
                "preset_unavailable"
            };
            return refused("class_candidates", code, why);
        };
        result["escalate_to"] = choices
            .iter()
            .skip(1)
            .filter_map(|b| step_up(first, b).map(|rank| (rank, b)))
            .min_by_key(|(rank, _)| *rank)
            .map_or(Value::Null, |(_, b)| b.clone());
        result["binding"] = first.clone();
        result["why"] = json!(why);
        Ok(result)
    }
}

/// A step up is more effort of the same model, else another model.
fn step_up(from: &Value, to: &Value) -> Option<(bool, u8)> {
    let rank = |b: &Value| match b["effort"].as_str().unwrap_or_default() {
        "low" => 1,
        "medium" | "default" => 2,
        "high" => 3,
        "xhigh" => 4,
        "max" => 5,
        _ => 0,
    };
    if from["model"] != to["model"] {
        return Some((true, 0));
    }
    (rank(to) > rank(from)).then(|| (false, rank(to)))
}

#[test]
fn a_step_up_is_more_effort_and_then_another_model() {
    let row = |model: &str, effort: &str| json!({"model":model,"effort":effort});
    let had = row("a", "medium");
    assert_eq!(step_up(&had, &row("a", "high")), Some((false, 3)));
    assert_eq!(step_up(&had, &row("a", "medium")), None);
    assert!(step_up(&had, &row("a", "high")) < step_up(&had, &row("b", "low")));
}
