//! `sessions.delegate`: a new session that carries out one task of the caller.
//! It is a creation with the brief behind the contract of the old Matrix, and
//! tells the caller when the turn or the native goal ends.
use super::{
    Operation, Part, Write,
    create::spawn,
    errors::{Error, argument, only_keys},
    queue::room_for_notice,
};
use crate::join::control::create::Delegation;
use crate::join::control::create::Wanted;
use machine_wire::{DelegationGoal, DelegationLaunch, ExecutorConfig, ExecutorProfile, WebSearch};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_GOAL_TOKEN_BUDGET: u64 = 9_007_199_254_740_991;
fn compact_field(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut field: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        field.push('…');
    }
    field
}

const EXECUTOR_CONTRACT_V4_GOAL: &str = "Complete this delegated task autonomously across as many turns as needed: implement, test, run the verification, integrate the latest default branch and re-run the verification, then commit on this session's branch with a clear message and report once.
End the task with these lines in the terminal report only (do not emit a terminal STATUS on intermediate turns):
STATUS: done | done_with_concerns | blocked | needs_context
QUESTION: <only for needs_context/blocked: one concrete decision, with options>
EVIDENCE: <commit hashes, commands run and their result>
Stop with needs_context only for the cases the brief lists. Decide everything else yourself. You talk only to the planner: never ask the human, and never start a login, authorization or approval flow (including ask:true); if one is needed, stop with needs_context naming what the planner must arrange. Only when the brief or repository policy requires human approval of a reviewable deliverable (document, spec or URL), present it via docs.present with request_feedback:true (discover the active review guidance in help:docs). Presentation is not asking the human; then stop with needs_context naming the doc_id. Execute the approved step only when the planner relays explicit approval citing that doc_id and digest.
Finish within your turn: wait for any background command you started in this turn instead of ending the turn. Do not start reviews (review.start / calls.start): the task is complete as specified.";

pub(super) const NAME: &str = "sessions.delegate";

pub(super) const PART: Part = Part {
    open: |door| door.root.creates_sessions(),
    operations: &[Operation {
        name: NAME,
        write: true,
        input: DELEGATE,
    }],
    answer: |write| Box::pin(delegate(write)),
};

const DELEGATE: &str = "{agent?:string,overrides?:{effort?:string},preset?:string,risk?:\"routine\"|\"elevated\"|\"critical\"|\"high\",reason?:string,role?:string,category?:string,paths?:string[],traits?:string[],escalated_from?:string,escalation_trigger?:string,cwd?:string,machine_id?:string,runtime_machine_id?:string,title:string,task_id:string,owns?:string[],base?:{commit:string}|{branch:string},brief:string,wait_ms_before_async?:integer,goal_mode?:boolean,goal_token_budget?:integer,memory_recall?:boolean,web_search?:\"disabled\"|\"cached\"|\"live\",owner_requested?:boolean}; creates an owned executor on a managed worktree with the v4 executor contract and a per-prompt completion watch. preset must be provider/preset when supplied; otherwise the first runnable standard Skill Config executor is used. critical requires category and non-empty reason. cwd (a project) and machine_id default to yours. Codex defaults to a native goal. goal_mode:false selects one turn. Only Codex accepts a goal, memory_recall or web_search. owner_requested is a retired compatibility field and is ignored. The receipt includes task_id";

/// Version 4 of the old Matrix, word for word.
const EXECUTOR_CONTRACT: &str = "Deliver, in one turn: implement, test, run the verification, integrate the latest default branch and re-run the verification, then commit on this session's branch with a clear message and report once.
End EVERY turn with these lines:
STATUS: done | done_with_concerns | blocked | needs_context
QUESTION: <only for needs_context/blocked: one concrete decision, with options>
EVIDENCE: <commit hashes, commands run and their result>
Stop with needs_context only for the cases the brief lists. Decide everything else yourself. You talk only to the planner: never ask the human, and never start a login, authorization or approval flow (including ask:true); if one is needed, stop with needs_context naming what the planner must arrange. Only when the brief or repository policy requires human approval of a reviewable deliverable (document, spec or URL), present it via docs.present with request_feedback:true (discover the active review guidance in help:docs). Presentation is not asking the human; then stop with needs_context naming the doc_id. Execute the approved step only when the planner relays explicit approval citing that doc_id and digest.
Finish within your turn: wait for any background command you started in this turn instead of ending the turn. Do not start reviews (review.start / calls.start): the task is complete as specified.";

