// Generated from contract.tsp. Do not edit.
// Derived struct decoders also accept positional arrays. Require a map on the wire.
fn object<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<T, D::Error> {
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: serde::Deserialize<'de>> serde::de::Visitor<'de> for Object<T> {
        type Value = T;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Object(std::marker::PhantomData))
}

fn present<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub(crate) fn valid_json(value: &serde_json::Value, depth: usize) -> bool {
    depth <= 32
        && match value {
            serde_json::Value::Array(a) => a.iter().all(|v| valid_json(v, depth + 1)),
            serde_json::Value::Object(o) => o.values().all(|v| valid_json(v, depth + 1)),
            serde_json::Value::Number(n) => {
                n.as_f64().is_some_and(|v| v.abs() <= 9007199254740991.0)
            }
            _ => true,
        }
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Accepted {
    pub tag: AcceptedTag,
    pub session: Id,
    pub operation: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<Start>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopping: Option<Detail>,
}
impl<'de> serde::Deserialize<'de> for Accepted {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: AcceptedTag,
            session: Id,
            operation: Id,
            #[serde(default, deserialize_with = "present")]
            start: Option<Start>,
            #[serde(default, deserialize_with = "present")]
            stopping: Option<Detail>,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Accepted.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Accepted.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }

        for value in wire.stopping.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Accepted.stopping: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            operation: wire.operation,
            start: wire.start,
            stopping: wire.stopping,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum AcceptedTag {
    #[serde(rename = "accepted")]
    Accepted,
}
impl TryFrom<String> for AcceptedTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "accepted" => Ok(Self::Accepted),
            _ => Err(format!("expected AcceptedTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Activity {
    #[serde(rename = "idle")]
    Idle,
    #[serde(rename = "busy")]
    Busy,
    #[serde(rename = "starting")]
    Starting,
    #[serde(rename = "stopping")]
    Stopping,
}
impl TryFrom<String> for Activity {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "idle" => Ok(Self::Idle),
            "busy" => Ok(Self::Busy),
            "starting" => Ok(Self::Starting),
            "stopping" => Ok(Self::Stopping),
            _ => Err(format!("expected Activity, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Again {
    #[serde(rename = "offered")]
    Offered,
    #[serde(rename = "held")]
    Held,
    #[serde(rename = "going")]
    Going,
}
impl TryFrom<String> for Again {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "offered" => Ok(Self::Offered),
            "held" => Ok(Self::Held),
            "going" => Ok(Self::Going),
            _ => Err(format!("expected Again, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AgentRef {
    pub id: Id,
    pub revision: Count,
}
impl<'de> serde::Deserialize<'de> for AgentRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            revision: Count,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AgentRef.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "AgentRef.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        Ok(Self {
            id: wire.id,
            revision: wire.revision,
        })
    }
}

pub type AnswerInput = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Approval {
    pub tag: ApprovalTag,
    pub epoch: Count,
    pub sequence: Count,
    pub request: Id,
    pub question: Body,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<Detail>,
    pub options: Options,
}
impl<'de> serde::Deserialize<'de> for Approval {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ApprovalTag,
            epoch: Count,
            sequence: Count,
            request: Id,
            question: Body,
            #[serde(default, deserialize_with = "present")]
            reference: Option<Detail>,
            options: Options,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "Approval.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        if !(0..=9007199254740991).contains(&wire.sequence) {
            return Err(serde::de::Error::custom(format!(
                "Approval.sequence: expected 0..=9007199254740991, got {:?}",
                wire.sequence
            )));
        }
        if wire.request.len() > 128
            || !wire.request.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Approval.request: expected Id token up to 128, got {:?}",
                wire.request
            )));
        }
        if wire.question.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "Approval.question: expected length <= 8192, got {:?}",
                wire.question.chars().count()
            )));
        }
        for value in wire.reference.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Approval.reference: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        if wire.options.len() > 16 {
            return Err(serde::de::Error::custom(format!(
                "Approval.options: expected length <= 16, got {:?}",
                wire.options.len()
            )));
        }
        for item in &wire.options {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Approval.options[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            epoch: wire.epoch,
            sequence: wire.sequence,
            request: wire.request,
            question: wire.question,
            reference: wire.reference,
            options: wire.options,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ApprovalTag {
    #[serde(rename = "approval")]
    Approval,
}
impl TryFrom<String> for ApprovalTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "approval" => Ok(Self::Approval),
            _ => Err(format!("expected ApprovalTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Approve {
    pub tag: ApproveTag,
    pub operation: Id,
    pub session: Id,
    pub epoch: Count,
    pub sequence: Count,
    pub request: Id,
    pub option: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<AnswerInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for Approve {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ApproveTag,
            operation: Id,
            session: Id,
            epoch: Count,
            sequence: Count,
            request: Id,
            option: Id,
            #[serde(default, deserialize_with = "present")]
            answer: Option<AnswerInput>,
            #[serde(default, deserialize_with = "present")]
            position: Option<Count>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Approve.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Approve.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "Approve.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        if !(0..=9007199254740991).contains(&wire.sequence) {
            return Err(serde::de::Error::custom(format!(
                "Approve.sequence: expected 0..=9007199254740991, got {:?}",
                wire.sequence
            )));
        }
        if wire.request.len() > 128
            || !wire.request.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Approve.request: expected Id token up to 128, got {:?}",
                wire.request
            )));
        }
        if wire.option.len() > 128
            || !wire.option.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.option.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Approve.option: expected Id token up to 128, got {:?}",
                wire.option
            )));
        }
        for value in wire.answer.as_slice() {
            if value.chars().count() > 65536 {
                return Err(serde::de::Error::custom(format!(
                    "Approve.answer: expected length <= 65536, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.position.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Approve.position: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            epoch: wire.epoch,
            sequence: wire.sequence,
            request: wire.request,
            option: wire.option,
            answer: wire.answer,
            position: wire.position,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ApproveTag {
    #[serde(rename = "approve")]
    Approve,
}
impl TryFrom<String> for ApproveTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "approve" => Ok(Self::Approve),
            _ => Err(format!("expected ApproveTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum AskDecision {
    #[serde(rename = "once")]
    Once,
    #[serde(rename = "decline")]
    Decline,
}
impl TryFrom<String> for AskDecision {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "once" => Ok(Self::Once),
            "decline" => Ok(Self::Decline),
            _ => Err(format!("expected AskDecision, got {:?}", value)),
        }
    }
}

pub type AskIds = Vec<Id>;

pub type AskRows = Vec<CallAsk>;

pub type AskedSessions = Vec<Id>;

pub type Attachments = Vec<UploadPart>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutoPolicy {
    pub enabled: CallFlag,
    pub revision: Count,
}
impl<'de> serde::Deserialize<'de> for AutoPolicy {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            enabled: CallFlag,
            revision: Count,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "AutoPolicy.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        Ok(Self {
            enabled: wire.enabled,
            revision: wire.revision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum AutomationAction {
    #[serde(rename = "list")]
    List,
    #[serde(rename = "show")]
    Show,
    #[serde(rename = "stage")]
    Stage,
    #[serde(rename = "challenge")]
    Challenge,
    #[serde(rename = "challenge_reject")]
    ChallengeReject,
    #[serde(rename = "challenge_resume")]
    ChallengeResume,
    #[serde(rename = "challenge_archive")]
    ChallengeArchive,
    #[serde(rename = "approve")]
    Approve,
    #[serde(rename = "reject")]
    Reject,
    #[serde(rename = "archive")]
    Archive,
    #[serde(rename = "pause")]
    Pause,
    #[serde(rename = "resume")]
    Resume,
    #[serde(rename = "run")]
    Run,
    #[serde(rename = "seen")]
    Seen,
}
impl TryFrom<String> for AutomationAction {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "list" => Ok(Self::List),
            "show" => Ok(Self::Show),
            "stage" => Ok(Self::Stage),
            "challenge" => Ok(Self::Challenge),
            "challenge_reject" => Ok(Self::ChallengeReject),
            "challenge_resume" => Ok(Self::ChallengeResume),
            "challenge_archive" => Ok(Self::ChallengeArchive),
            "approve" => Ok(Self::Approve),
            "reject" => Ok(Self::Reject),
            "archive" => Ok(Self::Archive),
            "pause" => Ok(Self::Pause),
            "resume" => Ok(Self::Resume),
            "run" => Ok(Self::Run),
            "seen" => Ok(Self::Seen),
            _ => Err(format!("expected AutomationAction, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutomationCommand {
    pub action: AutomationAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<AutomationPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for AutomationCommand {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            action: AutomationAction,
            #[serde(default, deserialize_with = "present")]
            id: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            operation: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            expected: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            plan: Option<AutomationPlan>,
            #[serde(default, deserialize_with = "present")]
            run: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            token: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            before: Option<Count>,
        }
        let wire: Wire = object(d)?;

        for value in wire.id.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "AutomationCommand.id: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.operation.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "AutomationCommand.operation: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.expected.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "AutomationCommand.expected: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        for value in wire.run.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "AutomationCommand.run: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.token.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "AutomationCommand.token: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.before.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "AutomationCommand.before: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            action: wire.action,
            id: wire.id,
            operation: wire.operation,
            expected: wire.expected,
            plan: wire.plan,
            run: wire.run,
            token: wire.token,
            before: wire.before,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutomationInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal: Option<Count>,
    pub id: Id,
    pub title: Detail,
    pub revision: Count,
    pub state: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for AutomationInfo {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            proposal: Option<Count>,
            id: Id,
            title: Detail,
            revision: Count,
            state: Id,
            #[serde(default, deserialize_with = "present")]
            due: Option<Count>,
        }
        let wire: Wire = object(d)?;
        for value in wire.proposal.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "AutomationInfo.proposal: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AutomationInfo.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.title.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "AutomationInfo.title: expected length <= 512, got {:?}",
                wire.title.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "AutomationInfo.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if wire.state.len() > 128
            || !wire.state.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.state.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AutomationInfo.state: expected Id token up to 128, got {:?}",
                wire.state
            )));
        }
        for value in wire.due.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "AutomationInfo.due: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            proposal: wire.proposal,
            id: wire.id,
            title: wire.title,
            revision: wire.revision,
            state: wire.state,
            due: wire.due,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutomationPlan {
    pub title: Detail,
    pub account: Id,
    pub machine: Id,
    pub project: Id,
    pub text: PromptText,
    pub every_ms: Count,
    pub window_ms: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cron: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<Detail>,
}
impl<'de> serde::Deserialize<'de> for AutomationPlan {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            title: Detail,
            account: Id,
            machine: Id,
            project: Id,
            text: PromptText,
            every_ms: Count,
            window_ms: Count,
            #[serde(default, deserialize_with = "present")]
            cron: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            timezone: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            preset: Option<Detail>,
        }
        let wire: Wire = object(d)?;
        if wire.title.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "AutomationPlan.title: expected length <= 512, got {:?}",
                wire.title.chars().count()
            )));
        }
        if wire.account.len() > 128
            || !wire.account.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.account.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AutomationPlan.account: expected Id token up to 128, got {:?}",
                wire.account
            )));
        }
        if wire.machine.len() > 128
            || !wire.machine.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.machine.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AutomationPlan.machine: expected Id token up to 128, got {:?}",
                wire.machine
            )));
        }
        if wire.project.len() > 128
            || !wire.project.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.project.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AutomationPlan.project: expected Id token up to 128, got {:?}",
                wire.project
            )));
        }
        if wire.text.chars().count() > 262144 {
            return Err(serde::de::Error::custom(format!(
                "AutomationPlan.text: expected length <= 262144, got {:?}",
                wire.text.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.every_ms) {
            return Err(serde::de::Error::custom(format!(
                "AutomationPlan.every_ms: expected 0..=9007199254740991, got {:?}",
                wire.every_ms
            )));
        }
        if !(0..=9007199254740991).contains(&wire.window_ms) {
            return Err(serde::de::Error::custom(format!(
                "AutomationPlan.window_ms: expected 0..=9007199254740991, got {:?}",
                wire.window_ms
            )));
        }
        for value in wire.cron.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "AutomationPlan.cron: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.timezone.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "AutomationPlan.timezone: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.preset.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "AutomationPlan.preset: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            title: wire.title,
            account: wire.account,
            machine: wire.machine,
            project: wire.project,
            text: wire.text,
            every_ms: wire.every_ms,
            window_ms: wire.window_ms,
            cron: wire.cron,
            timezone: wire.timezone,
            preset: wire.preset,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutomationResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposed_plan: Option<AutomationPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposed_digest: Option<UploadDigest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runs_a_day: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runs_with: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused_why: Option<Detail>,
    pub rows: AutomationRows,
    pub runs: AutomationRuns,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<AutomationPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<UploadDigest>,
    pub fresh: CallFlag,
}
impl<'de> serde::Deserialize<'de> for AutomationResult {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            proposed_plan: Option<AutomationPlan>,
            #[serde(default, deserialize_with = "present")]
            proposed_digest: Option<UploadDigest>,
            #[serde(default, deserialize_with = "present")]
            runs_a_day: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            runs_with: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            paused_why: Option<Detail>,
            rows: AutomationRows,
            runs: AutomationRuns,
            #[serde(default, deserialize_with = "present")]
            plan: Option<AutomationPlan>,
            #[serde(default, deserialize_with = "present")]
            token: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            digest: Option<UploadDigest>,
            fresh: CallFlag,
        }
        let wire: Wire = object(d)?;

        for value in wire.proposed_digest.as_slice() {
            if value.len() > 64
                || !value.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "AutomationResult.proposed_digest: expected UploadDigest token up to 64, got {:?}",
                    value
                )));
            }
        }
        for value in wire.runs_a_day.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "AutomationResult.runs_a_day: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.runs_with.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "AutomationResult.runs_with: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.paused_why.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "AutomationResult.paused_why: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        if wire.rows.len() > 64 {
            return Err(serde::de::Error::custom(format!(
                "AutomationResult.rows: expected length <= 64, got {:?}",
                wire.rows.len()
            )));
        }
        if wire.runs.len() > 32 {
            return Err(serde::de::Error::custom(format!(
                "AutomationResult.runs: expected length <= 32, got {:?}",
                wire.runs.len()
            )));
        }

        for value in wire.token.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "AutomationResult.token: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.digest.as_slice() {
            if value.len() > 64
                || !value.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "AutomationResult.digest: expected UploadDigest token up to 64, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            proposed_plan: wire.proposed_plan,
            proposed_digest: wire.proposed_digest,
            runs_a_day: wire.runs_a_day,
            runs_with: wire.runs_with,
            paused_why: wire.paused_why,
            rows: wire.rows,
            runs: wire.runs,
            plan: wire.plan,
            token: wire.token,
            digest: wire.digest,
            fresh: wire.fresh,
        })
    }
}

pub type AutomationRows = Vec<AutomationInfo>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutomationRun {
    pub session: Id,
    pub title: Detail,
    pub revision: Count,
    pub created: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<Count>,
    pub state: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen: Option<Count>,
    pub position: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for AutomationRun {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            title: Detail,
            revision: Count,
            created: Count,
            #[serde(default, deserialize_with = "present")]
            due: Option<Count>,
            state: Id,
            #[serde(default, deserialize_with = "present")]
            seen: Option<Count>,
            position: Count,
            #[serde(default, deserialize_with = "present")]
            error: Option<Id>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AutomationRun.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.title.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "AutomationRun.title: expected length <= 512, got {:?}",
                wire.title.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "AutomationRun.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if !(0..=9007199254740991).contains(&wire.created) {
            return Err(serde::de::Error::custom(format!(
                "AutomationRun.created: expected 0..=9007199254740991, got {:?}",
                wire.created
            )));
        }
        for value in wire.due.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "AutomationRun.due: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        if wire.state.len() > 128
            || !wire.state.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.state.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AutomationRun.state: expected Id token up to 128, got {:?}",
                wire.state
            )));
        }
        for value in wire.seen.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "AutomationRun.seen: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        if !(0..=9007199254740991).contains(&wire.position) {
            return Err(serde::de::Error::custom(format!(
                "AutomationRun.position: expected 0..=9007199254740991, got {:?}",
                wire.position
            )));
        }
        for value in wire.error.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "AutomationRun.error: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            title: wire.title,
            revision: wire.revision,
            created: wire.created,
            due: wire.due,
            state: wire.state,
            seen: wire.seen,
            position: wire.position,
            error: wire.error,
        })
    }
}

pub type AutomationRuns = Vec<AutomationRun>;

pub type Body = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Broken {
    #[serde(rename = "interrupted")]
    Interrupted,
    #[serde(rename = "failed_start")]
    FailedStart,
}
impl TryFrom<String> for Broken {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "interrupted" => Ok(Self::Interrupted),
            "failed_start" => Ok(Self::FailedStart),
            _ => Err(format!("expected Broken, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Call {
    pub call: Id,
    pub child: Id,
    pub purpose: CallPurpose,
    pub state: CallState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Detail>,
    pub approval_waiting: CallFlag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_ms: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for Call {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            call: Id,
            child: Id,
            purpose: CallPurpose,
            state: CallState,
            #[serde(default, deserialize_with = "present")]
            reason: Option<Detail>,
            approval_waiting: CallFlag,
            #[serde(default, deserialize_with = "present")]
            created_ms: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            ended_ms: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            error: Option<Id>,
        }
        let wire: Wire = object(d)?;
        if wire.call.len() > 128
            || !wire.call.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.call.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Call.call: expected Id token up to 128, got {:?}",
                wire.call
            )));
        }
        if wire.child.len() > 128
            || !wire.child.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.child.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Call.child: expected Id token up to 128, got {:?}",
                wire.child
            )));
        }

        for value in wire.reason.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Call.reason: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }

        for value in wire.created_ms.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Call.created_ms: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.ended_ms.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Call.ended_ms: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.error.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Call.error: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            call: wire.call,
            child: wire.child,
            purpose: wire.purpose,
            state: wire.state,
            reason: wire.reason,
            approval_waiting: wire.approval_waiting,
            created_ms: wire.created_ms,
            ended_ms: wire.ended_ms,
            error: wire.error,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallAsk {
    pub id: Id,
    pub agent: Id,
    pub purpose: Id,
    pub summary: Detail,
    pub preset: Id,
}
impl<'de> serde::Deserialize<'de> for CallAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            agent: Id,
            purpose: Id,
            summary: Detail,
            preset: Id,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallAsk.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.agent.len() > 128
            || !wire.agent.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.agent.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallAsk.agent: expected Id token up to 128, got {:?}",
                wire.agent
            )));
        }
        if wire.purpose.len() > 128
            || !wire.purpose.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.purpose.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallAsk.purpose: expected Id token up to 128, got {:?}",
                wire.purpose
            )));
        }
        if wire.summary.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "CallAsk.summary: expected length <= 512, got {:?}",
                wire.summary.chars().count()
            )));
        }
        if wire.preset.len() > 128
            || !wire.preset.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.preset.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallAsk.preset: expected Id token up to 128, got {:?}",
                wire.preset
            )));
        }
        Ok(Self {
            id: wire.id,
            agent: wire.agent,
            purpose: wire.purpose,
            summary: wire.summary,
            preset: wire.preset,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallAsks {
    pub items: AskRows,
    pub ids: AskIds,
    pub revision: Count,
    pub until_ms: Count,
}
impl<'de> serde::Deserialize<'de> for CallAsks {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            items: AskRows,
            ids: AskIds,
            revision: Count,
            until_ms: Count,
        }
        let wire: Wire = object(d)?;
        if wire.items.len() > 8 {
            return Err(serde::de::Error::custom(format!(
                "CallAsks.items: expected length <= 8, got {:?}",
                wire.items.len()
            )));
        }
        if wire.ids.len() > 32 {
            return Err(serde::de::Error::custom(format!(
                "CallAsks.ids: expected length <= 32, got {:?}",
                wire.ids.len()
            )));
        }
        for item in &wire.ids {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallAsks.ids[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "CallAsks.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if !(0..=9007199254740991).contains(&wire.until_ms) {
            return Err(serde::de::Error::custom(format!(
                "CallAsks.until_ms: expected 0..=9007199254740991, got {:?}",
                wire.until_ms
            )));
        }
        Ok(Self {
            items: wire.items,
            ids: wire.ids,
            revision: wire.revision,
            until_ms: wire.until_ms,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallCancel {
    pub call: Id,
}
impl<'de> serde::Deserialize<'de> for CallCancel {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            call: Id,
        }
        let wire: Wire = object(d)?;
        if wire.call.len() > 128
            || !wire.call.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.call.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallCancel.call: expected Id token up to 128, got {:?}",
                wire.call
            )));
        }
        Ok(Self { call: wire.call })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallContinue {
    pub call: Id,
    pub text: Body,
}
impl<'de> serde::Deserialize<'de> for CallContinue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            call: Id,
            text: Body,
        }
        let wire: Wire = object(d)?;
        if wire.call.len() > 128
            || !wire.call.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.call.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallContinue.call: expected Id token up to 128, got {:?}",
                wire.call
            )));
        }
        if wire.text.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "CallContinue.text: expected length <= 8192, got {:?}",
                wire.text.chars().count()
            )));
        }
        Ok(Self {
            call: wire.call,
            text: wire.text,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum CallDomain {
    #[serde(rename = "calls")]
    Calls,
}
impl TryFrom<String> for CallDomain {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "calls" => Ok(Self::Calls),
            _ => Err(format!("expected CallDomain, got {:?}", value)),
        }
    }
}

pub type CallFlag = bool;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallGet {
    pub call: Id,
}
impl<'de> serde::Deserialize<'de> for CallGet {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            call: Id,
        }
        let wire: Wire = object(d)?;
        if wire.call.len() > 128
            || !wire.call.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.call.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallGet.call: expected Id token up to 128, got {:?}",
                wire.call
            )));
        }
        Ok(Self { call: wire.call })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallList {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for CallList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            after: Option<Count>,
        }
        let wire: Wire = object(d)?;
        for value in wire.after.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "CallList.after: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self { after: wire.after })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum CallNotice {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "owed")]
    Owed,
    #[serde(rename = "queued")]
    Queued,
    #[serde(rename = "dropped")]
    Dropped,
}
impl TryFrom<String> for CallNotice {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "none" => Ok(Self::None),
            "owed" => Ok(Self::Owed),
            "queued" => Ok(Self::Queued),
            "dropped" => Ok(Self::Dropped),
            _ => Err(format!("expected CallNotice, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallOrigin {
    pub call: Id,
    pub child: Id,
}
impl<'de> serde::Deserialize<'de> for CallOrigin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            call: Id,
            child: Id,
        }
        let wire: Wire = object(d)?;
        if wire.call.len() > 128
            || !wire.call.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.call.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallOrigin.call: expected Id token up to 128, got {:?}",
                wire.call
            )));
        }
        if wire.child.len() > 128
            || !wire.child.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.child.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallOrigin.child: expected Id token up to 128, got {:?}",
                wire.child
            )));
        }
        Ok(Self {
            call: wire.call,
            child: wire.child,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallPage {
    pub calls: Calls,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for CallPage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            calls: Calls,
            #[serde(default, deserialize_with = "present")]
            next: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if wire.calls.len() > 64 {
            return Err(serde::de::Error::custom(format!(
                "CallPage.calls: expected length <= 64, got {:?}",
                wire.calls.len()
            )));
        }
        for value in wire.next.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "CallPage.next: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            calls: wire.calls,
            next: wire.next,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum CallPurpose {
    #[serde(rename = "task")]
    Task,
    #[serde(rename = "review")]
    Review,
}
impl TryFrom<String> for CallPurpose {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "task" => Ok(Self::Task),
            "review" => Ok(Self::Review),
            _ => Err(format!("expected CallPurpose, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallReceipt {
    pub domain: CallDomain,
    pub operation: Id,
}
impl<'de> serde::Deserialize<'de> for CallReceipt {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            domain: CallDomain,
            operation: Id,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallReceipt.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        Ok(Self {
            domain: wire.domain,
            operation: wire.operation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallResult {
    pub call: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chars: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for CallResult {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            call: Id,
            #[serde(default, deserialize_with = "present")]
            offset: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            chars: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if wire.call.len() > 128
            || !wire.call.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.call.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallResult.call: expected Id token up to 128, got {:?}",
                wire.call
            )));
        }
        for value in wire.offset.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "CallResult.offset: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.chars.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "CallResult.chars: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            call: wire.call,
            offset: wire.offset,
            chars: wire.chars,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallStart {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub risk: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<Id>,
    pub provider: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<Id>,
    pub purpose: CallPurpose,
    pub title: Detail,
    pub text: Body,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for CallStart {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            risk: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            reason: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            preset: Option<Id>,
            provider: Id,
            #[serde(default, deserialize_with = "present")]
            account: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            project: Option<Id>,
            purpose: CallPurpose,
            title: Detail,
            text: Body,
            #[serde(default, deserialize_with = "present")]
            commit: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            base: Option<Id>,
        }
        let wire: Wire = object(d)?;
        for value in wire.risk.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallStart.risk: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.reason.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "CallStart.reason: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.preset.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallStart.preset: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        if wire.provider.len() > 128
            || !wire.provider.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.provider.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallStart.provider: expected Id token up to 128, got {:?}",
                wire.provider
            )));
        }
        for value in wire.account.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallStart.account: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.project.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallStart.project: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

        if wire.title.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "CallStart.title: expected length <= 512, got {:?}",
                wire.title.chars().count()
            )));
        }
        if wire.text.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "CallStart.text: expected length <= 8192, got {:?}",
                wire.text.chars().count()
            )));
        }
        for value in wire.commit.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallStart.commit: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.base.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallStart.base: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            risk: wire.risk,
            reason: wire.reason,
            preset: wire.preset,
            provider: wire.provider,
            account: wire.account,
            project: wire.project,
            purpose: wire.purpose,
            title: wire.title,
            text: wire.text,
            commit: wire.commit,
            base: wire.base,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum CallState {
    #[serde(rename = "open")]
    Open,
    #[serde(rename = "finished")]
    Finished,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "stopped")]
    Stopped,
    #[serde(rename = "unclear")]
    Unclear,
    #[serde(rename = "needs_person")]
    NeedsPerson,
}
impl TryFrom<String> for CallState {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "open" => Ok(Self::Open),
            "finished" => Ok(Self::Finished),
            "failed" => Ok(Self::Failed),
            "stopped" => Ok(Self::Stopped),
            "unclear" => Ok(Self::Unclear),
            "needs_person" => Ok(Self::NeedsPerson),
            _ => Err(format!("expected CallState, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallText {
    pub text: Body,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<CallState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub earlier: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for CallText {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            text: Body,
            #[serde(default, deserialize_with = "present")]
            next: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            state: Option<CallState>,
            #[serde(default, deserialize_with = "present")]
            earlier: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if wire.text.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "CallText.text: expected length <= 8192, got {:?}",
                wire.text.chars().count()
            )));
        }
        for value in wire.next.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "CallText.next: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        for value in wire.earlier.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "CallText.earlier: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            text: wire.text,
            next: wire.next,
            state: wire.state,
            earlier: wire.earlier,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<ReviewSelection>,
    pub id: Id,
    pub purpose: CallPurpose,
    pub state: CallState,
    pub notice: CallNotice,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice_reason: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for CallView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            preset: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            selection: Option<ReviewSelection>,
            id: Id,
            purpose: CallPurpose,
            state: CallState,
            notice: CallNotice,
            #[serde(default, deserialize_with = "present")]
            notice_reason: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            error: Option<Id>,
        }
        let wire: Wire = object(d)?;
        for value in wire.preset.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallView.preset: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallView.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }

        for value in wire.notice_reason.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "CallView.notice_reason: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.error.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallView.error: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            preset: wire.preset,
            selection: wire.selection,
            id: wire.id,
            purpose: wire.purpose,
            state: wire.state,
            notice: wire.notice,
            notice_reason: wire.notice_reason,
            error: wire.error,
        })
    }
}

