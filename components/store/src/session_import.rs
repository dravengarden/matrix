//! What must come along when a session leaves the main Store for its actor,
//! and what forbids the move. Nothing outside tests moves a session yet.
//!
//! The lists are closed. A setting, a column or a table that no list names
//! refuses the move, and a test fails as soon as this release gets a new one.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actor_ledger::{Connection, CoreTx};
use crate::agent_model::is_tracked_notice_cmid;
use crate::delivery_origin::DeliveryOrigin;
use crate::model::QueuedMessage;
use crate::model::settings_keys as keys;
use crate::session_rows::{self as rows, ClientId, NewPrompt, PromptKey, SessionTables, Stage};
use crate::store::in_flight_prompts::PersistedInFlightState;
pub use crate::store::session_export::{
    Dispatch, PROVIDERS, Refusal, StoredSession, Transfer, give_back::Back,
};
use crate::store::transcript_source::staying;

pub mod back;
#[cfg(test)]
mod tests;

/// The prompts of the Hub's time. The first generation of an actor is 1.
const HUB: u64 = 0;

/// What the move does with a setting.
#[derive(Clone, Copy, Debug)]
pub enum Setting {
    /// It decides about prompts, so the actor has it from then on.
    Moves(Shape),
    /// The Hub goes on reading and writing it, whoever has the queue.
    Stays,
    /// Nothing may be open under it.
    Settled(fn(&Value) -> Option<Refusal>),
}

/// The values that a moving setting may have.
#[derive(Clone, Copy, Debug)]
pub enum Shape {
    Flag,
    /// Why only a person ends the pause.
    PauseReason,
    /// Message IDs.
    Ids,
    /// `[{"cmid", "at_ms"}]`, or the bare IDs of an old release.
    Receipts,
    /// Why the head of the queue waits.
    Wait,
    /// Of a message that ended the turn before it.
    Operation,
    /// The one start after a failure that nobody asked for.
    Restart,
}

/// Global settings moved as a unit. None is a session suffix, including
/// the single map of dormant sessions. Never append a session ID to these.
pub const GLOBAL_RETAINED_SETTINGS: &[&str] = &[
    keys::AGENT_TOOLS_PREFIX,
    keys::AGENT_REVIEW_EFFORT_PREFIX,
    keys::AGENT_TURN_BUDGET_PREFIX,
    keys::PROVIDER_ACCOUNT_LOGOUT_PREFIX,
    keys::PROVIDER_UPDATE_FAILURE_PREFIX,
    keys::SESSION_DORMANT_SINCE,
    keys::TRANSCRIPT_ANCHORS_CALLS_SINCE,
];

