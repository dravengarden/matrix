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
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Accepted {
    pub tag: AcceptedTag,
}
impl<'de> serde::Deserialize<'de> for Accepted {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: AcceptedTag,
        }
        let wire: Wire = object(d)?;
        Ok(Self { tag: wire.tag })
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ActorInput {
    pub now_ms: Number,
    pub input_id: Id,
    pub state: State,
    pub input: Input,
}
impl<'de> serde::Deserialize<'de> for ActorInput {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            now_ms: Number,
            input_id: Id,
            state: State,
            input: Input,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.now_ms) {
            return Err(serde::de::Error::custom(format!(
                "ActorInput.now_ms: expected 0..=9007199254740991, got {:?}",
                wire.now_ms
            )));
        }
        if wire.input_id.len() > 256
            || !wire.input_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.input_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ActorInput.input_id: expected Id token up to 256, got {:?}",
                wire.input_id
            )));
        }
        if wire.state.chars().count() > 106496 {
            return Err(serde::de::Error::custom(format!(
                "ActorInput.state: expected length <= 106496, got {:?}",
                wire.state.chars().count()
            )));
        }
        Ok(Self {
            now_ms: wire.now_ms,
            input_id: wire.input_id,
            state: wire.state,
            input: wire.input,
        })
    }
}

pub type Actors = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AnswerIntent {
    pub tag: AnswerPermissionTag,
    pub attempt: AttemptRef,
    pub answer_id: Id,
    pub request_id: Id,
    pub option_id: Id,
}
impl<'de> serde::Deserialize<'de> for AnswerIntent {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: AnswerPermissionTag,
            attempt: AttemptRef,
            answer_id: Id,
            request_id: Id,
            option_id: Id,
        }
        let wire: Wire = object(d)?;

        if wire.answer_id.len() > 256
            || !wire.answer_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.answer_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AnswerIntent.answer_id: expected Id token up to 256, got {:?}",
                wire.answer_id
            )));
        }
        if wire.request_id.len() > 256
            || !wire.request_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AnswerIntent.request_id: expected Id token up to 256, got {:?}",
                wire.request_id
            )));
        }
        if wire.option_id.len() > 256
            || !wire.option_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.option_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AnswerIntent.option_id: expected Id token up to 256, got {:?}",
                wire.option_id
            )));
        }
        Ok(Self {
            tag: wire.tag,
            attempt: wire.attempt,
            answer_id: wire.answer_id,
            request_id: wire.request_id,
            option_id: wire.option_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AnswerPermission {
    pub tag: AnswerPermissionTag,
    pub attempt: Attempt,
    pub answer_id: Id,
    pub request_id: Id,
    pub option_id: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<AnswerText>,
}
impl<'de> serde::Deserialize<'de> for AnswerPermission {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: AnswerPermissionTag,
            attempt: Attempt,
            answer_id: Id,
            request_id: Id,
            option_id: Id,
            #[serde(default, deserialize_with = "present")]
            answer: Option<AnswerText>,
        }
        let wire: Wire = object(d)?;

        if wire.answer_id.len() > 256
            || !wire.answer_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.answer_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AnswerPermission.answer_id: expected Id token up to 256, got {:?}",
                wire.answer_id
            )));
        }
        if wire.request_id.len() > 256
            || !wire.request_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AnswerPermission.request_id: expected Id token up to 256, got {:?}",
                wire.request_id
            )));
        }
        if wire.option_id.len() > 256
            || !wire.option_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.option_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AnswerPermission.option_id: expected Id token up to 256, got {:?}",
                wire.option_id
            )));
        }
        for value in wire.answer.as_slice() {
            if value.chars().count() > 8192 {
                return Err(serde::de::Error::custom(format!(
                    "AnswerPermission.answer: expected length <= 8192, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            attempt: wire.attempt,
            answer_id: wire.answer_id,
            request_id: wire.request_id,
            option_id: wire.option_id,
            answer: wire.answer,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum AnswerPermissionTag {
    #[serde(rename = "answer_permission")]
    AnswerPermission,
}
impl TryFrom<String> for AnswerPermissionTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "answer_permission" => Ok(Self::AnswerPermission),
            _ => Err(format!("expected AnswerPermissionTag, got {:?}", value)),
        }
    }
}

pub type AnswerText = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Attempt {
    pub attempt_id: Id,
    pub session: Id,
    pub epoch: Number,
    pub number: AttemptNumber,
}
impl<'de> serde::Deserialize<'de> for Attempt {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            attempt_id: Id,
            session: Id,
            epoch: Number,
            number: AttemptNumber,
        }
        let wire: Wire = object(d)?;
        if wire.attempt_id.len() > 256
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Attempt.attempt_id: expected Id token up to 256, got {:?}",
                wire.attempt_id
            )));
        }
        if wire.session.len() > 256
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Attempt.session: expected Id token up to 256, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "Attempt.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        if !(1..=9007199254740991).contains(&wire.number) {
            return Err(serde::de::Error::custom(format!(
                "Attempt.number: expected 1..=9007199254740991, got {:?}",
                wire.number
            )));
        }
        Ok(Self {
            attempt_id: wire.attempt_id,
            session: wire.session,
            epoch: wire.epoch,
            number: wire.number,
        })
    }
}

