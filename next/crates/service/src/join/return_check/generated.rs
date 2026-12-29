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
    pub id: Key,
    pub text: Body,
    pub status: PromptState,
    pub reason: Body,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<Key>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<ReplyRef>,
}
impl<'de> serde::Deserialize<'de> for Accepted {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Key,
            text: Body,
            status: PromptState,
            reason: Body,
            #[serde(default, deserialize_with = "present")]
            attempt_id: Option<Key>,
            #[serde(default, deserialize_with = "present")]
            reply: Option<ReplyRef>,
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
                "Accepted.id: expected Key token up to 256, got {:?}",
                wire.id
            )));
        }
        if wire.text.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "Accepted.text: expected length <= 8192, got {:?}",
                wire.text.chars().count()
            )));
        }

        if wire.reason.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "Accepted.reason: expected length <= 8192, got {:?}",
                wire.reason.chars().count()
            )));
        }
        for value in wire.attempt_id.as_slice() {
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
                    "Accepted.attempt_id: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            id: wire.id,
            text: wire.text,
            status: wire.status,
            reason: wire.reason,
            attempt_id: wire.attempt_id,
            reply: wire.reply,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Action {
    #[serde(rename = "start_worker")]
    StartWorker,
    #[serde(rename = "write_prompt")]
    WritePrompt,
    #[serde(rename = "stop")]
    Stop,
}
impl TryFrom<String> for Action {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "start_worker" => Ok(Self::StartWorker),
            "write_prompt" => Ok(Self::WritePrompt),
            "stop" => Ok(Self::Stop),
            _ => Err(format!("expected Action, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Admission {
    pub held: Flag,
    pub spaced: Flag,
    pub brake: Flag,
}
impl<'de> serde::Deserialize<'de> for Admission {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            held: Flag,
            spaced: Flag,
            brake: Flag,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            held: wire.held,
            spaced: wire.spaced,
            brake: wire.brake,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum AnswerTag {
    #[serde(rename = "approve")]
    Approve,
}
impl TryFrom<String> for AnswerTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "approve" => Ok(Self::Approve),
            _ => Err(format!("expected AnswerTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Approve {
    pub tag: AnswerTag,
    pub by: Sender,
    pub epoch: Count,
    pub sequence: Count,
    pub request: Key,
    pub option: Key,
}
impl<'de> serde::Deserialize<'de> for Approve {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: AnswerTag,
            by: Sender,
            epoch: Count,
            sequence: Count,
            request: Key,
            option: Key,
        }
        let wire: Wire = object(d)?;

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
        if wire.request.len() > 256
            || !wire.request.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Approve.request: expected Key token up to 256, got {:?}",
                wire.request
            )));
        }
        if wire.option.len() > 256
            || !wire.option.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.option.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Approve.option: expected Key token up to 256, got {:?}",
                wire.option
            )));
        }
        Ok(Self {
            tag: wire.tag,
            by: wire.by,
            epoch: wire.epoch,
            sequence: wire.sequence,
            request: wire.request,
            option: wire.option,
        })
    }
}

