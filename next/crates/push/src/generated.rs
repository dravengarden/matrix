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
pub struct Choices {
    pub input: Flag,
    pub error: Flag,
    pub completed: Flag,
}
impl<'de> serde::Deserialize<'de> for Choices {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            input: Flag,
            error: Flag,
            completed: Flag,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            input: wire.input,
            error: wire.error,
            completed: wire.completed,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Choose {
    pub tag: ChooseTag,
    pub operation: Id,
    pub endpoint: Endpoint,
    pub choices: Choices,
}
impl<'de> serde::Deserialize<'de> for Choose {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ChooseTag,
            operation: Id,
            endpoint: Endpoint,
            choices: Choices,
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
                "Choose.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.endpoint.chars().count() > 2048 {
            return Err(serde::de::Error::custom(format!(
                "Choose.endpoint: expected length <= 2048, got {:?}",
                wire.endpoint.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            endpoint: wire.endpoint,
            choices: wire.choices,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ChooseTag {
    #[serde(rename = "choose")]
    Choose,
}
impl TryFrom<String> for ChooseTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "choose" => Ok(Self::Choose),
            _ => Err(format!("expected ChooseTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Chosen {
    pub tag: ChosenTag,
    pub choices: Choices,
}
impl<'de> serde::Deserialize<'de> for Chosen {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ChosenTag,
            choices: Choices,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            tag: wire.tag,
            choices: wire.choices,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ChosenTag {
    #[serde(rename = "chosen")]
    Chosen,
}
impl TryFrom<String> for ChosenTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "chosen" => Ok(Self::Chosen),
            _ => Err(format!("expected ChosenTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Contract {
    pub command: Request,
    pub state: Replies,
    pub effects: Notice,
}
impl<'de> serde::Deserialize<'de> for Contract {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            command: Request,
            state: Replies,
            effects: Notice,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            command: wire.command,
            state: wire.state,
            effects: wire.effects,
        })
    }
}

pub type Endpoint = String;

pub type Flag = bool;

pub type Id = String;

pub type Key = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Keys {
    pub auth: Key,
    pub p256dh: Key,
}
impl<'de> serde::Deserialize<'de> for Keys {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            auth: Key,
            p256dh: Key,
        }
        let wire: Wire = object(d)?;
        if wire.auth.chars().count() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Keys.auth: expected length <= 128, got {:?}",
                wire.auth.chars().count()
            )));
        }
        if wire.p256dh.chars().count() > 128 {
            return Err(serde::de::Error::custom(format!(
                "Keys.p256dh: expected length <= 128, got {:?}",
                wire.p256dh.chars().count()
            )));
        }
        Ok(Self {
            auth: wire.auth,
            p256dh: wire.p256dh,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Kind {
    #[serde(rename = "approval")]
    Approval,
    #[serde(rename = "question")]
    Question,
    #[serde(rename = "finished")]
    Finished,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "limit")]
    Limit,
}
impl TryFrom<String> for Kind {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "approval" => Ok(Self::Approval),
            "question" => Ok(Self::Question),
            "finished" => Ok(Self::Finished),
            "failed" => Ok(Self::Failed),
            "limit" => Ok(Self::Limit),
            _ => Err(format!("expected Kind, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Notice {
    pub session: Id,
    pub kind: Kind,
}
impl<'de> serde::Deserialize<'de> for Notice {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            kind: Kind,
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
                "Notice.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            session: wire.session,
            kind: wire.kind,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReadChoices {
    pub tag: ChosenTag,
    pub endpoint: Endpoint,
}
impl<'de> serde::Deserialize<'de> for ReadChoices {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ChosenTag,
            endpoint: Endpoint,
        }
        let wire: Wire = object(d)?;

        if wire.endpoint.chars().count() > 2048 {
            return Err(serde::de::Error::custom(format!(
                "ReadChoices.endpoint: expected length <= 2048, got {:?}",
                wire.endpoint.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            endpoint: wire.endpoint,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Remove {
    pub tag: RemoveTag,
    pub operation: Id,
    pub endpoint: Endpoint,
}
impl<'de> serde::Deserialize<'de> for Remove {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: RemoveTag,
            operation: Id,
            endpoint: Endpoint,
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
                "Remove.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.endpoint.chars().count() > 2048 {
            return Err(serde::de::Error::custom(format!(
                "Remove.endpoint: expected length <= 2048, got {:?}",
                wire.endpoint.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            endpoint: wire.endpoint,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum RemoveTag {
    #[serde(rename = "remove")]
    Remove,
}
impl TryFrom<String> for RemoveTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "remove" => Ok(Self::Remove),
            _ => Err(format!("expected RemoveTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Replies {
    pub stored: Stored,
    pub chosen: Chosen,
    pub key: ServerKey,
}
impl<'de> serde::Deserialize<'de> for Replies {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            stored: Stored,
            chosen: Chosen,
            key: ServerKey,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            stored: wire.stored,
            chosen: wire.chosen,
            key: wire.key,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Request {
    Subscribe(Subscribe),
    Remove(Remove),
    Choose(Choose),
    ReadChoices(ReadChoices),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ServerKey {
    pub public_key: Key,
}
impl<'de> serde::Deserialize<'de> for ServerKey {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            public_key: Key,
        }
        let wire: Wire = object(d)?;
        if wire.public_key.chars().count() > 128 {
            return Err(serde::de::Error::custom(format!(
                "ServerKey.public_key: expected length <= 128, got {:?}",
                wire.public_key.chars().count()
            )));
        }
        Ok(Self {
            public_key: wire.public_key,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Stored {
    pub tag: StoredTag,
    pub operation: Id,
}
impl<'de> serde::Deserialize<'de> for Stored {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: StoredTag,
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
                "Stored.operation: expected Id token up to 128, got {:?}",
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
pub struct Subscribe {
    pub tag: SubscribeTag,
    pub operation: Id,
    pub endpoint: Endpoint,
    pub keys: Keys,
}
impl<'de> serde::Deserialize<'de> for Subscribe {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SubscribeTag,
            operation: Id,
            endpoint: Endpoint,
            keys: Keys,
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
                "Subscribe.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.endpoint.chars().count() > 2048 {
            return Err(serde::de::Error::custom(format!(
                "Subscribe.endpoint: expected length <= 2048, got {:?}",
                wire.endpoint.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            endpoint: wire.endpoint,
            keys: wire.keys,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SubscribeTag {
    #[serde(rename = "subscribe")]
    Subscribe,
}
impl TryFrom<String> for SubscribeTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "subscribe" => Ok(Self::Subscribe),
            _ => Err(format!("expected SubscribeTag, got {:?}", value)),
        }
    }
}
