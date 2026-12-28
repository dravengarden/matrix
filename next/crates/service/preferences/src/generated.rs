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