pub type Calls = Vec<Call>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CapturedSelection {
    pub path: FileName,
    pub blob: UploadDigest,
    pub base: UploadDigest,
    pub commit: UploadDigest,
}
impl<'de> serde::Deserialize<'de> for CapturedSelection {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            path: FileName,
            blob: UploadDigest,
            base: UploadDigest,
            commit: UploadDigest,
        }
        let wire: Wire = object(d)?;
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "CapturedSelection.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "CapturedSelection.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.blob.len() > 64
            || !wire
                .blob
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .blob
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "CapturedSelection.blob: expected UploadDigest token up to 64, got {:?}",
                wire.blob
            )));
        }
        if wire.base.len() > 64
            || !wire
                .base
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .base
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "CapturedSelection.base: expected UploadDigest token up to 64, got {:?}",
                wire.base
            )));
        }
        if wire.commit.len() > 64
            || !wire
                .commit
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .commit
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "CapturedSelection.commit: expected UploadDigest token up to 64, got {:?}",
                wire.commit
            )));
        }
        Ok(Self {
            path: wire.path,
            blob: wire.blob,
            base: wire.base,
            commit: wire.commit,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Change {
    pub path: FileName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<FileName>,
    pub status: ChangeStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<Count>,
    pub mark: Id,
}
impl<'de> serde::Deserialize<'de> for Change {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            path: FileName,
            #[serde(default, deserialize_with = "present")]
            old: Option<FileName>,
            status: ChangeStatus,
            #[serde(default, deserialize_with = "present")]
            added: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            removed: Option<Count>,
            mark: Id,
        }
        let wire: Wire = object(d)?;
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "Change.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "Change.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        for value in wire.old.as_slice() {
            if value.chars().count() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "Change.old: expected length <= 1024, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "Change.old: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }

        for value in wire.added.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Change.added: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.removed.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Change.removed: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        if wire.mark.len() > 128
            || !wire.mark.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.mark.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Change.mark: expected Id token up to 128, got {:?}",
                wire.mark
            )));
        }
        Ok(Self {
            path: wire.path,
            old: wire.old,
            status: wire.status,
            added: wire.added,
            removed: wire.removed,
            mark: wire.mark,
        })
    }
}

pub type ChangeEntries = Vec<Change>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ChangeStatus {
    #[serde(rename = "modified")]
    Modified,
    #[serde(rename = "added")]
    Added,
    #[serde(rename = "deleted")]
    Deleted,
    #[serde(rename = "renamed")]
    Renamed,
    #[serde(rename = "untracked")]
    Untracked,
    #[serde(rename = "conflicted")]
    Conflicted,
}
impl TryFrom<String> for ChangeStatus {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "modified" => Ok(Self::Modified),
            "added" => Ok(Self::Added),
            "deleted" => Ok(Self::Deleted),
            "renamed" => Ok(Self::Renamed),
            "untracked" => Ok(Self::Untracked),
            "conflicted" => Ok(Self::Conflicted),
            _ => Err(format!("expected ChangeStatus, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Changes {
    pub entries: ChangeEntries,
    pub truncated: CallFlag,
    pub hidden: Count,
    pub base: CallFlag,
    pub revision: Id,
}
impl<'de> serde::Deserialize<'de> for Changes {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            entries: ChangeEntries,
            truncated: CallFlag,
            hidden: Count,
            base: CallFlag,
            revision: Id,
        }
        let wire: Wire = object(d)?;
        if wire.entries.len() > 500 {
            return Err(serde::de::Error::custom(format!(
                "Changes.entries: expected length <= 500, got {:?}",
                wire.entries.len()
            )));
        }

        if !(0..=9007199254740991).contains(&wire.hidden) {
            return Err(serde::de::Error::custom(format!(
                "Changes.hidden: expected 0..=9007199254740991, got {:?}",
                wire.hidden
            )));
        }

        if wire.revision.len() > 128
            || !wire.revision.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.revision.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Changes.revision: expected Id token up to 128, got {:?}",
                wire.revision
            )));
        }
        Ok(Self {
            entries: wire.entries,
            truncated: wire.truncated,
            hidden: wire.hidden,
            base: wire.base,
            revision: wire.revision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ChangesAsk {
    pub session: Id,
    pub base: CallFlag,
}
impl<'de> serde::Deserialize<'de> for ChangesAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            base: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ChangesAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            session: wire.session,
            base: wire.base,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ChildEvent {
    pub position: Count,
    pub changed: Count,
    pub worker: Detail,
    pub sequence: Count,
    pub data: FrameText,
}
impl<'de> serde::Deserialize<'de> for ChildEvent {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            position: Count,
            changed: Count,
            worker: Detail,
            sequence: Count,
            data: FrameText,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.position) {
            return Err(serde::de::Error::custom(format!(
                "ChildEvent.position: expected 0..=9007199254740991, got {:?}",
                wire.position
            )));
        }
        if !(0..=9007199254740991).contains(&wire.changed) {
            return Err(serde::de::Error::custom(format!(
                "ChildEvent.changed: expected 0..=9007199254740991, got {:?}",
                wire.changed
            )));
        }
        if wire.worker.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "ChildEvent.worker: expected length <= 512, got {:?}",
                wire.worker.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.sequence) {
            return Err(serde::de::Error::custom(format!(
                "ChildEvent.sequence: expected 0..=9007199254740991, got {:?}",
                wire.sequence
            )));
        }
        if wire.data.chars().count() > 33554432 {
            return Err(serde::de::Error::custom(format!(
                "ChildEvent.data: expected length <= 33554432, got {:?}",
                wire.data.chars().count()
            )));
        }
        Ok(Self {
            position: wire.position,
            changed: wire.changed,
            worker: wire.worker,
            sequence: wire.sequence,
            data: wire.data,
        })
    }
}

pub type ChildEvents = Vec<ChildEvent>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ChildLookup {
    pub session: Id,
    pub ids: ChildNames,
}
impl<'de> serde::Deserialize<'de> for ChildLookup {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            ids: ChildNames,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ChildLookup.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.ids.len() > 200 {
            return Err(serde::de::Error::custom(format!(
                "ChildLookup.ids: expected length <= 200, got {:?}",
                wire.ids.len()
            )));
        }
        for item in &wire.ids {
            if item.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "ChildLookup.ids[]: expected length <= 512, got {:?}",
                    item.chars().count()
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            ids: wire.ids,
        })
    }
}

pub type ChildNames = Vec<Detail>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ChildPage {
    pub events: ChildEvents,
    pub more: CallFlag,
}
impl<'de> serde::Deserialize<'de> for ChildPage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            events: ChildEvents,
            more: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.events.len() > 200 {
            return Err(serde::de::Error::custom(format!(
                "ChildPage.events: expected length <= 200, got {:?}",
                wire.events.len()
            )));
        }
        Ok(Self {
            events: wire.events,
            more: wire.more,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ChildRead {
    pub session: Id,
    pub child: Detail,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for ChildRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            child: Detail,
            #[serde(default, deserialize_with = "present")]
            before: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            after: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ChildRead.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.child.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "ChildRead.child: expected length <= 512, got {:?}",
                wire.child.chars().count()
            )));
        }
        for value in wire.before.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "ChildRead.before: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.after.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "ChildRead.after: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            child: wire.child,
            before: wire.before,
            after: wire.after,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Clear {
    pub tag: ClearTag,
    pub operation: Id,
    pub session: Id,
    pub expected: StoppedQueue,
}
impl<'de> serde::Deserialize<'de> for Clear {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ClearTag,
            operation: Id,
            session: Id,
            expected: StoppedQueue,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Clear.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Clear.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.expected.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Clear.expected: expected length <= 128, got {:?}",
                wire.expected.len()
            )));
        }
        for item in &wire.expected {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Clear.expected[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            expected: wire.expected,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ClearConversation {
    pub tag: ClearConversationTag,
    pub operation: Id,
    pub session: Id,
}
impl<'de> serde::Deserialize<'de> for ClearConversation {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ClearConversationTag,
            operation: Id,
            session: Id,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ClearConversation.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ClearConversation.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ClearConversationTag {
    #[serde(rename = "clear_conversation")]
    ClearConversation,
}
impl TryFrom<String> for ClearConversationTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "clear_conversation" => Ok(Self::ClearConversation),
            _ => Err(format!("expected ClearConversationTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ClearTag {
    #[serde(rename = "clear")]
    Clear,
}
impl TryFrom<String> for ClearTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "clear" => Ok(Self::Clear),
            _ => Err(format!("expected ClearTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Close {
    pub tag: CloseTag,
    pub session: Id,
    pub operation: Id,
}
impl<'de> serde::Deserialize<'de> for Close {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: CloseTag,
            session: Id,
            operation: Id,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Close.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Close.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            operation: wire.operation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum CloseResult {
    Closed(Closed),
    Accepted(Accepted),
    Problem(Problem),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum CloseTag {
    #[serde(rename = "close")]
    Close,
}
impl TryFrom<String> for CloseTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "close" => Ok(Self::Close),
            _ => Err(format!("expected CloseTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Closed {
    pub tag: ClosedTag,
    pub session: Id,
    pub operation: Id,
}
impl<'de> serde::Deserialize<'de> for Closed {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ClosedTag,
            session: Id,
            operation: Id,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Closed.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Closed.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            operation: wire.operation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ClosedTag {
    #[serde(rename = "closed")]
    Closed,
}
impl TryFrom<String> for ClosedTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "closed" => Ok(Self::Closed),
            _ => Err(format!("expected ClosedTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CommitAsk {
    pub session: Id,
    pub oid: UploadDigest,
}
impl<'de> serde::Deserialize<'de> for CommitAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            oid: UploadDigest,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CommitAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.oid.len() > 64
            || !wire
                .oid
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .oid
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "CommitAsk.oid: expected UploadDigest token up to 64, got {:?}",
                wire.oid
            )));
        }
        Ok(Self {
            session: wire.session,
            oid: wire.oid,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CommitInfo {
    pub oid: UploadDigest,
    pub parents: GitParents,
    pub author: FilePath,
    pub email: FilePath,
    pub date: Detail,
    pub message: PromptText,
    pub files: CommitPaths,
    pub truncated: CallFlag,
}
impl<'de> serde::Deserialize<'de> for CommitInfo {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            oid: UploadDigest,
            parents: GitParents,
            author: FilePath,
            email: FilePath,
            date: Detail,
            message: PromptText,
            files: CommitPaths,
            truncated: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.oid.len() > 64
            || !wire
                .oid
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .oid
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "CommitInfo.oid: expected UploadDigest token up to 64, got {:?}",
                wire.oid
            )));
        }
        if wire.parents.len() > 64 {
            return Err(serde::de::Error::custom(format!(
                "CommitInfo.parents: expected length <= 64, got {:?}",
                wire.parents.len()
            )));
        }
        for item in &wire.parents {
            if item.len() > 64
                || !item.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !item.chars().skip(1).all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "CommitInfo.parents[]: expected UploadDigest token up to 64, got {:?}",
                    item
                )));
            }
        }
        if wire.author.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "CommitInfo.author: expected length <= 1024, got {:?}",
                wire.author.chars().count()
            )));
        }
        if wire.email.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "CommitInfo.email: expected length <= 1024, got {:?}",
                wire.email.chars().count()
            )));
        }
        if wire.date.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "CommitInfo.date: expected length <= 512, got {:?}",
                wire.date.chars().count()
            )));
        }
        if wire.message.chars().count() > 262144 {
            return Err(serde::de::Error::custom(format!(
                "CommitInfo.message: expected length <= 262144, got {:?}",
                wire.message.chars().count()
            )));
        }
        if wire.files.len() > 500 {
            return Err(serde::de::Error::custom(format!(
                "CommitInfo.files: expected length <= 500, got {:?}",
                wire.files.len()
            )));
        }
        Ok(Self {
            oid: wire.oid,
            parents: wire.parents,
            author: wire.author,
            email: wire.email,
            date: wire.date,
            message: wire.message,
            files: wire.files,
            truncated: wire.truncated,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CommitPath {
    pub path: FileName,
    pub status: ChangeStatus,
}
impl<'de> serde::Deserialize<'de> for CommitPath {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            path: FileName,
            status: ChangeStatus,
        }
        let wire: Wire = object(d)?;
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "CommitPath.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "CommitPath.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        Ok(Self {
            path: wire.path,
            status: wire.status,
        })
    }
}

pub type CommitPaths = Vec<CommitPath>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CommitRow {
    pub oid: UploadDigest,
    pub parents: GitParents,
    pub author: FilePath,
    pub date: Detail,
    pub subject: Body,
}
impl<'de> serde::Deserialize<'de> for CommitRow {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            oid: UploadDigest,
            parents: GitParents,
            author: FilePath,
            date: Detail,
            subject: Body,
        }
        let wire: Wire = object(d)?;
        if wire.oid.len() > 64
            || !wire
                .oid
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .oid
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "CommitRow.oid: expected UploadDigest token up to 64, got {:?}",
                wire.oid
            )));
        }
        if wire.parents.len() > 64 {
            return Err(serde::de::Error::custom(format!(
                "CommitRow.parents: expected length <= 64, got {:?}",
                wire.parents.len()
            )));
        }
        for item in &wire.parents {
            if item.len() > 64
                || !item.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !item.chars().skip(1).all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "CommitRow.parents[]: expected UploadDigest token up to 64, got {:?}",
                    item
                )));
            }
        }
        if wire.author.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "CommitRow.author: expected length <= 1024, got {:?}",
                wire.author.chars().count()
            )));
        }
        if wire.date.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "CommitRow.date: expected length <= 512, got {:?}",
                wire.date.chars().count()
            )));
        }
        if wire.subject.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "CommitRow.subject: expected length <= 8192, got {:?}",
                wire.subject.chars().count()
            )));
        }
        Ok(Self {
            oid: wire.oid,
            parents: wire.parents,
            author: wire.author,
            date: wire.date,
            subject: wire.subject,
        })
    }
}

pub type CommitRows = Vec<CommitRow>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Contract {
    pub command: Request,
    pub state: Response,
}
impl<'de> serde::Deserialize<'de> for Contract {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            command: Request,
            state: Response,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            command: wire.command,
            state: wire.state,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum CopiedTree {
    #[serde(rename = "whole")]
    Whole,
    #[serde(rename = "committed")]
    Committed,
}
impl TryFrom<String> for CopiedTree {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "whole" => Ok(Self::Whole),
            "committed" => Ok(Self::Committed),
            _ => Err(format!("expected CopiedTree, got {:?}", value)),
        }
    }
}

pub type Count = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Create {
    pub tag: CreateTag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<Title>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<LinkedSources>,
    pub operation: Id,
    pub session: Id,
    pub provider: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<PromptText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for Create {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: CreateTag,
            #[serde(default, deserialize_with = "present")]
            title: Option<Title>,
            #[serde(default, deserialize_with = "present")]
            agent: Option<AgentRef>,
            #[serde(default, deserialize_with = "present")]
            sources: Option<LinkedSources>,
            operation: Id,
            session: Id,
            provider: Id,
            #[serde(default, deserialize_with = "present")]
            project: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            first: Option<PromptText>,
            #[serde(default, deserialize_with = "present")]
            model: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            effort: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            mode: Option<Id>,
        }
        let wire: Wire = object(d)?;

        for value in wire.title.as_slice() {
            if value.chars().count() > 160 {
                return Err(serde::de::Error::custom(format!(
                    "Create.title: expected length <= 160, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "Create.title: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }

        for value in wire.sources.as_slice() {
            if value.len() > 32 {
                return Err(serde::de::Error::custom(format!(
                    "Create.sources: expected length <= 32, got {:?}",
                    value.len()
                )));
            }
            for item in value {
                if item.len() > 128
                    || !item.starts_with(|c: char| {
                        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                    })
                    || !item.chars().skip(1).all(|c| {
                        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-"
                            .contains(c)
                    })
                {
                    return Err(serde::de::Error::custom(format!(
                        "Create.sources[]: expected Id token up to 128, got {:?}",
                        item
                    )));
                }
            }
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Create.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Create.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.provider.len() > 128
            || !wire.provider.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.provider.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Create.provider: expected Id token up to 128, got {:?}",
                wire.provider
            )));
        }
        for value in wire.project.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Create.project: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.first.as_slice() {
            if value.chars().count() > 262144 {
                return Err(serde::de::Error::custom(format!(
                    "Create.first: expected length <= 262144, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.model.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Create.model: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.effort.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Create.effort: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.mode.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Create.mode: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            title: wire.title,
            agent: wire.agent,
            sources: wire.sources,
            operation: wire.operation,
            session: wire.session,
            provider: wire.provider,
            project: wire.project,
            first: wire.first,
            model: wire.model,
            effort: wire.effort,
            mode: wire.mode,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum CreateTag {
    #[serde(rename = "create")]
    Create,
}
impl TryFrom<String> for CreateTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "create" => Ok(Self::Create),
            _ => Err(format!("expected CreateTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum DefaultField {
    #[serde(rename = "project")]
    Project,
    #[serde(rename = "machine")]
    Machine,
    #[serde(rename = "runtime_machine")]
    RuntimeMachine,
    #[serde(rename = "default_agent_id")]
    DefaultAgentId,
    #[serde(rename = "provider")]
    Provider,
    #[serde(rename = "preset")]
    Preset,
    #[serde(rename = "review_directory")]
    ReviewDirectory,
    #[serde(rename = "language_servers")]
    LanguageServers,
}
impl TryFrom<String> for DefaultField {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "project" => Ok(Self::Project),
            "machine" => Ok(Self::Machine),
            "runtime_machine" => Ok(Self::RuntimeMachine),
            "default_agent_id" => Ok(Self::DefaultAgentId),
            "provider" => Ok(Self::Provider),
            "preset" => Ok(Self::Preset),
            "review_directory" => Ok(Self::ReviewDirectory),
            "language_servers" => Ok(Self::LanguageServers),
            _ => Err(format!("expected DefaultField, got {:?}", value)),
        }
    }
}

pub type DefaultText = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Delegated {
    pub watches: DelegatedWatches,
    pub inputs: DelegatedInputs,
}
impl<'de> serde::Deserialize<'de> for Delegated {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            watches: DelegatedWatches,
            inputs: DelegatedInputs,
        }
        let wire: Wire = object(d)?;
        if wire.watches.len() > 256 {
            return Err(serde::de::Error::custom(format!(
                "Delegated.watches: expected length <= 256, got {:?}",
                wire.watches.len()
            )));
        }
        if wire.inputs.len() > 64 {
            return Err(serde::de::Error::custom(format!(
                "Delegated.inputs: expected length <= 64, got {:?}",
                wire.inputs.len()
            )));
        }
        Ok(Self {
            watches: wire.watches,
            inputs: wire.inputs,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DelegatedAsk {
    pub session: Id,
    pub children: AskedSessions,
}
impl<'de> serde::Deserialize<'de> for DelegatedAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            children: AskedSessions,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DelegatedAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.children.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "DelegatedAsk.children: expected length <= 128, got {:?}",
                wire.children.len()
            )));
        }
        for item in &wire.children {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "DelegatedAsk.children[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            children: wire.children,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DelegatedInput {
    pub child: Id,
    pub request: Id,
    pub position: Count,
    pub since: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<FrameText>,
}
impl<'de> serde::Deserialize<'de> for DelegatedInput {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            child: Id,
            request: Id,
            position: Count,
            since: Count,
            #[serde(default, deserialize_with = "present")]
            frame: Option<FrameText>,
        }
        let wire: Wire = object(d)?;
        if wire.child.len() > 128
            || !wire.child.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.child.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DelegatedInput.child: expected Id token up to 128, got {:?}",
                wire.child
            )));
        }
        if wire.request.len() > 128
            || !wire.request.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DelegatedInput.request: expected Id token up to 128, got {:?}",
                wire.request
            )));
        }
        if !(0..=9007199254740991).contains(&wire.position) {
            return Err(serde::de::Error::custom(format!(
                "DelegatedInput.position: expected 0..=9007199254740991, got {:?}",
                wire.position
            )));
        }
        if !(0..=9007199254740991).contains(&wire.since) {
            return Err(serde::de::Error::custom(format!(
                "DelegatedInput.since: expected 0..=9007199254740991, got {:?}",
                wire.since
            )));
        }
        for value in wire.frame.as_slice() {
            if value.chars().count() > 33554432 {
                return Err(serde::de::Error::custom(format!(
                    "DelegatedInput.frame: expected length <= 33554432, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            child: wire.child,
            request: wire.request,
            position: wire.position,
            since: wire.since,
            frame: wire.frame,
        })
    }
}

pub type DelegatedInputs = Vec<DelegatedInput>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DelegatedWatch {
    pub child: Id,
    pub prompt: Id,
    pub created: CallFlag,
    pub running: CallFlag,
    pub offline: CallFlag,
    pub started: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_told: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for DelegatedWatch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            child: Id,
            prompt: Id,
            created: CallFlag,
            running: CallFlag,
            offline: CallFlag,
            started: Count,
            #[serde(default, deserialize_with = "present")]
            task: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            idle_told: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if wire.child.len() > 128
            || !wire.child.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.child.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DelegatedWatch.child: expected Id token up to 128, got {:?}",
                wire.child
            )));
        }
        if wire.prompt.len() > 128
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DelegatedWatch.prompt: expected Id token up to 128, got {:?}",
                wire.prompt
            )));
        }

        if !(0..=9007199254740991).contains(&wire.started) {
            return Err(serde::de::Error::custom(format!(
                "DelegatedWatch.started: expected 0..=9007199254740991, got {:?}",
                wire.started
            )));
        }
        for value in wire.task.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "DelegatedWatch.task: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.idle_told.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "DelegatedWatch.idle_told: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            child: wire.child,
            prompt: wire.prompt,
            created: wire.created,
            running: wire.running,
            offline: wire.offline,
            started: wire.started,
            task: wire.task,
            idle_told: wire.idle_told,
        })
    }
}

pub type DelegatedWatches = Vec<DelegatedWatch>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Delivered {
    pub tag: DeliveredTag,
    pub reply: Body,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<Detail>,
}
impl<'de> serde::Deserialize<'de> for Delivered {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: DeliveredTag,
            reply: Body,
            #[serde(default, deserialize_with = "present")]
            reference: Option<Detail>,
        }
        let wire: Wire = object(d)?;

        if wire.reply.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "Delivered.reply: expected length <= 8192, got {:?}",
                wire.reply.chars().count()
            )));
        }
        for value in wire.reference.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Delivered.reference: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            reply: wire.reply,
            reference: wire.reference,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum DeliveredTag {
    #[serde(rename = "delivered")]
    Delivered,
}
impl TryFrom<String> for DeliveredTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "delivered" => Ok(Self::Delivered),
            _ => Err(format!("expected DeliveredTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum DeliveryMode {
    #[serde(rename = "steer")]
    Steer,
    #[serde(rename = "tool_boundary")]
    ToolBoundary,
    #[serde(rename = "next_turn")]
    NextTurn,
}
impl TryFrom<String> for DeliveryMode {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "steer" => Ok(Self::Steer),
            "tool_boundary" => Ok(Self::ToolBoundary),
            "next_turn" => Ok(Self::NextTurn),
            _ => Err(format!("expected DeliveryMode, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DeliveryPolicy {
    pub mode: DeliveryMode,
    pub revision: Count,
}
impl<'de> serde::Deserialize<'de> for DeliveryPolicy {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            mode: DeliveryMode,
            revision: Count,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "DeliveryPolicy.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        Ok(Self {
            mode: wire.mode,
            revision: wire.revision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DeliveryTarget {
    pub worker_epoch: Detail,
    pub turn_id: Detail,
}
impl<'de> serde::Deserialize<'de> for DeliveryTarget {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            worker_epoch: Detail,
            turn_id: Detail,
        }
        let wire: Wire = object(d)?;
        if wire.worker_epoch.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "DeliveryTarget.worker_epoch: expected length <= 512, got {:?}",
                wire.worker_epoch.chars().count()
            )));
        }
        if wire.turn_id.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "DeliveryTarget.turn_id: expected length <= 512, got {:?}",
                wire.turn_id.chars().count()
            )));
        }
        Ok(Self {
            worker_epoch: wire.worker_epoch,
            turn_id: wire.turn_id,
        })
    }
}

