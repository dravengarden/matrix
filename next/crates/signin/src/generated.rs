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
pub struct BrowserGrant {
    pub current: Current,
    pub expires_ms: Milliseconds,
}
impl<'de> serde::Deserialize<'de> for BrowserGrant {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            current: Current,
            expires_ms: Milliseconds,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.expires_ms) {
            return Err(serde::de::Error::custom(format!(
                "BrowserGrant.expires_ms: expected 0..=9007199254740991, got {:?}",
                wire.expires_ms
            )));
        }
        Ok(Self {
            current: wire.current,
            expires_ms: wire.expires_ms,
        })
    }
}

pub type BrowserGrants = Vec<BrowserGrant>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BrowserInventory {
    pub sessions: BrowserGrants,
}
impl<'de> serde::Deserialize<'de> for BrowserInventory {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            sessions: BrowserGrants,
        }
        let wire: Wire = object(d)?;
        if wire.sessions.len() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "BrowserInventory.sessions: expected length <= 4096, got {:?}",
                wire.sessions.len()
            )));
        }
        Ok(Self {
            sessions: wire.sessions,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BrowserSession {
    pub person: Subject,
    pub expires_ms: Milliseconds,
}
impl<'de> serde::Deserialize<'de> for BrowserSession {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            person: Subject,
            expires_ms: Milliseconds,
        }
        let wire: Wire = object(d)?;
        if wire.person.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "BrowserSession.person: expected length <= 512, got {:?}",
                wire.person.chars().count()
            )));
        }
        if wire.person.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "BrowserSession.person: expected nonblank text, got {:?}",
                wire.person.chars().count()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.expires_ms) {
            return Err(serde::de::Error::custom(format!(
                "BrowserSession.expires_ms: expected 0..=9007199254740991, got {:?}",
                wire.expires_ms
            )));
        }
        Ok(Self {
            person: wire.person,
            expires_ms: wire.expires_ms,
        })
    }
}

pub type CallbackUri = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Contract {
    pub state: BrowserSession,
}
impl<'de> serde::Deserialize<'de> for Contract {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            state: BrowserSession,
        }
        let wire: Wire = object(d)?;
        Ok(Self { state: wire.state })
    }
}

pub type Current = bool;

pub type Issuer = String;

pub type KeyId = String;

pub type Milliseconds = u64;

pub type PrincipalId = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Protocol {
    #[serde(rename = "v4")]
    V4,
    #[serde(rename = "v1")]
    V1,
}
impl TryFrom<String> for Protocol {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "v4" => Ok(Self::V4),
            "v1" => Ok(Self::V1),
            _ => Err(format!("expected Protocol, got {:?}", value)),
        }
    }
}

pub type Subject = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct V1Profile {
    pub issuer: Issuer,
    pub principal_id: PrincipalId,
    pub kid: KeyId,
    pub callback_uri: CallbackUri,
    pub subject: Subject,
}
impl<'de> serde::Deserialize<'de> for V1Profile {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            issuer: Issuer,
            principal_id: PrincipalId,
            kid: KeyId,
            callback_uri: CallbackUri,
            subject: Subject,
        }
        let wire: Wire = object(d)?;
        if wire.issuer.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "V1Profile.issuer: expected length <= 256, got {:?}",
                wire.issuer.chars().count()
            )));
        }
        if wire.issuer.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "V1Profile.issuer: expected nonblank text, got {:?}",
                wire.issuer.chars().count()
            )));
        }
        if wire.principal_id.chars().count() > 22 {
            return Err(serde::de::Error::custom(format!(
                "V1Profile.principal_id: expected length <= 22, got {:?}",
                wire.principal_id.chars().count()
            )));
        }
        if wire.principal_id.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "V1Profile.principal_id: expected nonblank text, got {:?}",
                wire.principal_id.chars().count()
            )));
        }
        if wire.kid.chars().count() > 43 {
            return Err(serde::de::Error::custom(format!(
                "V1Profile.kid: expected length <= 43, got {:?}",
                wire.kid.chars().count()
            )));
        }
        if wire.kid.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "V1Profile.kid: expected nonblank text, got {:?}",
                wire.kid.chars().count()
            )));
        }
        if wire.callback_uri.chars().count() > 2048 {
            return Err(serde::de::Error::custom(format!(
                "V1Profile.callback_uri: expected length <= 2048, got {:?}",
                wire.callback_uri.chars().count()
            )));
        }
        if wire.callback_uri.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "V1Profile.callback_uri: expected nonblank text, got {:?}",
                wire.callback_uri.chars().count()
            )));
        }
        if wire.subject.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "V1Profile.subject: expected length <= 512, got {:?}",
                wire.subject.chars().count()
            )));
        }
        if wire.subject.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "V1Profile.subject: expected nonblank text, got {:?}",
                wire.subject.chars().count()
            )));
        }
        Ok(Self {
            issuer: wire.issuer,
            principal_id: wire.principal_id,
            kid: wire.kid,
            callback_uri: wire.callback_uri,
            subject: wire.subject,
        })
    }
}
