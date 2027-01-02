mod arguments;
pub mod input;
pub mod window;
use crate::join::calls::{self, Limits};
pub use arguments::{check, problem};
use serde::Deserialize;
#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    List,
    Tasks,
    Reviews,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub mode: Mode,
    #[serde(default)]
    pub limits: Limits,
}

pub const HELP: &str = r#"Read-only ask: calls.start {provider?,purpose?,instruction?,focus?,task?,base?,root?,fresh?,files?,sessions?,child_session_id?,agent?,overrides?,preset?,ask?,title?,notify?,risk?,reason?,role?,category?,paths?,traits?,escalated_from?,escalation_trigger?}. provider is auto, codex, antigravity or claude-code. purpose is analysis, review or design_review. review.start {focus?,design?,task?,base?,root?,fresh?,files?} starts a fresh review. task, base (a full commit ID) and root together bind it to that range: the same input returns the earlier result, fresh:true asks again. files are paths relative to root. files, sessions and a root other than your worktree need codex. sessions:[{session_id,after?,before?}] makes an analysis of recorded history instead of a worktree. agent is an ID or slug of agents.list, or @coder, @reviewer, @triage, in place of provider and preset, with overrides:{effort}. ask:true asks the owner once for a preset that needs approval. Continue a codex child: calls.start with child_session_id, instruction, risk and the purpose of its first call; it keeps the child's preset and reads your worktree as it is now. An analysis by another provider continues with the copy from its start; its review cannot be continued: use a fresh review.start and put the earlier findings in focus. calls.list {before?,limit?}, calls.capabilities {}, calls.inspect {call_id}, calls.wait {call_id,timeout_ms?}, calls.observe {request_id}, calls.result {call_id,offset?,chars?,compact?}. calls.cancel: {call_id:string}; operation MUST equal call_id. Cancellation is idempotent.
Older gateway form with text: Use matrix_execute with action, arguments and a stable operation ID for each invocation. calls.list {after?}, calls.get {call}, calls.result {call,offset?,chars?}, calls.start {provider,account?,project?,purpose,title,text,preset?,commit?,base?}, calls.continue {call,text}, calls.cancel {call}. purpose is exactly task or review, never free text; put the work itself in title and text. provider is codex or antigravity. commit and base belong to reviews only. Use preset for the exact owner-selected model and effort. Omit it only for the owner default. Never substitute another preset for a refused choice. After an unclear answer use matrix_receipt with domain calls and the original operation. Never repeat with a new ID. calls.result gives the final answer. chars may be 1 to 12000, a page may hold less, and next other than 0 is the offset of the rest. With a state other than finished it may be partial. earlier counts messages before the answer that it leaves out."#;
pub const LIST_HELP: &str = "Only matrix_status, help and matrix_execute with action calls.list {after?} are available. For newest first use before and limit instead of after.";
pub const ROUTING: &str = " For a gateway review with text provide two full commit IDs. Routing supports provider auto and risk routine or high (give a reason for high). The owner selects the review tier.";

pub const SELECTION_HELP: &str = "On the active Review fork use matrix_execute with action review.start {files,focus?,task?,base?,root?,notify?,title?,provider?,risk?} and a stable operation, files:[selected path], focus and notify:true. Omit provider and risk. Copy task, base and root exactly when supplied. The service captures that file at the original checkout. After an uncertain reply check the receipt of the same operation.";