pub type Detail = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DiffAsk {
    pub session: Id,
    pub path: FileName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<FileName>,
    pub base: CallFlag,
    pub context: Count,
    pub whitespace: CallFlag,
}
impl<'de> serde::Deserialize<'de> for DiffAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            path: FileName,
            #[serde(default, deserialize_with = "present")]
            old: Option<FileName>,
            base: CallFlag,
            context: Count,
            whitespace: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DiffAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "DiffAsk.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "DiffAsk.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        for value in wire.old.as_slice() {
            if value.chars().count() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "DiffAsk.old: expected length <= 1024, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "DiffAsk.old: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }

        if !(0..=9007199254740991).contains(&wire.context) {
            return Err(serde::de::Error::custom(format!(
                "DiffAsk.context: expected 0..=9007199254740991, got {:?}",
                wire.context
            )));
        }
        Ok(Self {
            session: wire.session,
            path: wire.path,
            old: wire.old,
            base: wire.base,
            context: wire.context,
            whitespace: wire.whitespace,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Dismiss {
    pub tag: DismissTag,
    pub operation: Id,
    pub session: Id,
    pub input_id: Detail,
}
impl<'de> serde::Deserialize<'de> for Dismiss {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: DismissTag,
            operation: Id,
            session: Id,
            input_id: Detail,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Dismiss.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Dismiss.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.input_id.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Dismiss.input_id: expected length <= 512, got {:?}",
                wire.input_id.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            input_id: wire.input_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum DismissTag {
    #[serde(rename = "dismiss")]
    Dismiss,
}
impl TryFrom<String> for DismissTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "dismiss" => Ok(Self::Dismiss),
            _ => Err(format!("expected DismissTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DocumentList {
    pub docs: PinRows,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for DocumentList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            docs: PinRows,
            #[serde(default, deserialize_with = "present")]
            before: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if wire.docs.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "DocumentList.docs: expected length <= 128, got {:?}",
                wire.docs.len()
            )));
        }
        for value in wire.before.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "DocumentList.before: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            docs: wire.docs,
            before: wire.before,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DocumentRead {
    pub trashed: CallFlag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for DocumentRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            trashed: CallFlag,
            #[serde(default, deserialize_with = "present")]
            before: Option<Count>,
        }
        let wire: Wire = object(d)?;

        for value in wire.before.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "DocumentRead.before: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            trashed: wire.trashed,
            before: wire.before,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Draft {
    pub id: Id,
    pub revision: Count,
    pub text: PromptText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Attachments>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<DraftSchedule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missed_in_trash: Option<CallFlag>,
}
impl<'de> serde::Deserialize<'de> for Draft {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            revision: Count,
            text: PromptText,
            #[serde(default, deserialize_with = "present")]
            content: Option<Attachments>,
            #[serde(default, deserialize_with = "present")]
            schedule: Option<DraftSchedule>,
            #[serde(default, deserialize_with = "present")]
            missed_in_trash: Option<CallFlag>,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Draft.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "Draft.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if wire.text.chars().count() > 262144 {
            return Err(serde::de::Error::custom(format!(
                "Draft.text: expected length <= 262144, got {:?}",
                wire.text.chars().count()
            )));
        }
        for value in wire.content.as_slice() {
            if value.len() > 8 {
                return Err(serde::de::Error::custom(format!(
                    "Draft.content: expected length <= 8, got {:?}",
                    value.len()
                )));
            }
        }

        Ok(Self {
            id: wire.id,
            revision: wire.revision,
            text: wire.text,
            content: wire.content,
            schedule: wire.schedule,
            missed_in_trash: wire.missed_in_trash,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum DraftDelivery {
    #[serde(rename = "back")]
    Back,
    #[serde(rename = "front")]
    Front,
}
impl TryFrom<String> for DraftDelivery {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "back" => Ok(Self::Back),
            "front" => Ok(Self::Front),
            _ => Err(format!("expected DraftDelivery, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DraftGone {
    pub id: Id,
    pub revision: Count,
}
impl<'de> serde::Deserialize<'de> for DraftGone {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            revision: Count,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DraftGone.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "DraftGone.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        Ok(Self {
            id: wire.id,
            revision: wire.revision,
        })
    }
}

pub type DraftIds = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DraftMark {
    pub id: Id,
    pub revision: Count,
}
impl<'de> serde::Deserialize<'de> for DraftMark {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            revision: Count,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DraftMark.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "DraftMark.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        Ok(Self {
            id: wire.id,
            revision: wire.revision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DraftOrder {
    pub session: Id,
    pub expected: Count,
    pub order: DraftIds,
}
impl<'de> serde::Deserialize<'de> for DraftOrder {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            expected: Count,
            order: DraftIds,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DraftOrder.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.expected) {
            return Err(serde::de::Error::custom(format!(
                "DraftOrder.expected: expected 0..=9007199254740991, got {:?}",
                wire.expected
            )));
        }
        if wire.order.len() > 100 {
            return Err(serde::de::Error::custom(format!(
                "DraftOrder.order: expected length <= 100, got {:?}",
                wire.order.len()
            )));
        }
        for item in &wire.order {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "DraftOrder.order[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            expected: wire.expected,
            order: wire.order,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DraftPage {
    pub tag: DraftsTag,
    pub session: Id,
    pub items: DraftRows,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<PageCursor>,
}
impl<'de> serde::Deserialize<'de> for DraftPage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: DraftsTag,
            session: Id,
            items: DraftRows,
            #[serde(default, deserialize_with = "present")]
            next: Option<PageCursor>,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DraftPage.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.items.len() > 32 {
            return Err(serde::de::Error::custom(format!(
                "DraftPage.items: expected length <= 32, got {:?}",
                wire.items.len()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            items: wire.items,
            next: wire.next,
        })
    }
}

pub type DraftRows = Vec<Draft>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DraftSchedule {
    pub fire_at_ms: Count,
    pub delivery: DraftDelivery,
}
impl<'de> serde::Deserialize<'de> for DraftSchedule {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            fire_at_ms: Count,
            delivery: DraftDelivery,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.fire_at_ms) {
            return Err(serde::de::Error::custom(format!(
                "DraftSchedule.fire_at_ms: expected 0..=9007199254740991, got {:?}",
                wire.fire_at_ms
            )));
        }
        Ok(Self {
            fire_at_ms: wire.fire_at_ms,
            delivery: wire.delivery,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Drafts {
    pub tag: DraftsTag,
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<PageCursor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for Drafts {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: DraftsTag,
            session: Id,
            #[serde(default, deserialize_with = "present")]
            after: Option<PageCursor>,
            #[serde(default, deserialize_with = "present")]
            expected: Option<Count>,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Drafts.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }

        for value in wire.expected.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Drafts.expected: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            after: wire.after,
            expected: wire.expected,
        })
    }
}

pub type DraftsGone = Vec<DraftGone>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum DraftsTag {
    #[serde(rename = "drafts")]
    Drafts,
}
impl TryFrom<String> for DraftsTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "drafts" => Ok(Self::Drafts),
            _ => Err(format!("expected DraftsTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DropDraft {
    pub tag: DropDraftTag,
    pub operation: Id,
    pub session: Id,
    pub draft: DraftMark,
}
impl<'de> serde::Deserialize<'de> for DropDraft {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: DropDraftTag,
            operation: Id,
            session: Id,
            draft: DraftMark,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DropDraft.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "DropDraft.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            draft: wire.draft,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum DropDraftTag {
    #[serde(rename = "drop_draft")]
    DropDraft,
}
impl TryFrom<String> for DropDraftTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "drop_draft" => Ok(Self::DropDraft),
            _ => Err(format!("expected DropDraftTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Editing {
    pub id: Id,
    pub token: Id,
}
impl<'de> serde::Deserialize<'de> for Editing {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            token: Id,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Editing.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.token.len() > 128
            || !wire.token.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.token.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Editing.token: expected Id token up to 128, got {:?}",
                wire.token
            )));
        }
        Ok(Self {
            id: wire.id,
            token: wire.token,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EndAnyway {
    pub tag: EndAnywayTag,
    pub operation: Id,
    pub session: Id,
    pub end_id: Id,
}
impl<'de> serde::Deserialize<'de> for EndAnyway {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: EndAnywayTag,
            operation: Id,
            session: Id,
            end_id: Id,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "EndAnyway.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "EndAnyway.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.end_id.len() > 128
            || !wire.end_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.end_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "EndAnyway.end_id: expected Id token up to 128, got {:?}",
                wire.end_id
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            end_id: wire.end_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum EndAnywayTag {
    #[serde(rename = "end_anyway")]
    EndAnyway,
}
impl TryFrom<String> for EndAnywayTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "end_anyway" => Ok(Self::EndAnyway),
            _ => Err(format!("expected EndAnywayTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EndWorker {
    pub tag: EndWorkerTag,
    pub operation: Id,
    pub session: Id,
    pub attempt_id: Id,
}
impl<'de> serde::Deserialize<'de> for EndWorker {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: EndWorkerTag,
            operation: Id,
            session: Id,
            attempt_id: Id,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "EndWorker.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "EndWorker.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.attempt_id.len() > 128
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "EndWorker.attempt_id: expected Id token up to 128, got {:?}",
                wire.attempt_id
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            attempt_id: wire.attempt_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum EndWorkerTag {
    #[serde(rename = "end_worker")]
    EndWorker,
}
impl TryFrom<String> for EndWorkerTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "end_worker" => Ok(Self::EndWorker),
            _ => Err(format!("expected EndWorkerTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Ended {
    pub tag: EndedTag,
    pub reason: HeldReason,
}
impl<'de> serde::Deserialize<'de> for Ended {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: EndedTag,
            reason: HeldReason,
        }
        let wire: Wire = object(d)?;

        if wire.reason.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Ended.reason: expected length <= 512, got {:?}",
                wire.reason.chars().count()
            )));
        }
        if wire.reason.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "Ended.reason: expected nonblank text, got {:?}",
                wire.reason.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum EndedTag {
    #[serde(rename = "ended")]
    Ended,
}
impl TryFrom<String> for EndedTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "ended" => Ok(Self::Ended),
            _ => Err(format!("expected EndedTag, got {:?}", value)),
        }
    }
}

pub type Entries = Vec<Entry>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<CallOrigin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_session: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steers: Option<Steers>,
    pub prompt: Id,
    pub text: PromptText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Attachments>,
    pub state: Visible,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved: Option<CallFlag>,
}
impl<'de> serde::Deserialize<'de> for Entry {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            origin: Option<CallOrigin>,
            #[serde(default, deserialize_with = "present")]
            from_session: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            steers: Option<Steers>,
            prompt: Id,
            text: PromptText,
            #[serde(default, deserialize_with = "present")]
            content: Option<Attachments>,
            state: Visible,
            #[serde(default, deserialize_with = "present")]
            moved: Option<CallFlag>,
        }
        let wire: Wire = object(d)?;

        for value in wire.from_session.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Entry.from_session: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.steers.as_slice() {
            if value.len() > 128 {
                return Err(serde::de::Error::custom(format!(
                    "Entry.steers: expected length <= 128, got {:?}",
                    value.len()
                )));
            }
        }
        if wire.prompt.len() > 128
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Entry.prompt: expected Id token up to 128, got {:?}",
                wire.prompt
            )));
        }
        if wire.text.chars().count() > 262144 {
            return Err(serde::de::Error::custom(format!(
                "Entry.text: expected length <= 262144, got {:?}",
                wire.text.chars().count()
            )));
        }
        for value in wire.content.as_slice() {
            if value.len() > 8 {
                return Err(serde::de::Error::custom(format!(
                    "Entry.content: expected length <= 8, got {:?}",
                    value.len()
                )));
            }
        }

        Ok(Self {
            origin: wire.origin,
            from_session: wire.from_session,
            steers: wire.steers,
            prompt: wire.prompt,
            text: wire.text,
            content: wire.content,
            state: wire.state,
            moved: wire.moved,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Erase {
    pub tag: EraseTag,
    pub operation: Id,
    pub sessions: TrashItems,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drafts: Option<TrashDrafts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folders: Option<FolderPlan>,
}
impl<'de> serde::Deserialize<'de> for Erase {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: EraseTag,
            operation: Id,
            sessions: TrashItems,
            #[serde(default, deserialize_with = "present")]
            drafts: Option<TrashDrafts>,
            #[serde(default, deserialize_with = "present")]
            folders: Option<FolderPlan>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Erase.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.sessions.len() > 1000 {
            return Err(serde::de::Error::custom(format!(
                "Erase.sessions: expected length <= 1000, got {:?}",
                wire.sessions.len()
            )));
        }
        for value in wire.drafts.as_slice() {
            if value.len() > 500 {
                return Err(serde::de::Error::custom(format!(
                    "Erase.drafts: expected length <= 500, got {:?}",
                    value.len()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            sessions: wire.sessions,
            drafts: wire.drafts,
            folders: wire.folders,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum EraseTag {
    #[serde(rename = "erase")]
    Erase,
}
impl TryFrom<String> for EraseTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "erase" => Ok(Self::Erase),
            _ => Err(format!("expected EraseTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Erased {
    pub tag: ErasedTag,
    pub operation: Id,
}
impl<'de> serde::Deserialize<'de> for Erased {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ErasedTag,
            operation: Id,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Erased.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ErasedTag {
    #[serde(rename = "erased")]
    Erased,
}
impl TryFrom<String> for ErasedTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "erased" => Ok(Self::Erased),
            _ => Err(format!("expected ErasedTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ErrorTag {
    #[serde(rename = "error")]
    Error,
}
impl TryFrom<String> for ErrorTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "error" => Ok(Self::Error),
            _ => Err(format!("expected ErrorTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Event {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<PinMeta>,
    pub position: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<AnswerInput>,
    pub frame: FrameText,
}
impl<'de> serde::Deserialize<'de> for Event {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            card: Option<PinMeta>,
            position: Count,
            #[serde(default, deserialize_with = "present")]
            prompt: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            answer: Option<AnswerInput>,
            frame: FrameText,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.position) {
            return Err(serde::de::Error::custom(format!(
                "Event.position: expected 0..=9007199254740991, got {:?}",
                wire.position
            )));
        }
        for value in wire.prompt.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Event.prompt: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.answer.as_slice() {
            if value.chars().count() > 65536 {
                return Err(serde::de::Error::custom(format!(
                    "Event.answer: expected length <= 65536, got {:?}",
                    value.chars().count()
                )));
            }
        }
        if wire.frame.chars().count() > 33554432 {
            return Err(serde::de::Error::custom(format!(
                "Event.frame: expected length <= 33554432, got {:?}",
                wire.frame.chars().count()
            )));
        }
        Ok(Self {
            card: wire.card,
            position: wire.position,
            prompt: wire.prompt,
            answer: wire.answer,
            frame: wire.frame,
        })
    }
}

pub type Events = Vec<Event>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExplainAsk {
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reuse: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for ExplainAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            #[serde(default, deserialize_with = "present")]
            reuse: Option<Id>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ExplainAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        for value in wire.reuse.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "ExplainAsk.reuse: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            reuse: wire.reuse,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExplainPoint {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reuse: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for ExplainPoint {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            message: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            reuse: Option<Id>,
        }
        let wire: Wire = object(d)?;
        for value in wire.message.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "ExplainPoint.message: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.reuse.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "ExplainPoint.reuse: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            message: wire.message,
            reuse: wire.reuse,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExtensionAsk {
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<ExtensionResource>,
}
impl<'de> serde::Deserialize<'de> for ExtensionAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            #[serde(default, deserialize_with = "present")]
            resource: Option<ExtensionResource>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ExtensionAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            session: wire.session,
            resource: wire.resource,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExtensionResource {
    pub plugin: ResourceName,
    pub version: ResourceName,
    pub digest: ResourceName,
    pub remote: ResourceName,
    pub view: ResourceName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<ResourceNumber>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<ResourceFilter>,
    pub page: ResourcePage,
}
impl<'de> serde::Deserialize<'de> for ExtensionResource {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            plugin: ResourceName,
            version: ResourceName,
            digest: ResourceName,
            remote: ResourceName,
            view: ResourceName,
            #[serde(default, deserialize_with = "present")]
            item: Option<ResourceNumber>,
            #[serde(default, deserialize_with = "present")]
            filter: Option<ResourceFilter>,
            page: ResourcePage,
        }
        let wire: Wire = object(d)?;
        if wire.plugin.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.plugin: expected length <= 256, got {:?}",
                wire.plugin.chars().count()
            )));
        }
        if wire.plugin.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.plugin: expected nonblank text, got {:?}",
                wire.plugin.chars().count()
            )));
        }
        if wire.version.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.version: expected length <= 256, got {:?}",
                wire.version.chars().count()
            )));
        }
        if wire.version.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.version: expected nonblank text, got {:?}",
                wire.version.chars().count()
            )));
        }
        if wire.digest.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.digest: expected length <= 256, got {:?}",
                wire.digest.chars().count()
            )));
        }
        if wire.digest.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.digest: expected nonblank text, got {:?}",
                wire.digest.chars().count()
            )));
        }
        if wire.remote.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.remote: expected length <= 256, got {:?}",
                wire.remote.chars().count()
            )));
        }
        if wire.remote.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.remote: expected nonblank text, got {:?}",
                wire.remote.chars().count()
            )));
        }
        if wire.view.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.view: expected length <= 256, got {:?}",
                wire.view.chars().count()
            )));
        }
        if wire.view.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.view: expected nonblank text, got {:?}",
                wire.view.chars().count()
            )));
        }
        for value in wire.item.as_slice() {
            if value.chars().count() > 24 {
                return Err(serde::de::Error::custom(format!(
                    "ExtensionResource.item: expected length <= 24, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "ExtensionResource.item: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.filter.as_slice() {
            if value.chars().count() > 64 {
                return Err(serde::de::Error::custom(format!(
                    "ExtensionResource.filter: expected length <= 64, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "ExtensionResource.filter: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        if !(1..=1000).contains(&wire.page) {
            return Err(serde::de::Error::custom(format!(
                "ExtensionResource.page: expected 1..=1000, got {:?}",
                wire.page
            )));
        }
        Ok(Self {
            plugin: wire.plugin,
            version: wire.version,
            digest: wire.digest,
            remote: wire.remote,
            view: wire.view,
            item: wire.item,
            filter: wire.filter,
            page: wire.page,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileAsk {
    pub session: Id,
    pub path: FileName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<Detail>,
}
impl<'de> serde::Deserialize<'de> for FileAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            path: FileName,
            #[serde(default, deserialize_with = "present")]
            offset: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            revision: Option<Detail>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FileAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "FileAsk.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "FileAsk.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        for value in wire.offset.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "FileAsk.offset: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.revision.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "FileAsk.revision: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            path: wire.path,
            offset: wire.offset,
            revision: wire.revision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileBlob {
    pub path: FileName,
    pub oid: UploadDigest,
}
impl<'de> serde::Deserialize<'de> for FileBlob {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            path: FileName,
            oid: UploadDigest,
        }
        let wire: Wire = object(d)?;
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "FileBlob.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "FileBlob.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.oid.len() > 64
            || !wire
                .oid
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .oid
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "FileBlob.oid: expected UploadDigest token up to 64, got {:?}",
                wire.oid
            )));
        }
        Ok(Self {
            path: wire.path,
            oid: wire.oid,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileBlobAsk {
    pub session: Id,
    pub path: FileName,
}
impl<'de> serde::Deserialize<'de> for FileBlobAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            path: FileName,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FileBlobAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "FileBlobAsk.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "FileBlobAsk.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        Ok(Self {
            session: wire.session,
            path: wire.path,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileDiff {
    pub text: FileText,
    pub limited: CallFlag,
    pub mark: Id,
}
impl<'de> serde::Deserialize<'de> for FileDiff {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            text: FileText,
            limited: CallFlag,
            mark: Id,
        }
        let wire: Wire = object(d)?;
        if wire.text.chars().count() > 524288 {
            return Err(serde::de::Error::custom(format!(
                "FileDiff.text: expected length <= 524288, got {:?}",
                wire.text.chars().count()
            )));
        }

        if wire.mark.len() > 128
            || !wire.mark.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.mark.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FileDiff.mark: expected Id token up to 128, got {:?}",
                wire.mark
            )));
        }
        Ok(Self {
            text: wire.text,
            limited: wire.limited,
            mark: wire.mark,
        })
    }
}

pub type FileName = String;

pub type FileNames = Vec<FileName>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FilePart {
    pub size: Count,
    pub revision: Detail,
    pub text: FileText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limited: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for FilePart {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            size: Count,
            revision: Detail,
            text: FileText,
            #[serde(default, deserialize_with = "present")]
            media: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            binary: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            limited: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            next: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.size) {
            return Err(serde::de::Error::custom(format!(
                "FilePart.size: expected 0..=9007199254740991, got {:?}",
                wire.size
            )));
        }
        if wire.revision.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "FilePart.revision: expected length <= 512, got {:?}",
                wire.revision.chars().count()
            )));
        }
        if wire.text.chars().count() > 524288 {
            return Err(serde::de::Error::custom(format!(
                "FilePart.text: expected length <= 524288, got {:?}",
                wire.text.chars().count()
            )));
        }
        for value in wire.media.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "FilePart.media: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }

        for value in wire.next.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "FilePart.next: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            size: wire.size,
            revision: wire.revision,
            text: wire.text,
            media: wire.media,
            binary: wire.binary,
            limited: wire.limited,
            next: wire.next,
        })
    }
}

pub type FilePath = String;

pub type FileQuery = String;