/// Every setting that a session can have, by its prefix.
pub const SETTINGS: &[(&str, Setting)] = {
    use Setting::{Moves, Settled, Stays};
    &[
        (keys::SESSION_QUEUE_PAUSED_PREFIX, Moves(Shape::Flag)),
        (keys::SESSION_PAUSE_REASON_PREFIX, Moves(Shape::PauseReason)),
        (keys::SESSION_HIBERNATED_PREFIX, Moves(Shape::Flag)),
        (keys::SESSION_FAILURE_HOLD_PREFIX, Moves(Shape::Flag)),
        (keys::SESSION_STOP_ASKED_PREFIX, Moves(Shape::Flag)),
        (
            keys::SESSION_AUTOMATIC_RESTART_PREFIX,
            Moves(Shape::Restart),
        ),
        (keys::SESSION_RESOURCE_WAIT_PREFIX, Moves(Shape::Wait)),
        (keys::SESSION_HELD_SENDS_PREFIX, Moves(Shape::Receipts)),
        (keys::SESSION_REMOVED_PROMPTS_PREFIX, Moves(Shape::Ids)),
        (keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX, Settled(in_flight)),
        (
            keys::SESSION_CANCELLED_PROMPTS_PREFIX,
            Settled(|value| open(value, Refusal::CancelledPrompt)),
        ),
        (
            keys::SESSION_STEER_RESERVATIONS_PREFIX,
            Settled(|value| open(value, Refusal::Steer)),
        ),
        (
            keys::SESSION_DELIVERY_HOLD_PREFIX,
            // The caller asks whether the message that set it is over.
            Moves(Shape::Operation),
        ),
        (
            keys::SESSION_PENDING_UNDELIVERED_NOTICES_PREFIX,
            Settled(|value| open(value, Refusal::UndeliveredNotice)),
        ),
        (
            keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
            Settled(|value| open(value, Refusal::ProviderReload)),
        ),
        (
            keys::SESSION_STARTUP_CLEANUP_PREFIX,
            Settled(|value| open(value, Refusal::StartupCleanup)),
        ),
        (
            keys::SESSION_OUTPUT_PAUSE_PREFIX,
            Settled(|value| open(value, Refusal::OutputPaused)),
        ),
        // What the native context still has of a retired guidance. The Hub reads and
        // settles it for an actor's session as well, since every prompt leaves
        // through its dispatcher.
        (keys::SESSION_SOL_DELEGATION_PREFIX, Stays),
        (keys::SESSION_SOL_DELEGATION_DELIVERY_PREFIX, Stays),
        // The Hub has the Trash, also for the session of an actor.
        (keys::SESSION_TRASHED_WITH_PREFIX, Stays),
        // The retention reads it there, whoever has the queue.
        (keys::PERSON_TRASH_SESSION_PREFIX, Stays),
        (
            keys::SESSION_WAITING_MOVES_PREFIX,
            Settled(|value| open(value, Refusal::DraftTransfer)),
        ),
        // Somebody wants it deleted, and that ends here.
        (
            keys::SESSION_WAITING_DELETION_PREFIX,
            Settled(|value| open(value, Refusal::WaitingDeletion)),
        ),
        // Only a mark for one time in the Trash. After its return it says nothing.
        (keys::SESSION_TRASH_KEPT_PREFIX, Stays),
        (keys::SESSION_FORK_PREFIX, Settled(fork)),
        (keys::SESSION_CONTEXT_PREFIX, Settled(context)),
        (keys::SESSION_SOL_DELEGATION_REFUSALS_PREFIX, Stays),
        (keys::SESSION_CONTEXT_PAID_CONSENT_PREFIX, Stays),
        (keys::SESSION_CONTEXT_CARRIER_PREFIX, Stays),
        (keys::SESSION_CONTEXT_ROLLOVER_PREFIX, Stays),
        (keys::SESSION_CONTINUED_FROM_PREFIX, Stays),
        (keys::SESSION_DELIVERY_POLICY_PREFIX, Stays),
        (keys::SESSION_CAPABILITIES_PREFIX, Stays),
        (keys::SESSION_UNCERTAIN_EFFECT_ACK_PREFIX, Stays),
        (keys::SESSION_HANDOFF_RESUMED_PREFIX, Stays),
        (keys::SESSION_CLEARED_NATIVE_PREFIX, Stays),
        (keys::SESSION_CLEARED_WORKER_PREFIX, Stays),
        (keys::SESSION_SPAWNED_FROM_PREFIX, Stays),
        (keys::SESSION_CREATED_BY_PREFIX, Stays),
        (keys::DELEGATION_TASK_PREFIX, Stays),
        (keys::SESSION_SIDEBAR_DETACHED_PREFIX, Stays),
        (keys::SESSION_STARTUP_HISTORY_PREFIX, Stays),
        (keys::SESSION_TURN_GRANTS_PREFIX, Stays),
        (keys::SESSION_OWNER_TURN_LOST_PREFIX, Stays),
        (keys::SESSION_CONFIG_REVERT_PREFIX, Stays),
        (keys::SESSION_MCP_BINDINGS_PREFIX, Stays),
        (keys::SESSION_MCP_DEFAULT_PREFIX, Stays),
        (keys::SESSION_REVIEW_EFFORT_PREFIX, Stays),
        (keys::SESSION_TURN_BUDGET_PREFIX, Stays),
        (keys::SESSION_TOOLS_PREFIX, Stays),
        (keys::SESSION_TRIGGER_PREFIX, Stays),
        (keys::SESSION_PROVIDER_AUTO_UPDATE_PREFIX, Stays),
        (keys::SESSION_PROVIDER_UPDATE_WHEN_IDLE_PREFIX, Stays),
        (keys::SESSION_PROVIDER_AUTH_RECOVERY_PREFIX, Stays),
        (keys::SESSION_SUBAGENT_PARENT_PREFIX, Stays),
        (keys::SESSION_SUBAGENT_POLICY_PREFIX, Stays),
        (keys::SESSION_SWARM_IDENTITY_PREFIX, Stays),
        (keys::SESSION_SWARM_POLICY_PREFIX, Stays),
        (keys::SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX, Stays),
        (keys::SESSION_WORKFLOW_AGENT_POLICY_PREFIX, Stays),
        // Private keys of the Store.
        (TRANSCRIPT, Settled(transcript)),
        (MARK, Settled(mark)),
        (
            "transcript_ledger:clear:",
            Settled(|value| open(value, Refusal::Transcript)),
        ),
        ("transcript_ledger:restore:", Stays),
    ]
};

