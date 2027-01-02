//! Read models supplied by the owners. The link has no persistent state.
use super::Error;
use actor_contract::{Attempt, Outcome};
use machine_wire::{StartSession, WorkerSnapshot};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Action {
    Wrap {
        worker: String,
        turn: String,
    },
    Aside {
        // Used only by the original writer. A reopened target never
        // sends a question, nor needs the private panel transcript.
        #[serde(skip)]
        history: Vec<machine_wire::SideExchange>,
        worker: String,
        question: String,
    },
    Start,
    Prompt(Prompt),
    Steer {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        checkpoint: bool,
        worker: String,
        turn: String,
        text: String,
    },
    Cancel,
    Hibernate,
    StopSession,
    Permission {
        answer: String,
        request: String,
        option: String,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub attempt: Attempt,
    pub action: Action,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub account: String,
    pub epoch: u64,
    pub worker: Option<String>,
    #[serde(with = "kept")]
    pub launch: StartSession,
}

/// The release before does not know a reading child, and one row that it cannot
/// read stops it. So the ledger names it a picture child of schema 2. There it
/// takes no start and no prompt, because its round names no release.
mod kept {
    use super::{Deserialize, Serialize, StartSession};
    use machine_wire::execution::{ImageProfile, LaunchBinding};
    use serde::{Deserializer, Serializer};
    const READS: u16 = 2;
    pub fn serialize<S: Serializer>(launch: &StartSession, to: S) -> Result<S::Ok, S::Error> {
        let mut launch = std::borrow::Cow::Borrowed(launch);
        if let Some(LaunchBinding::Image(child)) = launch.execution_binding.as_deref()
            && child.profile == ImageProfile::ReadOnlyV1
        {
            let mut child = child.clone();
            (child.schema, child.profile) = (READS, ImageProfile::ImageV1);
            launch.to_mut().execution_binding = Some(Box::new(LaunchBinding::Image(child)));
        }
        launch.serialize(to)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<StartSession, D::Error> {
        let mut launch = StartSession::deserialize(from)?;
        if let Some(LaunchBinding::Image(child)) = launch.execution_binding.as_deref_mut()
            && child.schema == READS
        {
            (child.schema, child.profile) = (1, ImageProfile::ReadOnlyV1);
        }
        Ok(launch)
    }
}

#[derive(Clone)]
pub struct Receipt {
    pub request: Request,
    pub worker: Option<String>,
    pub outcome: Outcome,
    pub reviewed: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub binding: Session,
    /// A reconnect can still list the worker that preceded this start.
    #[serde(default)]
    pub previous_worker: Option<String>,
    /// Only a matching snapshot can re-establish this session's route.
    #[serde(default)]
    pub worker_fault: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worker_limit: bool,
    /// An exited snapshot can still have a replay tail. Never route writes to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) retired_through: Option<u64>,
    /// A snapshot lost this route. Only positive exit evidence releases the worker.
    #[serde(default)]
    pub unreachable: bool,
    /// Observed provider identity, kept separate from the immutable launch.
    #[serde(default)]
    pub(crate) native: Option<String>,
    #[serde(default)]
    pub(crate) materialized: bool,
    #[serde(default)]
    pub(crate) conversation: bool,
    /// Private diagnostic for the current launch. Never evidence of delivery.
    #[serde(default)]
    pub start_failure: Option<(String, String)>,
    /// Last authenticated snapshot, including subsequent event updates.
    #[serde(default)]
    pub end_refusal: Option<String>,
    #[serde(default)]
    pub uncertain_effect: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncertain_sequence: Option<u64>,
    /// The exact End action and effect sequence authorized by the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drain_ack: Option<(String, u64)>,
    pub position: u64,
    pub turn: Option<String>,
    // Only fresh controls on the authenticated line establish this capability.
    #[serde(skip)]
    pub steer_turn: Option<String>,
    #[serde(skip)]
    pub checkpoint: bool,
    #[serde(skip)]
    pub wrap_turn: Option<String>,
    pub permissions: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub crashed: bool,
    pub exited: bool,
    pub held: bool,
    pub ready: Option<u64>,
}

impl View {
    pub fn new(session: Session) -> Result<Self, Error> {
        let id = &session.launch.session_id;
        if session.account.is_empty()
            || !id.starts_with("n-")
            || id.len() <= 2
            || session
                .worker
                .as_ref()
                .is_some_and(|w| w.is_empty() || w == &format!("broker-{id}"))
            || session.launch.provider.is_empty()
            || session.launch.provider_version.is_empty()
            || session.launch.provider_generation_digest.is_empty()
            || session.launch.generation.is_empty()
        {
            return Err(Error::Protocol);
        }

        Ok(Self {
            native: session.launch.agent_session_id.clone(),
            materialized: session.launch.agent_session_id.is_some(),
            conversation: session.launch.agent_session_id.is_some(),
            binding: session,
            previous_worker: None,
            worker_fault: false,
            worker_limit: false,
            retired_through: None,
            unreachable: false,
            start_failure: None,
            end_refusal: None,
            uncertain_effect: false,
            position: 0,
            turn: None,
            steer_turn: None,
            checkpoint: false,
            wrap_turn: None,
            permissions: BTreeSet::new(),
            crashed: false,
            uncertain_sequence: None,
            drain_ack: None,
            exited: false,
            held: false,
            ready: None,
        })
    }
    /// For a start without a known worker, never send an unqualified
    /// Hibernate. The broker checks absence before comparing epochs. This
    /// local marker cannot match a real worker or authorize its termination.
    pub fn end_epoch(&self) -> String {
        self.binding
            .worker
            .clone()
            .unwrap_or_else(|| format!("unbound-start-{}", self.binding.epoch))
    }
    /// What the provider named, also if it never said that it stored it.
    pub fn conversation_id(&self) -> Option<&str> {
        self.native.as_deref().filter(|id| !id.trim().is_empty())
    }
    /// The conversation a later worker can continue or copy.
    pub fn thread_id(&self) -> Option<&str> {
        self.native
            .as_deref()
            .filter(|id| self.materialized && !id.trim().is_empty())
    }
    pub fn missing_conversation(&self) -> bool {
        self.conversation
            && (!self.materialized || self.native.as_ref().is_none_or(|id| id.trim().is_empty()))
    }

    /// The next launch starts a new conversation. Only for an ended worker.
    pub fn forget(&mut self) {
        self.native = None;
        self.materialized = false;
        self.conversation = false;
    }

    pub(crate) fn thread(&mut self, id: &str, materialized: bool) {
        if self.native.as_deref() != Some(id) {
            self.native = Some(id.to_owned());
            self.materialized = false;
        }
        self.materialized |= materialized;
        self.conversation |= materialized;
    }

    pub(crate) fn observe_controls(&mut self, s: &WorkerSnapshot, ended: bool) {
        self.steer_turn = s.current_turn_id.clone().filter(|_| {
            s.supports_current_turn
                && crate::wire::takes_more(s)
                && !s.native_cycle_active
                && matches!(
                    s.state,
                    machine_wire::WorkerState::Busy | machine_wire::WorkerState::Running
                )
        });
        self.checkpoint = self.steer_turn.is_some()
            && s.delivery_controls.version > 0
            && s.delivery_controls.next_checkpoint;
        self.wrap_turn = s.current_turn_id.clone().filter(|_| {
            s.wrap_up_steering
                && !s.supports_current_turn
                && crate::wire::takes_more(s)
                && !s.native_cycle_active
                && matches!(
                    s.state,
                    machine_wire::WorkerState::Busy | machine_wire::WorkerState::Running
                )
        });
        self.crashed = s.state == machine_wire::WorkerState::Crashed;
        self.uncertain_sequence = s.uncertain_effect.as_ref().map(|x| x.sequence.max(1));
        if self.drain_ack.as_ref().map(|(_, n)| *n) != self.uncertain_sequence {
            self.drain_ack = None;
        }
        self.uncertain_effect = s.uncertain_effect.is_some();
        let pins = if s.reports_worker_pins {
            s.worker_pinned_background_tasks
        } else {
            s.background_tasks
        };
        self.end_refusal = if s.state == machine_wire::WorkerState::Starting {
            Some("session is starting")
        } else if !ended && !s.pending_permissions.is_empty() {
            Some("session is waiting for a permission decision")
        } else if pins != Some(0) {
            Some("session has background work in progress")
        } else if s.pending_prompt_count > 0 {
            Some("session has queued prompts")
        } else if s.native_cycle_active || s.native_cycle_id.is_some() {
            Some("session is busy")
        } else {
            None
        }
        .map(str::to_owned);
    }

    pub fn cursor(&self) -> u64 {
        self.position
    }
    pub fn accepts(&self, s: &WorkerSnapshot) -> bool {
        self.binding.worker.as_ref() == Some(&s.worker_epoch) && self.matches_launch(s)
    }
    /// A worker that just reattached is listed before it reports its state.
    /// Behind the stored cursor that entry proves only that a process exists.
    pub fn outruns(&self, s: &WorkerSnapshot) -> bool {
        self.binding.worker.as_ref() == Some(&s.worker_epoch)
            && crate::wire::live(s)
            && s.last_runtime_seq < self.cursor()
    }
    /// Broker crash placeholders carry the launch but no real worker epoch.
    pub fn matches_launch(&self, s: &WorkerSnapshot) -> bool {
        s.session_id == self.binding.launch.session_id
            && s.agent_no == self.binding.launch.agent_no
            && s.generation == self.binding.launch.generation
            && s.launch.as_ref().is_some_and(|l| {
                // The worker declares the behavior of its installed generation.
                // The digest already pins it. A start never sets this field.
                let mut l = l.clone();
                l.provider_behavior
                    .clone_from(&self.binding.launch.provider_behavior);
                // Only the start names it. The ledger of the session keeps it.
                l.native_fork = None;
                // The resident writes the extension descriptor separately.
                // The worker omits it from its launch snapshot. Retain the
                // ledger grant and reject any contradictory declaration.
                if l.extensions.is_none() {
                    l.extensions.clone_from(&self.binding.launch.extensions);
                }
                l == self.binding.launch
            })
    }
    pub fn turn(&self) -> Option<&str> {
        self.turn.as_deref()
    }
    pub fn requested(&self, id: &str) -> bool {
        self.permissions.contains(id)
    }
}

/// ACP IDs may contain JSON quotes. The Pack and HTTP boundary take tokens.
/// Reserve the prefix even for token-shaped worker IDs, so a literal ID
/// cannot impersonate the reference for another pending question.
pub fn question_key(raw: &str) -> String {
    use sha2::{Digest, Sha256};
    if !raw.starts_with("acp-")
        && raw.len() <= 128
        && raw
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
    {
        raw.to_owned()
    } else {
        format!("acp-{:x}", Sha256::digest(raw.as_bytes()))
    }
}

// Keep the original serialized string for every text-only receipt.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Prompt {
    Goal {
        text: String,
        goal: machine_wire::DelegationGoal,
    },
    Text(String),
    Attached {
        text: String,
        blocks: Vec<serde_json::Value>,
    },
}
impl From<&str> for Prompt {
    fn from(text: &str) -> Self {
        Self::Text(text.into())
    }
}
impl From<String> for Prompt {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}
impl std::ops::Deref for Prompt {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            Self::Text(t) | Self::Goal { text: t, .. } | Self::Attached { text: t, .. } => t,
        }
    }
}
impl PartialEq<str> for Prompt {
    fn eq(&self, s: &str) -> bool {
        matches!(self,Self::Text(t) if t==s)
    }
}
impl Prompt {
    pub fn new(text: String, blocks: Vec<serde_json::Value>) -> Self {
        if blocks.is_empty() {
            Self::Text(text)
        } else {
            Self::Attached { text, blocks }
        }
    }
    // Match the composer: inline images appear between their text
    // segments. Other attachments precede unmarked text.
    pub fn content(&self) -> Vec<serde_json::Value> {
        if let Self::Goal { text, goal } = self {
            return vec![
                serde_json::json!({"type":"text","text":text,"_meta":{"cowboyDelegationGoal":goal}}),
            ];
        }
        let Self::Attached { text, blocks } = self else {
            return vec![serde_json::json!({"type":"text","text":&**self})];
        };
        let mut result = Vec::new();
        let mut rest = text.as_str();
        let mut search = rest;
        let mut parts = blocks.iter();
        while let Some((_, label)) = search.split_once("![") {
            let Some((_, suffix)) = label.split_once(']') else {
                break;
            };
            search = suffix;
            let Some(id) = suffix
                .strip_prefix("(matrix-att:")
                .or_else(|| suffix.strip_prefix("(cowboy-att:"))
            else {
                continue;
            };
            let Some((key, tail)) = id.split_once(')') else {
                break;
            };
            if key.is_empty() {
                continue;
            }
            let Some(part) = parts.next() else { break };
            let before = &rest[..rest.len() - label.len() - 2];
            if !before.trim().is_empty() {
                result.push(serde_json::json!({"type":"text","text":before}));
            }
            result.push(part.clone());
            rest = tail;
            search = tail;
        }
        if result.is_empty() {
            result.extend(blocks.iter().cloned());
            if !rest.is_empty() {
                result.push(serde_json::json!({"type":"text","text":rest}));
            }
        } else {
            if !rest.trim().is_empty() {
                result.push(serde_json::json!({"type":"text","text":rest}));
            }
            result.extend(parts.cloned());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::Prompt;
    /// Release 42 reads only these words, and the same launch comes back.
    #[test]
    fn a_reading_child_is_kept_in_words_of_the_release_before() {
        use machine_wire::execution::{ImageChild, ImageProfile, LaunchBinding};
        for (profile, schema) in [(ImageProfile::ReadOnlyV1, 2), (ImageProfile::ImageV1, 1)] {
            let child = ImageChild {
                schema: 1,
                phase: "managed_child".into(),
                session_id: "n-c-a".into(),
                parent_session_id: "n-a".into(),
                machine_id: "one".into(),
                workspace_id: "w".into(),
                cwd: "/managed/n-c-a/workspace".into(),
                profile,
            };
            let session = super::Session {
                account: "one".into(),
                epoch: 1,
                worker: None,
                launch: machine_wire::StartSession {
                    execution_binding: Some(Box::new(LaunchBinding::Image(child))),
                    ..Default::default()
                },
            };
            let kept = serde_json::to_value(&session).unwrap();
            let words = &kept["launch"]["execution_binding"];
            assert_eq!(words["schema"], schema);
            assert_eq!(words["profile"], "image_v1");
            assert!(serde_json::from_value::<super::Session>(kept).unwrap() == session);
        }
    }

    #[test]
    fn inline_order() {
        use serde_json::json;
        let image = json!({"type":"image"});
        let file = json!({"type":"resource"});
        let p = Prompt::new(
            "before![photo](matrix-att:one)after".into(),
            vec![image.clone(), file.clone()],
        );
        assert_eq!(
            p.content(),
            vec![
                json!({"type":"text","text":"before"}),
                image,
                json!({"type":"text","text":"after"}),
                file
            ]
        );
    }
    #[test]
    fn quoted_and_literal_requests_cannot_alias() {
        use super::question_key;
        let key = question_key(r#""ask""#);
        assert_ne!(key, question_key("ask"));
        assert_ne!(key, question_key(&key));
    }
}