pub type AttemptNumber = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AttemptRef {
    pub attempt_id: Id,
    pub session: Id,
    pub epoch: Number,
}
impl<'de> serde::Deserialize<'de> for AttemptRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            attempt_id: Id,
            session: Id,
            epoch: Number,
        }
        let wire: Wire = object(d)?;
        if wire.attempt_id.len() > 256
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AttemptRef.attempt_id: expected Id token up to 256, got {:?}",
                wire.attempt_id
            )));
        }
        if wire.session.len() > 256
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AttemptRef.session: expected Id token up to 256, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "AttemptRef.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        Ok(Self {
            attempt_id: wire.attempt_id,
            session: wire.session,
            epoch: wire.epoch,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum CommandAnswer {
    Accepted(Accepted),
    NotAccepted(NotAccepted),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Commit {
    #[serde(rename = "committed")]
    Committed,
    #[serde(rename = "already_applied")]
    AlreadyApplied,
    #[serde(rename = "stale")]
    Stale,
}
impl TryFrom<String> for Commit {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "committed" => Ok(Self::Committed),
            "already_applied" => Ok(Self::AlreadyApplied),
            "stale" => Ok(Self::Stale),
            _ => Err(format!("expected Commit, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Contract {
    pub state: State,
    pub command: ActorInput,
    pub effects: Effects,
}
impl<'de> serde::Deserialize<'de> for Contract {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            state: State,
            command: ActorInput,
            effects: Effects,
        }
        let wire: Wire = object(d)?;
        if wire.state.chars().count() > 106496 {
            return Err(serde::de::Error::custom(format!(
                "Contract.state: expected length <= 106496, got {:?}",
                wire.state.chars().count()
            )));
        }

        if wire.effects.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Contract.effects: expected length <= 128, got {:?}",
                wire.effects.len()
            )));
        }
        Ok(Self {
            state: wire.state,
            command: wire.command,
            effects: wire.effects,
        })
    }
}

pub type Data = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Effect {
    pub effect_id: Id,
    pub kind: Id,
    pub class: EffectClass,
    pub payload: Payload,
}
impl<'de> serde::Deserialize<'de> for Effect {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            effect_id: Id,
            kind: Id,
            class: EffectClass,
            payload: Payload,
        }
        let wire: Wire = object(d)?;
        if wire.effect_id.len() > 256
            || !wire.effect_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.effect_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Effect.effect_id: expected Id token up to 256, got {:?}",
                wire.effect_id
            )));
        }
        if wire.kind.len() > 256
            || !wire.kind.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.kind.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Effect.kind: expected Id token up to 256, got {:?}",
                wire.kind
            )));
        }

        if wire.payload.chars().count() > 65536 {
            return Err(serde::de::Error::custom(format!(
                "Effect.payload: expected length <= 65536, got {:?}",
                wire.payload.chars().count()
            )));
        }
        Ok(Self {
            effect_id: wire.effect_id,
            kind: wire.kind,
            class: wire.class,
            payload: wire.payload,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum EffectClass {
    #[serde(rename = "repeatable")]
    Repeatable,
    #[serde(rename = "lookup")]
    Lookup,
    #[serde(rename = "never_repeat")]
    NeverRepeat,
}
impl TryFrom<String> for EffectClass {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "repeatable" => Ok(Self::Repeatable),
            "lookup" => Ok(Self::Lookup),
            "never_repeat" => Ok(Self::NeverRepeat),
            _ => Err(format!("expected EffectClass, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EffectResult {
    pub tag: EffectResultTag,
    pub attempt_id: Id,
    pub outcome: Outcome,
}
impl<'de> serde::Deserialize<'de> for EffectResult {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: EffectResultTag,
            attempt_id: Id,
            outcome: Outcome,
        }
        let wire: Wire = object(d)?;

        if wire.attempt_id.len() > 256
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "EffectResult.attempt_id: expected Id token up to 256, got {:?}",
                wire.attempt_id
            )));
        }
        Ok(Self {
            tag: wire.tag,
            attempt_id: wire.attempt_id,
            outcome: wire.outcome,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum EffectResultTag {
    #[serde(rename = "effect_result")]
    EffectResult,
}
impl TryFrom<String> for EffectResultTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "effect_result" => Ok(Self::EffectResult),
            _ => Err(format!("expected EffectResultTag, got {:?}", value)),
        }
    }
}