const TRANSCRIPT: &str = "transcript_ledger:session:";
/// Says that the session moves or has moved. See `session_marks`.
pub const MARK: &str = "session_ledger:session:";

/// What the move does with a column of `sessions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    /// The actor has it from then on.
    Moves,
    /// Checked before the move.
    Checked,
    Stays,
}

pub const COLUMNS: &[(&str, Column)] = &[
    ("id", Column::Checked),
    ("queue", Column::Moves),
    ("drafts", Column::Moves),
    ("title", Column::Moves),
    ("config_preferences", Column::Moves),
    ("status", Column::Moves),
    ("created_at_ms", Column::Moves),
    ("provider", Column::Checked),
    ("deleted_at_ms", Column::Checked),
    ("trashed_at_ms", Column::Stays),
    ("purge_after_at_ms", Column::Stays),
    ("system", Column::Checked),
    ("machine_id", Column::Stays),
    ("workspace_id", Column::Stays),
    ("workspace_name", Column::Stays),
    ("workspace_source_path", Column::Stays),
    ("cwd", Column::Stays),
    ("origin", Column::Stays),
    ("next_seq", Column::Stays),
    ("updated_at_ms", Column::Stays),
    ("agent_session_id", Column::Stays),
    ("position", Column::Stays),
    ("auto_resume", Column::Stays),
    ("awaiting_user", Column::Stays),
    ("done", Column::Stays),
    ("judge_runs", Column::Stays),
    ("mobile_review_state", Column::Stays),
    ("config_options", Column::Stays),
    ("provider_version", Column::Stays),
    ("provider_generation_digest", Column::Stays),
    ("provider_auth_generation", Column::Stays),
    ("provider_behavior", Column::Stays),
    ("owner_user_id", Column::Stays),
    ("folder_id", Column::Stays),
    ("execution_binding", Column::Stays),
    ("provider_account_id", Column::Stays),
    ("last_usage", Column::Stays),
    ("colocated_failure", Column::Stays),
    ("colocated_request_id", Column::Stays),
    ("required_policy_schema", Column::Stays),
];

fn open(value: &Value, refusal: Refusal) -> Option<Refusal> {
    let nothing = match value {
        Value::Null | Value::Bool(false) => true,
        Value::Array(entries) => entries.is_empty(),
        Value::Object(entries) => entries.is_empty(),
        _ => false,
    };
    (!nothing).then_some(refusal)
}

fn in_flight(value: &Value) -> Option<Refusal> {
    if value.is_array() {
        return open(value, Refusal::PromptInFlight);
    }
    match serde_json::from_value::<PersistedInFlightState>(value.clone()) {
        Ok(state) => (!state.prompts.is_empty()).then_some(Refusal::PromptInFlight),
        Err(_) => Some(Refusal::SettingValue(
            keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX,
        )),
    }
}

fn fork(value: &Value) -> Option<Refusal> {
    match value.get("state").and_then(Value::as_str) {
        Some("staging") => Some(Refusal::ForkStaging),
        Some("pending" | "forked" | "discarded" | "refused") => None,
        _ => Some(Refusal::SettingValue(keys::SESSION_FORK_PREFIX)),
    }
}

fn context(value: &Value) -> Option<Refusal> {
    let delivery = value.get("delivery").filter(|delivery| !delivery.is_null());
    match delivery.map(|delivery| delivery.get("state").and_then(Value::as_str)) {
        None | Some(Some("accepted" | "failed" | "cancelled")) => None,
        Some(Some("preparing" | "unknown")) => Some(Refusal::ContextDelivery),
        Some(_) => Some(Refusal::SettingValue(keys::SESSION_CONTEXT_PREFIX)),
    }
}