pub type Body = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Clear {
    pub tag: ClearTag,
    pub by: Sender,
    pub expected: Keys,
}
impl<'de> serde::Deserialize<'de> for Clear {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ClearTag,
            by: Sender,
            expected: Keys,
        }
        let wire: Wire = object(d)?;

        if wire.expected.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Clear.expected: expected length <= 128, got {:?}",
                wire.expected.len()
            )));
        }
        for item in &wire.expected {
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
                    "Clear.expected[]: expected Key token up to 256, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            by: wire.by,
            expected: wire.expected,
        })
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Code {
    #[serde(rename = "accepted")]
    Accepted,
    #[serde(rename = "duplicate")]
    Duplicate,
    #[serde(rename = "held")]
    Held,
    #[serde(rename = "spacing")]
    Spacing,
    #[serde(rename = "brake")]
    Brake,
    #[serde(rename = "stopped")]
    Stopped,
    #[serde(rename = "busy")]
    Busy,
    #[serde(rename = "limit")]
    Limit,
    #[serde(rename = "stale")]
    Stale,
    #[serde(rename = "gap")]
    Gap,
    #[serde(rename = "uncertain")]
    Uncertain,
}
impl TryFrom<String> for Code {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "accepted" => Ok(Self::Accepted),
            "duplicate" => Ok(Self::Duplicate),
            "held" => Ok(Self::Held),
            "spacing" => Ok(Self::Spacing),
            "brake" => Ok(Self::Brake),
            "stopped" => Ok(Self::Stopped),
            "busy" => Ok(Self::Busy),
            "limit" => Ok(Self::Limit),
            "stale" => Ok(Self::Stale),
            "gap" => Ok(Self::Gap),
            "uncertain" => Ok(Self::Uncertain),
            _ => Err(format!("expected Code, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ColdResume {
    pub tag: ResumeTag,
    pub by: Person,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now: Option<Key>,
    pub start: Start,
}
impl<'de> serde::Deserialize<'de> for ColdResume {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ResumeTag,
            by: Person,
            #[serde(default, deserialize_with = "present")]
            now: Option<Key>,
            start: Start,
        }
        let wire: Wire = object(d)?;

        for value in wire.now.as_slice() {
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
                    "ColdResume.now: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            by: wire.by,
            now: wire.now,
            start: wire.start,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ColdSubmit {
    pub tag: SubmitTag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub front: Option<Flag>,
    pub prompt: Submission,
    pub start: Start,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_stop: Option<QueueChoice>,
}
impl<'de> serde::Deserialize<'de> for ColdSubmit {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SubmitTag,
            #[serde(default, deserialize_with = "present")]
            front: Option<Flag>,
            prompt: Submission,
            start: Start,
            #[serde(default, deserialize_with = "present")]
            after_stop: Option<QueueChoice>,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            front: wire.front,
            prompt: wire.prompt,
            start: wire.start,
            after_stop: wire.after_stop,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Command {
    Create(Create),
    Submit(Submit),
    IdleWake(IdleWake),
    Start(Start),
    Withdraw(Withdraw),
    Replace(Replace),
    Reorder(Reorder),
    SendNow(SendNow),
    Clear(Clear),
    Stop(Stop),
    Resume(Resume),
    Approve(Approve),
    Restart(Restart),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Contract {
    pub state: State,
    pub command: Command,
}
impl<'de> serde::Deserialize<'de> for Contract {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            state: State,
            command: Command,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            state: wire.state,
            command: wire.command,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CoreCall {
    pub state: Cursor,
    pub step: Step,
    pub next: Key,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub admission: Option<Admission>,
}
impl<'de> serde::Deserialize<'de> for CoreCall {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            state: Cursor,
            step: Step,
            next: Key,
            #[serde(default, deserialize_with = "present")]
            admission: Option<Admission>,
        }
        let wire: Wire = object(d)?;

        if wire.next.len() > 256
            || !wire.next.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.next.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CoreCall.next: expected Key token up to 256, got {:?}",
                wire.next
            )));
        }
        Ok(Self {
            state: wire.state,
            step: wire.step,
            next: wire.next,
            admission: wire.admission,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CoreReply {
    pub state: Cursor,
    pub code: Code,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
}
impl<'de> serde::Deserialize<'de> for CoreReply {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            state: Cursor,
            code: Code,
            #[serde(default, deserialize_with = "present")]
            action: Option<Action>,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            state: wire.state,
            code: wire.code,
            action: wire.action,
        })
    }
}

pub type Count = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Create {
    pub tag: CreateTag,
    pub session: Key,
    pub provider: Provider,
    pub admission: Admission,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<Submission>,
}
impl<'de> serde::Deserialize<'de> for Create {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: CreateTag,
            session: Key,
            provider: Provider,
            admission: Admission,
            #[serde(default, deserialize_with = "present")]
            first: Option<Submission>,
        }
        let wire: Wire = object(d)?;