pub type Effects = Vec<Effect>;

pub type Events = Vec<WorkerEvent>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Held {
    pub tag: HeldTag,
    pub reason: Reason,
}
impl<'de> serde::Deserialize<'de> for Held {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: HeldTag,
            reason: Reason,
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

pub type Id = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Input {
    Message(Message),
    WorkerEvent(WorkerEvent),
    EffectResult(EffectResult),
    Timer(Timer),
}

pub type Log = Vec<LogText>;

pub type LogText = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Manifest {
    pub id: Id,
    pub version: Id,
    pub actors: Actors,
    pub contract_version: Id,
    pub requested_rights: Rights,
    pub settings_schema: Data,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine_program: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for Manifest {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            version: Id,
            actors: Actors,
            contract_version: Id,
            requested_rights: Rights,
            settings_schema: Data,
            #[serde(default, deserialize_with = "present")]
            machine_program: Option<Id>,
        }
        let wire: Wire = object(d)?;
        if wire.id.len() > 256
            || !wire.id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Manifest.id: expected Id token up to 256, got {:?}",
                wire.id
            )));
        }
        if wire.version.len() > 256
            || !wire.version.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.version.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Manifest.version: expected Id token up to 256, got {:?}",
                wire.version
            )));
        }
        if wire.actors.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Manifest.actors: expected length <= 128, got {:?}",
                wire.actors.len()
            )));
        }
        for item in &wire.actors {
            if item.len() > 256
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-"
                        .contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Manifest.actors[]: expected Id token up to 256, got {:?}",
                    item
                )));
            }
        }
        if wire.contract_version.len() > 256
            || !wire.contract_version.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.contract_version.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Manifest.contract_version: expected Id token up to 256, got {:?}",
                wire.contract_version
            )));
        }
        if wire.requested_rights.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Manifest.requested_rights: expected length <= 128, got {:?}",
                wire.requested_rights.len()
            )));
        }
        for item in &wire.requested_rights {
            if item.len() > 256
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-"
                        .contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Manifest.requested_rights[]: expected Id token up to 256, got {:?}",
                    item
                )));
            }
        }
        if wire.settings_schema.chars().count() > 1048576 {
            return Err(serde::de::Error::custom(format!(
                "Manifest.settings_schema: expected length <= 1048576, got {:?}",
                wire.settings_schema.chars().count()
            )));
        }
        for value in wire.machine_program.as_slice() {
            if value.len() > 256
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-"
                        .contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Manifest.machine_program: expected Id token up to 256, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            id: wire.id,
            version: wire.version,
            actors: wire.actors,
            contract_version: wire.contract_version,
            requested_rights: wire.requested_rights,
            settings_schema: wire.settings_schema,
            machine_program: wire.machine_program,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Message {
    pub tag: MessageTag,
    pub payload: Payload,
}
impl<'de> serde::Deserialize<'de> for Message {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: MessageTag,
            payload: Payload,
        }
        let wire: Wire = object(d)?;

        if wire.payload.chars().count() > 65536 {
            return Err(serde::de::Error::custom(format!(
                "Message.payload: expected length <= 65536, got {:?}",
                wire.payload.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            payload: wire.payload,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum MessageTag {
    #[serde(rename = "message")]
    Message,
}
impl TryFrom<String> for MessageTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "message" => Ok(Self::Message),
            _ => Err(format!("expected MessageTag, got {:?}", value)),
        }
    }
}

pub type Messages = Vec<Outgoing>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NotAccepted {
    pub tag: NotAcceptedTag,
    pub reason: Reason,
}
impl<'de> serde::Deserialize<'de> for NotAccepted {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: NotAcceptedTag,
            reason: Reason,
        }
        let wire: Wire = object(d)?;

        if wire.reason.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "NotAccepted.reason: expected length <= 512, got {:?}",
                wire.reason.chars().count()
            )));
        }
        if wire.reason.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "NotAccepted.reason: expected nonblank text, got {:?}",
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
pub enum NotAcceptedTag {
    #[serde(rename = "not_accepted")]
    NotAccepted,
}
impl TryFrom<String> for NotAcceptedTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "not_accepted" => Ok(Self::NotAccepted),
            _ => Err(format!("expected NotAcceptedTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NotWritten {
    pub tag: NotWrittenTag,
    pub proof: Id,
}
impl<'de> serde::Deserialize<'de> for NotWritten {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: NotWrittenTag,
            proof: Id,
        }
        let wire: Wire = object(d)?;

        if wire.proof.len() > 256
            || !wire.proof.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.proof.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "NotWritten.proof: expected Id token up to 256, got {:?}",
                wire.proof
            )));
        }
        Ok(Self {
            tag: wire.tag,
            proof: wire.proof,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum NotWrittenTag {
    #[serde(rename = "not_written")]
    NotWritten,
}
impl TryFrom<String> for NotWrittenTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "not_written" => Ok(Self::NotWritten),
            _ => Err(format!("expected NotWrittenTag, got {:?}", value)),
        }
    }
}

