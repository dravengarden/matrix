//! Values exchanged with the owner of delivery history. These live outside
//! the session snapshot. A source class describes provenance only.

use super::{
    proof::{self, About, Known, Proof, Said, Source},
    work::NoticeSource,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Producer {
    Person,
    FirstPrompt,
    Queued,
    ScheduledDraft,
    Wakeup,
    Transfer,
    Handover,
    Child,
    SupervisedWake,
    SupervisedFollowUp,
    Steer,
    Interrupt,
    WrapUp,
    SideQuestion,
    WidgetClick,
    Peer,
    Automation,
    Notice(NoticeSource),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Waiting,
    Checking,
    Kept,
    Confirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Denial {
    Closed,
    UnsupportedProducer,
    NoticeMismatch,
    Unauthorized,
    StaleOwner,
    StaleRevision,
    Unavailable,
    InexactTarget,
    UnsupportedBinding,
    UnsupportedRelease,
    Held,
    ChangedInput,
    InvalidPage,
}

/// Stable across ownership transfers. A version identifies the particular text.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Item {
    pub session: String,
    pub incarnation: String,
    pub id: String,
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Body {
    pub text: String,
    pub blocks: Vec<serde_json::Value>,
    pub pins: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub machine: String,
    pub worker: String,
    pub epoch: u64,
    pub turn: Option<String>,
}

/// Only values supplied by the caller, before resolution. Compare every field
/// on replay, including any explicit target and pins. Never fill absent values
/// from current bindings or storage. Keep the resolved worker on Attempt and
/// server-assigned pins on the retained body, outside this comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Input {
    pub producer: Producer,
    pub source: Option<Item>,
    pub message_id: Option<String>,
    pub target: Option<Target>,
    pub body: Body,
}

/// The immutable answer to admission. Later observations belong to the history row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub owner: String,
    pub item: Item,
    pub operation: String,
    pub input: Input,
    pub accepted_revision: u64,
}

impl Receipt {
    /// Called after lookup by owner, session incarnation and operation.
    ///
    /// # Errors
    /// A changed request cannot reuse a receipt.
    pub fn replay(&self, input: &Input) -> Result<&Self, Denial> {
        if &self.input != input {
            return Err(Denial::ChangedInput);
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub item: Item,
    pub number: u32,
    pub command_id: String,
    pub effect_id: String,
    pub owner_generation: u64,
    pub actor_epoch: u64,
    pub target: Target,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Acceptance {
    New(Receipt),
    Repeated(Receipt),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Park {
    /// Compare against the current item revision in the owner's transaction.
    pub expected_revision: u64,
    pub item: Item,
    pub reason: String,
    pub due_ms: Option<i64>,
    /// Absolute count. A lower value must be refused.
    pub charged: u32,
}

/// Both queue and transport compare against the current committed attempt.
/// Construction requires an exact turn. Never fall back to a session cancel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactStop(Attempt);

impl ExactStop {
    /// # Errors
    /// Refuse incomplete command, worker or turn coordinates.
    pub fn new(attempt: Attempt) -> Result<Self, Denial> {
        if attempt.command_id.is_empty()
            || attempt.target.machine.is_empty()
            || attempt.target.worker.is_empty()
            || attempt.target.turn.as_deref().is_none_or(str::is_empty)
        {
            return Err(Denial::InexactTarget);
        }
        Ok(Self(attempt))
    }

    #[must_use]
    pub fn matches(&self, current: &Attempt) -> bool {
        &self.0 == current
    }

    #[must_use]
    pub fn attempt(&self) -> &Attempt {
        &self.0
    }
}

/// Observed connection identity, supplied by trusted transport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speaker {
    BeforeWrite,
    Machine {
        machine: String,
    },
    Worker {
        machine: String,
        worker: String,
        epoch: u64,
    },
    Unattributed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Observation {
    ReportedUnused,
    Refused,
    /// An acknowledgement of this command from any worker bars another send.
    /// It cannot establish a full echo or authorize retirement.
    Acknowledged,
    WorkerSettled,
    FullEcho,
    Silence,
}

/// No caller supplies a verdict, current binding, or prior knowledge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub command_id: String,
    pub speaker: Speaker,
    pub observation: Observation,
}

impl Attempt {
    /// The owner loads this attempt and its committed facts in one decision.
    #[must_use]
    pub fn assess(&self, report: &Report, known: Known) -> Proof {
        let about = if report.command_id.is_empty() {
            About::Unknown
        } else if report.command_id == self.command_id {
            About::Current
        } else {
            About::Another
        };
        let target = &self.target;
        let source = match &report.speaker {
            Speaker::BeforeWrite => Source::BeforeWrite,
            Speaker::Machine { machine } if machine == &target.machine => Source::Machine,
            Speaker::Worker {
                machine,
                worker,
                epoch,
            } if machine == &target.machine
                && worker == &target.worker
                && *epoch == target.epoch =>
            {
                Source::ItsWorker
            }
            Speaker::Worker { .. } => Source::OtherWorker,
            Speaker::Unattributed | Speaker::Machine { .. } => Source::Unattributed,
        };
        let said = match report.observation {
            Observation::ReportedUnused => Said::NotUsed,
            Observation::Refused => Said::Refused,
            Observation::Acknowledged | Observation::FullEcho => Said::Used,
            Observation::WorkerSettled | Observation::Silence => Said::Nothing,
        };
        proof::prove(about, source, said, known)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    pub attempt: Attempt,
    pub report: Report,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wording {
    Original(Body),
    Reconstructed(Body),
    MissingAttachments { body: Body, missing: Vec<String> },
    Missing,
    Unreadable { reference: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub item: Item,
    pub accepted_ms: i64,
    pub source: Option<Item>,
    pub message_id: Option<String>,
    pub target: Option<Target>,
    pub operation: Option<String>,
    pub producer: Producer,
    pub wording: Wording,
    pub view: View,
    pub reason: String,
    pub revision: u64,
    pub due_ms: Option<i64>,
    pub charged: u32,
    pub evidence: Vec<Evidence>,
    pub related: Vec<Item>,
    pub transcript: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyToDraft {
    pub original: Item,
    pub expected_revision: u64,
}

/// Shared example available to consumers that compile these rules by path.
pub mod example {
    use super::{Body, Input, Item, Producer, Receipt};

    #[must_use]
    pub fn receipt() -> Receipt {
        Receipt {
            owner: "o1".into(),
            item: Item {
                session: "s1".into(),
                incarnation: "i1".into(),
                id: "item1".into(),
                version: 1,
            },
            operation: "op1".into(),
            input: Input {
                producer: Producer::Person,
                source: None,
                message_id: Some("m1".into()),
                target: None,
                body: Body {
                    text: "first\nsecond ".into(),
                    blocks: vec![serde_json::json!({"type":"text","text":"first\nsecond "})],
                    pins: vec!["object1".into()],
                },
            },
            accepted_revision: 7,
        }
    }

    #[test]
    fn receipt_preserves_original_and_rejects_changed_input() {
        let original = receipt();
        let bytes = serde_json::to_vec(&original).unwrap();
        let read: Receipt = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(read.replay(&original.input), Ok(&original));
        let mut edited = original.input.clone();
        edited.body.pins.clear();
        assert_eq!(read.replay(&edited), Err(super::Denial::ChangedInput));
    }
}
