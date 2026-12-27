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
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum AccountCommand {
    AccountStatus(AccountStatus),
    OpenAccount(OpenAccount),
    ConfirmLogin(ConfirmLogin),
    ReleaseHold(ReleaseHold),
    Handover(Handover),
    BrakeSeen(BrakeSeen),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AccountHold {
    pub id: Id,
    pub reason: Body,
    pub releasable: Flag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<Body>,
}
impl<'de> serde::Deserialize<'de> for AccountHold {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            reason: Body,
            releasable: Flag,
            #[serde(default, deserialize_with = "present")]
            group: Option<Body>,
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
                "AccountHold.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.reason.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "AccountHold.reason: expected length <= 8192, got {:?}",
                wire.reason.chars().count()
            )));
        }

        for value in wire.group.as_slice() {
            if value.chars().count() > 8192 {
                return Err(serde::de::Error::custom(format!(
                    "AccountHold.group: expected length <= 8192, got {:?}",
                    value.chars().count()
                )));
            }
        }
        Ok(Self {
            id: wire.id,
            reason: wire.reason,
            releasable: wire.releasable,
            group: wire.group,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AccountStatus {
    pub tag: StatusTag,
}
impl<'de> serde::Deserialize<'de> for AccountStatus {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: StatusTag,
        }
        let wire: Wire = object(d)?;
        Ok(Self { tag: wire.tag })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AccountView {
    pub owner: Id,
    pub login_confirmed: Flag,
    pub brake_unseen: Flag,
    pub holds: Holds,
}
impl<'de> serde::Deserialize<'de> for AccountView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            owner: Id,
            login_confirmed: Flag,
            brake_unseen: Flag,
            holds: Holds,
        }
        let wire: Wire = object(d)?;
        if wire.owner.len() > 128
            || !wire.owner.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.owner.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AccountView.owner: expected Id token up to 128, got {:?}",
                wire.owner
            )));
        }

        if wire.holds.len() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "AccountView.holds: expected length <= 1024, got {:?}",
                wire.holds.len()
            )));
        }
        Ok(Self {
            owner: wire.owner,
            login_confirmed: wire.login_confirmed,
            brake_unseen: wire.brake_unseen,
            holds: wire.holds,
        })
    }
}

pub type Body = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BrakeSeen {
    pub tag: BrakeSeenTag,
}
impl<'de> serde::Deserialize<'de> for BrakeSeen {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: BrakeSeenTag,
        }
        let wire: Wire = object(d)?;
        Ok(Self { tag: wire.tag })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum BrakeSeenTag {
    #[serde(rename = "brake_seen")]
    BrakeSeen,
}
impl TryFrom<String> for BrakeSeenTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "brake_seen" => Ok(Self::BrakeSeen),
            _ => Err(format!("expected BrakeSeenTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ConfirmLogin {
    pub tag: LoginTag,
    pub generation: Count,
}
impl<'de> serde::Deserialize<'de> for ConfirmLogin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: LoginTag,
            generation: Count,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.generation) {
            return Err(serde::de::Error::custom(format!(
                "ConfirmLogin.generation: expected 0..=9007199254740991, got {:?}",
                wire.generation
            )));
        }
        Ok(Self {
            tag: wire.tag,
            generation: wire.generation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Contract {
    pub command: AccountCommand,
    pub state: AccountView,
}
impl<'de> serde::Deserialize<'de> for Contract {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            command: AccountCommand,
            state: AccountView,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            command: wire.command,
            state: wire.state,
        })
    }
}

pub type Count = u64;

pub type Detail = String;

pub type Flag = bool;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Handover {
    pub tag: HandoverTag,
    pub number: Count,
    pub step: StepJson,
}
impl<'de> serde::Deserialize<'de> for Handover {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: HandoverTag,
            number: Count,
            step: StepJson,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.number) {
            return Err(serde::de::Error::custom(format!(
                "Handover.number: expected 0..=9007199254740991, got {:?}",
                wire.number
            )));
        }
        if wire.step.chars().count() > 60000 {
            return Err(serde::de::Error::custom(format!(
                "Handover.step: expected length <= 60000, got {:?}",
                wire.step.chars().count()
            )));
        }
        if wire.step.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "Handover.step: expected nonblank text, got {:?}",
                wire.step.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            number: wire.number,
            step: wire.step,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum HandoverTag {
    #[serde(rename = "handover")]
    Handover,
}
impl TryFrom<String> for HandoverTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "handover" => Ok(Self::Handover),
            _ => Err(format!("expected HandoverTag, got {:?}", value)),
        }
    }
}

pub type Holds = Vec<AccountHold>;

pub type Id = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum LoginTag {
    #[serde(rename = "login")]
    Login,
}
impl TryFrom<String> for LoginTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "login" => Ok(Self::Login),
            _ => Err(format!("expected LoginTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OpenAccount {
    pub tag: OpenTag,
    pub number: Count,
    pub approval: Detail,
}
impl<'de> serde::Deserialize<'de> for OpenAccount {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: OpenTag,
            number: Count,
            approval: Detail,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.number) {
            return Err(serde::de::Error::custom(format!(
                "OpenAccount.number: expected 0..=9007199254740991, got {:?}",
                wire.number
            )));
        }
        if wire.approval.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "OpenAccount.approval: expected length <= 512, got {:?}",
                wire.approval.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            number: wire.number,
            approval: wire.approval,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum OpenTag {
    #[serde(rename = "open")]
    Open,
}
impl TryFrom<String> for OpenTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "open" => Ok(Self::Open),
            _ => Err(format!("expected OpenTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReleaseHold {
    pub tag: ReleaseTag,
    pub id: Id,
    pub reason: Body,
}
impl<'de> serde::Deserialize<'de> for ReleaseHold {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ReleaseTag,
            id: Id,
            reason: Body,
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
                "ReleaseHold.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.reason.chars().count() > 8192 {
            return Err(serde::de::Error::custom(format!(
                "ReleaseHold.reason: expected length <= 8192, got {:?}",
                wire.reason.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            id: wire.id,
            reason: wire.reason,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ReleaseTag {
    #[serde(rename = "release")]
    Release,
}
impl TryFrom<String> for ReleaseTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "release" => Ok(Self::Release),
            _ => Err(format!("expected ReleaseTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum StatusTag {
    #[serde(rename = "status")]
    Status,
}
impl TryFrom<String> for StatusTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "status" => Ok(Self::Status),
            _ => Err(format!("expected StatusTag, got {:?}", value)),
        }
    }
}

pub type StepJson = String;