fn transcript(value: &Value) -> Option<Refusal> {
    (value.as_str() != Some("moved")).then_some(Refusal::Transcript)
}

/// The session is read once more under the mark that this very move wrote.
fn mark(value: &Value) -> Option<Refusal> {
    let moving = value.get("state").and_then(Value::as_str) == Some("moving");
    (!moving).then_some(Refusal::Marked)
}

impl Shape {
    fn fits(self, value: &Value) -> bool {
        let text = |value: &Value, key: &str| value.get(key).is_some_and(Value::is_string);
        let only = |value: &Value, known: &[&str]| {
            let object = value.as_object();
            object.is_some_and(|object| object.keys().all(|key| known.contains(&key.as_str())))
        };
        let all = |fits: &dyn Fn(&Value) -> bool| {
            value
                .as_array()
                .is_some_and(|entries| entries.iter().all(fits))
        };
        match self {
            Self::Flag => value.is_boolean(),
            Self::PauseReason => value == crate::model::PAUSE_MAY_HAVE_BEEN_SENT,
            Self::Operation => value
                .as_str()
                .is_some_and(|operation| !operation.is_empty()),
            Self::Ids => all(&Value::is_string),
            Self::Receipts => all(&|entry| {
                entry.is_string()
                    || (only(entry, &["cmid", "at_ms"])
                        && text(entry, "cmid")
                        && entry["at_ms"].is_i64())
            }),
            // `explicit`, `row` and `cmid` named a held send in old releases.
            // The Hub moves such a request onto its row when it starts.
            Self::Wait => {
                only(
                    value,
                    &[
                        "reason",
                        "since_ms",
                        "retry_dispatch",
                        "retry_target",
                        "for_person",
                    ],
                ) && text(value, "reason")
                    && value["since_ms"].is_i64()
                    && value.get("retry_dispatch").is_none_or(Value::is_string)
                    && value.get("retry_target").is_none_or(Value::is_boolean)
                    && value.get("for_person").is_none_or(|kept| {
                        (kept.as_array()).is_some_and(|kept| kept.iter().all(Value::is_string))
                    })
            }
            Self::Restart => {
                only(value, &["cmid", "started", "held"])
                    && text(value, "cmid")
                    && value["started"].is_boolean()
                    && value["held"].is_boolean()
            }
        }
    }
}

/// Everything in the main Store that keeps this session there. Each reason
/// once, sorted.
#[must_use]
pub fn refusals(stored: &StoredSession) -> Vec<Refusal> {
    let mut found: BTreeSet<Refusal> = stored.open.iter().cloned().collect();
    let column = |name: &str| stored.columns.get(name).unwrap_or(&Value::Null);
    for name in stored.columns.keys() {
        if !COLUMNS.iter().any(|(known, _)| known == name) {
            found.insert(Refusal::Unreadable("sessions"));
        }
    }
    if !column("deleted_at_ms").is_null() {
        found.insert(Refusal::Deleted);
    }
    if column("system").as_i64() != Some(0) {
        found.insert(Refusal::System);
    }
    let providers = PROVIDERS;
    #[cfg(any(test, feature = "test-support"))]
    let providers = crate::store::session_export::rehearsal::allowed(stored).unwrap_or(providers);
    if stored.providers.is_empty() || staying(&stored.providers, providers).is_some() {
        found.insert(Refusal::Provider);
    }
    if !stored.settings.contains_key(TRANSCRIPT) {
        found.insert(Refusal::Transcript);
    }
    for (prefix, value) in &stored.settings {
        let Some((prefix, setting)) = SETTINGS.iter().find(|(known, _)| known == prefix) else {
            found.insert(Refusal::UnknownSetting(prefix.clone()));
            continue;
        };
        match setting {
            // A setting that was taken back.
            _ if value.is_null() && *prefix != TRANSCRIPT => {}
            Setting::Moves(shape) if !shape.fits(value) => {
                found.insert(Refusal::SettingValue(prefix));
            }
            Setting::Moves(_) | Setting::Stays => {}
            Setting::Settled(check) => found.extend(check(value)),
        }
    }
    if stored
        .transfers
        .iter()
        .any(|transfer| transfer.ended_at_ms.is_none())
    {
        found.insert(Refusal::DraftTransfer);
    }
    match (stored.queue(), stored.drafts()) {
        (Some(queue), Some(drafts)) => {
            let mut cmids = queue
                .iter()
                .chain(&drafts)
                .filter_map(|row| row.cmid.as_ref());
            if cmids.any(|cmid| is_tracked_notice_cmid(cmid)) {
                found.insert(Refusal::Notice);
            }
            if queue.iter().chain(&drafts).any(|row| guided(stored, row)) {
                found.insert(Refusal::Delegation);
            }
            if waits_for_agent(stored, &queue) {
                found.insert(Refusal::WaitsForAgent);
            }
        }
        _ => {
            found.insert(Refusal::Unreadable("queue"));
        }
    }
    found.into_iter().collect()
}

