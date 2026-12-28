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
pub struct AgentCatalog {
    pub policies: Policies,
    pub open: Count,
    pub enabled: Flag,
}
impl<'de> serde::Deserialize<'de> for AgentCatalog {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            policies: Policies,
            open: Count,
            enabled: Flag,
        }
        let wire: Wire = object(d)?;
        if wire.policies.len() > 2 {
            return Err(serde::de::Error::custom(format!(
                "AgentCatalog.policies: expected length <= 2, got {:?}",
                wire.policies.len()
            )));
        }
        if !(0..=9007199254740991).contains(&wire.open) {
            return Err(serde::de::Error::custom(format!(
                "AgentCatalog.open: expected 0..=9007199254740991, got {:?}",
                wire.open
            )));
        }
        Ok(Self {
            policies: wire.policies,
            open: wire.open,
            enabled: wire.enabled,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AgentPolicy {
    pub provider: Id,
    pub revision: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<CallDefaults>,
}
impl<'de> serde::Deserialize<'de> for AgentPolicy {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            provider: Id,
            revision: Count,
            #[serde(default, deserialize_with = "present")]
            settings: Option<CallDefaults>,
        }
        let wire: Wire = object(d)?;
        if wire.provider.len() > 128
            || !wire.provider.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.provider.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AgentPolicy.provider: expected Id token up to 128, got {:?}",
                wire.provider
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "AgentPolicy.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        Ok(Self {
            provider: wire.provider,
            revision: wire.revision,
            settings: wire.settings,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallDefaults {
    pub enabled: Flag,
    pub targets: Providers,
    pub preferred: Id,
    pub concurrent: Count,
    pub per_turn: Count,
}
impl<'de> serde::Deserialize<'de> for CallDefaults {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            enabled: Flag,
            targets: Providers,
            preferred: Id,
            concurrent: Count,
            per_turn: Count,
        }
        let wire: Wire = object(d)?;

        if wire.targets.len() > 2 {
            return Err(serde::de::Error::custom(format!(
                "CallDefaults.targets: expected length <= 2, got {:?}",
                wire.targets.len()
            )));
        }
        for item in &wire.targets {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallDefaults.targets[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        if wire.preferred.len() > 128
            || !wire.preferred.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.preferred.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CallDefaults.preferred: expected Id token up to 128, got {:?}",
                wire.preferred
            )));
        }
        if !(0..=9007199254740991).contains(&wire.concurrent) {
            return Err(serde::de::Error::custom(format!(
                "CallDefaults.concurrent: expected 0..=9007199254740991, got {:?}",
                wire.concurrent
            )));
        }
        if !(0..=9007199254740991).contains(&wire.per_turn) {
            return Err(serde::de::Error::custom(format!(
                "CallDefaults.per_turn: expected 0..=9007199254740991, got {:?}",
                wire.per_turn
            )));
        }
        Ok(Self {
            enabled: wire.enabled,
            targets: wire.targets,
            preferred: wire.preferred,
            concurrent: wire.concurrent,
            per_turn: wire.per_turn,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Contract {
    pub state: AgentCatalog,
    pub command: AgentPolicy,
}
impl<'de> serde::Deserialize<'de> for Contract {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            state: AgentCatalog,
            command: AgentPolicy,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            state: wire.state,
            command: wire.command,
        })
    }
}

pub type Count = u64;

pub type Flag = bool;

pub type Id = String;

pub type Policies = Vec<AgentPolicy>;

pub type Providers = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionPolicy {
    pub session: Id,
    pub provider: Id,
    pub base: Count,
    pub revision: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<SessionRules>,
}
impl<'de> serde::Deserialize<'de> for SessionPolicy {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            provider: Id,
            base: Count,
            revision: Count,
            #[serde(default, deserialize_with = "present")]
            rules: Option<SessionRules>,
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
                "SessionPolicy.session: expected Id token up to 128, got {:?}",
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
                "SessionPolicy.provider: expected Id token up to 128, got {:?}",
                wire.provider
            )));
        }
        if !(0..=9007199254740991).contains(&wire.base) {
            return Err(serde::de::Error::custom(format!(
                "SessionPolicy.base: expected 0..=9007199254740991, got {:?}",
                wire.base
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "SessionPolicy.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        Ok(Self {
            session: wire.session,
            provider: wire.provider,
            base: wire.base,
            revision: wire.revision,
            rules: wire.rules,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionRules {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<Flag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_calls: Option<Flag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub targets: Option<Providers>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preferred: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_turn: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for SessionRules {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            enabled: Option<Flag>,
            #[serde(default, deserialize_with = "present")]
            self_calls: Option<Flag>,
            #[serde(default, deserialize_with = "present")]
            targets: Option<Providers>,
            #[serde(default, deserialize_with = "present")]
            preferred: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            per_turn: Option<Count>,
        }
        let wire: Wire = object(d)?;

        for value in wire.targets.as_slice() {
            if value.len() > 2 {
                return Err(serde::de::Error::custom(format!(
                    "SessionRules.targets: expected length <= 2, got {:?}",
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
                        "SessionRules.targets[]: expected Id token up to 128, got {:?}",
                        item
                    )));
                }
            }
        }
        for value in wire.preferred.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "SessionRules.preferred: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.per_turn.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "SessionRules.per_turn: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            enabled: wire.enabled,
            self_calls: wire.self_calls,
            targets: wire.targets,
            preferred: wire.preferred,
            per_turn: wire.per_turn,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ToolRead {
    pub session: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<SessionPolicy>,
}
impl<'de> serde::Deserialize<'de> for ToolRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            #[serde(default, deserialize_with = "present")]
            change: Option<SessionPolicy>,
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
                "ToolRead.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        Ok(Self {
            session: wire.session,
            change: wire.change,
        })
    }
}
