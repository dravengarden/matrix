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

pub type Milliseconds = u64;

pub type Subject = String;