const FIELDS: &[&str] = &[
    "agent",
    "overrides",
    "preset",
    "risk",
    "reason",
    "role",
    "category",
    "paths",
    "traits",
    "escalated_from",
    "escalation_trigger",
    "cwd",
    "machine_id",
    "runtime_machine_id",
    "title",
    "task_id",
    "owns",
    "base",
    "brief",
    "wait_ms_before_async",
    "goal_mode",
    "goal_token_budget",
    "memory_recall",
    "web_search",
    "owner_requested",
];

#[derive(Deserialize, Clone)]
struct Overrides {
    effort: Option<String>,
}

#[derive(Deserialize)]
struct Delegate {
    agent: Option<String>,
    overrides: Option<Overrides>,
    #[serde(default)]
    preset: Value,
    risk: Option<String>,
    reason: Option<String>,
    role: Option<String>,
    category: Option<String>,
    paths: Option<Vec<String>>,
    traits: Option<Vec<String>>,
    escalated_from: Option<String>,
    escalation_trigger: Option<String>,
    cwd: Option<String>,
    machine_id: Option<String>,
    runtime_machine_id: Option<String>,
    title: String,
    #[serde(default)]
    task_id: Value,
    #[serde(default)]
    owns: Vec<String>,
    base: Option<Value>,
    brief: String,
    #[serde(rename = "wait_ms_before_async")]
    _wait: Option<u64>,
    goal_mode: Option<bool>,
    goal_token_budget: Option<u64>,
    memory_recall: Option<bool>,
    web_search: Option<WebSearch>,
    #[serde(rename = "owner_requested")]
    _owner_requested: Option<bool>,
}

fn identifier(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn branch_name(value: &str) -> bool {
    value != "HEAD"
        && !value.starts_with('-')
        && !value.contains("..")
        && !value.ends_with('.')
        && value.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with(".lock")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

fn base_command(base: &Value) -> Result<String, &'static str> {
    let map = base
        .as_object()
        .filter(|map| map.len() == 1)
        .ok_or("invalid_base")?;
    if let Some(sha) = map.get("commit").and_then(Value::as_str)
        && matches!(sha.len(), 40 | 64)
        && sha.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Ok(format!("git merge --no-edit {sha}"));
    }
    if let Some(branch) = map
        .get("branch")
        .and_then(Value::as_str)
        .filter(|branch| branch_name(branch))
    {
        return Ok(format!(
            "git fetch origin {branch} && git merge --no-edit FETCH_HEAD"
        ));
    }
    Err("invalid_base")
}

/// Below the worktree, as the old one said it.
fn inside(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains(['\\', '\0', '\r', '\n'])
        && !path.split('/').any(|part| part == "..")
}