pub type FileText = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Files {
    pub files: FileNames,
}
impl<'de> serde::Deserialize<'de> for Files {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            files: FileNames,
        }
        let wire: Wire = object(d)?;
        if wire.files.len() > 20 {
            return Err(serde::de::Error::custom(format!(
                "Files.files: expected length <= 20, got {:?}",
                wire.files.len()
            )));
        }
        for item in &wire.files {
            if item.chars().count() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "Files.files[]: expected length <= 1024, got {:?}",
                    item.chars().count()
                )));
            }
            if item.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "Files.files[]: expected nonblank text, got {:?}",
                    item.chars().count()
                )));
            }
        }
        Ok(Self { files: wire.files })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FilesAsk {
    pub session: Id,
    pub query: FileQuery,
}
impl<'de> serde::Deserialize<'de> for FilesAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            query: FileQuery,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FilesAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.query.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "FilesAsk.query: expected length <= 256, got {:?}",
                wire.query.chars().count()
            )));
        }
        Ok(Self {
            session: wire.session,
            query: wire.query,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Folder {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed_ms: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trash_batch: Option<Id>,
    pub id: Id,
    pub name: FolderName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<FolderProject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defaults: Option<FolderSettings>,
}
impl<'de> serde::Deserialize<'de> for Folder {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            trashed_ms: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            trash_batch: Option<Id>,
            id: Id,
            name: FolderName,
            #[serde(default, deserialize_with = "present")]
            parent: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            project: Option<FolderProject>,
            #[serde(default, deserialize_with = "present")]
            defaults: Option<FolderSettings>,
        }
        let wire: Wire = object(d)?;
        for value in wire.trashed_ms.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Folder.trashed_ms: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.trash_batch.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Folder.trash_batch: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Folder.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.name.chars().count() > 320 {
            return Err(serde::de::Error::custom(format!(
                "Folder.name: expected length <= 320, got {:?}",
                wire.name.chars().count()
            )));
        }
        if wire.name.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "Folder.name: expected nonblank text, got {:?}",
                wire.name.chars().count()
            )));
        }
        for value in wire.parent.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Folder.parent: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.project.as_slice() {
            if value.chars().count() > 255 {
                return Err(serde::de::Error::custom(format!(
                    "Folder.project: expected length <= 255, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "Folder.project: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.defaults.as_slice() {
            if value.len() > 8 {
                return Err(serde::de::Error::custom(format!(
                    "Folder.defaults: expected length <= 8, got {:?}",
                    value.len()
                )));
            }
        }
        Ok(Self {
            trashed_ms: wire.trashed_ms,
            trash_batch: wire.trash_batch,
            id: wire.id,
            name: wire.name,
            parent: wire.parent,
            project: wire.project,
            defaults: wire.defaults,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderAsk {
    pub operation: Id,
    pub change: FolderChange,
}
impl<'de> serde::Deserialize<'de> for FolderAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            operation: Id,
            change: FolderChange,
        }
        let wire: Wire = object(d)?;
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FolderAsk.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        Ok(Self {
            operation: wire.operation,
            change: wire.change,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderBind {
    pub tag: FolderBindTag,
    pub id: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<FolderProject>,
}
impl<'de> serde::Deserialize<'de> for FolderBind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FolderBindTag,
            id: Id,
            #[serde(default, deserialize_with = "present")]
            project: Option<FolderProject>,
        }
        let wire: Wire = object(d)?;

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FolderBind.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        for value in wire.project.as_slice() {
            if value.chars().count() > 255 {
                return Err(serde::de::Error::custom(format!(
                    "FolderBind.project: expected length <= 255, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "FolderBind.project: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            id: wire.id,
            project: wire.project,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FolderBindTag {
    #[serde(rename = "bind")]
    Bind,
}
impl TryFrom<String> for FolderBindTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "bind" => Ok(Self::Bind),
            _ => Err(format!("expected FolderBindTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum FolderChange {
    FolderTrash(FolderTrash),
    FolderRestore(FolderRestore),
    SidebarDetach(SidebarDetach),
    FolderDefaults(FolderDefaults),
    FolderCreate(FolderCreate),
    FolderRename(FolderRename),
    FolderMove(FolderMove),
    FolderSort(FolderSort),
    FolderBind(FolderBind),
    FolderFile(FolderFile),
    FolderRemove(FolderRemove),
    SortSessions(SortSessions),
    SortRows(SortRows),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderCreate {
    pub tag: FolderCreateTag,
    pub id: Id,
    pub name: FolderName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<FolderProject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defaults: Option<FolderSettings>,
}
impl<'de> serde::Deserialize<'de> for FolderCreate {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FolderCreateTag,
            id: Id,
            name: FolderName,
            #[serde(default, deserialize_with = "present")]
            parent: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            project: Option<FolderProject>,
            #[serde(default, deserialize_with = "present")]
            defaults: Option<FolderSettings>,
        }
        let wire: Wire = object(d)?;

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FolderCreate.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.name.chars().count() > 320 {
            return Err(serde::de::Error::custom(format!(
                "FolderCreate.name: expected length <= 320, got {:?}",
                wire.name.chars().count()
            )));
        }
        if wire.name.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "FolderCreate.name: expected nonblank text, got {:?}",
                wire.name.chars().count()
            )));
        }
        for value in wire.parent.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "FolderCreate.parent: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.project.as_slice() {
            if value.chars().count() > 255 {
                return Err(serde::de::Error::custom(format!(
                    "FolderCreate.project: expected length <= 255, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "FolderCreate.project: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.defaults.as_slice() {
            if value.len() > 8 {
                return Err(serde::de::Error::custom(format!(
                    "FolderCreate.defaults: expected length <= 8, got {:?}",
                    value.len()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            id: wire.id,
            name: wire.name,
            parent: wire.parent,
            project: wire.project,
            defaults: wire.defaults,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FolderCreateTag {
    #[serde(rename = "create")]
    Create,
}
impl TryFrom<String> for FolderCreateTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "create" => Ok(Self::Create),
            _ => Err(format!("expected FolderCreateTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderDefaults {
    pub tag: FolderDefaultsTag,
    pub id: Id,
    pub values: FolderSettings,
    pub inherit: InheritedFields,
}
impl<'de> serde::Deserialize<'de> for FolderDefaults {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FolderDefaultsTag,
            id: Id,
            values: FolderSettings,
            inherit: InheritedFields,
        }
        let wire: Wire = object(d)?;

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FolderDefaults.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.values.len() > 8 {
            return Err(serde::de::Error::custom(format!(
                "FolderDefaults.values: expected length <= 8, got {:?}",
                wire.values.len()
            )));
        }
        if wire.inherit.len() > 8 {
            return Err(serde::de::Error::custom(format!(
                "FolderDefaults.inherit: expected length <= 8, got {:?}",
                wire.inherit.len()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            id: wire.id,
            values: wire.values,
            inherit: wire.inherit,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FolderDefaultsTag {
    #[serde(rename = "defaults")]
    Defaults,
}
impl TryFrom<String> for FolderDefaultsTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "defaults" => Ok(Self::Defaults),
            _ => Err(format!("expected FolderDefaultsTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderFile {
    pub tag: FolderFileTag,
    pub sessions: PlacedSessions,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for FolderFile {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FolderFileTag,
            sessions: PlacedSessions,
            #[serde(default, deserialize_with = "present")]
            folder: Option<Id>,
        }
        let wire: Wire = object(d)?;

        if wire.sessions.len() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "FolderFile.sessions: expected length <= 4096, got {:?}",
                wire.sessions.len()
            )));
        }
        for item in &wire.sessions {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "FolderFile.sessions[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        for value in wire.folder.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "FolderFile.folder: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            sessions: wire.sessions,
            folder: wire.folder,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FolderFileTag {
    #[serde(rename = "file")]
    File,
}
impl TryFrom<String> for FolderFileTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "file" => Ok(Self::File),
            _ => Err(format!("expected FolderFileTag, got {:?}", value)),
        }
    }
}

pub type FolderIds = Vec<Id>;

pub type FolderList = Vec<Folder>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderMove {
    pub tag: FolderMoveTag,
    pub id: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for FolderMove {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FolderMoveTag,
            id: Id,
            #[serde(default, deserialize_with = "present")]
            parent: Option<Id>,
        }
        let wire: Wire = object(d)?;

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FolderMove.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        for value in wire.parent.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "FolderMove.parent: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            id: wire.id,
            parent: wire.parent,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FolderMoveTag {
    #[serde(rename = "move")]
    Move,
}
impl TryFrom<String> for FolderMoveTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "move" => Ok(Self::Move),
            _ => Err(format!("expected FolderMoveTag, got {:?}", value)),
        }
    }
}

pub type FolderName = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderPlace {
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for FolderPlace {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            #[serde(default, deserialize_with = "present")]
            folder: Option<Id>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FolderPlace.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        for value in wire.folder.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "FolderPlace.folder: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            folder: wire.folder,
        })
    }
}

pub type FolderPlaces = Vec<FolderPlace>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderPlan {
    pub revision: Count,
    pub items: TrashFolders,
}
impl<'de> serde::Deserialize<'de> for FolderPlan {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            revision: Count,
            items: TrashFolders,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "FolderPlan.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if wire.items.len() > 256 {
            return Err(serde::de::Error::custom(format!(
                "FolderPlan.items: expected length <= 256, got {:?}",
                wire.items.len()
            )));
        }
        Ok(Self {
            revision: wire.revision,
            items: wire.items,
        })
    }
}

pub type FolderProject = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderRemove {
    pub tag: FolderRemoveTag,
    pub id: Id,
}
impl<'de> serde::Deserialize<'de> for FolderRemove {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FolderRemoveTag,
            id: Id,
        }
        let wire: Wire = object(d)?;

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FolderRemove.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        Ok(Self {
            tag: wire.tag,
            id: wire.id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FolderRemoveTag {
    #[serde(rename = "remove")]
    Remove,
}
impl TryFrom<String> for FolderRemoveTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "remove" => Ok(Self::Remove),
            _ => Err(format!("expected FolderRemoveTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderRename {
    pub tag: FolderRenameTag,
    pub id: Id,
    pub name: FolderName,
}
impl<'de> serde::Deserialize<'de> for FolderRename {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FolderRenameTag,
            id: Id,
            name: FolderName,
        }
        let wire: Wire = object(d)?;

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FolderRename.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.name.chars().count() > 320 {
            return Err(serde::de::Error::custom(format!(
                "FolderRename.name: expected length <= 320, got {:?}",
                wire.name.chars().count()
            )));
        }
        if wire.name.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "FolderRename.name: expected nonblank text, got {:?}",
                wire.name.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            id: wire.id,
            name: wire.name,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FolderRenameTag {
    #[serde(rename = "rename")]
    Rename,
}
impl TryFrom<String> for FolderRenameTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "rename" => Ok(Self::Rename),
            _ => Err(format!("expected FolderRenameTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderRestore {
    pub tag: FolderRestoreTag,
    pub id: Id,
    pub revision: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for FolderRestore {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FolderRestoreTag,
            id: Id,
            revision: Count,
            #[serde(default, deserialize_with = "present")]
            receipt: Option<Id>,
        }
        let wire: Wire = object(d)?;

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FolderRestore.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "FolderRestore.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        for value in wire.receipt.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "FolderRestore.receipt: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            id: wire.id,
            revision: wire.revision,
            receipt: wire.receipt,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FolderRestoreTag {
    #[serde(rename = "folder_restore")]
    FolderRestore,
}
impl TryFrom<String> for FolderRestoreTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "folder_restore" => Ok(Self::FolderRestore),
            _ => Err(format!("expected FolderRestoreTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderSetting {
    pub field: DefaultField,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<DefaultText>,
}
impl<'de> serde::Deserialize<'de> for FolderSetting {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            field: DefaultField,
            #[serde(default, deserialize_with = "present")]
            value: Option<DefaultText>,
        }
        let wire: Wire = object(d)?;

        for value in wire.value.as_slice() {
            if value.chars().count() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "FolderSetting.value: expected length <= 1024, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "FolderSetting.value: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            field: wire.field,
            value: wire.value,
        })
    }
}

pub type FolderSettings = Vec<FolderSetting>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderSort {
    pub tag: FolderSortTag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<Id>,
    pub order: FolderIds,
}
impl<'de> serde::Deserialize<'de> for FolderSort {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FolderSortTag,
            #[serde(default, deserialize_with = "present")]
            parent: Option<Id>,
            order: FolderIds,
        }
        let wire: Wire = object(d)?;

        for value in wire.parent.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "FolderSort.parent: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        if wire.order.len() > 256 {
            return Err(serde::de::Error::custom(format!(
                "FolderSort.order: expected length <= 256, got {:?}",
                wire.order.len()
            )));
        }
        for item in &wire.order {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "FolderSort.order[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            parent: wire.parent,
            order: wire.order,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FolderSortTag {
    #[serde(rename = "sort")]
    Sort,
}
impl TryFrom<String> for FolderSortTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "sort" => Ok(Self::Sort),
            _ => Err(format!("expected FolderSortTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FolderTrash {
    pub tag: FolderTrashTag,
    pub id: Id,
    pub revision: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only: Option<CallFlag>,
}
impl<'de> serde::Deserialize<'de> for FolderTrash {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FolderTrashTag,
            id: Id,
            revision: Count,
            #[serde(default, deserialize_with = "present")]
            only: Option<CallFlag>,
        }
        let wire: Wire = object(d)?;

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FolderTrash.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "FolderTrash.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        Ok(Self {
            tag: wire.tag,
            id: wire.id,
            revision: wire.revision,
            only: wire.only,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FolderTrashTag {
    #[serde(rename = "folder_trash")]
    FolderTrash,
}
impl TryFrom<String> for FolderTrashTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "folder_trash" => Ok(Self::FolderTrash),
            _ => Err(format!("expected FolderTrashTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Folders {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lifted_drafts: Option<LiftedDrafts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detached: Option<PlacedSessions>,
    pub revision: Count,
    pub folders: FolderList,
    pub places: FolderPlaces,
    pub sessions: RowKeys,
    pub rows: RowKeys,
}
impl<'de> serde::Deserialize<'de> for Folders {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            lifted_drafts: Option<LiftedDrafts>,
            #[serde(default, deserialize_with = "present")]
            detached: Option<PlacedSessions>,
            revision: Count,
            folders: FolderList,
            places: FolderPlaces,
            sessions: RowKeys,
            rows: RowKeys,
        }
        let wire: Wire = object(d)?;
        for value in wire.lifted_drafts.as_slice() {
            if value.len() > 4096 {
                return Err(serde::de::Error::custom(format!(
                    "Folders.lifted_drafts: expected length <= 4096, got {:?}",
                    value.len()
                )));
            }
        }
        for value in wire.detached.as_slice() {
            if value.len() > 4096 {
                return Err(serde::de::Error::custom(format!(
                    "Folders.detached: expected length <= 4096, got {:?}",
                    value.len()
                )));
            }
            for item in value {
                if item.len() > 128
                    || !item.starts_with(|c: char| {
                        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                    })
                    || !item.chars().skip(1).all(|c| {
                        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-"
                            .contains(c)
                    })
                {
                    return Err(serde::de::Error::custom(format!(
                        "Folders.detached[]: expected Id token up to 128, got {:?}",
                        item
                    )));
                }
            }
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "Folders.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if wire.folders.len() > 256 {
            return Err(serde::de::Error::custom(format!(
                "Folders.folders: expected length <= 256, got {:?}",
                wire.folders.len()
            )));
        }
        if wire.places.len() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "Folders.places: expected length <= 4096, got {:?}",
                wire.places.len()
            )));
        }
        if wire.sessions.len() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "Folders.sessions: expected length <= 4096, got {:?}",
                wire.sessions.len()
            )));
        }
        for item in &wire.sessions {
            if item.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Folders.sessions[]: expected length <= 512, got {:?}",
                    item.chars().count()
                )));
            }
            if item.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "Folders.sessions[]: expected nonblank text, got {:?}",
                    item.chars().count()
                )));
            }
        }
        if wire.rows.len() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "Folders.rows: expected length <= 4096, got {:?}",
                wire.rows.len()
            )));
        }
        for item in &wire.rows {
            if item.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Folders.rows[]: expected length <= 512, got {:?}",
                    item.chars().count()
                )));
            }
            if item.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "Folders.rows[]: expected nonblank text, got {:?}",
                    item.chars().count()
                )));
            }
        }
        Ok(Self {
            lifted_drafts: wire.lifted_drafts,
            detached: wire.detached,
            revision: wire.revision,
            folders: wire.folders,
            places: wire.places,
            sessions: wire.sessions,
            rows: wire.rows,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FollowAsk {
    pub session: Id,
    pub after: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for FollowAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            after: Count,
            #[serde(default, deserialize_with = "present")]
            finished: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "FollowAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.after) {
            return Err(serde::de::Error::custom(format!(
                "FollowAsk.after: expected 0..=9007199254740991, got {:?}",
                wire.after
            )));
        }
        for value in wire.finished.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "FollowAsk.finished: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            after: wire.after,
            finished: wire.finished,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Followed {
    pub page: Transcript,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<RecordPage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for Followed {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            page: Transcript,
            #[serde(default, deserialize_with = "present")]
            record: Option<RecordPage>,
            #[serde(default, deserialize_with = "present")]
            order: Option<Count>,
        }
        let wire: Wire = object(d)?;

        for value in wire.order.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Followed.order: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            page: wire.page,
            record: wire.record,
            order: wire.order,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Fork {
    pub tag: ForkTag,
    pub operation: Id,
    pub session: Id,
    pub source: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<ForkTarget>,
}
impl<'de> serde::Deserialize<'de> for Fork {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ForkTag,
            operation: Id,
            session: Id,
            source: Id,
            #[serde(default, deserialize_with = "present")]
            message: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            target: Option<ForkTarget>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Fork.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Fork.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.source.len() > 128
            || !wire.source.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.source.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Fork.source: expected Id token up to 128, got {:?}",
                wire.source
            )));
        }
        for value in wire.message.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Fork.message: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            source: wire.source,
            message: wire.message,
            target: wire.target,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ForkTag {
    #[serde(rename = "fork")]
    Fork,
}
impl TryFrom<String> for ForkTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "fork" => Ok(Self::Fork),
            _ => Err(format!("expected ForkTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ForkTarget {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherit: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree: Option<CopiedTree>,
}
impl<'de> serde::Deserialize<'de> for ForkTarget {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            agent: Option<AgentRef>,
            #[serde(default, deserialize_with = "present")]
            before: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            provider: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            account: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            project: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            linked: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            inherit: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            model: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            effort: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            tree: Option<CopiedTree>,
        }
        let wire: Wire = object(d)?;

        for value in wire.before.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "ForkTarget.before: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.provider.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "ForkTarget.provider: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.account.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "ForkTarget.account: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.project.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "ForkTarget.project: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

        for value in wire.model.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "ForkTarget.model: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.effort.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "ForkTarget.effort: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            agent: wire.agent,
            before: wire.before,
            provider: wire.provider,
            account: wire.account,
            project: wire.project,
            linked: wire.linked,
            inherit: wire.inherit,
            model: wire.model,
            effort: wire.effort,
            tree: wire.tree,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Forked {
    pub session: Id,
    pub before: Count,
}
impl<'de> serde::Deserialize<'de> for Forked {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            before: Count,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Forked.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.before) {
            return Err(serde::de::Error::custom(format!(
                "Forked.before: expected 0..=9007199254740991, got {:?}",
                wire.before
            )));
        }
        Ok(Self {
            session: wire.session,
            before: wire.before,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FoundBy {
    #[serde(rename = "session")]
    Session,
    #[serde(rename = "notice")]
    Notice,
}
impl TryFrom<String> for FoundBy {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "session" => Ok(Self::Session),
            "notice" => Ok(Self::Notice),
            _ => Err(format!("expected FoundBy, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FoundMessage {
    pub position: Count,
    pub person: CallFlag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<FoundBy>,
    pub text: Detail,
}
impl<'de> serde::Deserialize<'de> for FoundMessage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            position: Count,
            person: CallFlag,
            #[serde(default, deserialize_with = "present")]
            by: Option<FoundBy>,
            text: Detail,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.position) {
            return Err(serde::de::Error::custom(format!(
                "FoundMessage.position: expected 0..=9007199254740991, got {:?}",
                wire.position
            )));
        }

        if wire.text.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "FoundMessage.text: expected length <= 512, got {:?}",
                wire.text.chars().count()
            )));
        }
        Ok(Self {
            position: wire.position,
            person: wire.person,
            by: wire.by,
            text: wire.text,
        })
    }
}

pub type FoundMessages = Vec<FoundMessage>;

pub type FrameText = String;

pub type GitParents = Vec<UploadDigest>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Gone {
    pub tag: GoneTag,
    pub sessions: PlacedSessions,
}
impl<'de> serde::Deserialize<'de> for Gone {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: GoneTag,
            sessions: PlacedSessions,
        }
        let wire: Wire = object(d)?;

        if wire.sessions.len() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "Gone.sessions: expected length <= 4096, got {:?}",
                wire.sessions.len()
            )));
        }
        for item in &wire.sessions {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Gone.sessions[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            sessions: wire.sessions,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GoneItem {
    pub session: Id,
    pub archived: CallFlag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forked: Option<Forked>,
}
impl<'de> serde::Deserialize<'de> for GoneItem {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            archived: CallFlag,
            #[serde(default, deserialize_with = "present")]
            forked: Option<Forked>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "GoneItem.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }

        Ok(Self {
            session: wire.session,
            archived: wire.archived,
            forked: wire.forked,
        })
    }
}

pub type GoneItems = Vec<GoneItem>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum GoneTag {
    #[serde(rename = "gone")]
    Gone,
}
impl TryFrom<String> for GoneTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "gone" => Ok(Self::Gone),
            _ => Err(format!("expected GoneTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Handoff {
    pub session: Id,
    pub action: HandoffAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<PromptText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<ForkTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<LinkedSources>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<DraftMark>,
}
impl<'de> serde::Deserialize<'de> for Handoff {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            action: HandoffAction,
            #[serde(default, deserialize_with = "present")]
            revision: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            operation: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            text: Option<PromptText>,
            #[serde(default, deserialize_with = "present")]
            target: Option<ForkTarget>,
            #[serde(default, deserialize_with = "present")]
            machine: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            sources: Option<LinkedSources>,
            #[serde(default, deserialize_with = "present")]
            draft: Option<DraftMark>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Handoff.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }

        for value in wire.revision.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Handoff.revision: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.operation.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Handoff.operation: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.text.as_slice() {
            if value.chars().count() > 262144 {
                return Err(serde::de::Error::custom(format!(
                    "Handoff.text: expected length <= 262144, got {:?}",
                    value.chars().count()
                )));
            }
        }

        for value in wire.machine.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Handoff.machine: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.sources.as_slice() {
            if value.len() > 32 {
                return Err(serde::de::Error::custom(format!(
                    "Handoff.sources: expected length <= 32, got {:?}",
                    value.len()
                )));
            }
            for item in value {
                if item.len() > 128
                    || !item.starts_with(|c: char| {
                        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                    })
                    || !item.chars().skip(1).all(|c| {
                        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-"
                            .contains(c)
                    })
                {
                    return Err(serde::de::Error::custom(format!(
                        "Handoff.sources[]: expected Id token up to 128, got {:?}",
                        item
                    )));
                }
            }
        }
        Ok(Self {
            session: wire.session,
            action: wire.action,
            revision: wire.revision,
            operation: wire.operation,
            text: wire.text,
            target: wire.target,
            machine: wire.machine,
            sources: wire.sources,
            draft: wire.draft,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum HandoffAction {
    #[serde(rename = "read")]
    Read,
    #[serde(rename = "stage")]
    Stage,
    #[serde(rename = "send")]
    Send,
    #[serde(rename = "resume")]
    Resume,
}
impl TryFrom<String> for HandoffAction {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "read" => Ok(Self::Read),
            "stage" => Ok(Self::Stage),
            "send" => Ok(Self::Send),
            "resume" => Ok(Self::Resume),
            _ => Err(format!("expected HandoffAction, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HandoffView {
    pub available: LinkedSources,
    pub revision: Count,
    pub applied: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<ForkTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<Id>,
    pub sources: LinkedSources,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<Id>,
    pub resumed: CallFlag,
}
impl<'de> serde::Deserialize<'de> for HandoffView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            available: LinkedSources,
            revision: Count,
            applied: Count,
            #[serde(default, deserialize_with = "present")]
            target: Option<ForkTarget>,
            #[serde(default, deserialize_with = "present")]
            machine: Option<Id>,
            sources: LinkedSources,
            #[serde(default, deserialize_with = "present")]
            operation: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            destination: Option<Id>,
            resumed: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.available.len() > 32 {
            return Err(serde::de::Error::custom(format!(
                "HandoffView.available: expected length <= 32, got {:?}",
                wire.available.len()
            )));
        }
        for item in &wire.available {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "HandoffView.available[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "HandoffView.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if !(0..=9007199254740991).contains(&wire.applied) {
            return Err(serde::de::Error::custom(format!(
                "HandoffView.applied: expected 0..=9007199254740991, got {:?}",
                wire.applied
            )));
        }

        for value in wire.machine.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "HandoffView.machine: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        if wire.sources.len() > 32 {
            return Err(serde::de::Error::custom(format!(
                "HandoffView.sources: expected length <= 32, got {:?}",
                wire.sources.len()
            )));
        }
        for item in &wire.sources {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "HandoffView.sources[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        for value in wire.operation.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "HandoffView.operation: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.destination.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "HandoffView.destination: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            available: wire.available,
            revision: wire.revision,
            applied: wire.applied,
            target: wire.target,
            machine: wire.machine,
            sources: wire.sources,
            operation: wire.operation,
            destination: wire.destination,
            resumed: wire.resumed,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Held {
    pub tag: HeldTag,
    pub reason: HeldReason,
}
impl<'de> serde::Deserialize<'de> for Held {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: HeldTag,
            reason: HeldReason,
        }
        let wire: Wire = object(d)?;

        if wire.reason.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Held.reason: expected length <= 512, got {:?}",
                wire.reason.chars().count()
            )));
        }
        if wire.reason.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "Held.reason: expected nonblank text, got {:?}",
                wire.reason.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            reason: wire.reason,
        })
    }
}

pub type HeldReason = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum HeldTag {
    #[serde(rename = "held")]
    Held,
}
impl TryFrom<String> for HeldTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "held" => Ok(Self::Held),
            _ => Err(format!("expected HeldTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Hibernate {
    pub tag: HibernateTag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automatic: Option<AutoPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateWish>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reload: Option<CallFlag>,
    pub operation: Id,
    pub session: Id,
}
impl<'de> serde::Deserialize<'de> for Hibernate {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: HibernateTag,
            #[serde(default, deserialize_with = "present")]
            automatic: Option<AutoPolicy>,
            #[serde(default, deserialize_with = "present")]
            update: Option<UpdateWish>,
            #[serde(default, deserialize_with = "present")]
            reload: Option<CallFlag>,
            operation: Id,
            session: Id,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Hibernate.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Hibernate.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            tag: wire.tag,
            automatic: wire.automatic,
            update: wire.update,
            reload: wire.reload,
            operation: wire.operation,
            session: wire.session,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum HibernateTag {
    #[serde(rename = "hibernate")]
    Hibernate,
}
impl TryFrom<String> for HibernateTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "hibernate" => Ok(Self::Hibernate),
            _ => Err(format!("expected HibernateTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct History {
    pub tag: HistoryTag,
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<PageCursor>,
}
impl<'de> serde::Deserialize<'de> for History {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: HistoryTag,
            session: Id,
            #[serde(default, deserialize_with = "present")]
            after: Option<PageCursor>,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "History.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            after: wire.after,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum HistoryTag {
    #[serde(rename = "history")]
    History,
}
impl TryFrom<String> for HistoryTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "history" => Ok(Self::History),
            _ => Err(format!("expected HistoryTag, got {:?}", value)),
        }
    }
}

pub type HoldReasons = Vec<Detail>;

pub type Id = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Info {
    pub tag: InfoTag,
    pub session: Id,
}
impl<'de> serde::Deserialize<'de> for Info {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: InfoTag,
            session: Id,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Info.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum InfoTag {
    #[serde(rename = "info")]
    Info,
}
impl TryFrom<String> for InfoTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "info" => Ok(Self::Info),
            _ => Err(format!("expected InfoTag, got {:?}", value)),
        }
    }
}

pub type InheritedFields = Vec<DefaultField>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InputIssue {
    pub input_id: Detail,
    pub state: IssueState,
    pub reason: HeldReason,
}
impl<'de> serde::Deserialize<'de> for InputIssue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            input_id: Detail,
            state: IssueState,
            reason: HeldReason,
        }
        let wire: Wire = object(d)?;
        if wire.input_id.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "InputIssue.input_id: expected length <= 512, got {:?}",
                wire.input_id.chars().count()
            )));
        }

        if wire.reason.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "InputIssue.reason: expected length <= 512, got {:?}",
                wire.reason.chars().count()
            )));
        }
        if wire.reason.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "InputIssue.reason: expected nonblank text, got {:?}",
                wire.reason.chars().count()
            )));
        }
        Ok(Self {
            input_id: wire.input_id,
            state: wire.state,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum IssueState {
    #[serde(rename = "waiting")]
    Waiting,
    #[serde(rename = "held")]
    Held,
}
impl TryFrom<String> for IssueState {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "waiting" => Ok(Self::Waiting),
            "held" => Ok(Self::Held),
            _ => Err(format!("expected IssueState, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct KeepFor {
    pub tag: KeepForTag,
    pub operation: Id,
    pub revision: Count,
    pub days: Count,
}
impl<'de> serde::Deserialize<'de> for KeepFor {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: KeepForTag,
            operation: Id,
            revision: Count,
            days: Count,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "KeepFor.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "KeepFor.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if !(0..=9007199254740991).contains(&wire.days) {
            return Err(serde::de::Error::custom(format!(
                "KeepFor.days: expected 0..=9007199254740991, got {:?}",
                wire.days
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            revision: wire.revision,
            days: wire.days,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum KeepForTag {
    #[serde(rename = "keep_for")]
    KeepFor,
}
impl TryFrom<String> for KeepForTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "keep_for" => Ok(Self::KeepFor),
            _ => Err(format!("expected KeepForTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Kept {
    pub tag: KeptTag,
    pub reason: Detail,
}
impl<'de> serde::Deserialize<'de> for Kept {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: KeptTag,
            reason: Detail,
        }
        let wire: Wire = object(d)?;

        if wire.reason.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Kept.reason: expected length <= 512, got {:?}",
                wire.reason.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct KeptItem {
    pub session: Id,
    pub reason: Detail,
}
impl<'de> serde::Deserialize<'de> for KeptItem {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            reason: Detail,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "KeptItem.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.reason.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "KeptItem.reason: expected length <= 512, got {:?}",
                wire.reason.chars().count()
            )));
        }
        Ok(Self {
            session: wire.session,
            reason: wire.reason,
        })
    }
}

pub type KeptItems = Vec<KeptItem>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum KeptTag {
    #[serde(rename = "kept")]
    Kept,
}
impl TryFrom<String> for KeptTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "kept" => Ok(Self::Kept),
            _ => Err(format!("expected KeptTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum LeaseAction {
    #[serde(rename = "acquire")]
    Acquire,
    #[serde(rename = "renew")]
    Renew,
    #[serde(rename = "release")]
    Release,
}
impl TryFrom<String> for LeaseAction {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "acquire" => Ok(Self::Acquire),
            "renew" => Ok(Self::Renew),
            "release" => Ok(Self::Release),
            _ => Err(format!("expected LeaseAction, got {:?}", value)),
        }
    }
}

pub type LibraryDraftId = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LiftedDraft {
    pub id: LibraryDraftId,
    pub revision: Count,
    pub metadata_revision: Count,
}
impl<'de> serde::Deserialize<'de> for LiftedDraft {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: LibraryDraftId,
            revision: Count,
            metadata_revision: Count,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "LiftedDraft.id: expected LibraryDraftId token up to 128, got {:?}",
                wire.id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "LiftedDraft.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if !(0..=9007199254740991).contains(&wire.metadata_revision) {
            return Err(serde::de::Error::custom(format!(
                "LiftedDraft.metadata_revision: expected 0..=9007199254740991, got {:?}",
                wire.metadata_revision
            )));
        }
        Ok(Self {
            id: wire.id,
            revision: wire.revision,
            metadata_revision: wire.metadata_revision,
        })
    }
}

pub type LiftedDrafts = Vec<LiftedDraft>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LinkBounds {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<LinkLevel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<LinkLevel>,
}
impl<'de> serde::Deserialize<'de> for LinkBounds {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            min: Option<LinkLevel>,
            #[serde(default, deserialize_with = "present")]
            max: Option<LinkLevel>,
        }
        let wire: Wire = object(d)?;
        for value in wire.min.as_slice() {
            if !(0..=2).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "LinkBounds.min: expected 0..=2, got {:?}",
                    value
                )));
            }
        }
        for value in wire.max.as_slice() {
            if !(0..=2).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "LinkBounds.max: expected 0..=2, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            min: wire.min,
            max: wire.max,
        })
    }
}