/// The row still has the retired guidance that was added for its first dispatch. The
/// Hub takes it off by the message ID, and an actor sends under another one.
fn guided(stored: &StoredSession, row: &QueuedMessage) -> bool {
    let claim = (stored
        .settings
        .get(keys::SESSION_SOL_DELEGATION_DELIVERY_PREFIX))
    .and_then(|delivery| delivery.get("claimed"));
    let of = |key: &str| claim.and_then(|claim| claim.get(key)?.as_str());
    let last = row.content.last().and_then(|block| block["text"].as_str());
    row.cmid.is_some() && row.cmid.as_deref() == of("cmid") && last.is_some() && last == of("text")
}

/// The first message of a continuation is still in the queue.
fn waits_for_agent(stored: &StoredSession, queue: &[QueuedMessage]) -> bool {
    let first = (stored.settings.get(keys::SESSION_CONTEXT_PREFIX))
        .and_then(|context| context.pointer("/injection/cmid")?.as_str());
    let continues = (stored.settings.get(keys::SESSION_CONTINUED_FROM_PREFIX))
        .is_some_and(|from| !from.is_null());
    let queued = |cmid| queue.iter().any(|row| row.cmid.as_deref() == Some(cmid));
    continues && first.is_some_and(queued)
}

/// How a prompt of the Hub's time ended. Nothing of it may look as if it were
/// still on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Ended,
    Returned,
    Parked,
}

impl End {
    const fn stage(self) -> Stage {
        match self {
            Self::Ended => Stage::Ended,
            Self::Returned => Stage::Returned,
            Self::Parked => Stage::Parked,
        }
    }
}

/// A prompt that left before the move.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub cmid: String,
    pub origin: DeliveryOrigin,
    pub sender: DeliveryOrigin,
    pub at_ms: i64,
    pub end: End,
}

/// Every ID that a client, or Matrix for it, could use a second time.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ids {
    /// In the order in which they left.
    pub left: Vec<Left>,
    /// Of messages that never left, or of which only the Hub knows.
    pub messages: BTreeSet<String>,
    /// Of commands to send now, and whether each still waits.
    pub requests: BTreeMap<String, bool>,
}

/// A row of the transcript that carries a message ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Echo {
    pub cmid: String,
    pub at_ms: i64,
}

/// The message IDs in a transcript of the ledger, oldest first.
///
/// # Errors
/// When the ledger cannot be read.
pub fn echoes(db: &Connection, session: &str) -> Result<Vec<Echo>> {
    let mut query = db.prepare(
        "SELECT cmid, min(created_at_ms) FROM core_transcript_rows
         WHERE session_id=? AND cmid IS NOT NULL GROUP BY cmid ORDER BY min(seq)",
    )?;
    let echoes = query.query_map([session], |row| {
        Ok(Echo {
            cmid: row.get(0)?,
            at_ms: row.get(1)?,
        })
    })?;
    Ok(echoes.collect::<rusqlite::Result<_>>()?)
}