impl Delegate {
    fn execution(&self, planner: &str, provider: &str, task: &str) -> Result<Delegation, Error> {
        let paths = if self.owns.is_empty() {
            "as stated below".into()
        } else {
            self.owns.join(", ")
        };
        let goal = self.goal(provider, task, &paths).map_err(|_| argument(format!(
            "goal_mode:true is only valid for codex; goal_token_budget requires an enabled goal and must be 1..={MAX_GOAL_TOKEN_BUDGET}"
        )))?;
        if provider != "codex" && (self.memory_recall.is_some() || self.web_search.is_some()) {
            return Err(argument(
                "memory_recall and web_search are only valid for codex",
            ));
        }
        let config = ExecutorConfig {
            memory_recall: self.memory_recall,
            web_search: self.web_search.clone(),
            goal_token_budget: self.goal_token_budget,
            ..ExecutorConfig::default()
        };
        let launch = matches!(provider, "codex" | "antigravity" | "claude-code").then_some(
            DelegationLaunch {
                profile: ExecutorProfile::ExecutorV1,
                codex: (config != ExecutorConfig::default()).then_some(config),
            },
        );
        Ok(Delegation {
            planner: planner.into(),
            provider: provider.into(),
            launch,
            goal,
        })
    }
    fn goal(
        &self,
        provider: &str,
        task: &str,
        paths: &str,
    ) -> Result<Option<DelegationGoal>, &'static str> {
        let enabled = self.goal_mode.unwrap_or(provider == "codex");
        if (enabled && provider != "codex")
            || self
                .goal_token_budget
                .is_some_and(|budget| !enabled || !(1..=MAX_GOAL_TOKEN_BUDGET).contains(&budget))
        {
            return Err("invalid_argument");
        }
        if !enabled {
            return Ok(None);
        }
        // The full brief and exact ownership/base instructions stay in Turn 1.
        // A bounded native objective must not truncate the stopping contract.
        let title = compact_field(&self.title, 160);
        let paths = compact_field(paths, 650);
        let objective = format!(
            "Complete Matrix delegation {task}: {title}. Owned paths: {paths} (follow the exact initial brief). \
             Implement only the brief, test and run its verification, integrate the latest default branch, re-run verification, and commit on this session's branch. \
             Report once with a terminal STATUS: done or STATUS: done_with_concerns and EVIDENCE. \
             If externally blocked or human input/approval is required, stop with STATUS: blocked or STATUS: needs_context, QUESTION and EVIDENCE for the planner; do not ask the human or start approval/login/reviews. Wait for your background commands."
        );
        let goal = DelegationGoal {
            objective,
            token_budget: self.goal_token_budget,
        };
        debug_assert!(goal.objective.chars().count() <= 1500);
        Ok(Some(goal))
    }

    /// Validate the intent before selecting an executor.
    fn routing(&self) -> Result<(), &'static str> {
        let one_of = |value: &Option<String>, all: &[&str]| {
            value.as_deref().is_none_or(|value| all.contains(&value))
        };
        let word = |value: &String| {
            !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        };
        if !one_of(
            &self.role,
            &[
                "reviewer",
                "design-reviewer",
                "analyst",
                "context-asker",
                "implementer",
                "explorer",
                "ui-designer",
            ],
        ) {
            return Err("invalid role");
        }
        if !one_of(
            &self.category,
            &[
                "security_compromise",
                "irreversible_destruction",
                "blast_radius",
            ],
        ) {
            return Err("invalid category");
        }
        if self
            .paths
            .as_ref()
            .is_some_and(|all| all.len() > 64 || !all.iter().all(|path| inside(path)))
        {
            return Err("invalid paths");
        }
        if self
            .traits
            .as_ref()
            .is_some_and(|all| all.len() > 8 || all.join(",").len() > 256 || !all.iter().all(word))
        {
            return Err("invalid traits");
        }
        if self
            .escalated_from
            .as_deref()
            .is_some_and(|id| crate::id("call", id).is_err())
        {
            return Err("invalid escalated_from");
        }
        if !one_of(
            &self.escalation_trigger,
            &[
                "verify_failed_repeat",
                "blocked",
                "review_conflict",
                "low_confidence",
            ],
        ) {
            return Err("invalid escalation_trigger");
        }
        if !one_of(&self.risk, &["routine", "elevated", "critical", "high"]) {
            return Err("invalid risk");
        }
        if self.risk.as_deref() == Some("critical")
            && (self.category.is_none() || self.reason.as_ref().is_none_or(|v| v.trim().is_empty()))
        {
            return Err("critical risk requires category and non-empty reason");
        }
        Ok(())
    }

    /// The task and the whole first prompt, for a caller of this title.
    fn prompt(&self, caller: &str, title: &str) -> Result<(String, String), Error> {
        self.routing().map_err(argument)?;
        match &self.preset {
            Value::Null => {}
            Value::String(preset)
                if preset
                    .split_once('/')
                    .is_some_and(|(a, b)| identifier(a) && identifier(b)) => {}
            _ => return Err("invalid_preset".into()),
        }
        let task = self
            .task_id
            .as_str()
            .filter(|id| identifier(id))
            .ok_or("invalid_task_id")?;
        let base = self.base.as_ref().map(base_command).transpose()?;
        if self.brief.len() > 64 * 1024
            || self.owns.len() > 32
            || !self.owns.iter().all(|path| inside(path))
        {
            return Err(argument(
                "brief must be at most 64 KiB and owns at most 32 non-empty worktree-relative paths without parent traversal",
            ));
        }
        let paths = if self.owns.is_empty() {
            "as stated below".into()
        } else {
            self.owns.join(", ")
        };
        let mut prompt = format!(
            "{EXECUTOR_CONTRACT}\n\n[Matrix delegation] task {task} from {caller} ({}); owned paths: {paths}\n\n",
            json!(title)
        );
        if let Some(command) = base {
            prompt.push_str(&format!("First, before anything else: {command}\nIf this step fails, report STATUS: blocked without resolving unrelated code.\n\n"));
        }
        prompt.push_str(&self.brief);
        Ok((task.to_owned(), prompt))
    }
}