pub type LinkLevel = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LinkStep {
    pub frames: TranscriptLimit,
    pub timeout_ms: LinkTimeout,
}
impl<'de> serde::Deserialize<'de> for LinkStep {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            frames: TranscriptLimit,
            timeout_ms: LinkTimeout,
        }
        let wire: Wire = object(d)?;
        if !(1..=128).contains(&wire.frames) {
            return Err(serde::de::Error::custom(format!(
                "LinkStep.frames: expected 1..=128, got {:?}",
                wire.frames
            )));
        }
        if !(1000..=60000).contains(&wire.timeout_ms) {
            return Err(serde::de::Error::custom(format!(
                "LinkStep.timeout_ms: expected 1000..=60000, got {:?}",
                wire.timeout_ms
            )));
        }
        Ok(Self {
            frames: wire.frames,
            timeout_ms: wire.timeout_ms,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LinkTable {
    pub min: LinkLevel,
    pub max: LinkLevel,
    pub weak: LinkStep,
    pub ordinary: LinkStep,
    pub fast: LinkStep,
    pub weak_ms: Count,
    pub fast_ms: Count,
    pub weak_bps: Count,
    pub fast_bps: Count,
}
impl<'de> serde::Deserialize<'de> for LinkTable {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            min: LinkLevel,
            max: LinkLevel,
            weak: LinkStep,
            ordinary: LinkStep,
            fast: LinkStep,
            weak_ms: Count,
            fast_ms: Count,
            weak_bps: Count,
            fast_bps: Count,
        }
        let wire: Wire = object(d)?;
        if !(0..=2).contains(&wire.min) {
            return Err(serde::de::Error::custom(format!(
                "LinkTable.min: expected 0..=2, got {:?}",
                wire.min
            )));
        }
        if !(0..=2).contains(&wire.max) {
            return Err(serde::de::Error::custom(format!(
                "LinkTable.max: expected 0..=2, got {:?}",
                wire.max
            )));
        }

        if !(0..=9007199254740991).contains(&wire.weak_ms) {
            return Err(serde::de::Error::custom(format!(
                "LinkTable.weak_ms: expected 0..=9007199254740991, got {:?}",
                wire.weak_ms
            )));
        }
        if !(0..=9007199254740991).contains(&wire.fast_ms) {
            return Err(serde::de::Error::custom(format!(
                "LinkTable.fast_ms: expected 0..=9007199254740991, got {:?}",
                wire.fast_ms
            )));
        }
        if !(0..=9007199254740991).contains(&wire.weak_bps) {
            return Err(serde::de::Error::custom(format!(
                "LinkTable.weak_bps: expected 0..=9007199254740991, got {:?}",
                wire.weak_bps
            )));
        }
        if !(0..=9007199254740991).contains(&wire.fast_bps) {
            return Err(serde::de::Error::custom(format!(
                "LinkTable.fast_bps: expected 0..=9007199254740991, got {:?}",
                wire.fast_bps
            )));
        }
        Ok(Self {
            min: wire.min,
            max: wire.max,
            weak: wire.weak,
            ordinary: wire.ordinary,
            fast: wire.fast,
            weak_ms: wire.weak_ms,
            fast_ms: wire.fast_ms,
            weak_bps: wire.weak_bps,
            fast_bps: wire.fast_bps,
        })
    }
}

pub type LinkTimeout = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LinkedSource {
    pub session: Id,
    pub before: Count,
    pub available: CallFlag,
}
impl<'de> serde::Deserialize<'de> for LinkedSource {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            before: Count,
            available: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "LinkedSource.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.before) {
            return Err(serde::de::Error::custom(format!(
                "LinkedSource.before: expected 0..=9007199254740991, got {:?}",
                wire.before
            )));
        }
        Ok(Self {
            session: wire.session,
            before: wire.before,
            available: wire.available,
        })
    }
}

pub type LinkedSources = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LinkedView {
    pub sources: SourceRows,
    pub claimed: CallFlag,
}
impl<'de> serde::Deserialize<'de> for LinkedView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            sources: SourceRows,
            claimed: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.sources.len() > 32 {
            return Err(serde::de::Error::custom(format!(
                "LinkedView.sources: expected length <= 32, got {:?}",
                wire.sources.len()
            )));
        }
        Ok(Self {
            sources: wire.sources,
            claimed: wire.claimed,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ListSessions {
    pub tag: ListTag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<PageCursor>,
}
impl<'de> serde::Deserialize<'de> for ListSessions {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ListTag,
            #[serde(default, deserialize_with = "present")]
            after: Option<PageCursor>,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            after: wire.after,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ListTag {
    #[serde(rename = "list")]
    List,
}
impl TryFrom<String> for ListTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "list" => Ok(Self::List),
            _ => Err(format!("expected ListTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Listing {
    pub tag: ListingTag,
    pub sessions: Sessions,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<PageCursor>,
}
impl<'de> serde::Deserialize<'de> for Listing {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ListingTag,
            sessions: Sessions,
            #[serde(default, deserialize_with = "present")]
            next: Option<PageCursor>,
        }
        let wire: Wire = object(d)?;

        if wire.sessions.len() > 200 {
            return Err(serde::de::Error::custom(format!(
                "Listing.sessions: expected length <= 200, got {:?}",
                wire.sessions.len()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            sessions: wire.sessions,
            next: wire.next,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ListingTag {
    #[serde(rename = "listing")]
    Listing,
}
impl TryFrom<String> for ListingTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "listing" => Ok(Self::Listing),
            _ => Err(format!("expected ListingTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LogAsk {
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<UploadDigest>,
}
impl<'de> serde::Deserialize<'de> for LogAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            #[serde(default, deserialize_with = "present")]
            after: Option<UploadDigest>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "LogAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        for value in wire.after.as_slice() {
            if value.len() > 64
                || !value.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "LogAsk.after: expected UploadDigest token up to 64, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            after: wire.after,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LogPage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktrees: Option<WorktreeHeads>,
    pub commits: CommitRows,
    pub truncated: CallFlag,
    pub head: UploadDigest,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<FileName>,
}
impl<'de> serde::Deserialize<'de> for LogPage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            worktrees: Option<WorktreeHeads>,
            commits: CommitRows,
            truncated: CallFlag,
            head: UploadDigest,
            #[serde(default, deserialize_with = "present")]
            branch: Option<FileName>,
        }
        let wire: Wire = object(d)?;
        for value in wire.worktrees.as_slice() {
            if value.len() > 500 {
                return Err(serde::de::Error::custom(format!(
                    "LogPage.worktrees: expected length <= 500, got {:?}",
                    value.len()
                )));
            }
        }
        if wire.commits.len() > 64 {
            return Err(serde::de::Error::custom(format!(
                "LogPage.commits: expected length <= 64, got {:?}",
                wire.commits.len()
            )));
        }

        if wire.head.len() > 64
            || !wire
                .head
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .head
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "LogPage.head: expected UploadDigest token up to 64, got {:?}",
                wire.head
            )));
        }
        for value in wire.branch.as_slice() {
            if value.chars().count() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "LogPage.branch: expected length <= 1024, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "LogPage.branch: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            worktrees: wire.worktrees,
            commits: wire.commits,
            truncated: wire.truncated,
            head: wire.head,
            branch: wire.branch,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Lookup {
    pub tag: LookupTag,
    pub session: Id,
    pub operation: Id,
}
impl<'de> serde::Deserialize<'de> for Lookup {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: LookupTag,
            session: Id,
            operation: Id,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Lookup.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Lookup.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            operation: wire.operation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LookupResult {
    pub tag: LookupResultTag,
    pub operation: Id,
    pub record: RecordPage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_written: Option<Detail>,
}
impl<'de> serde::Deserialize<'de> for LookupResult {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: LookupResultTag,
            operation: Id,
            record: RecordPage,
            #[serde(default, deserialize_with = "present")]
            not_written: Option<Detail>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "LookupResult.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }

        for value in wire.not_written.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "LookupResult.not_written: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            record: wire.record,
            not_written: wire.not_written,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum LookupResultTag {
    #[serde(rename = "lookup_result")]
    LookupResult,
}
impl TryFrom<String> for LookupResultTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "lookup_result" => Ok(Self::LookupResult),
            _ => Err(format!("expected LookupResultTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum LookupTag {
    #[serde(rename = "lookup")]
    Lookup,
}
impl TryFrom<String> for LookupTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "lookup" => Ok(Self::Lookup),
            _ => Err(format!("expected LookupTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MoveDraft {
    pub session: Id,
    pub to_session: Id,
    pub draft: DraftMark,
    pub operation: Id,
}
impl<'de> serde::Deserialize<'de> for MoveDraft {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            to_session: Id,
            draft: DraftMark,
            operation: Id,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "MoveDraft.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.to_session.len() > 128
            || !wire.to_session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.to_session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "MoveDraft.to_session: expected Id token up to 128, got {:?}",
                wire.to_session
            )));
        }

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "MoveDraft.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        Ok(Self {
            session: wire.session,
            to_session: wire.to_session,
            draft: wire.draft,
            operation: wire.operation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Mute {
    pub tag: MuteTag,
    pub operation: Id,
    pub session: Id,
    pub muted: CallFlag,
}
impl<'de> serde::Deserialize<'de> for Mute {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: MuteTag,
            operation: Id,
            session: Id,
            muted: CallFlag,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Mute.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Mute.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            muted: wire.muted,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum MuteTag {
    #[serde(rename = "mute")]
    Mute,
}
impl TryFrom<String> for MuteTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "mute" => Ok(Self::Mute),
            _ => Err(format!("expected MuteTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Notice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beat: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_ms: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for Notice {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            session: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            library: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            beat: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            order: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            age_ms: Option<Count>,
        }
        let wire: Wire = object(d)?;
        for value in wire.session.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Notice.session: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

        for value in wire.order.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Notice.order: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.age_ms.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Notice.age_ms: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            library: wire.library,
            beat: wire.beat,
            order: wire.order,
            age_ms: wire.age_ms,
        })
    }
}

pub type OptionValue = serde_json::Value;

pub type Options = Vec<Id>;

pub type OwnHolds = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PageCursor {
    pub position: Count,
}
impl<'de> serde::Deserialize<'de> for PageCursor {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            position: Count,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.position) {
            return Err(serde::de::Error::custom(format!(
                "PageCursor.position: expected 0..=9007199254740991, got {:?}",
                wire.position
            )));
        }
        Ok(Self {
            position: wire.position,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PatchAsk {
    pub session: Id,
    pub oid: UploadDigest,
    pub path: FileName,
}
impl<'de> serde::Deserialize<'de> for PatchAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            oid: UploadDigest,
            path: FileName,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PatchAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.oid.len() > 64
            || !wire
                .oid
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .oid
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "PatchAsk.oid: expected UploadDigest token up to 64, got {:?}",
                wire.oid
            )));
        }
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "PatchAsk.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "PatchAsk.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        Ok(Self {
            session: wire.session,
            oid: wire.oid,
            path: wire.path,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Pause {
    pub tag: PauseTag,
    pub operation: Id,
    pub session: Id,
    pub paused: CallFlag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause_mark: Option<UploadDigest>,
}
impl<'de> serde::Deserialize<'de> for Pause {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: PauseTag,
            operation: Id,
            session: Id,
            paused: CallFlag,
            #[serde(default, deserialize_with = "present")]
            pause_mark: Option<UploadDigest>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Pause.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Pause.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }

        for value in wire.pause_mark.as_slice() {
            if value.len() > 64
                || !value.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Pause.pause_mark: expected UploadDigest token up to 64, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            paused: wire.paused,
            pause_mark: wire.pause_mark,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum PauseTag {
    #[serde(rename = "pause")]
    Pause,
}
impl TryFrom<String> for PauseTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "pause" => Ok(Self::Pause),
            _ => Err(format!("expected PauseTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Pending {
    pub tag: PendingTag,
    pub reason: HeldReason,
}
impl<'de> serde::Deserialize<'de> for Pending {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: PendingTag,
            reason: HeldReason,
        }
        let wire: Wire = object(d)?;

        if wire.reason.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Pending.reason: expected length <= 512, got {:?}",
                wire.reason.chars().count()
            )));
        }
        if wire.reason.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "Pending.reason: expected nonblank text, got {:?}",
                wire.reason.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum PendingTag {
    #[serde(rename = "waiting")]
    Waiting,
}
impl TryFrom<String> for PendingTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "waiting" => Ok(Self::Waiting),
            _ => Err(format!("expected PendingTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PersonDecision {
    pub session: Id,
    pub decision: AskDecision,
    pub presented: AskIds,
}
impl<'de> serde::Deserialize<'de> for PersonDecision {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            decision: AskDecision,
            presented: AskIds,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PersonDecision.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }

        if wire.presented.len() > 32 {
            return Err(serde::de::Error::custom(format!(
                "PersonDecision.presented: expected length <= 32, got {:?}",
                wire.presented.len()
            )));
        }
        for item in &wire.presented {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "PersonDecision.presented[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            decision: wire.decision,
            presented: wire.presented,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PersonDismiss {
    pub session: Id,
    pub operation: Id,
    pub call_ids: VisibilityIds,
    pub dismissed: CallFlag,
}
impl<'de> serde::Deserialize<'de> for PersonDismiss {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            operation: Id,
            call_ids: VisibilityIds,
            dismissed: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PersonDismiss.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PersonDismiss.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.call_ids.len() > 100 {
            return Err(serde::de::Error::custom(format!(
                "PersonDismiss.call_ids: expected length <= 100, got {:?}",
                wire.call_ids.len()
            )));
        }
        for item in &wire.call_ids {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "PersonDismiss.call_ids[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            operation: wire.operation,
            call_ids: wire.call_ids,
            dismissed: wire.dismissed,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PersonStop {
    pub session: Id,
    pub call: Id,
    pub operation: Id,
}
impl<'de> serde::Deserialize<'de> for PersonStop {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            call: Id,
            operation: Id,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PersonStop.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.call.len() > 128
            || !wire.call.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.call.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PersonStop.call: expected Id token up to 128, got {:?}",
                wire.call
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PersonStop.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        Ok(Self {
            session: wire.session,
            call: wire.call,
            operation: wire.operation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PinDetail {
    pub doc: PinMeta,
    pub text: PromptText,
}
impl<'de> serde::Deserialize<'de> for PinDetail {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            doc: PinMeta,
            text: PromptText,
        }
        let wire: Wire = object(d)?;

        if wire.text.chars().count() > 262144 {
            return Err(serde::de::Error::custom(format!(
                "PinDetail.text: expected length <= 262144, got {:?}",
                wire.text.chars().count()
            )));
        }
        Ok(Self {
            doc: wire.doc,
            text: wire.text,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PinList {
    pub docs: PinRows,
}
impl<'de> serde::Deserialize<'de> for PinList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            docs: PinRows,
        }
        let wire: Wire = object(d)?;
        if wire.docs.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "PinList.docs: expected length <= 128, got {:?}",
                wire.docs.len()
            )));
        }
        Ok(Self { docs: wire.docs })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PinMessage {
    pub session: Id,
    pub first: Count,
    pub last: Count,
}
impl<'de> serde::Deserialize<'de> for PinMessage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            first: Count,
            last: Count,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PinMessage.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.first) {
            return Err(serde::de::Error::custom(format!(
                "PinMessage.first: expected 0..=9007199254740991, got {:?}",
                wire.first
            )));
        }
        if !(0..=9007199254740991).contains(&wire.last) {
            return Err(serde::de::Error::custom(format!(
                "PinMessage.last: expected 0..=9007199254740991, got {:?}",
                wire.last
            )));
        }
        Ok(Self {
            session: wire.session,
            first: wire.first,
            last: wire.last,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PinMeta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presentation: Option<Presentation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unpinned: Option<CallFlag>,
    pub id: Id,
    pub session: Id,
    pub first: Count,
    pub last: Count,
    pub digest: UploadDigest,
    pub title: Detail,
    pub created: Count,
}
impl<'de> serde::Deserialize<'de> for PinMeta {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            presentation: Option<Presentation>,
            #[serde(default, deserialize_with = "present")]
            unpinned: Option<CallFlag>,
            id: Id,
            session: Id,
            first: Count,
            last: Count,
            digest: UploadDigest,
            title: Detail,
            created: Count,
        }
        let wire: Wire = object(d)?;

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PinMeta.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PinMeta.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.first) {
            return Err(serde::de::Error::custom(format!(
                "PinMeta.first: expected 0..=9007199254740991, got {:?}",
                wire.first
            )));
        }
        if !(0..=9007199254740991).contains(&wire.last) {
            return Err(serde::de::Error::custom(format!(
                "PinMeta.last: expected 0..=9007199254740991, got {:?}",
                wire.last
            )));
        }
        if wire.digest.len() > 64
            || !wire
                .digest
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .digest
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "PinMeta.digest: expected UploadDigest token up to 64, got {:?}",
                wire.digest
            )));
        }
        if wire.title.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "PinMeta.title: expected length <= 512, got {:?}",
                wire.title.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.created) {
            return Err(serde::de::Error::custom(format!(
                "PinMeta.created: expected 0..=9007199254740991, got {:?}",
                wire.created
            )));
        }
        Ok(Self {
            presentation: wire.presentation,
            unpinned: wire.unpinned,
            id: wire.id,
            session: wire.session,
            first: wire.first,
            last: wire.last,
            digest: wire.digest,
            title: wire.title,
            created: wire.created,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PinRead {
    pub id: Id,
}
impl<'de> serde::Deserialize<'de> for PinRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PinRead.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        Ok(Self { id: wire.id })
    }
}

pub type PinRows = Vec<PinMeta>;

pub type PlacedSessions = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PolicyRequest {
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<DeliveryPolicy>,
}
impl<'de> serde::Deserialize<'de> for PolicyRequest {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            #[serde(default, deserialize_with = "present")]
            policy: Option<DeliveryPolicy>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PolicyRequest.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            session: wire.session,
            policy: wire.policy,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Presentation {
    pub path: FileName,
    pub revision: Detail,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<Body>,
    pub agent_title: CallFlag,
    pub feedback: CallFlag,
}
impl<'de> serde::Deserialize<'de> for Presentation {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            path: FileName,
            revision: Detail,
            #[serde(default, deserialize_with = "present")]
            summary: Option<Body>,
            agent_title: CallFlag,
            feedback: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "Presentation.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "Presentation.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.revision.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Presentation.revision: expected length <= 512, got {:?}",
                wire.revision.chars().count()
            )));
        }
        for value in wire.summary.as_slice() {
            if value.chars().count() > 8192 {
                return Err(serde::de::Error::custom(format!(
                    "Presentation.summary: expected length <= 8192, got {:?}",
                    value.chars().count()
                )));
            }
        }

        Ok(Self {
            path: wire.path,
            revision: wire.revision,
            summary: wire.summary,
            agent_title: wire.agent_title,
            feedback: wire.feedback,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Problem {
    pub tag: ErrorTag,
    pub field: Detail,
    pub rule: Detail,
    pub value: Detail,
}
impl<'de> serde::Deserialize<'de> for Problem {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ErrorTag,
            field: Detail,
            rule: Detail,
            value: Detail,
        }
        let wire: Wire = object(d)?;

        if wire.field.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Problem.field: expected length <= 512, got {:?}",
                wire.field.chars().count()
            )));
        }
        if wire.rule.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Problem.rule: expected length <= 512, got {:?}",
                wire.rule.chars().count()
            )));
        }
        if wire.value.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Problem.value: expected length <= 512, got {:?}",
                wire.value.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            field: wire.field,
            rule: wire.rule,
            value: wire.value,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Prompt {
    pub tag: PromptTag,
    pub operation: Id,
    pub session: Id,
    pub text: PromptText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Attachments>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_stop: Option<QueueChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub front: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrap: Option<DeliveryTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<DraftMark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause_mark: Option<UploadDigest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_holds: Option<OwnHolds>,
}
impl<'de> serde::Deserialize<'de> for Prompt {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: PromptTag,
            operation: Id,
            session: Id,
            text: PromptText,
            #[serde(default, deserialize_with = "present")]
            content: Option<Attachments>,
            #[serde(default, deserialize_with = "present")]
            after_stop: Option<QueueChoice>,
            #[serde(default, deserialize_with = "present")]
            front: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            wrap: Option<DeliveryTarget>,
            #[serde(default, deserialize_with = "present")]
            draft: Option<DraftMark>,
            #[serde(default, deserialize_with = "present")]
            held: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            pause_mark: Option<UploadDigest>,
            #[serde(default, deserialize_with = "present")]
            own_holds: Option<OwnHolds>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Prompt.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Prompt.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.text.chars().count() > 262144 {
            return Err(serde::de::Error::custom(format!(
                "Prompt.text: expected length <= 262144, got {:?}",
                wire.text.chars().count()
            )));
        }
        for value in wire.content.as_slice() {
            if value.len() > 8 {
                return Err(serde::de::Error::custom(format!(
                    "Prompt.content: expected length <= 8, got {:?}",
                    value.len()
                )));
            }
        }

        for value in wire.pause_mark.as_slice() {
            if value.len() > 64
                || !value.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Prompt.pause_mark: expected UploadDigest token up to 64, got {:?}",
                    value
                )));
            }
        }
        for value in wire.own_holds.as_slice() {
            if value.len() > 8 {
                return Err(serde::de::Error::custom(format!(
                    "Prompt.own_holds: expected length <= 8, got {:?}",
                    value.len()
                )));
            }
            for item in value {
                if item.len() > 128
                    || !item.starts_with(|c: char| {
                        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                    })
                    || !item.chars().skip(1).all(|c| {
                        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-"
                            .contains(c)
                    })
                {
                    return Err(serde::de::Error::custom(format!(
                        "Prompt.own_holds[]: expected Id token up to 128, got {:?}",
                        item
                    )));
                }
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            text: wire.text,
            content: wire.content,
            after_stop: wire.after_stop,
            front: wire.front,
            wrap: wire.wrap,
            draft: wire.draft,
            held: wire.held,
            pause_mark: wire.pause_mark,
            own_holds: wire.own_holds,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum PromptTag {
    #[serde(rename = "prompt")]
    Prompt,
}
impl TryFrom<String> for PromptTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "prompt" => Ok(Self::Prompt),
            _ => Err(format!("expected PromptTag, got {:?}", value)),
        }
    }
}

pub type PromptText = String;

pub type PullAccount = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PullAsk {
    pub session: Id,
    pub resource: ExtensionResource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery: Option<PullQuery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<PullRead>,
}
impl<'de> serde::Deserialize<'de> for PullAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            resource: ExtensionResource,
            #[serde(default, deserialize_with = "present")]
            discovery: Option<PullQuery>,
            #[serde(default, deserialize_with = "present")]
            review: Option<PullRead>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PullAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }

        Ok(Self {
            session: wire.session,
            resource: wire.resource,
            discovery: wire.discovery,
            review: wire.review,
        })
    }
}