pub type Number = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Outcome {
    Written(Written),
    NotWritten(NotWritten),
    Unknown(Unknown),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Outgoing {
    pub actor: Id,
    pub input_id: Id,
    pub input: Message,
}
impl<'de> serde::Deserialize<'de> for Outgoing {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            actor: Id,
            input_id: Id,
            input: Message,
        }
        let wire: Wire = object(d)?;
        if wire.actor.len() > 256
            || !wire.actor.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.actor.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Outgoing.actor: expected Id token up to 256, got {:?}",
                wire.actor
            )));
        }
        if wire.input_id.len() > 256
            || !wire.input_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.input_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Outgoing.input_id: expected Id token up to 256, got {:?}",
                wire.input_id
            )));
        }
        Ok(Self {
            actor: wire.actor,
            input_id: wire.input_id,
            input: wire.input,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Page {
    pub cursor: Data,
    pub events: Events,
}
impl<'de> serde::Deserialize<'de> for Page {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            cursor: Data,
            events: Events,
        }
        let wire: Wire = object(d)?;
        if wire.cursor.chars().count() > 1048576 {
            return Err(serde::de::Error::custom(format!(
                "Page.cursor: expected length <= 1048576, got {:?}",
                wire.cursor.chars().count()
            )));
        }
        if wire.events.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Page.events: expected length <= 128, got {:?}",
                wire.events.len()
            )));
        }
        Ok(Self {
            cursor: wire.cursor,
            events: wire.events,
        })
    }
}