fn read(input: &Value) -> Result<Delegate, Error> {
    only_keys(input, FIELDS)?;
    if !input["overrides"].is_null() {
        only_keys(&input["overrides"], &["effort"])?;
    }
    for key in ["title", "brief"] {
        if input[key].is_null() {
            return Err(argument(format!("{key} is required")));
        }
    }
    serde_json::from_value(input.clone())
        .map_err(|_| argument("check required fields, argument types and accepted enum options"))
}

async fn delegate(write: Write) -> Value {
    let root = write.door.root.clone();
    let caller = write.caller().to_owned();
    let request = match read(&write.input) {
        Ok(request) => request,
        Err(error) => return write.refused(error),
    };
    let Ok(title) = root.own_title(&caller) else {
        return write.refused("unavailable".into());
    };
    let (task, prompt) = match request.prompt(&caller, &title) {
        Ok(made) => made,
        Err(error) => return write.refused(error),
    };
    let mut wanted = Wanted {
        role: request.role.clone(),
        risk: request.risk.clone(),
        agent: request.agent.clone(),
        effort: request.overrides.clone().and_then(|o| o.effort),
        preset: request.preset.as_str().map(str::to_owned),
        project: request.cwd.clone(),
        machine: request.machine_id.clone(),
        runtime: request.runtime_machine_id.clone(),
        title: Some(request.title.clone()),
        first: Some(prompt),
        ..Wanted::default()
    };
    if wanted.agent.is_none() && wanted.preset.is_none() {
        let Ok(standard) = root.standard_executors(&caller) else {
            return write.refused("unavailable".into());
        };
        wanted.preset = standard.into_iter().find(|preset| {
            let probe = Wanted {
                preset: Some(preset.clone()),
                ..wanted.clone()
            };
            root.prepare_session(&caller, &write.domain, &probe).is_ok()
        });
        if wanted.preset.is_none() {
            return write.refused("invalid_preset".into());
        }
    }
    // Resolve the actual provider first. spawn repeats admission and rejects
    // a changed target before it can persist a mismatched profile.
    if let Ok(ready) = root.prepare_session(&caller, &write.domain, &wanted) {
        let execution = match request.execution(&caller, ready.provider(), &task) {
            Ok(value) => value,
            Err(error) => return write.refused(error),
        };
        if execution.goal.is_some() {
            wanted.first = wanted
                .first
                .map(|text| text.replacen(EXECUTOR_CONTRACT, EXECUTOR_CONTRACT_V4_GOAL, 1));
        }
        wanted.delegation = Some(execution);
    }
    if let Err(receipt) = room_for_notice(&write) {
        return write.rejected(receipt);
    }
    spawn(write, wanted, true, Some(task)).await
}

