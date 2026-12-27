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

pub type Keys = Vec<Key>;

pub type Key = String;

pub type Flag = bool;

pub type Count = u64;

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