        if wire.session.len() > 256
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Create.session: expected Key token up to 256, got {:?}",
                wire.session
            )));
        }

        Ok(Self {
            tag: wire.tag,
            session: wire.session,
            provider: wire.provider,
            admission: wire.admission,
            first: wire.first,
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Cursor {
    pub phase: Phase,
    pub queue: Keys,
    pub stopped: Flag,
    pub epoch: Count,
    pub through: Count,
    pub missing_until: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<Key>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<Key>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_id: Option<Key>,
    pub starts: Count,
}
impl<'de> serde::Deserialize<'de> for Cursor {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            phase: Phase,
            queue: Keys,
            stopped: Flag,
            epoch: Count,
            through: Count,
            missing_until: Count,
            #[serde(default, deserialize_with = "present")]
            attempt_id: Option<Key>,
            #[serde(default, deserialize_with = "present")]
            current: Option<Key>,
            #[serde(default, deserialize_with = "present")]
            stop_id: Option<Key>,
            starts: Count,
        }
        let wire: Wire = object(d)?;

        if wire.queue.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Cursor.queue: expected length <= 128, got {:?}",
                wire.queue.len()
            )));
        }
        for item in &wire.queue {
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
                    "Cursor.queue[]: expected Key token up to 256, got {:?}",
                    item
                )));
            }
        }

        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "Cursor.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        if !(0..=9007199254740991).contains(&wire.through) {
            return Err(serde::de::Error::custom(format!(
                "Cursor.through: expected 0..=9007199254740991, got {:?}",
                wire.through
            )));
        }
        if !(0..=9007199254740991).contains(&wire.missing_until) {
            return Err(serde::de::Error::custom(format!(
                "Cursor.missing_until: expected 0..=9007199254740991, got {:?}",
                wire.missing_until
            )));
        }
        for value in wire.attempt_id.as_slice() {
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
                    "Cursor.attempt_id: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        for value in wire.current.as_slice() {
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
                    "Cursor.current: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        for value in wire.stop_id.as_slice() {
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
                    "Cursor.stop_id: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        if !(0..=9007199254740991).contains(&wire.starts) {
            return Err(serde::de::Error::custom(format!(
                "Cursor.starts: expected 0..=9007199254740991, got {:?}",
                wire.starts
            )));
        }
        Ok(Self {
            phase: wire.phase,
            queue: wire.queue,
            stopped: wire.stopped,
            epoch: wire.epoch,
            through: wire.through,
            missing_until: wire.missing_until,
            attempt_id: wire.attempt_id,
            current: wire.current,
            stop_id: wire.stop_id,
            starts: wire.starts,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Decision {
    pub question: Question,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_id: Option<Key>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option: Option<Key>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<Key>,
}
impl<'de> serde::Deserialize<'de> for Decision {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            question: Question,
            #[serde(default, deserialize_with = "present")]
            answer_id: Option<Key>,
            #[serde(default, deserialize_with = "present")]
            option: Option<Key>,
            #[serde(default, deserialize_with = "present")]
            retry_after: Option<Key>,
        }
        let wire: Wire = object(d)?;

        for value in wire.answer_id.as_slice() {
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
                    "Decision.answer_id: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        for value in wire.option.as_slice() {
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
                    "Decision.option: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        for value in wire.retry_after.as_slice() {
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
                    "Decision.retry_after: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            question: wire.question,
            answer_id: wire.answer_id,
            option: wire.option,
            retry_after: wire.retry_after,
        })
    }
}

pub type Decisions = Vec<Decision>;

pub type Digest = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Echo {
    pub tag: EchoTag,
    pub source: Source,
}
impl<'de> serde::Deserialize<'de> for Echo {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: EchoTag,
            source: Source,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            source: wire.source,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum EchoTag {
    #[serde(rename = "echo")]
    Echo,
}
impl TryFrom<String> for EchoTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "echo" => Ok(Self::Echo),
            _ => Err(format!("expected EchoTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Exit {
    pub tag: ExitTag,
    pub source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normal_idle: Option<Flag>,
}
impl<'de> serde::Deserialize<'de> for Exit {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ExitTag,
            source: Source,
            #[serde(default, deserialize_with = "present")]
            normal_idle: Option<Flag>,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            source: wire.source,
            normal_idle: wire.normal_idle,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ExitTag {
    #[serde(rename = "exit")]
    Exit,
}
impl TryFrom<String> for ExitTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "exit" => Ok(Self::Exit),
            _ => Err(format!("expected ExitTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Finished {
    pub tag: FinishedTag,
    pub source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<ReplyRef>,
}
impl<'de> serde::Deserialize<'de> for Finished {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FinishedTag,
            source: Source,
            #[serde(default, deserialize_with = "present")]
            reply: Option<ReplyRef>,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            source: wire.source,
            reply: wire.reply,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FinishedTag {
    #[serde(rename = "finished")]
    Finished,
}
impl TryFrom<String> for FinishedTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "finished" => Ok(Self::Finished),
            _ => Err(format!("expected FinishedTag, got {:?}", value)),
        }
    }
}

pub type Flag = bool;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct History {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub questions: Option<Questions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answers: Option<Decisions>,
    pub session: Key,
    pub start: StartView,
    pub items: Items,
    pub attempts: Receipts,
    pub notices: Notices,
}
impl<'de> serde::Deserialize<'de> for History {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            questions: Option<Questions>,
            #[serde(default, deserialize_with = "present")]
            answers: Option<Decisions>,
            session: Key,
            start: StartView,
            items: Items,
            attempts: Receipts,
            notices: Notices,
        }
        let wire: Wire = object(d)?;
        for value in wire.questions.as_slice() {
            if value.len() > 128 {
                return Err(serde::de::Error::custom(format!(
                    "History.questions: expected length <= 128, got {:?}",
                    value.len()
                )));
            }
        }
        for value in wire.answers.as_slice() {
            if value.len() > 128 {
                return Err(serde::de::Error::custom(format!(
                    "History.answers: expected length <= 128, got {:?}",
                    value.len()
                )));
            }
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
                "History.session: expected Key token up to 256, got {:?}",
                wire.session
            )));
        }

        if wire.items.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "History.items: expected length <= 128, got {:?}",
                wire.items.len()
            )));
        }
        if wire.attempts.len() > 512 {
            return Err(serde::de::Error::custom(format!(
                "History.attempts: expected length <= 512, got {:?}",
                wire.attempts.len()
            )));
        }
        if wire.notices.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "History.notices: expected length <= 128, got {:?}",
                wire.notices.len()
            )));
        }
        Ok(Self {
            questions: wire.questions,
            answers: wire.answers,
            session: wire.session,
            start: wire.start,
            items: wire.items,
            attempts: wire.attempts,
            notices: wire.notices,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IdleWake {
    pub tag: WakeTag,
    pub epoch: Count,
    pub head: Key,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<RestartGate>,
}
impl<'de> serde::Deserialize<'de> for IdleWake {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: WakeTag,
            epoch: Count,
            head: Key,
            #[serde(default, deserialize_with = "present")]
            start: Option<RestartGate>,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "IdleWake.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        if wire.head.len() > 256
            || !wire.head.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.head.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "IdleWake.head: expected Key token up to 256, got {:?}",
                wire.head
            )));
        }
        Ok(Self {
            tag: wire.tag,
            epoch: wire.epoch,
            head: wire.head,
            start: wire.start,
        })
    }
}