#[test]
fn the_prompt_is_the_one_of_the_old_matrix() {
    let ask = |more: Value| {
        let mut input = json!({"title":"Build","task_id":"t-1","brief":"Do it."});
        for (key, value) in more.as_object().unwrap() {
            input[key] = value.clone();
        }
        read(&input)
            .and_then(|request| request.prompt("n-a", "Plan \"x\""))
            .map(|(_, prompt)| prompt.replace(EXECUTOR_CONTRACT, "V4"))
            .map_err(|error| error.code)
    };
    assert_eq!(
        ask(json!({})).unwrap(),
        "V4\n\n[Matrix delegation] task t-1 from n-a (\"Plan \\\"x\\\"\"); owned paths: as stated below\n\nDo it."
    );
    assert_eq!(
        ask(json!({"owns":["src","docs/a.md"],"base":{"branch":"matrix/one"}})).unwrap(),
        "V4\n\n[Matrix delegation] task t-1 from n-a (\"Plan \\\"x\\\"\"); owned paths: src, docs/a.md\n\n\
         First, before anything else: git fetch origin matrix/one && git merge --no-edit FETCH_HEAD\n\
         If this step fails, report STATUS: blocked without resolving unrelated code.\n\nDo it."
    );
    let sha = "a".repeat(40);
    assert!(
        ask(json!({"base":{"commit":sha}}))
            .unwrap()
            .contains(&format!("git merge --no-edit {sha}\n"))
    );
    for (more, code) in [
        (json!({"task_id":"a b"}), "invalid_task_id"),
        (json!({"task_id":null}), "invalid_task_id"),
        (json!({"base":"main"}), "invalid_base"),
        (json!({"base":{"commit":"abc"}}), "invalid_base"),
        (json!({"base":{"branch":"x; rm"}}), "invalid_base"),
        (json!({"base":{"branch":"--upload-pack"}}), "invalid_base"),
        (json!({"preset":"astra-6-3-medium"}), "invalid_preset"),
        (json!({"preset":7}), "invalid_preset"),
        (json!({"owns":["../x"]}), "invalid_argument"),
        (json!({"goal_mode":1}), "invalid_argument"),
        (json!({"web_search":"wrong"}), "invalid_argument"),
        (json!({"risk":"critical"}), "invalid_argument"),
        (json!({"risk":"none"}), "invalid_argument"),
        (json!({"notify":true}), "invalid_argument"),
        (json!({"wait_ms_before_async":"5"}), "invalid_argument"),
        (
            json!({"brief":"x".repeat(64 * 1024 + 1)}),
            "invalid_argument",
        ),
    ] {
        assert_eq!(ask(more.clone()).unwrap_err(), code, "{more}");
    }
    assert!(ask(json!({"goal_mode":false,"owner_requested":true,"risk":"high"})).is_ok());
}

#[test]
fn native_goals_and_overrides_are_codex_only() {
    let mut request = read(&json!({"title":"Build","task_id":"t","brief":"Work"}))
        .ok()
        .unwrap();
    let run = |request: &Delegate, provider| request.execution("n-a", provider, "t").ok();
    assert!(run(&request, "codex").unwrap().goal.is_some());
    assert!(run(&request, "antigravity").unwrap().goal.is_none());
    request.goal_mode = Some(false);
    assert!(run(&request, "codex").unwrap().goal.is_none());
    request.goal_mode = Some(true);
    assert!(run(&request, "antigravity").is_none());
    for budget in [0, MAX_GOAL_TOKEN_BUDGET + 1] {
        request.goal_token_budget = Some(budget);
        assert!(run(&request, "codex").is_none());
    }
    request.goal_token_budget = None;
    request.goal_mode = None;
    request.memory_recall = Some(false);
    assert!(run(&request, "antigravity").is_none());
    request.memory_recall = None;
    request.web_search = Some(WebSearch::Live);
    assert!(run(&request, "antigravity").is_none());
}
