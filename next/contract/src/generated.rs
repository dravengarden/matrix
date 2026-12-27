// Generated from contract.tsp. Do not edit.
fn present<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorInput {
    pub now_ms: Number,
    pub input_id: Id,
    pub state: Data,
    pub input: Input,
}

pub type Actors = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerPermission {
    pub tag: AnswerPermissionTag,
    pub attempt: Attempt,
    pub answer_id: Id,
    pub request_id: Id,
    pub option_id: Id,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AnswerPermissionTag {
    #[serde(rename = "answer_permission")]
    AnswerPermission,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    pub attempt_id: Id,
    pub session: Id,
    pub epoch: Number,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Commit {
    #[serde(rename = "committed")]
    Committed,
    #[serde(rename = "already_applied")]
    AlreadyApplied,
    #[serde(rename = "stale")]
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub state: Data,
    pub command: ActorInput,
    pub effects: Effects,
}

pub type Data = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub effect_id: Id,
    pub kind: Id,
    pub class: EffectClass,
    pub payload: Data,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EffectClass {
    #[serde(rename = "repeatable")]
    Repeatable,
    #[serde(rename = "lookup")]
    Lookup,
    #[serde(rename = "never_repeat")]
    NeverRepeat,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectResult {
    pub tag: EffectResultTag,
    pub attempt_id: Id,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EffectResultTag {
    #[serde(rename = "effect_result")]
    EffectResult,
}

pub type Effects = Vec<Effect>;

pub type Events = Vec<WorkerEvent>;

pub type Id = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Input {
    Message(Message),
    WorkerEvent(WorkerEvent),
    EffectResult(EffectResult),
    Timer(Timer),
}

pub type Log = Vec<Data>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: Id,
    pub version: Id,
    pub actors: Actors,
    pub contract_version: Id,
    pub requested_rights: Rights,
    pub settings_schema: Data,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub machine_program: Option<Id>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub tag: MessageTag,
    pub payload: Data,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MessageTag {
    #[serde(rename = "message")]
    Message,
}

pub type Messages = Vec<Outgoing>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotWritten {
    pub tag: NotWrittenTag,
    pub proof: Id,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NotWrittenTag {
    #[serde(rename = "not_written")]
    NotWritten,
}

pub type Number = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Outcome {
    Written(Written),
    NotWritten(NotWritten),
    Unknown(Unknown),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outgoing {
    pub actor: Id,
    pub input_id: Id,
    pub input: Input,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub cursor: Data,
    pub events: Events,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub state: Data,
    pub log: Log,
    pub messages: Messages,
    pub timers: Timers,
    pub effects: Effects,
}

pub type Rights = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub due_ms: Number,
    pub timer: Timer,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timer {
    pub tag: TimerTag,
    pub timer_id: Id,
    pub payload: Data,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TimerTag {
    #[serde(rename = "timer")]
    Timer,
}

pub type Timers = Vec<Schedule>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub actor: Id,
    pub input_id: Id,
    pub source_pos: Number,
    pub expected_rev: Number,
    pub proposal: Proposal,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unknown {
    pub tag: UnknownTag,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum UnknownTag {
    #[serde(rename = "unknown")]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerEvent {
    pub tag: WorkerEventTag,
    pub payload: Data,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WorkerEventTag {
    #[serde(rename = "worker_event")]
    WorkerEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Written {
    pub tag: WrittenTag,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WrittenTag {
    #[serde(rename = "written")]
    Written,
}