pub type Payload = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum PlainPromptState {
    #[serde(rename = "waiting")]
    Waiting,
    #[serde(rename = "being_sent")]
    BeingSent,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "answered")]
    Answered,
    #[serde(rename = "ended_without_reply")]
    EndedWithoutReply,
    #[serde(rename = "not_sent")]
    NotSent,
    #[serde(rename = "unknown")]
    Unknown,
}
impl TryFrom<String> for PlainPromptState {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "waiting" => Ok(Self::Waiting),
            "being_sent" => Ok(Self::BeingSent),
            "running" => Ok(Self::Running),
            "answered" => Ok(Self::Answered),
            "ended_without_reply" => Ok(Self::EndedWithoutReply),
            "not_sent" => Ok(Self::NotSent),
            "unknown" => Ok(Self::Unknown),
            _ => Err(format!("expected PlainPromptState, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PromptRef {
    pub prompt: Id,
    pub text_id: Id,
}
impl<'de> serde::Deserialize<'de> for PromptRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            prompt: Id,
            text_id: Id,
        }
        let wire: Wire = object(d)?;
        if wire.prompt.len() > 256
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PromptRef.prompt: expected Id token up to 256, got {:?}",
                wire.prompt
            )));
        }
        if wire.text_id.len() > 256
            || !wire.text_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.text_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "PromptRef.text_id: expected Id token up to 256, got {:?}",
                wire.text_id
            )));
        }
        Ok(Self {
            prompt: wire.prompt,
            text_id: wire.text_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum PromptState {
    PlainPromptState(PlainPromptState),
    Held(Held),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Proposal {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<CommandAnswer>,
    pub state: State,
    pub log: Log,
    pub messages: Messages,
    pub timers: Timers,
    pub effects: Effects,
}
impl<'de> serde::Deserialize<'de> for Proposal {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            answer: Option<CommandAnswer>,
            state: State,
            log: Log,
            messages: Messages,
            timers: Timers,
            effects: Effects,
        }
        let wire: Wire = object(d)?;

        if wire.state.chars().count() > 106496 {
            return Err(serde::de::Error::custom(format!(
                "Proposal.state: expected length <= 106496, got {:?}",
                wire.state.chars().count()
            )));
        }
        if wire.log.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Proposal.log: expected length <= 128, got {:?}",
                wire.log.len()
            )));
        }
        for item in &wire.log {
            if item.chars().count() > 8192 {
                return Err(serde::de::Error::custom(format!(
                    "Proposal.log[]: expected length <= 8192, got {:?}",
                    item.chars().count()
                )));
            }
        }
        if wire.messages.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Proposal.messages: expected length <= 128, got {:?}",
                wire.messages.len()
            )));
        }
        if wire.timers.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Proposal.timers: expected length <= 128, got {:?}",
                wire.timers.len()
            )));
        }
        if wire.effects.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Proposal.effects: expected length <= 128, got {:?}",
                wire.effects.len()
            )));
        }
        Ok(Self {
            answer: wire.answer,
            state: wire.state,
            log: wire.log,
            messages: wire.messages,
            timers: wire.timers,
            effects: wire.effects,
        })
    }
}

pub type Reason = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReplyRef {
    pub prompt: Id,
    pub reply_id: Id,
}
impl<'de> serde::Deserialize<'de> for ReplyRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            prompt: Id,
            reply_id: Id,
        }
        let wire: Wire = object(d)?;
        if wire.prompt.len() > 256
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReplyRef.prompt: expected Id token up to 256, got {:?}",
                wire.prompt
            )));
        }
        if wire.reply_id.len() > 256
            || !wire.reply_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.reply_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReplyRef.reply_id: expected Id token up to 256, got {:?}",
                wire.reply_id
            )));
        }
        Ok(Self {
            prompt: wire.prompt,
            reply_id: wire.reply_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Resume {
    pub tag: ResumeTag,
    pub operation: Id,
    pub session: Id,
}
impl<'de> serde::Deserialize<'de> for Resume {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ResumeTag,
            operation: Id,
            session: Id,
        }
        let wire: Wire = object(d)?;

        if wire.operation.len() > 256
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Resume.operation: expected Id token up to 256, got {:?}",
                wire.operation
            )));
        }
        if wire.session.len() > 256
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Resume.session: expected Id token up to 256, got {:?}",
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

pub type Rights = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Schedule {
    pub due_ms: Number,
    pub timer: Timer,
}
impl<'de> serde::Deserialize<'de> for Schedule {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            due_ms: Number,
            timer: Timer,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.due_ms) {
            return Err(serde::de::Error::custom(format!(
                "Schedule.due_ms: expected 0..=9007199254740991, got {:?}",
                wire.due_ms
            )));
        }
        Ok(Self {
            due_ms: wire.due_ms,
            timer: wire.timer,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum StartState {
    #[serde(rename = "held")]
    Held,
    #[serde(rename = "waiting")]
    Waiting,
    #[serde(rename = "starting")]
    Starting,
    #[serde(rename = "ready")]
    Ready,
    #[serde(rename = "refused")]
    Refused,
    #[serde(rename = "unknown")]
    Unknown,
}
impl TryFrom<String> for StartState {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "held" => Ok(Self::Held),
            "waiting" => Ok(Self::Waiting),
            "starting" => Ok(Self::Starting),
            "ready" => Ok(Self::Ready),
            "refused" => Ok(Self::Refused),
            "unknown" => Ok(Self::Unknown),
            _ => Err(format!("expected StartState, got {:?}", value)),
        }
    }
}