/// Collect the IDs from every place that has some. `memory` are those that the
/// Hub would call a repeat now.
///
/// # Errors
/// When the queue or a setting cannot be read, which [`refusals`] names.
pub fn ids(stored: &StoredSession, echoes: &[Echo], memory: &BTreeSet<String>) -> Result<Ids> {
    let (Some(queue), Some(drafts)) = (stored.queue(), stored.drafts()) else {
        anyhow::bail!("the queue cannot be read");
    };
    let mut ids = Ids::default();
    let dispatched: BTreeSet<&str> = (stored.dispatches.iter())
        .map(|dispatch| dispatch.cmid.as_str())
        .collect();
    let echoed: BTreeSet<&str> = echoes.iter().map(|echo| echo.cmid.as_str()).collect();
    // From before dispatches were recorded.
    let unrecorded = echoes
        .iter()
        .filter(|echo| !dispatched.contains(echo.cmid.as_str()));
    let unknown = DeliveryOrigin::matrix("unrecorded");
    ids.left.extend(unrecorded.map(|echo| Left {
        cmid: echo.cmid.clone(),
        origin: unknown.clone(),
        sender: unknown.clone(),
        at_ms: echo.at_ms,
        end: End::Ended,
    }));
    let waits = |cmid: &str| {
        // The draft of a prompt that may have arrived does not free its ID.
        let recovery = |row: &&QueuedMessage| !row.id.starts_with("recovery-");
        let mut rows = queue.iter().chain(drafts.iter().filter(recovery));
        rows.any(|row| row.cmid.as_deref() == Some(cmid))
    };
    for dispatch in &stored.dispatches {
        let Dispatch {
            cmid,
            origin,
            sender,
            at_ms,
            retired,
            ..
        } = dispatch;
        let end = if *retired {
            End::Parked
        } else if waits(cmid) && !echoed.contains(cmid.as_str()) {
            End::Returned
        } else {
            End::Ended
        };
        ids.left.push(Left {
            cmid: cmid.clone(),
            origin: origin.clone(),
            sender: sender.clone(),
            at_ms: *at_ms,
            end,
        });
    }
    let rows = queue.iter().chain(&drafts);
    ids.messages.extend(rows.filter_map(|row| row.cmid.clone()));
    let setting = |prefix: &str| stored.settings.get(prefix).and_then(Value::as_array);
    let removed = setting(keys::SESSION_REMOVED_PROMPTS_PREFIX);
    let removed = removed.into_iter().flatten().filter_map(Value::as_str);
    ids.messages.extend(removed.map(str::to_owned));
    let left: BTreeSet<&str> = ids.left.iter().map(|left| left.cmid.as_str()).collect();
    let known = memory.iter().filter(|cmid| !left.contains(cmid.as_str()));
    ids.messages.extend(known.cloned());
    for entry in setting(keys::SESSION_HELD_SENDS_PREFIX)
        .into_iter()
        .flatten()
    {
        let command = entry
            .as_str()
            .or_else(|| entry.get("cmid").and_then(Value::as_str));
        ensure!(command.is_some(), "a receipt without its command");
        ids.requests
            .extend(command.map(|command| (command.to_owned(), false)));
    }
    let head = queue.first().and_then(|head| head.explicit.as_ref());
    if let Some(command) = head.and_then(|held| held.command.clone()) {
        // The receipt is written before the queue that ended the request, so a
        // command with a receipt has ended.
        ids.requests.entry(command).or_insert(true);
    }
    Ok(ids)
}

/// An origin as the rules of a session write it.
#[must_use]
pub fn origin(from: &DeliveryOrigin) -> Value {
    match from {
        DeliveryOrigin::Owner => json!({"actor": "owner"}),
        DeliveryOrigin::Automation => json!({"actor": "automation"}),
        DeliveryOrigin::Peer { from_session } => {
            json!({"actor": "peer", "from_session": from_session})
        }
        inside => json!({"actor": "controller", "source": inside.matrix_source()}),
    }
}