pub type Items = Vec<Accepted>;

pub type Key = String;

pub type Keys = Vec<Key>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum NativeCommand {
    ReserveSteer(ReserveSteer),
    ColdResume(ColdResume),
    ColdSubmit(ColdSubmit),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NativeQuestion {
    pub source: Source,
    pub request: Key,
    pub text: QuestionText,
}
impl<'de> serde::Deserialize<'de> for NativeQuestion {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            source: Source,
            request: Key,
            text: QuestionText,
        }
        let wire: Wire = object(d)?;

        if wire.request.len() > 256
            || !wire.request.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "NativeQuestion.request: expected Key token up to 256, got {:?}",
                wire.request
            )));
        }
        if wire.text.chars().count() > 1048576 {
            return Err(serde::de::Error::custom(format!(
                "NativeQuestion.text: expected length <= 1048576, got {:?}",
                wire.text.chars().count()
            )));
        }
        Ok(Self {
            source: wire.source,
            request: wire.request,
            text: wire.text,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Notice {
    pub id: Key,
    pub target: Key,
    pub prompt: Key,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<ReplyRef>,
}
impl<'de> serde::Deserialize<'de> for Notice {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Key,
            target: Key,
            prompt: Key,
            #[serde(default, deserialize_with = "present")]
            reply: Option<ReplyRef>,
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
                "Notice.id: expected Key token up to 256, got {:?}",
                wire.id
            )));
        }
        if wire.target.len() > 256
            || !wire.target.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.target.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Notice.target: expected Key token up to 256, got {:?}",
                wire.target
            )));
        }
        if wire.prompt.len() > 256
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Notice.prompt: expected Key token up to 256, got {:?}",
                wire.prompt
            )));
        }
        Ok(Self {
            id: wire.id,
            target: wire.target,
            prompt: wire.prompt,
            reply: wire.reply,
        })
    }
}

pub type Notices = Vec<Notice>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NotifyPayload {
    pub session: Key,
    pub target: Key,
    pub prompt: Key,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<ReplyRef>,
}
impl<'de> serde::Deserialize<'de> for NotifyPayload {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Key,
            target: Key,
            prompt: Key,
            #[serde(default, deserialize_with = "present")]
            reply: Option<ReplyRef>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 256
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "NotifyPayload.session: expected Key token up to 256, got {:?}",
                wire.session
            )));
        }
        if wire.target.len() > 256
            || !wire.target.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.target.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "NotifyPayload.target: expected Key token up to 256, got {:?}",
                wire.target
            )));
        }
        if wire.prompt.len() > 256
            || !wire.prompt.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.prompt.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "NotifyPayload.prompt: expected Key token up to 256, got {:?}",
                wire.prompt
            )));
        }
        Ok(Self {
            session: wire.session,
            target: wire.target,
            prompt: wire.prompt,
            reply: wire.reply,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Operation {
    #[serde(rename = "submit")]
    Submit,
    #[serde(rename = "start")]
    Start,
    #[serde(rename = "stop")]
    Stop,
    #[serde(rename = "resume")]
    Resume,
    #[serde(rename = "written")]
    Written,
    #[serde(rename = "not_written")]
    NotWritten,
    #[serde(rename = "uncertain")]
    Uncertain,
    #[serde(rename = "echo")]
    Echo,
    #[serde(rename = "finished")]
    Finished,
    #[serde(rename = "question")]
    Question,
    #[serde(rename = "exit")]
    Exit,
    #[serde(rename = "restart")]
    Restart,
    #[serde(rename = "timeout")]
    Timeout,
}
impl TryFrom<String> for Operation {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "submit" => Ok(Self::Submit),
            "start" => Ok(Self::Start),
            "stop" => Ok(Self::Stop),
            "resume" => Ok(Self::Resume),
            "written" => Ok(Self::Written),
            "not_written" => Ok(Self::NotWritten),
            "uncertain" => Ok(Self::Uncertain),
            "echo" => Ok(Self::Echo),
            "finished" => Ok(Self::Finished),
            "question" => Ok(Self::Question),
            "exit" => Ok(Self::Exit),
            "restart" => Ok(Self::Restart),
            "timeout" => Ok(Self::Timeout),
            _ => Err(format!("expected Operation, got {:?}", value)),
        }
    }
}