pub type State = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Timer {
    pub tag: TimerTag,
    pub timer_id: Id,
    pub payload: Payload,
}
impl<'de> serde::Deserialize<'de> for Timer {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: TimerTag,
            timer_id: Id,
            payload: Payload,
        }
        let wire: Wire = object(d)?;

        if wire.timer_id.len() > 256
            || !wire.timer_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.timer_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Timer.timer_id: expected Id token up to 256, got {:?}",
                wire.timer_id
            )));
        }
        if wire.payload.chars().count() > 65536 {
            return Err(serde::de::Error::custom(format!(
                "Timer.payload: expected length <= 65536, got {:?}",
                wire.payload.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            timer_id: wire.timer_id,
            payload: wire.payload,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum TimerTag {
    #[serde(rename = "timer")]
    Timer,
}
impl TryFrom<String> for TimerTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "timer" => Ok(Self::Timer),
            _ => Err(format!("expected TimerTag, got {:?}", value)),
        }
    }
}

pub type Timers = Vec<Schedule>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Turn {
    pub actor: Id,
    pub input_id: Id,
    pub source_pos: Number,
    pub expected_rev: Number,
    pub proposal: Proposal,
}
impl<'de> serde::Deserialize<'de> for Turn {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            actor: Id,
            input_id: Id,
            source_pos: Number,
            expected_rev: Number,
            proposal: Proposal,
        }
        let wire: Wire = object(d)?;
        if wire.actor.len() > 256
            || !wire.actor.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.actor.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Turn.actor: expected Id token up to 256, got {:?}",
                wire.actor
            )));
        }
        if wire.input_id.len() > 256
            || !wire.input_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.input_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Turn.input_id: expected Id token up to 256, got {:?}",
                wire.input_id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.source_pos) {
            return Err(serde::de::Error::custom(format!(
                "Turn.source_pos: expected 0..=9007199254740991, got {:?}",
                wire.source_pos
            )));
        }
        if !(0..=9007199254740991).contains(&wire.expected_rev) {
            return Err(serde::de::Error::custom(format!(
                "Turn.expected_rev: expected 0..=9007199254740991, got {:?}",
                wire.expected_rev
            )));
        }
        Ok(Self {
            actor: wire.actor,
            input_id: wire.input_id,
            source_pos: wire.source_pos,
            expected_rev: wire.expected_rev,
            proposal: wire.proposal,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Unknown {
    pub tag: UnknownTag,
}
impl<'de> serde::Deserialize<'de> for Unknown {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: UnknownTag,
        }
        let wire: Wire = object(d)?;
        Ok(Self { tag: wire.tag })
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
pub struct WorkerEvent {
    pub tag: WorkerEventTag,
    pub payload: Payload,
}
impl<'de> serde::Deserialize<'de> for WorkerEvent {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: WorkerEventTag,
            payload: Payload,
        }
        let wire: Wire = object(d)?;

        if wire.payload.chars().count() > 65536 {
            return Err(serde::de::Error::custom(format!(
                "WorkerEvent.payload: expected length <= 65536, got {:?}",
                wire.payload.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            payload: wire.payload,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum WorkerEventTag {
    #[serde(rename = "worker_event")]
    WorkerEvent,
}
impl TryFrom<String> for WorkerEventTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "worker_event" => Ok(Self::WorkerEvent),
            _ => Err(format!("expected WorkerEventTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Written {
    pub tag: WrittenTag,
}
impl<'de> serde::Deserialize<'de> for Written {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: WrittenTag,
        }
        let wire: Wire = object(d)?;
        Ok(Self { tag: wire.tag })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum WrittenTag {
    #[serde(rename = "written")]
    Written,
}
impl TryFrom<String> for WrittenTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "written" => Ok(Self::Written),
            _ => Err(format!("expected WrittenTag, got {:?}", value)),
        }
    }
}