/// Write the IDs in the commit that gives the session to its actor. Those of an
/// earlier move are the same or fewer, so they are written anew.
///
/// # Errors
/// When a row cannot be written.
pub fn write_ids(
    tx: &CoreTx<'_, SessionTables>,
    session: &str,
    ids: &Ids,
    at_ms: i64,
) -> Result<()> {
    // A Clear since the last move may have taken the only other trace of an ID.
    tx.execute(
        "INSERT INTO core_session_commands
         SELECT DISTINCT session_id, 'message', cmid, 'done', ?3 FROM core_session_prompts
         WHERE session_id=?1 AND generation=?2 AND stage<>'returned'
         ON CONFLICT DO NOTHING",
        params![session, HUB, at_ms],
    )?;
    tx.execute(
        "UPDATE core_session_commands SET state='done' WHERE session_id=? AND state='waiting'",
        [session],
    )?;
    tx.execute(
        "DELETE FROM core_session_prompts WHERE session_id=? AND generation=?",
        params![session, HUB],
    )?;
    for (left, epoch) in ids.left.iter().zip(1..) {
        let key = PromptKey {
            session,
            generation: HUB,
            epoch,
        };
        let effect_id = format!("session/{session}/hub/{epoch}");
        let prompt = NewPrompt {
            item: &left.cmid,
            cmid: Some(&left.cmid),
            origin: &origin(&left.origin).to_string(),
            sender: &origin(&left.sender).to_string(),
            effect_id: &effect_id,
        };
        rows::prompt_leaves(tx, key, &prompt, left.at_ms)?;
        rows::set_prompt(tx, key, left.end.stage(), None, left.at_ms)?;
    }
    for id in &ids.messages {
        rows::set_command(tx, session, ClientId::Message(id), false, at_ms)?;
    }
    for (id, waiting) in &ids.requests {
        rows::set_command(tx, session, ClientId::Request(id), *waiting, at_ms)?;
    }
    Ok(())
}

/// Write the answers that the session gave to moves of its drafts.
///
/// # Errors
/// When one has not ended, or a row cannot be written.
pub fn write_transfers(
    tx: &CoreTx<'_, SessionTables>,
    session: &str,
    transfers: &[Transfer],
) -> Result<()> {
    let known: BTreeMap<String, String> = read_transfers(tx, session)?.into_iter().collect();
    for transfer in transfers {
        ensure!(transfer.ended_at_ms.is_some(), "a transfer is open");
        match known.get(&transfer.id) {
            // From an earlier move.
            Some(record) => ensure!(*record == transfer.record, "two answers to one transfer"),
            None => rows::set_transfer(tx, session, &transfer.id, &transfer.record, true)?,
        }
    }
    Ok(())
}

fn read_transfers(db: &Connection, session: &str) -> Result<Vec<(String, String)>> {
    let mut query = db.prepare(
        "SELECT transfer_id, record FROM core_session_transfers
         WHERE session_id=? ORDER BY transfer_id",
    )?;
    let found = query.query_map([session], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

/// Compare what [`write_ids`] and [`write_transfers`] stored with what they
/// were given. An ID of an earlier move may be there beside them.
///
/// # Errors
/// With the first kind of row that differs, without its content.
pub fn check_written(
    db: &Connection,
    session: &str,
    ids: &Ids,
    transfers: &[Transfer],
) -> Result<()> {
    let mut query = db.prepare(
        "SELECT cmid, origin, sender, stage, left_at_ms FROM core_session_prompts
         WHERE session_id=? AND generation=? ORDER BY epoch",
    )?;
    let found = query.query_map(params![session, HUB], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
        ))
    })?;
    let found: Vec<(String, String, String, String, i64)> =
        found.collect::<rusqlite::Result<_>>()?;
    let expected = ids.left.iter().map(|left| {
        let stage = match left.end {
            End::Ended => "ended",
            End::Returned => "returned",
            End::Parked => "parked",
        };
        (
            left.cmid.clone(),
            origin(&left.origin).to_string(),
            origin(&left.sender).to_string(),
            stage.to_owned(),
            left.at_ms,
        )
    });
    ensure!(expected.eq(found), "the prompts that left differ");
    for id in &ids.messages {
        let known = rows::command(db, session, ClientId::Message(id))?;
        ensure!(known.is_some(), "a message ID is missing");
    }
    for (id, waiting) in &ids.requests {
        let known = rows::command(db, session, ClientId::Request(id))?;
        ensure!(known == Some(*waiting), "the ID of a command differs");
    }
    let stored: BTreeMap<String, String> = read_transfers(db, session)?.into_iter().collect();
    ensure!(
        transfers
            .iter()
            .all(|transfer| stored.get(&transfer.id) == Some(&transfer.record)),
        "the transfers of drafts differ"
    );
    Ok(())
}
