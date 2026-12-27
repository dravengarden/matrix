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
pub type AppCode = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AppExchange {
    pub code: AppCode,
    pub verifier: Verifier,
}
impl<'de> serde::Deserialize<'de> for AppExchange {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            code: AppCode,
            verifier: Verifier,
        }
        let wire: Wire = object(d)?;
        if wire.code.chars().count() > 43 {
            return Err(serde::de::Error::custom(format!(
                "AppExchange.code: expected length <= 43, got {:?}",
                wire.code.chars().count()
            )));
        }
        if wire.verifier.chars().count() > 128 {
            return Err(serde::de::Error::custom(format!(
                "AppExchange.verifier: expected length <= 128, got {:?}",
                wire.verifier.chars().count()
            )));
        }
        Ok(Self {
            code: wire.code,
            verifier: wire.verifier,
        })
    }
}

pub type AppFlag = String;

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

pub type Milliseconds = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SignInQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<AppFlag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub challenge: Option<AppCode>,
}
impl<'de> serde::Deserialize<'de> for SignInQuery {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            app: Option<AppFlag>,
            #[serde(default, deserialize_with = "present")]
            challenge: Option<AppCode>,
        }
        let wire: Wire = object(d)?;
        for value in wire.app.as_slice() {
            if value.chars().count() > 1 {
                return Err(serde::de::Error::custom(format!(
                    "SignInQuery.app: expected length <= 1, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.challenge.as_slice() {
            if value.chars().count() > 43 {
                return Err(serde::de::Error::custom(format!(
                    "SignInQuery.challenge: expected length <= 43, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            app: wire.app,
            challenge: wire.challenge,
        })
    }
}

pub type Subject = String;

pub type Verifier = String;