pub type PullName = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PullQuery {
    pub relation: PullRelation,
    pub state: PullState,
    pub current: CallFlag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<PullAccount>,
}
impl<'de> serde::Deserialize<'de> for PullQuery {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            relation: PullRelation,
            state: PullState,
            current: CallFlag,
            #[serde(default, deserialize_with = "present")]
            account: Option<PullAccount>,
        }
        let wire: Wire = object(d)?;
        if wire.relation.chars().count() > 32 {
            return Err(serde::de::Error::custom(format!(
                "PullQuery.relation: expected length <= 32, got {:?}",
                wire.relation.chars().count()
            )));
        }
        if wire.relation.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "PullQuery.relation: expected nonblank text, got {:?}",
                wire.relation.chars().count()
            )));
        }
        if wire.state.chars().count() > 16 {
            return Err(serde::de::Error::custom(format!(
                "PullQuery.state: expected length <= 16, got {:?}",
                wire.state.chars().count()
            )));
        }
        if wire.state.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "PullQuery.state: expected nonblank text, got {:?}",
                wire.state.chars().count()
            )));
        }

        for value in wire.account.as_slice() {
            if value.chars().count() > 100 {
                return Err(serde::de::Error::custom(format!(
                    "PullQuery.account: expected length <= 100, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "PullQuery.account: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            relation: wire.relation,
            state: wire.state,
            current: wire.current,
            account: wire.account,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PullRead {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository_id: Option<ResourceNumber>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<ResourceName>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<PullName>,
}
impl<'de> serde::Deserialize<'de> for PullRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            repository_id: Option<ResourceNumber>,
            #[serde(default, deserialize_with = "present")]
            revision: Option<ResourceName>,
            #[serde(default, deserialize_with = "present")]
            repository: Option<PullName>,
        }
        let wire: Wire = object(d)?;
        for value in wire.repository_id.as_slice() {
            if value.chars().count() > 24 {
                return Err(serde::de::Error::custom(format!(
                    "PullRead.repository_id: expected length <= 24, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "PullRead.repository_id: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.revision.as_slice() {
            if value.chars().count() > 256 {
                return Err(serde::de::Error::custom(format!(
                    "PullRead.revision: expected length <= 256, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "PullRead.revision: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.repository.as_slice() {
            if value.chars().count() > 201 {
                return Err(serde::de::Error::custom(format!(
                    "PullRead.repository: expected length <= 201, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "PullRead.repository: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            repository_id: wire.repository_id,
            revision: wire.revision,
            repository: wire.repository,
        })
    }
}

pub type PullRelation = String;

pub type PullState = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum QueueAction {
    #[serde(rename = "send_all")]
    SendAll,
    #[serde(rename = "drop")]
    Drop,
}
impl TryFrom<String> for QueueAction {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "send_all" => Ok(Self::SendAll),
            "drop" => Ok(Self::Drop),
            _ => Err(format!("expected QueueAction, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct QueueChoice {
    pub action: QueueAction,
    pub prompts: StoppedQueue,
}
impl<'de> serde::Deserialize<'de> for QueueChoice {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            action: QueueAction,
            prompts: StoppedQueue,
        }
        let wire: Wire = object(d)?;

        if wire.prompts.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "QueueChoice.prompts: expected length <= 128, got {:?}",
                wire.prompts.len()
            )));
        }
        for item in &wire.prompts {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "QueueChoice.prompts[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            action: wire.action,
            prompts: wire.prompts,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct QueueLease {
    pub session: Id,
    pub editing: Editing,
    pub owner: Id,
    pub action: LeaseAction,
}
impl<'de> serde::Deserialize<'de> for QueueLease {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            editing: Editing,
            owner: Id,
            action: LeaseAction,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "QueueLease.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }

        if wire.owner.len() > 128
            || !wire.owner.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.owner.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "QueueLease.owner: expected Id token up to 128, got {:?}",
                wire.owner
            )));
        }
        Ok(Self {
            session: wire.session,
            editing: wire.editing,
            owner: wire.owner,
            action: wire.action,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct QueueView {
    pub prompts: StoppedQueue,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editing: Option<Editing>,
}
impl<'de> serde::Deserialize<'de> for QueueView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            prompts: StoppedQueue,
            #[serde(default, deserialize_with = "present")]
            editing: Option<Editing>,
        }
        let wire: Wire = object(d)?;
        if wire.prompts.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "QueueView.prompts: expected length <= 128, got {:?}",
                wire.prompts.len()
            )));
        }
        for item in &wire.prompts {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "QueueView.prompts[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            prompts: wire.prompts,
            editing: wire.editing,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Queued {
    pub tag: QueuedTag,
}
impl<'de> serde::Deserialize<'de> for Queued {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: QueuedTag,
        }
        let wire: Wire = object(d)?;
        Ok(Self { tag: wire.tag })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum QueuedTag {
    #[serde(rename = "queued")]
    Queued,
}
impl TryFrom<String> for QueuedTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "queued" => Ok(Self::Queued),
            _ => Err(format!("expected QueuedTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReadReply {
    pub tag: ReplyTag,
    pub session: Id,
    pub reference: Detail,
    pub offset: Count,
}
impl<'de> serde::Deserialize<'de> for ReadReply {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReplyTag,
            session: Id,
            reference: Detail,
            offset: Count,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReadReply.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.reference.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "ReadReply.reference: expected length <= 512, got {:?}",
                wire.reference.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.offset) {
            return Err(serde::de::Error::custom(format!(
                "ReadReply.offset: expected 0..=9007199254740991, got {:?}",
                wire.offset
            )));
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            reference: wire.reference,
            offset: wire.offset,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Ready {
    pub tag: ReadyTag,
}
impl<'de> serde::Deserialize<'de> for Ready {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReadyTag,
        }
        let wire: Wire = object(d)?;
        Ok(Self { tag: wire.tag })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ReadyTag {
    #[serde(rename = "ready")]
    Ready,
}
impl TryFrom<String> for ReadyTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "ready" => Ok(Self::Ready),
            _ => Err(format!("expected ReadyTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Reasons {
    pub tag: ReasonsTag,
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<PageCursor>,
}
impl<'de> serde::Deserialize<'de> for Reasons {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReasonsTag,
            session: Id,
            #[serde(default, deserialize_with = "present")]
            after: Option<PageCursor>,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Reasons.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            after: wire.after,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ReasonsTag {
    #[serde(rename = "reasons")]
    Reasons,
}
impl TryFrom<String> for ReasonsTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "reasons" => Ok(Self::Reasons),
            _ => Err(format!("expected ReasonsTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RecordPage {
    pub tag: RecordTag,
    pub summary: Summary,
    pub items: Entries,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<PageCursor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_queue: Option<QueueView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<QueueView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause_mark: Option<UploadDigest>,
}
impl<'de> serde::Deserialize<'de> for RecordPage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: RecordTag,
            summary: Summary,
            items: Entries,
            #[serde(default, deserialize_with = "present")]
            next: Option<PageCursor>,
            #[serde(default, deserialize_with = "present")]
            stopped_queue: Option<QueueView>,
            #[serde(default, deserialize_with = "present")]
            queue: Option<QueueView>,
            #[serde(default, deserialize_with = "present")]
            pause_mark: Option<UploadDigest>,
        }
        let wire: Wire = object(d)?;

        if wire.items.len() > 32 {
            return Err(serde::de::Error::custom(format!(
                "RecordPage.items: expected length <= 32, got {:?}",
                wire.items.len()
            )));
        }

        for value in wire.pause_mark.as_slice() {
            if value.len() > 64
                || !value.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "RecordPage.pause_mark: expected UploadDigest token up to 64, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            summary: wire.summary,
            items: wire.items,
            next: wire.next,
            stopped_queue: wire.stopped_queue,
            queue: wire.queue,
            pause_mark: wire.pause_mark,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum RecordTag {
    #[serde(rename = "record")]
    Record,
}
impl TryFrom<String> for RecordTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "record" => Ok(Self::Record),
            _ => Err(format!("expected RecordTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Reevaluate {
    pub tag: ReevaluateTag,
    pub operation: Id,
    pub session: Id,
    pub input_id: Detail,
}
impl<'de> serde::Deserialize<'de> for Reevaluate {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReevaluateTag,
            operation: Id,
            session: Id,
            input_id: Detail,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Reevaluate.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Reevaluate.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.input_id.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Reevaluate.input_id: expected length <= 512, got {:?}",
                wire.input_id.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            input_id: wire.input_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ReevaluateTag {
    #[serde(rename = "reevaluate")]
    Reevaluate,
}
impl TryFrom<String> for ReevaluateTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "reevaluate" => Ok(Self::Reevaluate),
            _ => Err(format!("expected ReevaluateTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Refused {
    pub tag: RefusedTag,
    pub reason: HeldReason,
}
impl<'de> serde::Deserialize<'de> for Refused {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: RefusedTag,
            reason: HeldReason,
        }
        let wire: Wire = object(d)?;

        if wire.reason.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Refused.reason: expected length <= 512, got {:?}",
                wire.reason.chars().count()
            )));
        }
        if wire.reason.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "Refused.reason: expected nonblank text, got {:?}",
                wire.reason.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum RefusedTag {
    #[serde(rename = "refused")]
    Refused,
}
impl TryFrom<String> for RefusedTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "refused" => Ok(Self::Refused),
            _ => Err(format!("expected RefusedTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Rename {
    pub tag: RenameTag,
    pub operation: Id,
    pub session: Id,
    pub title: Title,
}
impl<'de> serde::Deserialize<'de> for Rename {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: RenameTag,
            operation: Id,
            session: Id,
            title: Title,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Rename.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Rename.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.title.chars().count() > 160 {
            return Err(serde::de::Error::custom(format!(
                "Rename.title: expected length <= 160, got {:?}",
                wire.title.chars().count()
            )));
        }
        if wire.title.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "Rename.title: expected nonblank text, got {:?}",
                wire.title.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            title: wire.title,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum RenameTag {
    #[serde(rename = "rename")]
    Rename,
}
impl TryFrom<String> for RenameTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "rename" => Ok(Self::Rename),
            _ => Err(format!("expected RenameTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Reorder {
    pub tag: ReorderTag,
    pub operation: Id,
    pub session: Id,
    pub expected: StoppedQueue,
    pub prompts: StoppedQueue,
}
impl<'de> serde::Deserialize<'de> for Reorder {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReorderTag,
            operation: Id,
            session: Id,
            expected: StoppedQueue,
            prompts: StoppedQueue,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Reorder.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Reorder.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.expected.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Reorder.expected: expected length <= 128, got {:?}",
                wire.expected.len()
            )));
        }
        for item in &wire.expected {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Reorder.expected[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        if wire.prompts.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Reorder.prompts: expected length <= 128, got {:?}",
                wire.prompts.len()
            )));
        }
        for item in &wire.prompts {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Reorder.prompts[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            expected: wire.expected,
            prompts: wire.prompts,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ReorderTag {
    #[serde(rename = "reorder")]
    Reorder,
}
impl TryFrom<String> for ReorderTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "reorder" => Ok(Self::Reorder),
            _ => Err(format!("expected ReorderTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Replace {
    pub tag: ReplaceTag,
    pub operation: Id,
    pub session: Id,
    pub prompt: Id,
    pub text: Body,
}
impl<'de> serde::Deserialize<'de> for Replace {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReplaceTag,
            operation: Id,
            session: Id,
            prompt: Id,
            text: Body,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Replace.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Replace.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.prompt.len() > 128
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Replace.prompt: expected Id token up to 128, got {:?}",
                wire.prompt
            )));
        }
        if wire.text.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "Replace.text: expected length <= 8192, got {:?}",
                wire.text.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            prompt: wire.prompt,
            text: wire.text,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ReplaceTag {
    #[serde(rename = "replace")]
    Replace,
}
impl TryFrom<String> for ReplaceTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "replace" => Ok(Self::Replace),
            _ => Err(format!("expected ReplaceTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReplyPage {
    pub tag: ReplyTag,
    pub session: Id,
    pub reference: Detail,
    pub offset: Count,
    pub text: Body,
    pub next: Count,
}
impl<'de> serde::Deserialize<'de> for ReplyPage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReplyTag,
            session: Id,
            reference: Detail,
            offset: Count,
            text: Body,
            next: Count,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReplyPage.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.reference.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "ReplyPage.reference: expected length <= 512, got {:?}",
                wire.reference.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.offset) {
            return Err(serde::de::Error::custom(format!(
                "ReplyPage.offset: expected 0..=9007199254740991, got {:?}",
                wire.offset
            )));
        }
        if wire.text.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "ReplyPage.text: expected length <= 8192, got {:?}",
                wire.text.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.next) {
            return Err(serde::de::Error::custom(format!(
                "ReplyPage.next: expected 0..=9007199254740991, got {:?}",
                wire.next
            )));
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            reference: wire.reference,
            offset: wire.offset,
            text: wire.text,
            next: wire.next,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ReplyTag {
    #[serde(rename = "reply")]
    Reply,
}
impl TryFrom<String> for ReplyTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "reply" => Ok(Self::Reply),
            _ => Err(format!("expected ReplyTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Request {
    Fork(Fork),
    ClearConversation(ClearConversation),
    SaveDraft(SaveDraft),
    DropDraft(DropDraft),
    Drafts(Drafts),
    SendNow(SendNow),
    Clear(Clear),
    Pause(Pause),
    Mute(Mute),
    Hibernate(Hibernate),
    Info(Info),
    Trash(Trash),
    Restore(Restore),
    RestoreShown(RestoreShown),
    Rename(Rename),
    SetOption(SetOption),
    Steer(Steer),
    EndAnyway(EndAnyway),
    EndWorker(EndWorker),
    Dismiss(Dismiss),
    Reevaluate(Reevaluate),
    ReadReply(ReadReply),
    Resume(Resume),
    Create(Create),
    Prompt(Prompt),
    Withdraw(Withdraw),
    Replace(Replace),
    Reorder(Reorder),
    Stop(Stop),
    Approve(Approve),
    Lookup(Lookup),
    ListSessions(ListSessions),
    History(History),
    Reasons(Reasons),
}

pub type ResourceFilter = String;

pub type ResourceName = String;

pub type ResourceNumber = String;

pub type ResourcePage = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Response {
    SessionInfo(SessionInfo),
    DraftPage(DraftPage),
    Stored(Stored),
    ReplyPage(ReplyPage),
    Accepted(Accepted),
    LookupResult(LookupResult),
    Listing(Listing),
    RecordPage(RecordPage),
    Problem(Problem),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Restore {
    pub tag: RestoreTag,
    pub operation: Id,
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for Restore {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: RestoreTag,
            operation: Id,
            session: Id,
            #[serde(default, deserialize_with = "present")]
            version: Option<Count>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Restore.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Restore.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        for value in wire.version.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Restore.version: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            version: wire.version,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RestoreShown {
    pub tag: RestoreShownTag,
    pub operation: Id,
    pub session: Id,
}
impl<'de> serde::Deserialize<'de> for RestoreShown {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: RestoreShownTag,
            operation: Id,
            session: Id,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "RestoreShown.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "RestoreShown.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum RestoreShownTag {
    #[serde(rename = "restore_shown")]
    RestoreShown,
}
impl TryFrom<String> for RestoreShownTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "restore_shown" => Ok(Self::RestoreShown),
            _ => Err(format!("expected RestoreShownTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum RestoreTag {
    #[serde(rename = "restore")]
    Restore,
}
impl TryFrom<String> for RestoreTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "restore" => Ok(Self::Restore),
            _ => Err(format!("expected RestoreTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Resume {
    pub tag: ResumeTag,
    pub operation: Id,
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause_mark: Option<UploadDigest>,
}
impl<'de> serde::Deserialize<'de> for Resume {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ResumeTag,
            operation: Id,
            session: Id,
            #[serde(default, deserialize_with = "present")]
            pause_mark: Option<UploadDigest>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Resume.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Resume.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        for value in wire.pause_mark.as_slice() {
            if value.len() > 64
                || !value.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Resume.pause_mark: expected UploadDigest token up to 64, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            pause_mark: wire.pause_mark,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ResumeTag {
    #[serde(rename = "resume")]
    Resume,
}
impl TryFrom<String> for ResumeTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "resume" => Ok(Self::Resume),
            _ => Err(format!("expected ResumeTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Retention {
    pub revision: Count,
    pub days: Count,
}
impl<'de> serde::Deserialize<'de> for Retention {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            revision: Count,
            days: Count,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "Retention.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if !(0..=9007199254740991).contains(&wire.days) {
            return Err(serde::de::Error::custom(format!(
                "Retention.days: expected 0..=9007199254740991, got {:?}",
                wire.days
            )));
        }
        Ok(Self {
            revision: wire.revision,
            days: wire.days,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReviewCompletion {
    pub review_complete: CallFlag,
    pub verdict: Id,
    pub summary: Body,
    pub findings: ReviewFindings,
}
impl<'de> serde::Deserialize<'de> for ReviewCompletion {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            review_complete: CallFlag,
            verdict: Id,
            summary: Body,
            findings: ReviewFindings,
        }
        let wire: Wire = object(d)?;

        if wire.verdict.len() > 128
            || !wire.verdict.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.verdict.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReviewCompletion.verdict: expected Id token up to 128, got {:?}",
                wire.verdict
            )));
        }
        if wire.summary.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "ReviewCompletion.summary: expected length <= 8192, got {:?}",
                wire.summary.chars().count()
            )));
        }
        if wire.findings.len() > 64 {
            return Err(serde::de::Error::custom(format!(
                "ReviewCompletion.findings: expected length <= 64, got {:?}",
                wire.findings.len()
            )));
        }
        Ok(Self {
            review_complete: wire.review_complete,
            verdict: wire.verdict,
            summary: wire.summary,
            findings: wire.findings,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReviewFinding {
    pub severity: Id,
    pub file: FileName,
    pub line_start: Count,
    pub line_end: Count,
    pub title: Detail,
    pub body: Body,
}
impl<'de> serde::Deserialize<'de> for ReviewFinding {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            severity: Id,
            file: FileName,
            line_start: Count,
            line_end: Count,
            title: Detail,
            body: Body,
        }
        let wire: Wire = object(d)?;
        if wire.severity.len() > 128
            || !wire.severity.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.severity.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReviewFinding.severity: expected Id token up to 128, got {:?}",
                wire.severity
            )));
        }
        if wire.file.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "ReviewFinding.file: expected length <= 1024, got {:?}",
                wire.file.chars().count()
            )));
        }
        if wire.file.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "ReviewFinding.file: expected nonblank text, got {:?}",
                wire.file.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.line_start) {
            return Err(serde::de::Error::custom(format!(
                "ReviewFinding.line_start: expected 0..=9007199254740991, got {:?}",
                wire.line_start
            )));
        }
        if !(0..=9007199254740991).contains(&wire.line_end) {
            return Err(serde::de::Error::custom(format!(
                "ReviewFinding.line_end: expected 0..=9007199254740991, got {:?}",
                wire.line_end
            )));
        }
        if wire.title.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "ReviewFinding.title: expected length <= 512, got {:?}",
                wire.title.chars().count()
            )));
        }
        if wire.body.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "ReviewFinding.body: expected length <= 8192, got {:?}",
                wire.body.chars().count()
            )));
        }
        Ok(Self {
            severity: wire.severity,
            file: wire.file,
            line_start: wire.line_start,
            line_end: wire.line_end,
            title: wire.title,
            body: wire.body,
        })
    }
}