pub type Options = Vec<Key>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Person {
    #[serde(rename = "person")]
    Person,
}
impl TryFrom<String> for Person {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "person" => Ok(Self::Person),
            _ => Err(format!("expected Person, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Phase {
    #[serde(rename = "cold")]
    Cold,
    #[serde(rename = "starting")]
    Starting,
    #[serde(rename = "ready")]
    Ready,
    #[serde(rename = "writing")]
    Writing,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "uncertain")]
    Uncertain,
}
impl TryFrom<String> for Phase {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "cold" => Ok(Self::Cold),
            "starting" => Ok(Self::Starting),
            "ready" => Ok(Self::Ready),
            "writing" => Ok(Self::Writing),
            "running" => Ok(Self::Running),
            "uncertain" => Ok(Self::Uncertain),
            _ => Err(format!("expected Phase, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Prompt {
    pub id: Key,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify: Option<Key>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<Key>,
}
impl<'de> serde::Deserialize<'de> for Prompt {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Key,
            #[serde(default, deserialize_with = "present")]
            notify: Option<Key>,
            #[serde(default, deserialize_with = "present")]
            attempt_id: Option<Key>,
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
                "Prompt.id: expected Key token up to 256, got {:?}",
                wire.id
            )));
        }
        for value in wire.notify.as_slice() {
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
                    "Prompt.notify: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        for value in wire.attempt_id.as_slice() {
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
                    "Prompt.attempt_id: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            id: wire.id,
            notify: wire.notify,
            attempt_id: wire.attempt_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PromptRef {
    pub prompt: Key,
    pub text_id: Key,
}
impl<'de> serde::Deserialize<'de> for PromptRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            prompt: Key,
            text_id: Key,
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
                "PromptRef.prompt: expected Key token up to 256, got {:?}",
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
                "PromptRef.text_id: expected Key token up to 256, got {:?}",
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
#[serde(try_from = "String")]
pub enum PromptState {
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
impl TryFrom<String> for PromptState {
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
            _ => Err(format!("expected PromptState, got {:?}", value)),
        }
    }
}

pub type Prompts = Vec<Prompt>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Provider {
    pub id: Key,
    pub digest: Digest,
    pub enabled: Flag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_restart: Option<Flag>,
}
impl<'de> serde::Deserialize<'de> for Provider {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Key,
            digest: Digest,
            enabled: Flag,
            #[serde(default, deserialize_with = "present")]
            idle_restart: Option<Flag>,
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
                "Provider.id: expected Key token up to 256, got {:?}",
                wire.id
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
                "Provider.digest: expected Digest token up to 64, got {:?}",
                wire.digest
            )));
        }

        Ok(Self {
            id: wire.id,
            digest: wire.digest,
            enabled: wire.enabled,
            idle_restart: wire.idle_restart,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Question {
    pub tag: QuestionTag,
    pub source: Source,
    pub request: Key,
    pub options: Options,
}
impl<'de> serde::Deserialize<'de> for Question {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: QuestionTag,
            source: Source,
            request: Key,
            options: Options,
        }
        let wire: Wire = object(d)?;

        if wire.request.len() > 256
            || !wire.request.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Question.request: expected Key token up to 256, got {:?}",
                wire.request
            )));
        }
        if wire.options.len() > 16 {
            return Err(serde::de::Error::custom(format!(
                "Question.options: expected length <= 16, got {:?}",
                wire.options.len()
            )));
        }
        for item in &wire.options {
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
                    "Question.options[]: expected Key token up to 256, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            source: wire.source,
            request: wire.request,
            options: wire.options,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum QuestionTag {
    #[serde(rename = "question")]
    Question,
}
impl TryFrom<String> for QuestionTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "question" => Ok(Self::Question),
            _ => Err(format!("expected QuestionTag, got {:?}", value)),
        }
    }
}

pub type QuestionText = String;

pub type Questions = Vec<NativeQuestion>;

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
    pub prompts: Keys,
}
impl<'de> serde::Deserialize<'de> for QueueChoice {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            action: QueueAction,
            prompts: Keys,
        }
        let wire: Wire = object(d)?;

        if wire.prompts.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "QueueChoice.prompts: expected length <= 128, got {:?}",
                wire.prompts.len()
            )));
        }
        for item in &wire.prompts {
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
                    "QueueChoice.prompts[]: expected Key token up to 256, got {:?}",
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
pub struct Receipt {
    pub attempt_id: Key,
    pub status: Status,
}
impl<'de> serde::Deserialize<'de> for Receipt {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            attempt_id: Key,
            status: Status,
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
                "Receipt.attempt_id: expected Key token up to 256, got {:?}",
                wire.attempt_id
            )));
        }
        Ok(Self {
            attempt_id: wire.attempt_id,
            status: wire.status,
        })
    }
}

pub type Receipts = Vec<Receipt>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Reorder {
    pub tag: ReorderTag,
    pub by: Sender,
    pub expected: Keys,
    pub prompts: Keys,
}
impl<'de> serde::Deserialize<'de> for Reorder {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReorderTag,
            by: Sender,
            expected: Keys,
            prompts: Keys,
        }
        let wire: Wire = object(d)?;

        if wire.expected.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Reorder.expected: expected length <= 128, got {:?}",
                wire.expected.len()
            )));
        }
        for item in &wire.expected {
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
                    "Reorder.expected[]: expected Key token up to 256, got {:?}",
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
                    "Reorder.prompts[]: expected Key token up to 256, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            by: wire.by,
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
    pub by: Sender,
    pub prompt: Key,
    pub text: Body,
}
impl<'de> serde::Deserialize<'de> for Replace {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReplaceTag,
            by: Sender,
            prompt: Key,
            text: Body,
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
                "Replace.prompt: expected Key token up to 256, got {:?}",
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
            by: wire.by,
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
pub struct ReplyRef {
    pub prompt: Key,
    pub reply_id: Key,
}
impl<'de> serde::Deserialize<'de> for ReplyRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            prompt: Key,
            reply_id: Key,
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
                "ReplyRef.prompt: expected Key token up to 256, got {:?}",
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
                "ReplyRef.reply_id: expected Key token up to 256, got {:?}",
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
pub struct ReserveSteer {
    pub tag: ReserveSteerTag,
    pub by: Person,
    pub prompt: Key,
}
impl<'de> serde::Deserialize<'de> for ReserveSteer {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReserveSteerTag,
            by: Person,
            prompt: Key,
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
                "ReserveSteer.prompt: expected Key token up to 256, got {:?}",
                wire.prompt
            )));
        }
        Ok(Self {
            tag: wire.tag,
            by: wire.by,
            prompt: wire.prompt,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ReserveSteerTag {
    #[serde(rename = "reserve_steer")]
    ReserveSteer,
}
impl TryFrom<String> for ReserveSteerTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "reserve_steer" => Ok(Self::ReserveSteer),
            _ => Err(format!("expected ReserveSteerTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Restart {
    pub tag: RestartTag,
    pub restored: Flag,
}
impl<'de> serde::Deserialize<'de> for Restart {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: RestartTag,
            restored: Flag,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            restored: wire.restored,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RestartGate {
    pub provider: Provider,
    pub admission: Admission,
}
impl<'de> serde::Deserialize<'de> for RestartGate {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            provider: Provider,
            admission: Admission,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            provider: wire.provider,
            admission: wire.admission,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum RestartTag {
    #[serde(rename = "restart")]
    Restart,
}
impl TryFrom<String> for RestartTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "restart" => Ok(Self::Restart),
            _ => Err(format!("expected RestartTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Resume {
    pub tag: ResumeTag,
    pub by: Sender,
}
impl<'de> serde::Deserialize<'de> for Resume {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ResumeTag,
            by: Sender,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            by: wire.by,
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
pub struct SendNow {
    pub tag: SendNowTag,
    pub by: Sender,
    pub prompt: Key,
}
impl<'de> serde::Deserialize<'de> for SendNow {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SendNowTag,
            by: Sender,
            prompt: Key,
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
                "SendNow.prompt: expected Key token up to 256, got {:?}",
                wire.prompt
            )));
        }
        Ok(Self {
            tag: wire.tag,
            by: wire.by,
            prompt: wire.prompt,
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Sender {
    #[serde(rename = "person")]
    Person,
    #[serde(rename = "agent")]
    Agent,
}
impl TryFrom<String> for Sender {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "person" => Ok(Self::Person),
            "agent" => Ok(Self::Agent),
            _ => Err(format!("expected Sender, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Source {
    pub session: Key,
    pub epoch: Count,
    pub sequence: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<Key>,
}
impl<'de> serde::Deserialize<'de> for Source {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Key,
            epoch: Count,
            sequence: Count,
            #[serde(default, deserialize_with = "present")]
            attempt_id: Option<Key>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 256
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Source.session: expected Key token up to 256, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "Source.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        if !(0..=9007199254740991).contains(&wire.sequence) {
            return Err(serde::de::Error::custom(format!(
                "Source.sequence: expected 0..=9007199254740991, got {:?}",
                wire.sequence
            )));
        }
        for value in wire.attempt_id.as_slice() {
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
                    "Source.attempt_id: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            session: wire.session,
            epoch: wire.epoch,
            sequence: wire.sequence,
            attempt_id: wire.attempt_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Start {
    pub tag: StartTag,
    pub admission: Admission,
    pub provider: Provider,
}
impl<'de> serde::Deserialize<'de> for Start {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: StartTag,
            admission: Admission,
            provider: Provider,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            admission: wire.admission,
            provider: wire.provider,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StartPayload {
    pub session: Key,
    pub epoch: Count,
    pub attempt_id: Key,
    pub provider: Provider,
}
impl<'de> serde::Deserialize<'de> for StartPayload {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Key,
            epoch: Count,
            attempt_id: Key,
            provider: Provider,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 256
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "StartPayload.session: expected Key token up to 256, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "StartPayload.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        if wire.attempt_id.len() > 256
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "StartPayload.attempt_id: expected Key token up to 256, got {:?}",
                wire.attempt_id
            )));
        }
        Ok(Self {
            session: wire.session,
            epoch: wire.epoch,
            attempt_id: wire.attempt_id,
            provider: wire.provider,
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum StartTag {
    #[serde(rename = "start")]
    Start,
}
impl TryFrom<String> for StartTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "start" => Ok(Self::Start),
            _ => Err(format!("expected StartTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StartView {
    pub status: StartState,
    pub reason: Body,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Key>,
}
impl<'de> serde::Deserialize<'de> for StartView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            status: StartState,
            reason: Body,
            #[serde(default, deserialize_with = "present")]
            id: Option<Key>,
        }
        let wire: Wire = object(d)?;

        if wire.reason.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "StartView.reason: expected length <= 8192, got {:?}",
                wire.reason.chars().count()
            )));
        }
        for value in wire.id.as_slice() {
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
                    "StartView.id: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            status: wire.status,
            reason: wire.reason,
            id: wire.id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct State {
    pub session: Key,
    pub provider: Provider,
    pub cursor: Cursor,
    pub prompts: Prompts,
    pub decisions: Decisions,
    pub reason: Body,
    pub restored: Flag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normal_idle: Option<Flag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused_by_stop: Option<Flag>,
}
impl<'de> serde::Deserialize<'de> for State {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Key,
            provider: Provider,
            cursor: Cursor,
            prompts: Prompts,
            decisions: Decisions,
            reason: Body,
            restored: Flag,
            #[serde(default, deserialize_with = "present")]
            normal_idle: Option<Flag>,
            #[serde(default, deserialize_with = "present")]
            paused_by_stop: Option<Flag>,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 256
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "State.session: expected Key token up to 256, got {:?}",
                wire.session
            )));
        }

        if wire.prompts.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "State.prompts: expected length <= 128, got {:?}",
                wire.prompts.len()
            )));
        }
        if wire.decisions.len() > 128 {
            return Err(serde::de::Error::custom(format!(
                "State.decisions: expected length <= 128, got {:?}",
                wire.decisions.len()
            )));
        }
        if wire.reason.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "State.reason: expected length <= 8192, got {:?}",
                wire.reason.chars().count()
            )));
        }

        Ok(Self {
            session: wire.session,
            provider: wire.provider,
            cursor: wire.cursor,
            prompts: wire.prompts,
            decisions: wire.decisions,
            reason: wire.reason,
            restored: wire.restored,
            normal_idle: wire.normal_idle,
            paused_by_stop: wire.paused_by_stop,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Status {
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "written")]
    Written,
    #[serde(rename = "not_written")]
    NotWritten,
    #[serde(rename = "unknown")]
    Unknown,
    #[serde(rename = "held_as_draft")]
    HeldAsDraft,
}
impl TryFrom<String> for Status {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "pending" => Ok(Self::Pending),
            "written" => Ok(Self::Written),
            "not_written" => Ok(Self::NotWritten),
            "unknown" => Ok(Self::Unknown),
            "held_as_draft" => Ok(Self::HeldAsDraft),
            _ => Err(format!("expected Status, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Step {
    pub operation: Operation,
    pub attempt_id: Key,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<Key>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}
impl<'de> serde::Deserialize<'de> for Step {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            operation: Operation,
            attempt_id: Key,
            #[serde(default, deserialize_with = "present")]
            item: Option<Key>,
            #[serde(default, deserialize_with = "present")]
            source: Option<Source>,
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
                "Step.attempt_id: expected Key token up to 256, got {:?}",
                wire.attempt_id
            )));
        }
        for value in wire.item.as_slice() {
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
                    "Step.item: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            operation: wire.operation,
            attempt_id: wire.attempt_id,
            item: wire.item,
            source: wire.source,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Stop {
    pub tag: StopTag,
    pub prompt: Key,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_only: Option<Flag>,
}
impl<'de> serde::Deserialize<'de> for Stop {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: StopTag,
            prompt: Key,
            #[serde(default, deserialize_with = "present")]
            turn_only: Option<Flag>,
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
                "Stop.prompt: expected Key token up to 256, got {:?}",
                wire.prompt
            )));
        }
        Ok(Self {
            tag: wire.tag,
            prompt: wire.prompt,
            turn_only: wire.turn_only,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StopPayload {
    pub session: Key,
    pub epoch: Count,
    pub attempt_id: Key,
    pub running: Key,
}
impl<'de> serde::Deserialize<'de> for StopPayload {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Key,
            epoch: Count,
            attempt_id: Key,
            running: Key,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 256
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "StopPayload.session: expected Key token up to 256, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "StopPayload.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        if wire.attempt_id.len() > 256
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "StopPayload.attempt_id: expected Key token up to 256, got {:?}",
                wire.attempt_id
            )));
        }
        if wire.running.len() > 256
            || !wire.running.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.running.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "StopPayload.running: expected Key token up to 256, got {:?}",
                wire.running
            )));
        }
        Ok(Self {
            session: wire.session,
            epoch: wire.epoch,
            attempt_id: wire.attempt_id,
            running: wire.running,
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Submission {
    pub id: Key,
    pub text: Body,
    pub by: Sender,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify: Option<Key>,
}
impl<'de> serde::Deserialize<'de> for Submission {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Key,
            text: Body,
            by: Sender,
            #[serde(default, deserialize_with = "present")]
            notify: Option<Key>,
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
                "Submission.id: expected Key token up to 256, got {:?}",
                wire.id
            )));
        }
        if wire.text.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "Submission.text: expected length <= 8192, got {:?}",
                wire.text.chars().count()
            )));
        }

        for value in wire.notify.as_slice() {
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
                    "Submission.notify: expected Key token up to 256, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            id: wire.id,
            text: wire.text,
            by: wire.by,
            notify: wire.notify,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Submit {
    pub tag: SubmitTag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub front: Option<Flag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub defer: Option<Count>,
    pub prompt: Submission,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<RestartGate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_stop: Option<QueueChoice>,
}
impl<'de> serde::Deserialize<'de> for Submit {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SubmitTag,
            #[serde(default, deserialize_with = "present")]
            front: Option<Flag>,
            #[serde(default, deserialize_with = "present")]
            defer: Option<Count>,
            prompt: Submission,
            #[serde(default, deserialize_with = "present")]
            start: Option<RestartGate>,
            #[serde(default, deserialize_with = "present")]
            after_stop: Option<QueueChoice>,
        }
        let wire: Wire = object(d)?;

        for value in wire.defer.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Submit.defer: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        Ok(Self {
            tag: wire.tag,
            front: wire.front,
            defer: wire.defer,
            prompt: wire.prompt,
            start: wire.start,
            after_stop: wire.after_stop,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SubmitTag {
    #[serde(rename = "submit")]
    Submit,
}
impl TryFrom<String> for SubmitTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "submit" => Ok(Self::Submit),
            _ => Err(format!("expected SubmitTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum WakeTag {
    #[serde(rename = "idle_wake")]
    IdleWake,
}
impl TryFrom<String> for WakeTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "idle_wake" => Ok(Self::IdleWake),
            _ => Err(format!("expected WakeTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Withdraw {
    pub tag: WithdrawTag,
    pub by: Sender,
    pub prompt: Key,
}
impl<'de> serde::Deserialize<'de> for Withdraw {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: WithdrawTag,
            by: Sender,
            prompt: Key,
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
                "Withdraw.prompt: expected Key token up to 256, got {:?}",
                wire.prompt
            )));
        }
        Ok(Self {
            tag: wire.tag,
            by: wire.by,
            prompt: wire.prompt,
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
#[serde(untagged)]
pub enum Worker {
    Echo(Echo),
    Finished(Finished),
    Question(Question),
    Exit(Exit),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WritePayload {
    pub session: Key,
    pub epoch: Count,
    pub attempt_id: Key,
    pub prompt: PromptRef,
}
impl<'de> serde::Deserialize<'de> for WritePayload {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Key,
            epoch: Count,
            attempt_id: Key,
            prompt: PromptRef,
        }
        let wire: Wire = object(d)?;
        if wire.session.len() > 256
            || !wire.session.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.session.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "WritePayload.session: expected Key token up to 256, got {:?}",
                wire.session
            )));
        }
        if !(0..=9007199254740991).contains(&wire.epoch) {
            return Err(serde::de::Error::custom(format!(
                "WritePayload.epoch: expected 0..=9007199254740991, got {:?}",
                wire.epoch
            )));
        }
        if wire.attempt_id.len() > 256
            || !wire.attempt_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.attempt_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "WritePayload.attempt_id: expected Key token up to 256, got {:?}",
                wire.attempt_id
            )));
        }
        Ok(Self {
            session: wire.session,
            epoch: wire.epoch,
            attempt_id: wire.attempt_id,
            prompt: wire.prompt,
        })
    }
}