pub type ReviewFindings = Vec<ReviewFinding>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReviewRead {
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<CallResult>,
}
impl<'de> serde::Deserialize<'de> for ReviewRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            #[serde(default, deserialize_with = "present")]
            before: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            result: Option<CallResult>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReviewRead.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        for value in wire.before.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "ReviewRead.before: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            before: wire.before,
            result: wire.result,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReviewSelection {
    pub task: Id,
    pub captured: CapturedSelection,
}
impl<'de> serde::Deserialize<'de> for ReviewSelection {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            task: Id,
            captured: CapturedSelection,
        }
        let wire: Wire = object(d)?;
        if wire.task.len() > 128
            || !wire.task.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.task.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReviewSelection.task: expected Id token up to 128, got {:?}",
                wire.task
            )));
        }
        Ok(Self {
            task: wire.task,
            captured: wire.captured,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReviewStart {
    pub session: Id,
    pub operation: Id,
    pub request: CallStart,
}
impl<'de> serde::Deserialize<'de> for ReviewStart {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            operation: Id,
            request: CallStart,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReviewStart.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReviewStart.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        Ok(Self {
            session: wire.session,
            operation: wire.operation,
            request: wire.request,
        })
    }
}

pub type RowKey = String;

pub type RowKeys = Vec<RowKey>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Running {
    pub tag: RunningTag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<Approval>,
}
impl<'de> serde::Deserialize<'de> for Running {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: RunningTag,
            #[serde(default, deserialize_with = "present")]
            approval: Option<Approval>,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            approval: wire.approval,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum RunningTag {
    #[serde(rename = "running")]
    Running,
}
impl TryFrom<String> for RunningTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "running" => Ok(Self::Running),
            _ => Err(format!("expected RunningTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SaveDraft {
    pub tag: SaveDraftTag,
    pub operation: Id,
    pub session: Id,
    pub text: PromptText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Attachments>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<DraftMark>,
}
impl<'de> serde::Deserialize<'de> for SaveDraft {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SaveDraftTag,
            operation: Id,
            session: Id,
            text: PromptText,
            #[serde(default, deserialize_with = "present")]
            content: Option<Attachments>,
            #[serde(default, deserialize_with = "present")]
            draft: Option<DraftMark>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SaveDraft.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SaveDraft.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.text.chars().count() > 262144 {
            return Err(serde::de::Error::custom(format!(
                "SaveDraft.text: expected length <= 262144, got {:?}",
                wire.text.chars().count()
            )));
        }
        for value in wire.content.as_slice() {
            if value.len() > 8 {
                return Err(serde::de::Error::custom(format!(
                    "SaveDraft.content: expected length <= 8, got {:?}",
                    value.len()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            text: wire.text,
            content: wire.content,
            draft: wire.draft,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SaveDraftTag {
    #[serde(rename = "save_draft")]
    SaveDraft,
}
impl TryFrom<String> for SaveDraftTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "save_draft" => Ok(Self::SaveDraft),
            _ => Err(format!("expected SaveDraftTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SearchResult {
    pub found: FoundMessages,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for SearchResult {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            found: FoundMessages,
            #[serde(default, deserialize_with = "present")]
            before: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if wire.found.len() > 30 {
            return Err(serde::de::Error::custom(format!(
                "SearchResult.found: expected length <= 30, got {:?}",
                wire.found.len()
            )));
        }
        for value in wire.before.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "SearchResult.before: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            found: wire.found,
            before: wire.before,
        })
    }
}

pub type SearchText = String;

pub type SelectedPaths = Vec<FileName>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SelectionRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<FileName>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<UploadDigest>,
    pub files: SelectedPaths,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus: Option<Body>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub risk: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<Detail>,
}
impl<'de> serde::Deserialize<'de> for SelectionRequest {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            task: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            root: Option<FileName>,
            #[serde(default, deserialize_with = "present")]
            base: Option<UploadDigest>,
            files: SelectedPaths,
            #[serde(default, deserialize_with = "present")]
            focus: Option<Body>,
            #[serde(default, deserialize_with = "present")]
            provider: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            notify: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            risk: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            title: Option<Detail>,
        }
        let wire: Wire = object(d)?;
        for value in wire.task.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "SelectionRequest.task: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.root.as_slice() {
            if value.chars().count() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "SelectionRequest.root: expected length <= 1024, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "SelectionRequest.root: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.base.as_slice() {
            if value.len() > 64
                || !value.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "SelectionRequest.base: expected UploadDigest token up to 64, got {:?}",
                    value
                )));
            }
        }
        if wire.files.len() > 1 {
            return Err(serde::de::Error::custom(format!(
                "SelectionRequest.files: expected length <= 1, got {:?}",
                wire.files.len()
            )));
        }
        for item in &wire.files {
            if item.chars().count() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "SelectionRequest.files[]: expected length <= 1024, got {:?}",
                    item.chars().count()
                )));
            }
            if item.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "SelectionRequest.files[]: expected nonblank text, got {:?}",
                    item.chars().count()
                )));
            }
        }
        for value in wire.focus.as_slice() {
            if value.chars().count() > 8192 {
                return Err(serde::de::Error::custom(format!(
                    "SelectionRequest.focus: expected length <= 8192, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.provider.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "SelectionRequest.provider: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

        for value in wire.risk.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "SelectionRequest.risk: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.title.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "SelectionRequest.title: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            task: wire.task,
            root: wire.root,
            base: wire.base,
            files: wire.files,
            focus: wire.focus,
            provider: wire.provider,
            notify: wire.notify,
            risk: wire.risk,
            title: wire.title,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SendNow {
    pub tag: SendNowTag,
    pub operation: Id,
    pub session: Id,
    pub prompt: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrap: Option<DeliveryTarget>,
}
impl<'de> serde::Deserialize<'de> for SendNow {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SendNowTag,
            operation: Id,
            session: Id,
            prompt: Id,
            #[serde(default, deserialize_with = "present")]
            wrap: Option<DeliveryTarget>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SendNow.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SendNow.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.prompt.len() > 128
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SendNow.prompt: expected Id token up to 128, got {:?}",
                wire.prompt
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            prompt: wire.prompt,
            wrap: wire.wrap,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SendNowTag {
    #[serde(rename = "send_now")]
    SendNow,
}
impl TryFrom<String> for SendNowTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "send_now" => Ok(Self::SendNow),
            _ => Err(format!("expected SendNowTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Sending {
    pub tag: SendingTag,
    pub attempt_id: Id,
}
impl<'de> serde::Deserialize<'de> for Sending {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SendingTag,
            attempt_id: Id,
        }
        let wire: Wire = object(d)?;

        if wire.attempt_id.len() > 128
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Sending.attempt_id: expected Id token up to 128, got {:?}",
                wire.attempt_id
            )));
        }
        Ok(Self {
            tag: wire.tag,
            attempt_id: wire.attempt_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SendingTag {
    #[serde(rename = "sending")]
    Sending,
}
impl TryFrom<String> for SendingTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "sending" => Ok(Self::Sending),
            _ => Err(format!("expected SendingTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionInfo {
    pub tag: InfoTag,
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<Id>,
    pub account: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Body>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<Body>,
}
impl<'de> serde::Deserialize<'de> for SessionInfo {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: InfoTag,
            session: Id,
            #[serde(default, deserialize_with = "present")]
            machine: Option<Id>,
            account: Id,
            #[serde(default, deserialize_with = "present")]
            source: Option<Body>,
            #[serde(default, deserialize_with = "present")]
            directory: Option<Body>,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SessionInfo.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        for value in wire.machine.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "SessionInfo.machine: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        if wire.account.len() > 128
            || !wire.account.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.account.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SessionInfo.account: expected Id token up to 128, got {:?}",
                wire.account
            )));
        }
        for value in wire.source.as_slice() {
            if value.chars().count() > 8192 {
                return Err(serde::de::Error::custom(format!(
                    "SessionInfo.source: expected length <= 8192, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.directory.as_slice() {
            if value.chars().count() > 8192 {
                return Err(serde::de::Error::custom(format!(
                    "SessionInfo.directory: expected length <= 8192, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            machine: wire.machine,
            account: wire.account,
            source: wire.source,
            directory: wire.directory,
        })
    }
}

pub type SessionOptions = serde_json::Value;

pub type Sessions = Vec<Summary>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SetOption {
    pub tag: SetOptionTag,
    pub operation: Id,
    pub session: Id,
    pub option: Id,
    pub value: OptionValue,
}
impl<'de> serde::Deserialize<'de> for SetOption {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SetOptionTag,
            operation: Id,
            session: Id,
            option: Id,
            value: OptionValue,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SetOption.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SetOption.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.option.len() > 128
            || !wire.option.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.option.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SetOption.option: expected Id token up to 128, got {:?}",
                wire.option
            )));
        }
        if !valid_json(&wire.value, 0)
            || serde_json::to_vec(&wire.value).map_or(true, |bytes| bytes.len() > 512)
        {
            return Err(serde::de::Error::custom(format!(
                "SetOption.value: expected bounded JSON, got {:?}",
                "invalid JSON"
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            option: wire.option,
            value: wire.value,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SetOptionTag {
    #[serde(rename = "set_option")]
    SetOption,
}
impl TryFrom<String> for SetOptionTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "set_option" => Ok(Self::SetOption),
            _ => Err(format!("expected SetOptionTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ShownFile {
    pub path: FileName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<Count>,
    pub revision: Count,
}
impl<'de> serde::Deserialize<'de> for ShownFile {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            path: FileName,
            #[serde(default, deserialize_with = "present")]
            line: Option<Count>,
            revision: Count,
        }
        let wire: Wire = object(d)?;
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "ShownFile.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "ShownFile.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        for value in wire.line.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "ShownFile.line: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "ShownFile.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        Ok(Self {
            path: wire.path,
            line: wire.line,
            revision: wire.revision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SideAsk {
    pub session: Id,
    pub operation: Id,
    pub worker: Detail,
    pub question: AnswerInput,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<SideHistory>,
}
impl<'de> serde::Deserialize<'de> for SideAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            operation: Id,
            worker: Detail,
            question: AnswerInput,
            #[serde(default, deserialize_with = "present")]
            history: Option<SideHistory>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SideAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SideAsk.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.worker.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "SideAsk.worker: expected length <= 512, got {:?}",
                wire.worker.chars().count()
            )));
        }
        if wire.question.chars().count() > 65536 {
            return Err(serde::de::Error::custom(format!(
                "SideAsk.question: expected length <= 65536, got {:?}",
                wire.question.chars().count()
            )));
        }
        for value in wire.history.as_slice() {
            if value.len() > 64 {
                return Err(serde::de::Error::custom(format!(
                    "SideAsk.history: expected length <= 64, got {:?}",
                    value.len()
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            operation: wire.operation,
            worker: wire.worker,
            question: wire.question,
            history: wire.history,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SideControl {
    pub session: Id,
    pub operation: Id,
    pub worker: Detail,
    pub discard: CallFlag,
}
impl<'de> serde::Deserialize<'de> for SideControl {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            operation: Id,
            worker: Detail,
            discard: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SideControl.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SideControl.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.worker.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "SideControl.worker: expected length <= 512, got {:?}",
                wire.worker.chars().count()
            )));
        }
        Ok(Self {
            session: wire.session,
            operation: wire.operation,
            worker: wire.worker,
            discard: wire.discard,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SideExchange {
    pub question: AnswerInput,
    pub answer: PromptText,
}
impl<'de> serde::Deserialize<'de> for SideExchange {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            question: AnswerInput,
            answer: PromptText,
        }
        let wire: Wire = object(d)?;
        if wire.question.chars().count() > 65536 {
            return Err(serde::de::Error::custom(format!(
                "SideExchange.question: expected length <= 65536, got {:?}",
                wire.question.chars().count()
            )));
        }
        if wire.answer.chars().count() > 262144 {
            return Err(serde::de::Error::custom(format!(
                "SideExchange.answer: expected length <= 262144, got {:?}",
                wire.answer.chars().count()
            )));
        }
        Ok(Self {
            question: wire.question,
            answer: wire.answer,
        })
    }
}

pub type SideHistory = Vec<SideExchange>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SideRead {
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for SideRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            #[serde(default, deserialize_with = "present")]
            operation: Option<Id>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SideRead.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        for value in wire.operation.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "SideRead.operation: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            operation: wire.operation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SideReply {
    pub state: SideState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<AnswerInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<PromptText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multi_turn: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partial: Option<PromptText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synthetic: Option<CallFlag>,
}
impl<'de> serde::Deserialize<'de> for SideReply {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            state: SideState,
            #[serde(default, deserialize_with = "present")]
            worker: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            operation: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            question: Option<AnswerInput>,
            #[serde(default, deserialize_with = "present")]
            answer: Option<PromptText>,
            #[serde(default, deserialize_with = "present")]
            streaming: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            multi_turn: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            cancel: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            status: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            partial: Option<PromptText>,
            #[serde(default, deserialize_with = "present")]
            cancelled: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            synthetic: Option<CallFlag>,
        }
        let wire: Wire = object(d)?;

        for value in wire.worker.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "SideReply.worker: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.operation.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "SideReply.operation: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.question.as_slice() {
            if value.chars().count() > 65536 {
                return Err(serde::de::Error::custom(format!(
                    "SideReply.question: expected length <= 65536, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.answer.as_slice() {
            if value.chars().count() > 262144 {
                return Err(serde::de::Error::custom(format!(
                    "SideReply.answer: expected length <= 262144, got {:?}",
                    value.chars().count()
                )));
            }
        }

        for value in wire.status.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "SideReply.status: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.partial.as_slice() {
            if value.chars().count() > 262144 {
                return Err(serde::de::Error::custom(format!(
                    "SideReply.partial: expected length <= 262144, got {:?}",
                    value.chars().count()
                )));
            }
        }

        Ok(Self {
            state: wire.state,
            worker: wire.worker,
            operation: wire.operation,
            question: wire.question,
            answer: wire.answer,
            streaming: wire.streaming,
            multi_turn: wire.multi_turn,
            cancel: wire.cancel,
            status: wire.status,
            partial: wire.partial,
            cancelled: wire.cancelled,
            synthetic: wire.synthetic,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SideState {
    #[serde(rename = "ready")]
    Ready,
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "answered")]
    Answered,
    #[serde(rename = "refused")]
    Refused,
    #[serde(rename = "unclear")]
    Unclear,
}
impl TryFrom<String> for SideState {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "ready" => Ok(Self::Ready),
            "pending" => Ok(Self::Pending),
            "answered" => Ok(Self::Answered),
            "refused" => Ok(Self::Refused),
            "unclear" => Ok(Self::Unclear),
            _ => Err(format!("expected SideState, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SidebarDetach {
    pub tag: SidebarDetachTag,
    pub session: Id,
    pub detached: CallFlag,
}
impl<'de> serde::Deserialize<'de> for SidebarDetach {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SidebarDetachTag,
            session: Id,
            detached: CallFlag,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SidebarDetach.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            detached: wire.detached,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SidebarDetachTag {
    #[serde(rename = "sidebar_detach")]
    SidebarDetach,
}
impl TryFrom<String> for SidebarDetachTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "sidebar_detach" => Ok(Self::SidebarDetach),
            _ => Err(format!("expected SidebarDetachTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SortRows {
    pub tag: SortRowsTag,
    pub order: RowKeys,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named: Option<CallFlag>,
}
impl<'de> serde::Deserialize<'de> for SortRows {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SortRowsTag,
            order: RowKeys,
            #[serde(default, deserialize_with = "present")]
            named: Option<CallFlag>,
        }
        let wire: Wire = object(d)?;

        if wire.order.len() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "SortRows.order: expected length <= 4096, got {:?}",
                wire.order.len()
            )));
        }
        for item in &wire.order {
            if item.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "SortRows.order[]: expected length <= 512, got {:?}",
                    item.chars().count()
                )));
            }
            if item.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "SortRows.order[]: expected nonblank text, got {:?}",
                    item.chars().count()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            order: wire.order,
            named: wire.named,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SortRowsTag {
    #[serde(rename = "sort_rows")]
    SortRows,
}
impl TryFrom<String> for SortRowsTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "sort_rows" => Ok(Self::SortRows),
            _ => Err(format!("expected SortRowsTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SortSessions {
    pub tag: SortSessionsTag,
    pub order: RowKeys,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named: Option<CallFlag>,
}
impl<'de> serde::Deserialize<'de> for SortSessions {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SortSessionsTag,
            order: RowKeys,
            #[serde(default, deserialize_with = "present")]
            named: Option<CallFlag>,
        }
        let wire: Wire = object(d)?;

        if wire.order.len() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "SortSessions.order: expected length <= 4096, got {:?}",
                wire.order.len()
            )));
        }
        for item in &wire.order {
            if item.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "SortSessions.order[]: expected length <= 512, got {:?}",
                    item.chars().count()
                )));
            }
            if item.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "SortSessions.order[]: expected nonblank text, got {:?}",
                    item.chars().count()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            order: wire.order,
            named: wire.named,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SortSessionsTag {
    #[serde(rename = "sort_sessions")]
    SortSessions,
}
impl TryFrom<String> for SortSessionsTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "sort_sessions" => Ok(Self::SortSessions),
            _ => Err(format!("expected SortSessionsTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SourceKind {
    #[serde(rename = "queued")]
    Queued,
    #[serde(rename = "draft")]
    Draft,
}
impl TryFrom<String> for SourceKind {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "queued" => Ok(Self::Queued),
            "draft" => Ok(Self::Draft),
            _ => Err(format!("expected SourceKind, got {:?}", value)),
        }
    }
}

pub type SourceRows = Vec<LinkedSource>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SplitPlace {
    pub runtime: Id,
    pub files: Id,
}
impl<'de> serde::Deserialize<'de> for SplitPlace {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            runtime: Id,
            files: Id,
        }
        let wire: Wire = object(d)?;
        if wire.runtime.len() > 128
            || !wire.runtime.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.runtime.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SplitPlace.runtime: expected Id token up to 128, got {:?}",
                wire.runtime
            )));
        }
        if wire.files.len() > 128
            || !wire.files.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.files.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SplitPlace.files: expected Id token up to 128, got {:?}",
                wire.files
            )));
        }
        Ok(Self {
            runtime: wire.runtime,
            files: wire.files,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Start {
    Ready(Ready),
    Unknown(Unknown),
    Held(Held),
    Pending(Pending),
    Starting(Starting),
    Refused(Refused),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Starting {
    pub tag: StartingTag,
    pub attempt_id: Id,
    pub reason: HeldReason,
}
impl<'de> serde::Deserialize<'de> for Starting {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: StartingTag,
            attempt_id: Id,
            reason: HeldReason,
        }
        let wire: Wire = object(d)?;

        if wire.attempt_id.len() > 128
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Starting.attempt_id: expected Id token up to 128, got {:?}",
                wire.attempt_id
            )));
        }
        if wire.reason.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Starting.reason: expected length <= 512, got {:?}",
                wire.reason.chars().count()
            )));
        }
        if wire.reason.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "Starting.reason: expected nonblank text, got {:?}",
                wire.reason.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            attempt_id: wire.attempt_id,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum StartingTag {
    #[serde(rename = "starting")]
    Starting,
}
impl TryFrom<String> for StartingTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "starting" => Ok(Self::Starting),
            _ => Err(format!("expected StartingTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Steer {
    pub tag: SteerTag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consume_source: Option<SteerSource>,
    pub operation: Id,
    pub session: Id,
    pub prompt: Id,
    pub text: Body,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<DeliveryTarget>,
}
impl<'de> serde::Deserialize<'de> for Steer {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SteerTag,
            #[serde(default, deserialize_with = "present")]
            consume_source: Option<SteerSource>,
            operation: Id,
            session: Id,
            prompt: Id,
            text: Body,
            #[serde(default, deserialize_with = "present")]
            checkpoint: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            target: Option<DeliveryTarget>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Steer.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Steer.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.prompt.len() > 128
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Steer.prompt: expected Id token up to 128, got {:?}",
                wire.prompt
            )));
        }
        if wire.text.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "Steer.text: expected length <= 8192, got {:?}",
                wire.text.chars().count()
            )));
        }

        Ok(Self {
            tag: wire.tag,
            consume_source: wire.consume_source,
            operation: wire.operation,
            session: wire.session,
            prompt: wire.prompt,
            text: wire.text,
            checkpoint: wire.checkpoint,
            target: wire.target,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SteerSource {
    pub kind: SourceKind,
    pub id: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for SteerSource {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            kind: SourceKind,
            id: Id,
            #[serde(default, deserialize_with = "present")]
            revision: Option<Count>,
        }
        let wire: Wire = object(d)?;

        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SteerSource.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        for value in wire.revision.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "SteerSource.revision: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            kind: wire.kind,
            id: wire.id,
            revision: wire.revision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SteerState {
    #[serde(rename = "waiting")]
    Waiting,
    #[serde(rename = "sending")]
    Sending,
    #[serde(rename = "taken")]
    Taken,
    #[serde(rename = "not_delivered")]
    NotDelivered,
    #[serde(rename = "unclear")]
    Unclear,
}
impl TryFrom<String> for SteerState {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "waiting" => Ok(Self::Waiting),
            "sending" => Ok(Self::Sending),
            "taken" => Ok(Self::Taken),
            "not_delivered" => Ok(Self::NotDelivered),
            "unclear" => Ok(Self::Unclear),
            _ => Err(format!("expected SteerState, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SteerTag {
    #[serde(rename = "steer")]
    Steer,
}
impl TryFrom<String> for SteerTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "steer" => Ok(Self::Steer),
            _ => Err(format!("expected SteerTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SteerTarget {
    pub prompt: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<DeliveryTarget>,
}
impl<'de> serde::Deserialize<'de> for SteerTarget {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            prompt: Id,
            #[serde(default, deserialize_with = "present")]
            checkpoint: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            target: Option<DeliveryTarget>,
        }
        let wire: Wire = object(d)?;
        if wire.prompt.len() > 128
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SteerTarget.prompt: expected Id token up to 128, got {:?}",
                wire.prompt
            )));
        }

        Ok(Self {
            prompt: wire.prompt,
            checkpoint: wire.checkpoint,
            target: wire.target,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SteerView {
    pub operation: Id,
    pub text: Body,
    pub state: SteerState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_session: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for SteerView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            operation: Id,
            text: Body,
            state: SteerState,
            #[serde(default, deserialize_with = "present")]
            reason: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            from_session: Option<Id>,
        }
        let wire: Wire = object(d)?;
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SteerView.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.text.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "SteerView.text: expected length <= 8192, got {:?}",
                wire.text.chars().count()
            )));
        }

        for value in wire.reason.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "SteerView.reason: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.from_session.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "SteerView.from_session: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            operation: wire.operation,
            text: wire.text,
            state: wire.state,
            reason: wire.reason,
            from_session: wire.from_session,
        })
    }
}

pub type Steers = Vec<SteerView>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Stop {
    pub tag: StopTag,
    pub operation: Id,
    pub session: Id,
    pub prompt: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_only: Option<CallFlag>,
}
impl<'de> serde::Deserialize<'de> for Stop {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: StopTag,
            operation: Id,
            session: Id,
            prompt: Id,
            #[serde(default, deserialize_with = "present")]
            turn_only: Option<CallFlag>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Stop.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Stop.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.prompt.len() > 128
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Stop.prompt: expected Id token up to 128, got {:?}",
                wire.prompt
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            prompt: wire.prompt,
            turn_only: wire.turn_only,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum StopTag {
    #[serde(rename = "stop")]
    Stop,
}
impl TryFrom<String> for StopTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "stop" => Ok(Self::Stop),
            _ => Err(format!("expected StopTag, got {:?}", value)),
        }
    }
}

pub type StoppedQueue = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Stored {
    pub tag: StoredTag,
    pub session: Id,
    pub operation: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trash_version: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for Stored {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: StoredTag,
            session: Id,
            operation: Id,
            #[serde(default, deserialize_with = "present")]
            trash_version: Option<Count>,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Stored.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Stored.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        for value in wire.trash_version.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Stored.trash_version: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            operation: wire.operation,
            trash_version: wire.trash_version,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum StoredTag {
    #[serde(rename = "stored")]
    Stored,
}
impl TryFrom<String> for StoredTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "stored" => Ok(Self::Stored),
            _ => Err(format!("expected StoredTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Summary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown: Option<ShownFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_asks: Option<CallAsks>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passive: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broken: Option<Broken>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updating: Option<Updating>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split_place: Option<SplitPlace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watching: Option<Watching>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_model: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_state: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trash_root: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trash_kept: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trash_kept_reason: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trash_version: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trash_content: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trash_waited_ms: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_revision: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_notice: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automatic: Option<AutoPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdatePlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_scope: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff_version: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork_account: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continued_from: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff_resumed: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<CallView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls_open: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steer: Option<SteerTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrap: Option<DeliveryTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<SessionOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed_ms: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<FileName>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extensions: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installs: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pulls: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<FileName>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commands: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forked: Option<Forked>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drafts: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear: Option<CallFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub again: Option<Again>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holds: Option<HoldReasons>,
    pub title: Detail,
    pub created_ms: Count,
    pub changed_ms: Count,
    pub last: Count,
    pub activity: Activity,
    pub approvals: Count,
    pub questions: Count,
    pub queued: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<UsageContext>,
    pub session: Id,
    pub provider: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<Id>,
    pub start: Start,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<InputIssue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<WorkerView>,
}
impl<'de> serde::Deserialize<'de> for Summary {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            shown: Option<ShownFile>,
            #[serde(default, deserialize_with = "present")]
            call_asks: Option<CallAsks>,
            #[serde(default, deserialize_with = "present")]
            task: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            passive: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            broken: Option<Broken>,
            #[serde(default, deserialize_with = "present")]
            updating: Option<Updating>,
            #[serde(default, deserialize_with = "present")]
            split_place: Option<SplitPlace>,
            #[serde(default, deserialize_with = "present")]
            background: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            watching: Option<Watching>,
            #[serde(default, deserialize_with = "present")]
            review_model: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            order: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            automation: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            automation_state: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            trash_root: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            trash_kept: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            trash_kept_reason: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            trash_version: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            trash_content: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            trash_waited_ms: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            policy_revision: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            memory_notice: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            automatic: Option<AutoPolicy>,
            #[serde(default, deserialize_with = "present")]
            agent: Option<AgentRef>,
            #[serde(default, deserialize_with = "present")]
            update: Option<UpdatePlan>,
            #[serde(default, deserialize_with = "present")]
            login_scope: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            handoff_version: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            fork_account: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            continued_from: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            handoff_resumed: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            parent: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            call: Option<CallView>,
            #[serde(default, deserialize_with = "present")]
            calls_open: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            steer: Option<SteerTarget>,
            #[serde(default, deserialize_with = "present")]
            wrap: Option<DeliveryTarget>,
            #[serde(default, deserialize_with = "present")]
            options: Option<SessionOptions>,
            #[serde(default, deserialize_with = "present")]
            mode: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            trashed_ms: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            files: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            tree: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            folder: Option<FileName>,
            #[serde(default, deserialize_with = "present")]
            changes: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            repository: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            extensions: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            installs: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            pulls: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            worktree: Option<FileName>,
            #[serde(default, deserialize_with = "present")]
            calls: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            commands: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            muted: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            forked: Option<Forked>,
            #[serde(default, deserialize_with = "present")]
            paused: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            drafts: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            clear: Option<CallFlag>,
            #[serde(default, deserialize_with = "present")]
            again: Option<Again>,
            #[serde(default, deserialize_with = "present")]
            holds: Option<HoldReasons>,
            title: Detail,
            created_ms: Count,
            changed_ms: Count,
            last: Count,
            activity: Activity,
            approvals: Count,
            questions: Count,
            queued: Count,
            #[serde(default, deserialize_with = "present")]
            context: Option<UsageContext>,
            session: Id,
            provider: Id,
            #[serde(default, deserialize_with = "present")]
            project: Option<Id>,
            start: Start,
            #[serde(default, deserialize_with = "present")]
            issue: Option<InputIssue>,
            #[serde(default, deserialize_with = "present")]
            worker: Option<WorkerView>,
        }
        let wire: Wire = object(d)?;

        for value in wire.task.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Summary.task: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.passive.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.passive: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        for value in wire.background.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.background: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        for value in wire.review_model.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Summary.review_model: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.order.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.order: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.automation.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Summary.automation: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.automation_state.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Summary.automation_state: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.trash_root.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.trash_root: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        for value in wire.trash_kept_reason.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Summary.trash_kept_reason: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.trash_version.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.trash_version: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.trash_content.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.trash_content: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.trash_waited_ms.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.trash_waited_ms: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.policy_revision.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.policy_revision: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.memory_notice.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Summary.memory_notice: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }

        for value in wire.login_scope.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Summary.login_scope: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.handoff_version.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.handoff_version: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.fork_account.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Summary.fork_account: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.continued_from.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Summary.continued_from: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

        for value in wire.parent.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Summary.parent: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

        for value in wire.calls_open.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.calls_open: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        for value in wire.options.as_slice() {
            if !valid_json(value, 0)
                || serde_json::to_vec(value).map_or(true, |bytes| bytes.len() > 8192)
            {
                return Err(serde::de::Error::custom(format!(
                    "Summary.options: expected bounded JSON, got {:?}",
                    "invalid JSON"
                )));
            }
        }
        for value in wire.mode.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Summary.mode: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.trashed_ms.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.trashed_ms: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        for value in wire.folder.as_slice() {
            if value.chars().count() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "Summary.folder: expected length <= 1024, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "Summary.folder: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }

        for value in wire.installs.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.installs: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        for value in wire.worktree.as_slice() {
            if value.chars().count() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "Summary.worktree: expected length <= 1024, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "Summary.worktree: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }

        for value in wire.commands.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.commands: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        for value in wire.drafts.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Summary.drafts: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        for value in wire.holds.as_slice() {
            if value.len() > 16 {
                return Err(serde::de::Error::custom(format!(
                    "Summary.holds: expected length <= 16, got {:?}",
                    value.len()
                )));
            }
            for item in value {
                if item.chars().count() > 512 {
                    return Err(serde::de::Error::custom(format!(
                        "Summary.holds[]: expected length <= 512, got {:?}",
                        item.chars().count()
                    )));
                }
            }
        }
        if wire.title.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Summary.title: expected length <= 512, got {:?}",
                wire.title.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.created_ms) {
            return Err(serde::de::Error::custom(format!(
                "Summary.created_ms: expected 0..=9007199254740991, got {:?}",
                wire.created_ms
            )));
        }
        if !(0..=9007199254740991).contains(&wire.changed_ms) {
            return Err(serde::de::Error::custom(format!(
                "Summary.changed_ms: expected 0..=9007199254740991, got {:?}",
                wire.changed_ms
            )));
        }
        if !(0..=9007199254740991).contains(&wire.last) {
            return Err(serde::de::Error::custom(format!(
                "Summary.last: expected 0..=9007199254740991, got {:?}",
                wire.last
            )));
        }

        if !(0..=9007199254740991).contains(&wire.approvals) {
            return Err(serde::de::Error::custom(format!(
                "Summary.approvals: expected 0..=9007199254740991, got {:?}",
                wire.approvals
            )));
        }
        if !(0..=9007199254740991).contains(&wire.questions) {
            return Err(serde::de::Error::custom(format!(
                "Summary.questions: expected 0..=9007199254740991, got {:?}",
                wire.questions
            )));
        }
        if !(0..=9007199254740991).contains(&wire.queued) {
            return Err(serde::de::Error::custom(format!(
                "Summary.queued: expected 0..=9007199254740991, got {:?}",
                wire.queued
            )));
        }

        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Summary.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.provider.len() > 128
            || !wire.provider.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.provider.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Summary.provider: expected Id token up to 128, got {:?}",
                wire.provider
            )));
        }
        for value in wire.project.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Summary.project: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

        Ok(Self {
            shown: wire.shown,
            call_asks: wire.call_asks,
            task: wire.task,
            passive: wire.passive,
            broken: wire.broken,
            updating: wire.updating,
            split_place: wire.split_place,
            background: wire.background,
            watching: wire.watching,
            review_model: wire.review_model,
            order: wire.order,
            automation: wire.automation,
            automation_state: wire.automation_state,
            trash_root: wire.trash_root,
            trash_kept: wire.trash_kept,
            trash_kept_reason: wire.trash_kept_reason,
            trash_version: wire.trash_version,
            trash_content: wire.trash_content,
            trash_waited_ms: wire.trash_waited_ms,
            policy_revision: wire.policy_revision,
            memory_notice: wire.memory_notice,
            automatic: wire.automatic,
            agent: wire.agent,
            update: wire.update,
            login_scope: wire.login_scope,
            handoff_version: wire.handoff_version,
            fork_account: wire.fork_account,
            continued_from: wire.continued_from,
            handoff_resumed: wire.handoff_resumed,
            parent: wire.parent,
            call: wire.call,
            calls_open: wire.calls_open,
            steer: wire.steer,
            wrap: wire.wrap,
            options: wire.options,
            mode: wire.mode,
            trashed_ms: wire.trashed_ms,
            files: wire.files,
            tree: wire.tree,
            folder: wire.folder,
            changes: wire.changes,
            repository: wire.repository,
            extensions: wire.extensions,
            installs: wire.installs,
            pulls: wire.pulls,
            worktree: wire.worktree,
            calls: wire.calls,
            commands: wire.commands,
            muted: wire.muted,
            forked: wire.forked,
            paused: wire.paused,
            drafts: wire.drafts,
            clear: wire.clear,
            again: wire.again,
            holds: wire.holds,
            title: wire.title,
            created_ms: wire.created_ms,
            changed_ms: wire.changed_ms,
            last: wire.last,
            activity: wire.activity,
            approvals: wire.approvals,
            questions: wire.questions,
            queued: wire.queued,
            context: wire.context,
            session: wire.session,
            provider: wire.provider,
            project: wire.project,
            start: wire.start,
            issue: wire.issue,
            worker: wire.worker,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TimeDraft {
    pub operation: Id,
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<DraftMark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<PromptText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Attachments>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<DraftSchedule>,
}
impl<'de> serde::Deserialize<'de> for TimeDraft {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            operation: Id,
            session: Id,
            #[serde(default, deserialize_with = "present")]
            draft: Option<DraftMark>,
            #[serde(default, deserialize_with = "present")]
            text: Option<PromptText>,
            #[serde(default, deserialize_with = "present")]
            content: Option<Attachments>,
            #[serde(default, deserialize_with = "present")]
            schedule: Option<DraftSchedule>,
        }
        let wire: Wire = object(d)?;
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "TimeDraft.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "TimeDraft.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }

        for value in wire.text.as_slice() {
            if value.chars().count() > 262144 {
                return Err(serde::de::Error::custom(format!(
                    "TimeDraft.text: expected length <= 262144, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.content.as_slice() {
            if value.len() > 8 {
                return Err(serde::de::Error::custom(format!(
                    "TimeDraft.content: expected length <= 8, got {:?}",
                    value.len()
                )));
            }
        }
        Ok(Self {
            operation: wire.operation,
            session: wire.session,
            draft: wire.draft,
            text: wire.text,
            content: wire.content,
            schedule: wire.schedule,
        })
    }
}

pub type Title = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Transcript {
    pub events: Events,
    pub first: Count,
    pub last: Count,
}
impl<'de> serde::Deserialize<'de> for Transcript {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            events: Events,
            first: Count,
            last: Count,
        }
        let wire: Wire = object(d)?;
        if wire.events.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Transcript.events: expected length <= 128, got {:?}",
                wire.events.len()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.first) {
            return Err(serde::de::Error::custom(format!(
                "Transcript.first: expected 0..=9007199254740991, got {:?}",
                wire.first
            )));
        }
        if !(0..=9007199254740991).contains(&wire.last) {
            return Err(serde::de::Error::custom(format!(
                "Transcript.last: expected 0..=9007199254740991, got {:?}",
                wire.last
            )));
        }
        Ok(Self {
            events: wire.events,
            first: wire.first,
            last: wire.last,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TranscriptAsk {
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<TranscriptLimit>,
}
impl<'de> serde::Deserialize<'de> for TranscriptAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            #[serde(default, deserialize_with = "present")]
            before: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            after: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            limit: Option<TranscriptLimit>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "TranscriptAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        for value in wire.before.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "TranscriptAsk.before: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.after.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "TranscriptAsk.after: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.limit.as_slice() {
            if !(1..=128).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "TranscriptAsk.limit: expected 1..=128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            before: wire.before,
            after: wire.after,
            limit: wire.limit,
        })
    }
}

pub type TranscriptLimit = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TranscriptSearch {
    pub session: Id,
    pub text: SearchText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for TranscriptSearch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            text: SearchText,
            #[serde(default, deserialize_with = "present")]
            before: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "TranscriptSearch.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.text.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "TranscriptSearch.text: expected length <= 256, got {:?}",
                wire.text.chars().count()
            )));
        }
        if wire.text.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "TranscriptSearch.text: expected nonblank text, got {:?}",
                wire.text.chars().count()
            )));
        }
        for value in wire.before.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "TranscriptSearch.before: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            text: wire.text,
            before: wire.before,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Trash {
    pub tag: TrashTag,
    pub operation: Id,
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<CallFlag>,
}
impl<'de> serde::Deserialize<'de> for Trash {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: TrashTag,
            operation: Id,
            session: Id,
            #[serde(default, deserialize_with = "present")]
            children: Option<CallFlag>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Trash.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Trash.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            children: wire.children,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum TrashAsk {
    Erase(Erase),
    Erased(Erased),
    KeepFor(KeepFor),
    Gone(Gone),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TrashDraft {
    pub id: Id,
    pub revision: Count,
    pub trashed_ms: Count,
}
impl<'de> serde::Deserialize<'de> for TrashDraft {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            revision: Count,
            trashed_ms: Count,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "TrashDraft.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "TrashDraft.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if !(0..=9007199254740991).contains(&wire.trashed_ms) {
            return Err(serde::de::Error::custom(format!(
                "TrashDraft.trashed_ms: expected 0..=9007199254740991, got {:?}",
                wire.trashed_ms
            )));
        }
        Ok(Self {
            id: wire.id,
            revision: wire.revision,
            trashed_ms: wire.trashed_ms,
        })
    }
}

pub type TrashDrafts = Vec<TrashDraft>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TrashFolder {
    pub id: Id,
    pub batch: Id,
    pub trashed_ms: Count,
}
impl<'de> serde::Deserialize<'de> for TrashFolder {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            batch: Id,
            trashed_ms: Count,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 128
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "TrashFolder.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.batch.len() > 128
            || !wire.batch.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.batch.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "TrashFolder.batch: expected Id token up to 128, got {:?}",
                wire.batch
            )));
        }
        if !(0..=9007199254740991).contains(&wire.trashed_ms) {
            return Err(serde::de::Error::custom(format!(
                "TrashFolder.trashed_ms: expected 0..=9007199254740991, got {:?}",
                wire.trashed_ms
            )));
        }
        Ok(Self {
            id: wire.id,
            batch: wire.batch,
            trashed_ms: wire.trashed_ms,
        })
    }
}

pub type TrashFolders = Vec<TrashFolder>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TrashItem {
    pub session: Id,
    pub version: Count,
    pub content: Count,
}
impl<'de> serde::Deserialize<'de> for TrashItem {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            version: Count,
            content: Count,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "TrashItem.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.version) {
            return Err(serde::de::Error::custom(format!(
                "TrashItem.version: expected 0..=9007199254740991, got {:?}",
                wire.version
            )));
        }
        if !(0..=9007199254740991).contains(&wire.content) {
            return Err(serde::de::Error::custom(format!(
                "TrashItem.content: expected 0..=9007199254740991, got {:?}",
                wire.content
            )));
        }
        Ok(Self {
            session: wire.session,
            version: wire.version,
            content: wire.content,
        })
    }
}

pub type TrashItems = Vec<TrashItem>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TrashState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<CallFlag>,
    pub gone: GoneItems,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drafts: Option<DraftsGone>,
    pub kept: KeptItems,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retention: Option<Retention>,
}
impl<'de> serde::Deserialize<'de> for TrashState {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            done: Option<CallFlag>,
            gone: GoneItems,
            #[serde(default, deserialize_with = "present")]
            drafts: Option<DraftsGone>,
            kept: KeptItems,
            #[serde(default, deserialize_with = "present")]
            retention: Option<Retention>,
        }
        let wire: Wire = object(d)?;

        if wire.gone.len() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "TrashState.gone: expected length <= 4096, got {:?}",
                wire.gone.len()
            )));
        }
        for value in wire.drafts.as_slice() {
            if value.len() > 500 {
                return Err(serde::de::Error::custom(format!(
                    "TrashState.drafts: expected length <= 500, got {:?}",
                    value.len()
                )));
            }
        }
        if wire.kept.len() > 1000 {
            return Err(serde::de::Error::custom(format!(
                "TrashState.kept: expected length <= 1000, got {:?}",
                wire.kept.len()
            )));
        }
        Ok(Self {
            done: wire.done,
            gone: wire.gone,
            drafts: wire.drafts,
            kept: wire.kept,
            retention: wire.retention,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum TrashTag {
    #[serde(rename = "trash")]
    Trash,
}
impl TryFrom<String> for TrashTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "trash" => Ok(Self::Trash),
            _ => Err(format!("expected TrashTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Tree {
    pub entries: TreeEntries,
    pub truncated: CallFlag,
}
impl<'de> serde::Deserialize<'de> for Tree {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            entries: TreeEntries,
            truncated: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.entries.len() > 500 {
            return Err(serde::de::Error::custom(format!(
                "Tree.entries: expected length <= 500, got {:?}",
                wire.entries.len()
            )));
        }
        Ok(Self {
            entries: wire.entries,
            truncated: wire.truncated,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TreeAsk {
    pub session: Id,
    pub path: FilePath,
}
impl<'de> serde::Deserialize<'de> for TreeAsk {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            path: FilePath,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "TreeAsk.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "TreeAsk.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        Ok(Self {
            session: wire.session,
            path: wire.path,
        })
    }
}

pub type TreeEntries = Vec<TreeEntry>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TreeEntry {
    pub name: FileName,
    pub directory: CallFlag,
}
impl<'de> serde::Deserialize<'de> for TreeEntry {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            name: FileName,
            directory: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.name.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "TreeEntry.name: expected length <= 1024, got {:?}",
                wire.name.chars().count()
            )));
        }
        if wire.name.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "TreeEntry.name: expected nonblank text, got {:?}",
                wire.name.chars().count()
            )));
        }
        Ok(Self {
            name: wire.name,
            directory: wire.directory,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Unavailable {
    pub tag: UnavailableTag,
    pub reason: Detail,
}
impl<'de> serde::Deserialize<'de> for Unavailable {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: UnavailableTag,
            reason: Detail,
        }
        let wire: Wire = object(d)?;

        if wire.reason.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Unavailable.reason: expected length <= 512, got {:?}",
                wire.reason.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum UnavailableTag {
    #[serde(rename = "unavailable")]
    Unavailable,
}
impl TryFrom<String> for UnavailableTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "unavailable" => Ok(Self::Unavailable),
            _ => Err(format!("expected UnavailableTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Unknown {
    pub tag: UnknownTag,
    pub attempt_id: Id,
    pub link: Detail,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Detail>,
}
impl<'de> serde::Deserialize<'de> for Unknown {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: UnknownTag,
            attempt_id: Id,
            link: Detail,
            #[serde(default, deserialize_with = "present")]
            reason: Option<Detail>,
        }
        let wire: Wire = object(d)?;

        if wire.attempt_id.len() > 128
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Unknown.attempt_id: expected Id token up to 128, got {:?}",
                wire.attempt_id
            )));
        }
        if wire.link.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Unknown.link: expected length <= 512, got {:?}",
                wire.link.chars().count()
            )));
        }
        for value in wire.reason.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "Unknown.reason: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            attempt_id: wire.attempt_id,
            link: wire.link,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum UnknownTag {
    #[serde(rename = "unknown")]
    Unknown,
}
impl TryFrom<String> for UnknownTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "unknown" => Ok(Self::Unknown),
            _ => Err(format!("expected UnknownTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UpdatePlan {
    pub source: Detail,
    pub target: Detail,
    pub epoch: Count,
    pub current: Detail,
    pub version: Detail,
    pub scheduled: CallFlag,
}
impl<'de> serde::Deserialize<'de> for UpdatePlan {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            source: Detail,
            target: Detail,
            epoch: Count,
            current: Detail,
            version: Detail,
            scheduled: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.source.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "UpdatePlan.source: expected length <= 512, got {:?}",
                wire.source.chars().count()
            )));
        }
        if wire.target.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "UpdatePlan.target: expected length <= 512, got {:?}",
                wire.target.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "UpdatePlan.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        if wire.current.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "UpdatePlan.current: expected length <= 512, got {:?}",
                wire.current.chars().count()
            )));
        }
        if wire.version.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "UpdatePlan.version: expected length <= 512, got {:?}",
                wire.version.chars().count()
            )));
        }
        Ok(Self {
            source: wire.source,
            target: wire.target,
            epoch: wire.epoch,
            current: wire.current,
            version: wire.version,
            scheduled: wire.scheduled,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UpdateWish {
    pub source: Detail,
    pub target: Detail,
    pub epoch: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when_idle: Option<CallFlag>,
}
impl<'de> serde::Deserialize<'de> for UpdateWish {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            source: Detail,
            target: Detail,
            epoch: Count,
            #[serde(default, deserialize_with = "present")]
            when_idle: Option<CallFlag>,
        }
        let wire: Wire = object(d)?;
        if wire.source.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "UpdateWish.source: expected length <= 512, got {:?}",
                wire.source.chars().count()
            )));
        }
        if wire.target.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "UpdateWish.target: expected length <= 512, got {:?}",
                wire.target.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "UpdateWish.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        Ok(Self {
            source: wire.source,
            target: wire.target,
            epoch: wire.epoch,
            when_idle: wire.when_idle,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Updating {
    pub source: Detail,
    pub target: Detail,
    pub automatic: CallFlag,
    pub since: Count,
}
impl<'de> serde::Deserialize<'de> for Updating {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            source: Detail,
            target: Detail,
            automatic: CallFlag,
            since: Count,
        }
        let wire: Wire = object(d)?;
        if wire.source.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Updating.source: expected length <= 512, got {:?}",
                wire.source.chars().count()
            )));
        }
        if wire.target.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Updating.target: expected length <= 512, got {:?}",
                wire.target.chars().count()
            )));
        }

        if !(0..=9007199254740991).contains(&wire.since) {
            return Err(serde::de::Error::custom(format!(
                "Updating.since: expected 0..=9007199254740991, got {:?}",
                wire.since
            )));
        }
        Ok(Self {
            source: wire.source,
            target: wire.target,
            automatic: wire.automatic,
            since: wire.since,
        })
    }
}

pub type UploadDigest = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum UploadKind {
    #[serde(rename = "image")]
    Image,
    #[serde(rename = "file")]
    File,
}
impl TryFrom<String> for UploadKind {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "image" => Ok(Self::Image),
            "file" => Ok(Self::File),
            _ => Err(format!("expected UploadKind, got {:?}", value)),
        }
    }
}

pub type UploadName = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UploadPart {
    pub r#type: UploadKind,
    pub digest: UploadDigest,
    pub name: UploadName,
}
impl<'de> serde::Deserialize<'de> for UploadPart {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            r#type: UploadKind,
            digest: UploadDigest,
            name: UploadName,
        }
        let wire: Wire = object(d)?;

        if wire.digest.len() > 64
            || !wire
                .digest
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .digest
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "UploadPart.digest: expected UploadDigest token up to 64, got {:?}",
                wire.digest
            )));
        }
        if wire.name.chars().count() > 255 {
            return Err(serde::de::Error::custom(format!(
                "UploadPart.name: expected length <= 255, got {:?}",
                wire.name.chars().count()
            )));
        }
        if wire.name.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "UploadPart.name: expected nonblank text, got {:?}",
                wire.name.chars().count()
            )));
        }
        Ok(Self {
            r#type: wire.r#type,
            digest: wire.digest,
            name: wire.name,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UploadReceipt {
    pub digest: UploadDigest,
    pub bytes: Count,
    pub media: Detail,
}
impl<'de> serde::Deserialize<'de> for UploadReceipt {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            digest: UploadDigest,
            bytes: Count,
            media: Detail,
        }
        let wire: Wire = object(d)?;
        if wire.digest.len() > 64
            || !wire
                .digest
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .digest
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "UploadReceipt.digest: expected UploadDigest token up to 64, got {:?}",
                wire.digest
            )));
        }
        if !(0..=9007199254740991).contains(&wire.bytes) {
            return Err(serde::de::Error::custom(format!(
                "UploadReceipt.bytes: expected 0..=9007199254740991, got {:?}",
                wire.bytes
            )));
        }
        if wire.media.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "UploadReceipt.media: expected length <= 512, got {:?}",
                wire.media.chars().count()
            )));
        }
        Ok(Self {
            digest: wire.digest,
            bytes: wire.bytes,
            media: wire.media,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UsageContext {
    pub used: Count,
    pub size: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_at_ms: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for UsageContext {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            used: Count,
            size: Count,
            #[serde(default, deserialize_with = "present")]
            observed_at_ms: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.used) {
            return Err(serde::de::Error::custom(format!(
                "UsageContext.used: expected 0..=9007199254740991, got {:?}",
                wire.used
            )));
        }
        if !(0..=9007199254740991).contains(&wire.size) {
            return Err(serde::de::Error::custom(format!(
                "UsageContext.size: expected 0..=9007199254740991, got {:?}",
                wire.size
            )));
        }
        for value in wire.observed_at_ms.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "UsageContext.observed_at_ms: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            used: wire.used,
            size: wire.size,
            observed_at_ms: wire.observed_at_ms,
        })
    }
}

pub type VisibilityIds = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct VisibilityRead {
    pub session: Id,
    pub call_ids: VisibilityIds,
}
impl<'de> serde::Deserialize<'de> for VisibilityRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            call_ids: VisibilityIds,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "VisibilityRead.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.call_ids.len() > 100 {
            return Err(serde::de::Error::custom(format!(
                "VisibilityRead.call_ids: expected length <= 100, got {:?}",
                wire.call_ids.len()
            )));
        }
        for item in &wire.call_ids {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "VisibilityRead.call_ids[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            call_ids: wire.call_ids,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct VisibilityResult {
    pub call_ids: VisibilityIds,
}
impl<'de> serde::Deserialize<'de> for VisibilityResult {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            call_ids: VisibilityIds,
        }
        let wire: Wire = object(d)?;
        if wire.call_ids.len() > 100 {
            return Err(serde::de::Error::custom(format!(
                "VisibilityResult.call_ids: expected length <= 100, got {:?}",
                wire.call_ids.len()
            )));
        }
        for item in &wire.call_ids {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "VisibilityResult.call_ids[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            call_ids: wire.call_ids,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Visible {
    Held(Held),
    Waiting(Waiting),
    Delivered(Delivered),
    Kept(Kept),
    Sending(Sending),
    Running(Running),
    Ended(Ended),
    Unknown(Unknown),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Wait {
    Approval(Approval),
    Queued(Queued),
    Unknown(Unknown),
    Unavailable(Unavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Waiting {
    pub tag: WaitingTag,
    pub reason: Wait,
}
impl<'de> serde::Deserialize<'de> for Waiting {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: WaitingTag,
            reason: Wait,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum WaitingTag {
    #[serde(rename = "waiting")]
    Waiting,
}
impl TryFrom<String> for WaitingTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "waiting" => Ok(Self::Waiting),
            _ => Err(format!("expected WaitingTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Watching {
    pub count: Count,
    pub oldest: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for Watching {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            count: Count,
            oldest: Count,
            #[serde(default, deserialize_with = "present")]
            inputs: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.count) {
            return Err(serde::de::Error::custom(format!(
                "Watching.count: expected 0..=9007199254740991, got {:?}",
                wire.count
            )));
        }
        if !(0..=9007199254740991).contains(&wire.oldest) {
            return Err(serde::de::Error::custom(format!(
                "Watching.oldest: expected 0..=9007199254740991, got {:?}",
                wire.oldest
            )));
        }
        for value in wire.inputs.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Watching.inputs: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            count: wire.count,
            oldest: wire.oldest,
            inputs: wire.inputs,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Withdraw {
    pub tag: WithdrawTag,
    pub operation: Id,
    pub session: Id,
    pub prompt: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_draft: Option<CallFlag>,
}
impl<'de> serde::Deserialize<'de> for Withdraw {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: WithdrawTag,
            operation: Id,
            session: Id,
            prompt: Id,
            #[serde(default, deserialize_with = "present")]
            to_draft: Option<CallFlag>,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Withdraw.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Withdraw.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.prompt.len() > 128
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Withdraw.prompt: expected Id token up to 128, got {:?}",
                wire.prompt
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            session: wire.session,
            prompt: wire.prompt,
            to_draft: wire.to_draft,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum WithdrawTag {
    #[serde(rename = "withdraw")]
    Withdraw,
}
impl TryFrom<String> for WithdrawTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "withdraw" => Ok(Self::Withdraw),
            _ => Err(format!("expected WithdrawTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum WorkKind {
    #[serde(rename = "tool")]
    Tool,
    #[serde(rename = "terminal")]
    Terminal,
    #[serde(rename = "subagent")]
    Subagent,
}
impl TryFrom<String> for WorkKind {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "tool" => Ok(Self::Tool),
            "terminal" => Ok(Self::Terminal),
            "subagent" => Ok(Self::Subagent),
            _ => Err(format!("expected WorkKind, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorkList {
    pub worker: Detail,
    pub position: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Count>,
    pub rows: WorkRows,
    pub truncated: CallFlag,
}
impl<'de> serde::Deserialize<'de> for WorkList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            worker: Detail,
            position: Count,
            #[serde(default, deserialize_with = "present")]
            background: Option<Count>,
            rows: WorkRows,
            truncated: CallFlag,
        }
        let wire: Wire = object(d)?;
        if wire.worker.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "WorkList.worker: expected length <= 512, got {:?}",
                wire.worker.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.position) {
            return Err(serde::de::Error::custom(format!(
                "WorkList.position: expected 0..=9007199254740991, got {:?}",
                wire.position
            )));
        }
        for value in wire.background.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "WorkList.background: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        if wire.rows.len() > 256 {
            return Err(serde::de::Error::custom(format!(
                "WorkList.rows: expected length <= 256, got {:?}",
                wire.rows.len()
            )));
        }
        Ok(Self {
            worker: wire.worker,
            position: wire.position,
            background: wire.background,
            rows: wire.rows,
            truncated: wire.truncated,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorkRead {
    pub session: Id,
}
impl<'de> serde::Deserialize<'de> for WorkRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "WorkRead.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            session: wire.session,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorkRow {
    pub kind: WorkKind,
    pub status: WorkStatus,
    pub position: Count,
    pub slot: Count,
    pub title: Detail,
    pub changed: Count,
    pub fresh: CallFlag,
    pub stop: CallFlag,
}
impl<'de> serde::Deserialize<'de> for WorkRow {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            kind: WorkKind,
            status: WorkStatus,
            position: Count,
            slot: Count,
            title: Detail,
            changed: Count,
            fresh: CallFlag,
            stop: CallFlag,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.position) {
            return Err(serde::de::Error::custom(format!(
                "WorkRow.position: expected 0..=9007199254740991, got {:?}",
                wire.position
            )));
        }
        if !(0..=9007199254740991).contains(&wire.slot) {
            return Err(serde::de::Error::custom(format!(
                "WorkRow.slot: expected 0..=9007199254740991, got {:?}",
                wire.slot
            )));
        }
        if wire.title.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "WorkRow.title: expected length <= 512, got {:?}",
                wire.title.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.changed) {
            return Err(serde::de::Error::custom(format!(
                "WorkRow.changed: expected 0..=9007199254740991, got {:?}",
                wire.changed
            )));
        }

        Ok(Self {
            kind: wire.kind,
            status: wire.status,
            position: wire.position,
            slot: wire.slot,
            title: wire.title,
            changed: wire.changed,
            fresh: wire.fresh,
            stop: wire.stop,
        })
    }
}

pub type WorkRows = Vec<WorkRow>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum WorkStatus {
    #[serde(rename = "queued")]
    Queued,
    #[serde(rename = "starting")]
    Starting,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "waiting_input")]
    WaitingInput,
    #[serde(rename = "stopping")]
    Stopping,
}
impl TryFrom<String> for WorkStatus {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "queued" => Ok(Self::Queued),
            "starting" => Ok(Self::Starting),
            "running" => Ok(Self::Running),
            "waiting_input" => Ok(Self::WaitingInput),
            "stopping" => Ok(Self::Stopping),
            _ => Err(format!("expected WorkStatus, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorkStop {
    pub session: Id,
    pub operation: Id,
    pub worker: Detail,
    pub position: Count,
    pub slot: Count,
}
impl<'de> serde::Deserialize<'de> for WorkStop {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            operation: Id,
            worker: Detail,
            position: Count,
            slot: Count,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 128
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "WorkStop.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "WorkStop.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.worker.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "WorkStop.worker: expected length <= 512, got {:?}",
                wire.worker.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.position) {
            return Err(serde::de::Error::custom(format!(
                "WorkStop.position: expected 0..=9007199254740991, got {:?}",
                wire.position
            )));
        }
        if !(0..=9007199254740991).contains(&wire.slot) {
            return Err(serde::de::Error::custom(format!(
                "WorkStop.slot: expected 0..=9007199254740991, got {:?}",
                wire.slot
            )));
        }
        Ok(Self {
            session: wire.session,
            operation: wire.operation,
            worker: wire.worker,
            position: wire.position,
            slot: wire.slot,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum WorkerState {
    #[serde(rename = "available")]
    Available,
    #[serde(rename = "ending")]
    Ending,
    #[serde(rename = "ended")]
    Ended,
    #[serde(rename = "unknown")]
    Unknown,
}
impl TryFrom<String> for WorkerState {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "available" => Ok(Self::Available),
            "ending" => Ok(Self::Ending),
            "ended" => Ok(Self::Ended),
            "unknown" => Ok(Self::Unknown),
            _ => Err(format!("expected WorkerState, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorkerView {
    pub attempt_id: Id,
    pub state: WorkerState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Detail>,
}
impl<'de> serde::Deserialize<'de> for WorkerView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            attempt_id: Id,
            state: WorkerState,
            #[serde(default, deserialize_with = "present")]
            reason: Option<Detail>,
        }
        let wire: Wire = object(d)?;
        if wire.attempt_id.len() > 128
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "WorkerView.attempt_id: expected Id token up to 128, got {:?}",
                wire.attempt_id
            )));
        }

        for value in wire.reason.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "WorkerView.reason: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            attempt_id: wire.attempt_id,
            state: wire.state,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorktreeHead {
    pub path: FileName,
    pub head: UploadDigest,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<FileName>,
}
impl<'de> serde::Deserialize<'de> for WorktreeHead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            path: FileName,
            head: UploadDigest,
            #[serde(default, deserialize_with = "present")]
            branch: Option<FileName>,
        }
        let wire: Wire = object(d)?;
        if wire.path.chars().count() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "WorktreeHead.path: expected length <= 1024, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.path.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "WorktreeHead.path: expected nonblank text, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.head.len() > 64
            || !wire
                .head
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .head
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "WorktreeHead.head: expected UploadDigest token up to 64, got {:?}",
                wire.head
            )));
        }
        for value in wire.branch.as_slice() {
            if value.chars().count() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "WorktreeHead.branch: expected length <= 1024, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "WorktreeHead.branch: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            path: wire.path,
            head: wire.head,
            branch: wire.branch,
        })
    }
}

pub type WorktreeHeads = Vec<WorktreeHead>;
