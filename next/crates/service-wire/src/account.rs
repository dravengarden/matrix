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
    Logout(Logout),
    AccountStatus(AccountStatus),
    OpenAccount(OpenAccount),
    AdoptLogin(AdoptLogin),
    BeginLogin(BeginLogin),
    LoginStatus(LoginStatus),
    CancelLogin(CancelLogin),
    SubmitLoginCode(SubmitLoginCode),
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
pub struct AccountReading {
    pub label: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota: Option<Quota>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh: Option<QuotaRefresh>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnReading>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed: Option<ObservedWindows>,
}
impl<'de> serde::Deserialize<'de> for AccountReading {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            label: Id,
            #[serde(default, deserialize_with = "present")]
            since_ms: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            quota: Option<Quota>,
            #[serde(default, deserialize_with = "present")]
            refresh: Option<QuotaRefresh>,
            #[serde(default, deserialize_with = "present")]
            turn: Option<TurnReading>,
            #[serde(default, deserialize_with = "present")]
            observed: Option<ObservedWindows>,
        }
        let wire: Wire = object(d)?;
        if wire.label.len() > 128
            || !wire.label.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.label.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AccountReading.label: expected Id token up to 128, got {:?}",
                wire.label
            )));
        }
        for value in wire.since_ms.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "AccountReading.since_ms: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }

        Ok(Self {
            label: wire.label,
            since_ms: wire.since_ms,
            quota: wire.quota,
            refresh: wire.refresh,
            turn: wire.turn,
            observed: wire.observed,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login: Option<LoginView>,
    pub owner: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handover: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_gate: Option<Id>,
    pub login_confirmed: Flag,
    pub brake_unseen: Flag,
    pub holds: Holds,
}
impl<'de> serde::Deserialize<'de> for AccountView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            login: Option<LoginView>,
            owner: Id,
            #[serde(default, deserialize_with = "present")]
            handover: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            import_gate: Option<Id>,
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
        for value in wire.handover.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "AccountView.handover: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.import_gate.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "AccountView.import_gate: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

        if wire.holds.len() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "AccountView.holds: expected length <= 1024, got {:?}",
                wire.holds.len()
            )));
        }
        Ok(Self {
            login: wire.login,
            owner: wire.owner,
            handover: wire.handover,
            import_gate: wire.import_gate,
            login_confirmed: wire.login_confirmed,
            brake_unseen: wire.brake_unseen,
            holds: wire.holds,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AdoptLogin {
    pub tag: AdoptTag,
    pub account_id: Id,
    pub generation: Count,
    pub request_id: Id,
}
impl<'de> serde::Deserialize<'de> for AdoptLogin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: AdoptTag,
            account_id: Id,
            generation: Count,
            request_id: Id,
        }
        let wire: Wire = object(d)?;

        if wire.account_id.len() > 128
            || !wire.account_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.account_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AdoptLogin.account_id: expected Id token up to 128, got {:?}",
                wire.account_id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.generation) {
            return Err(serde::de::Error::custom(format!(
                "AdoptLogin.generation: expected 0..=9007199254740991, got {:?}",
                wire.generation
            )));
        }
        if wire.request_id.len() > 128
            || !wire.request_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "AdoptLogin.request_id: expected Id token up to 128, got {:?}",
                wire.request_id
            )));
        }
        Ok(Self {
            tag: wire.tag,
            account_id: wire.account_id,
            generation: wire.generation,
            request_id: wire.request_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum AdoptTag {
    #[serde(rename = "adopt")]
    Adopt,
}
impl TryFrom<String> for AdoptTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "adopt" => Ok(Self::Adopt),
            _ => Err(format!("expected AdoptTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BeginLogin {
    pub tag: BeginTag,
    pub operation: Id,
}
impl<'de> serde::Deserialize<'de> for BeginLogin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: BeginTag,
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
                "BeginLogin.operation: expected Id token up to 128, got {:?}",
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
pub enum BeginTag {
    #[serde(rename = "begin_login")]
    BeginLogin,
}
impl TryFrom<String> for BeginTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "begin_login" => Ok(Self::BeginLogin),
            _ => Err(format!("expected BeginTag, got {:?}", value)),
        }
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
pub struct CancelLogin {
    pub tag: CancelTag,
    pub request_id: Id,
}
impl<'de> serde::Deserialize<'de> for CancelLogin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: CancelTag,
            request_id: Id,
        }
        let wire: Wire = object(d)?;

        if wire.request_id.len() > 128
            || !wire.request_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CancelLogin.request_id: expected Id token up to 128, got {:?}",
                wire.request_id
            )));
        }
        Ok(Self {
            tag: wire.tag,
            request_id: wire.request_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum CancelTag {
    #[serde(rename = "cancel_login")]
    CancelLogin,
}
impl TryFrom<String> for CancelTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "cancel_login" => Ok(Self::CancelLogin),
            _ => Err(format!("expected CancelTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CapacityRow {
    pub label: Id,
    pub machine: Id,
    pub maximum: Count,
    pub holders: Holders,
}
impl<'de> serde::Deserialize<'de> for CapacityRow {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            label: Id,
            machine: Id,
            maximum: Count,
            holders: Holders,
        }
        let wire: Wire = object(d)?;
        if wire.label.len() > 128
            || !wire.label.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.label.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CapacityRow.label: expected Id token up to 128, got {:?}",
                wire.label
            )));
        }
        if wire.machine.len() > 128
            || !wire.machine.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.machine.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "CapacityRow.machine: expected Id token up to 128, got {:?}",
                wire.machine
            )));
        }
        if !(0..=9007199254740991).contains(&wire.maximum) {
            return Err(serde::de::Error::custom(format!(
                "CapacityRow.maximum: expected 0..=9007199254740991, got {:?}",
                wire.maximum
            )));
        }
        if wire.holders.len() > 65536 {
            return Err(serde::de::Error::custom(format!(
                "CapacityRow.holders: expected length <= 65536, got {:?}",
                wire.holders.len()
            )));
        }
        for item in &wire.holders {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CapacityRow.holders[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            label: wire.label,
            machine: wire.machine,
            maximum: wire.maximum,
            holders: wire.holders,
        })
    }
}

pub type CapacityRows = Vec<CapacityRow>;

pub type CardName = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum CodeTag {
    #[serde(rename = "submit_login_code")]
    SubmitLoginCode,
}
impl TryFrom<String> for CodeTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "submit_login_code" => Ok(Self::SubmitLoginCode),
            _ => Err(format!("expected CodeTag, got {:?}", value)),
        }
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExperimentRegistry {
    pub enabled: Flag,
    pub total: Count,
}
impl<'de> serde::Deserialize<'de> for ExperimentRegistry {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            enabled: Flag,
            total: Count,
        }
        let wire: Wire = object(d)?;

        if !(0..=9007199254740991).contains(&wire.total) {
            return Err(serde::de::Error::custom(format!(
                "ExperimentRegistry.total: expected 0..=9007199254740991, got {:?}",
                wire.total
            )));
        }
        Ok(Self {
            enabled: wire.enabled,
            total: wire.total,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExtensionAction {
    pub target: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install: Option<ExtensionInstall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removal: Option<ExtensionRemoval>,
}
impl<'de> serde::Deserialize<'de> for ExtensionAction {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            target: Id,
            #[serde(default, deserialize_with = "present")]
            install: Option<ExtensionInstall>,
            #[serde(default, deserialize_with = "present")]
            removal: Option<ExtensionRemoval>,
        }
        let wire: Wire = object(d)?;
        if wire.target.len() > 128
            || !wire.target.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.target.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ExtensionAction.target: expected Id token up to 128, got {:?}",
                wire.target
            )));
        }

        Ok(Self {
            target: wire.target,
            install: wire.install,
            removal: wire.removal,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExtensionInstall {
    pub operation_id: Id,
    pub version: Detail,
    pub digest: Id,
}
impl<'de> serde::Deserialize<'de> for ExtensionInstall {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            operation_id: Id,
            version: Detail,
            digest: Id,
        }
        let wire: Wire = object(d)?;
        if wire.operation_id.len() > 128
            || !wire.operation_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ExtensionInstall.operation_id: expected Id token up to 128, got {:?}",
                wire.operation_id
            )));
        }
        if wire.version.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "ExtensionInstall.version: expected length <= 512, got {:?}",
                wire.version.chars().count()
            )));
        }
        if wire.digest.len() > 128
            || !wire.digest.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.digest.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ExtensionInstall.digest: expected Id token up to 128, got {:?}",
                wire.digest
            )));
        }
        Ok(Self {
            operation_id: wire.operation_id,
            version: wire.version,
            digest: wire.digest,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExtensionRemoval {
    pub plan_id: Id,
    pub confirm_active_sessions: Flag,
}
impl<'de> serde::Deserialize<'de> for ExtensionRemoval {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            plan_id: Id,
            confirm_active_sessions: Flag,
        }
        let wire: Wire = object(d)?;
        if wire.plan_id.len() > 128
            || !wire.plan_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.plan_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ExtensionRemoval.plan_id: expected Id token up to 128, got {:?}",
                wire.plan_id
            )));
        }
        Ok(Self {
            plan_id: wire.plan_id,
            confirm_active_sessions: wire.confirm_active_sessions,
        })
    }
}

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

pub type Holders = Vec<Id>;

pub type Holds = Vec<AccountHold>;

pub type Id = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InstallAnswer {
    pub session: Id,
    pub operation: Id,
    pub binding: Id,
    pub install: Flag,
}
impl<'de> serde::Deserialize<'de> for InstallAnswer {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            operation: Id,
            binding: Id,
            install: Flag,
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
                "InstallAnswer.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "InstallAnswer.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.binding.len() > 128
            || !wire.binding.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.binding.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "InstallAnswer.binding: expected Id token up to 128, got {:?}",
                wire.binding
            )));
        }
        Ok(Self {
            session: wire.session,
            operation: wire.operation,
            binding: wire.binding,
            install: wire.install,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InstallCard {
    pub session: Id,
    pub operation: Id,
    pub binding: Id,
    pub machine: Id,
    pub title: Detail,
    pub reason: CardName,
    pub source: InstallSource,
    pub address: CardName,
    pub kind: InstallKind,
    pub plugin: Id,
    pub version: Detail,
    pub publisher: Detail,
    pub key: Detail,
    pub known: Flag,
    pub digest: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces_publisher: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces_unknown: Option<Flag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetched: Option<CardName>,
    pub sessions: Count,
    pub asked_ms: Count,
    pub until_ms: Count,
}
impl<'de> serde::Deserialize<'de> for InstallCard {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            session: Id,
            operation: Id,
            binding: Id,
            machine: Id,
            title: Detail,
            reason: CardName,
            source: InstallSource,
            address: CardName,
            kind: InstallKind,
            plugin: Id,
            version: Detail,
            publisher: Detail,
            key: Detail,
            known: Flag,
            digest: Id,
            #[serde(default, deserialize_with = "present")]
            replaces: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            replaces_publisher: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            replaces_unknown: Option<Flag>,
            #[serde(default, deserialize_with = "present")]
            fetched: Option<CardName>,
            sessions: Count,
            asked_ms: Count,
            until_ms: Count,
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
                "InstallCard.session: expected Id token up to 128, got {:?}",
                wire.session
            )));
        }
        if wire.operation.len() > 128
            || !wire.operation.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.operation.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if wire.binding.len() > 128
            || !wire.binding.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.binding.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.binding: expected Id token up to 128, got {:?}",
                wire.binding
            )));
        }
        if wire.machine.len() > 128
            || !wire.machine.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.machine.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.machine: expected Id token up to 128, got {:?}",
                wire.machine
            )));
        }
        if wire.title.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.title: expected length <= 512, got {:?}",
                wire.title.chars().count()
            )));
        }
        if wire.reason.chars().count() > 2048 {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.reason: expected length <= 2048, got {:?}",
                wire.reason.chars().count()
            )));
        }

        if wire.address.chars().count() > 2048 {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.address: expected length <= 2048, got {:?}",
                wire.address.chars().count()
            )));
        }

        if wire.plugin.len() > 128
            || !wire.plugin.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.plugin.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.plugin: expected Id token up to 128, got {:?}",
                wire.plugin
            )));
        }
        if wire.version.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.version: expected length <= 512, got {:?}",
                wire.version.chars().count()
            )));
        }
        if wire.publisher.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.publisher: expected length <= 512, got {:?}",
                wire.publisher.chars().count()
            )));
        }
        if wire.key.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.key: expected length <= 512, got {:?}",
                wire.key.chars().count()
            )));
        }

        if wire.digest.len() > 128
            || !wire.digest.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.digest.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.digest: expected Id token up to 128, got {:?}",
                wire.digest
            )));
        }
        for value in wire.replaces.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "InstallCard.replaces: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.replaces_publisher.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "InstallCard.replaces_publisher: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }

        for value in wire.fetched.as_slice() {
            if value.chars().count() > 2048 {
                return Err(serde::de::Error::custom(format!(
                    "InstallCard.fetched: expected length <= 2048, got {:?}",
                    value.chars().count()
                )));
            }
        }
        if !(0..=9007199254740991).contains(&wire.sessions) {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.sessions: expected 0..=9007199254740991, got {:?}",
                wire.sessions
            )));
        }
        if !(0..=9007199254740991).contains(&wire.asked_ms) {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.asked_ms: expected 0..=9007199254740991, got {:?}",
                wire.asked_ms
            )));
        }
        if !(0..=9007199254740991).contains(&wire.until_ms) {
            return Err(serde::de::Error::custom(format!(
                "InstallCard.until_ms: expected 0..=9007199254740991, got {:?}",
                wire.until_ms
            )));
        }
        Ok(Self {
            session: wire.session,
            operation: wire.operation,
            binding: wire.binding,
            machine: wire.machine,
            title: wire.title,
            reason: wire.reason,
            source: wire.source,
            address: wire.address,
            kind: wire.kind,
            plugin: wire.plugin,
            version: wire.version,
            publisher: wire.publisher,
            key: wire.key,
            known: wire.known,
            digest: wire.digest,
            replaces: wire.replaces,
            replaces_publisher: wire.replaces_publisher,
            replaces_unknown: wire.replaces_unknown,
            fetched: wire.fetched,
            sessions: wire.sessions,
            asked_ms: wire.asked_ms,
            until_ms: wire.until_ms,
        })
    }
}

pub type InstallCards = Vec<InstallCard>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum InstallKind {
    #[serde(rename = "workspace_extension")]
    WorkspaceExtension,
    #[serde(rename = "machine_browser")]
    MachineBrowser,
}
impl TryFrom<String> for InstallKind {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "workspace_extension" => Ok(Self::WorkspaceExtension),
            "machine_browser" => Ok(Self::MachineBrowser),
            _ => Err(format!("expected InstallKind, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InstallQuestions {
    pub cards: InstallCards,
}
impl<'de> serde::Deserialize<'de> for InstallQuestions {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            cards: InstallCards,
        }
        let wire: Wire = object(d)?;
        if wire.cards.len() > 8 {
            return Err(serde::de::Error::custom(format!(
                "InstallQuestions.cards: expected length <= 8, got {:?}",
                wire.cards.len()
            )));
        }
        Ok(Self { cards: wire.cards })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum InstallSource {
    #[serde(rename = "catalog")]
    Catalog,
    #[serde(rename = "url")]
    Url,
    #[serde(rename = "file")]
    File,
}
impl TryFrom<String> for InstallSource {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "catalog" => Ok(Self::Catalog),
            "url" => Ok(Self::Url),
            "file" => Ok(Self::File),
            _ => Err(format!("expected InstallSource, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Limit {
    pub id: Id,
    pub name: Detail,
    pub used: Percentage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for Limit {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            name: Detail,
            used: Percentage,
            #[serde(default, deserialize_with = "present")]
            reset: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            minutes: Option<Count>,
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
                "Limit.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.name.chars().count() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Limit.name: expected length <= 512, got {:?}",
                wire.name.chars().count()
            )));
        }
        if !(0..=100).contains(&wire.used) {
            return Err(serde::de::Error::custom(format!(
                "Limit.used: expected 0..=100, got {:?}",
                wire.used
            )));
        }
        for value in wire.reset.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Limit.reset: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.minutes.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Limit.minutes: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            id: wire.id,
            name: wire.name,
            used: wire.used,
            reset: wire.reset,
            minutes: wire.minutes,
        })
    }
}

pub type Limits = Vec<Limit>;

pub type LoginCode = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LoginStatus {
    pub tag: QueryTag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for LoginStatus {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: QueryTag,
            #[serde(default, deserialize_with = "present")]
            request_id: Option<Id>,
        }
        let wire: Wire = object(d)?;

        for value in wire.request_id.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "LoginStatus.request_id: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            request_id: wire.request_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LoginView {
    pub request_id: Id,
    pub generation: Count,
    pub state: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification_url: Option<Body>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_code: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_required: Option<Flag>,
    pub expires_at_ms: Count,
}
impl<'de> serde::Deserialize<'de> for LoginView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            request_id: Id,
            generation: Count,
            state: Id,
            #[serde(default, deserialize_with = "present")]
            detail: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            verification_url: Option<Body>,
            #[serde(default, deserialize_with = "present")]
            user_code: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            input_required: Option<Flag>,
            expires_at_ms: Count,
        }
        let wire: Wire = object(d)?;
        if wire.request_id.len() > 128
            || !wire.request_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "LoginView.request_id: expected Id token up to 128, got {:?}",
                wire.request_id
            )));
        }
        if !(0..=9007199254740991).contains(&wire.generation) {
            return Err(serde::de::Error::custom(format!(
                "LoginView.generation: expected 0..=9007199254740991, got {:?}",
                wire.generation
            )));
        }
        if wire.state.len() > 128
            || !wire.state.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.state.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "LoginView.state: expected Id token up to 128, got {:?}",
                wire.state
            )));
        }
        for value in wire.detail.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "LoginView.detail: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.verification_url.as_slice() {
            if value.chars().count() > 8192 {
                return Err(serde::de::Error::custom(format!(
                    "LoginView.verification_url: expected length <= 8192, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.user_code.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "LoginView.user_code: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }

        if !(0..=9007199254740991).contains(&wire.expires_at_ms) {
            return Err(serde::de::Error::custom(format!(
                "LoginView.expires_at_ms: expected 0..=9007199254740991, got {:?}",
                wire.expires_at_ms
            )));
        }
        Ok(Self {
            request_id: wire.request_id,
            generation: wire.generation,
            state: wire.state,
            detail: wire.detail,
            verification_url: wire.verification_url,
            user_code: wire.user_code,
            input_required: wire.input_required,
            expires_at_ms: wire.expires_at_ms,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Logout {
    pub tag: LogoutTag,
    pub operation: Id,
    pub generation: Count,
}
impl<'de> serde::Deserialize<'de> for Logout {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: LogoutTag,
            operation: Id,
            generation: Count,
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
                "Logout.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if !(0..=9007199254740991).contains(&wire.generation) {
            return Err(serde::de::Error::custom(format!(
                "Logout.generation: expected 0..=9007199254740991, got {:?}",
                wire.generation
            )));
        }
        Ok(Self {
            tag: wire.tag,
            operation: wire.operation,
            generation: wire.generation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum LogoutTag {
    #[serde(rename = "logout")]
    Logout,
}
impl TryFrom<String> for LogoutTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "logout" => Ok(Self::Logout),
            _ => Err(format!("expected LogoutTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MachineRow {
    pub machine: Id,
    pub connected: Flag,
    pub since_ms: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maximum: Option<Count>,
    pub used: Count,
}
impl<'de> serde::Deserialize<'de> for MachineRow {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            machine: Id,
            connected: Flag,
            since_ms: Count,
            #[serde(default, deserialize_with = "present")]
            version: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            generation: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            maximum: Option<Count>,
            used: Count,
        }
        let wire: Wire = object(d)?;
        if wire.machine.len() > 128
            || !wire.machine.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.machine.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "MachineRow.machine: expected Id token up to 128, got {:?}",
                wire.machine
            )));
        }

        if !(0..=9007199254740991).contains(&wire.since_ms) {
            return Err(serde::de::Error::custom(format!(
                "MachineRow.since_ms: expected 0..=9007199254740991, got {:?}",
                wire.since_ms
            )));
        }
        for value in wire.version.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "MachineRow.version: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.generation.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "MachineRow.generation: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.maximum.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "MachineRow.maximum: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        if !(0..=9007199254740991).contains(&wire.used) {
            return Err(serde::de::Error::custom(format!(
                "MachineRow.used: expected 0..=9007199254740991, got {:?}",
                wire.used
            )));
        }
        Ok(Self {
            machine: wire.machine,
            connected: wire.connected,
            since_ms: wire.since_ms,
            version: wire.version,
            generation: wire.generation,
            maximum: wire.maximum,
            used: wire.used,
        })
    }
}

pub type MachineRows = Vec<MachineRow>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Meter {
    pub used: Percentage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for Meter {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            used: Percentage,
            #[serde(default, deserialize_with = "present")]
            reset: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if !(0..=100).contains(&wire.used) {
            return Err(serde::de::Error::custom(format!(
                "Meter.used: expected 0..=100, got {:?}",
                wire.used
            )));
        }
        for value in wire.reset.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Meter.reset: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            used: wire.used,
            reset: wire.reset,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ObservedTotals {
    pub turns: Count,
    pub measured: Count,
    pub hits_known: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered_input: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for ObservedTotals {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            turns: Count,
            measured: Count,
            hits_known: Count,
            #[serde(default, deserialize_with = "present")]
            input: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            output: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            cached: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            covered_input: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.turns) {
            return Err(serde::de::Error::custom(format!(
                "ObservedTotals.turns: expected 0..=9007199254740991, got {:?}",
                wire.turns
            )));
        }
        if !(0..=9007199254740991).contains(&wire.measured) {
            return Err(serde::de::Error::custom(format!(
                "ObservedTotals.measured: expected 0..=9007199254740991, got {:?}",
                wire.measured
            )));
        }
        if !(0..=9007199254740991).contains(&wire.hits_known) {
            return Err(serde::de::Error::custom(format!(
                "ObservedTotals.hits_known: expected 0..=9007199254740991, got {:?}",
                wire.hits_known
            )));
        }
        for value in wire.input.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "ObservedTotals.input: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.output.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "ObservedTotals.output: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.cached.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "ObservedTotals.cached: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.covered_input.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "ObservedTotals.covered_input: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            turns: wire.turns,
            measured: wire.measured,
            hits_known: wire.hits_known,
            input: wire.input,
            output: wire.output,
            cached: wire.cached,
            covered_input: wire.covered_input,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ObservedWindows {
    pub at: Count,
    pub today: ObservedTotals,
    pub day: ObservedTotals,
    pub week: ObservedTotals,
    pub month: ObservedTotals,
}
impl<'de> serde::Deserialize<'de> for ObservedWindows {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            at: Count,
            today: ObservedTotals,
            day: ObservedTotals,
            week: ObservedTotals,
            month: ObservedTotals,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.at) {
            return Err(serde::de::Error::custom(format!(
                "ObservedWindows.at: expected 0..=9007199254740991, got {:?}",
                wire.at
            )));
        }

        Ok(Self {
            at: wire.at,
            today: wire.today,
            day: wire.day,
            week: wire.week,
            month: wire.month,
        })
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

pub type Percentage = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProviderRow {
    pub label: Id,
    pub provider: Id,
    pub primary: Flag,
    pub signed_in: Flag,
    pub generation: Count,
    pub holds: Reasons,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<Holds>,
    pub pending: Flag,
    pub can_login: Flag,
    pub can_logout: Flag,
    pub uncertain: Flag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_out: Option<SignOut>,
}
impl<'de> serde::Deserialize<'de> for ProviderRow {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            label: Id,
            provider: Id,
            primary: Flag,
            signed_in: Flag,
            generation: Count,
            holds: Reasons,
            #[serde(default, deserialize_with = "present")]
            release: Option<Holds>,
            pending: Flag,
            can_login: Flag,
            can_logout: Flag,
            uncertain: Flag,
            #[serde(default, deserialize_with = "present")]
            sign_out: Option<SignOut>,
        }
        let wire: Wire = object(d)?;
        if wire.label.len() > 128
            || !wire.label.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.label.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ProviderRow.label: expected Id token up to 128, got {:?}",
                wire.label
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
                "ProviderRow.provider: expected Id token up to 128, got {:?}",
                wire.provider
            )));
        }

        if !(0..=9007199254740991).contains(&wire.generation) {
            return Err(serde::de::Error::custom(format!(
                "ProviderRow.generation: expected 0..=9007199254740991, got {:?}",
                wire.generation
            )));
        }
        if wire.holds.len() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "ProviderRow.holds: expected length <= 1024, got {:?}",
                wire.holds.len()
            )));
        }
        for item in &wire.holds {
            if item.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "ProviderRow.holds[]: expected length <= 512, got {:?}",
                    item.chars().count()
                )));
            }
        }
        for value in wire.release.as_slice() {
            if value.len() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "ProviderRow.release: expected length <= 1024, got {:?}",
                    value.len()
                )));
            }
        }

        Ok(Self {
            label: wire.label,
            provider: wire.provider,
            primary: wire.primary,
            signed_in: wire.signed_in,
            generation: wire.generation,
            holds: wire.holds,
            release: wire.release,
            pending: wire.pending,
            can_login: wire.can_login,
            can_logout: wire.can_logout,
            uncertain: wire.uncertain,
            sign_out: wire.sign_out,
        })
    }
}

pub type ProviderRows = Vec<ProviderRow>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum QueryTag {
    #[serde(rename = "login_status")]
    LoginStatus,
}
impl TryFrom<String> for QueryTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "login_status" => Ok(Self::LoginStatus),
            _ => Err(format!("expected QueryTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Quota {
    pub read_ms: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short: Option<Meter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub week: Option<Meter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<Limits>,
}
impl<'de> serde::Deserialize<'de> for Quota {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            read_ms: Count,
            #[serde(default, deserialize_with = "present")]
            short: Option<Meter>,
            #[serde(default, deserialize_with = "present")]
            week: Option<Meter>,
            #[serde(default, deserialize_with = "present")]
            limits: Option<Limits>,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.read_ms) {
            return Err(serde::de::Error::custom(format!(
                "Quota.read_ms: expected 0..=9007199254740991, got {:?}",
                wire.read_ms
            )));
        }

        for value in wire.limits.as_slice() {
            if value.len() > 64 {
                return Err(serde::de::Error::custom(format!(
                    "Quota.limits: expected length <= 64, got {:?}",
                    value.len()
                )));
            }
        }
        Ok(Self {
            read_ms: wire.read_ms,
            short: wire.short,
            week: wire.week,
            limits: wire.limits,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct QuotaRefresh {
    pub last_ms: Count,
    pub next_ms: Count,
    pub busy: Flag,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for QuotaRefresh {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            last_ms: Count,
            next_ms: Count,
            busy: Flag,
            #[serde(default, deserialize_with = "present")]
            failed: Option<Id>,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.last_ms) {
            return Err(serde::de::Error::custom(format!(
                "QuotaRefresh.last_ms: expected 0..=9007199254740991, got {:?}",
                wire.last_ms
            )));
        }
        if !(0..=9007199254740991).contains(&wire.next_ms) {
            return Err(serde::de::Error::custom(format!(
                "QuotaRefresh.next_ms: expected 0..=9007199254740991, got {:?}",
                wire.next_ms
            )));
        }

        for value in wire.failed.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "QuotaRefresh.failed: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            last_ms: wire.last_ms,
            next_ms: wire.next_ms,
            busy: wire.busy,
            failed: wire.failed,
        })
    }
}

pub type Readings = Vec<AccountReading>;

pub type Reasons = Vec<Detail>;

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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SettingsSnapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub about: Option<Detail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity: Option<CapacityRows>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machines: Option<MachineRows>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub providers: Option<ProviderRows>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Readings>,
}
impl<'de> serde::Deserialize<'de> for SettingsSnapshot {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            about: Option<Detail>,
            #[serde(default, deserialize_with = "present")]
            capacity: Option<CapacityRows>,
            #[serde(default, deserialize_with = "present")]
            machines: Option<MachineRows>,
            #[serde(default, deserialize_with = "present")]
            providers: Option<ProviderRows>,
            #[serde(default, deserialize_with = "present")]
            usage: Option<Readings>,
        }
        let wire: Wire = object(d)?;
        for value in wire.about.as_slice() {
            if value.chars().count() > 512 {
                return Err(serde::de::Error::custom(format!(
                    "SettingsSnapshot.about: expected length <= 512, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.capacity.as_slice() {
            if value.len() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "SettingsSnapshot.capacity: expected length <= 1024, got {:?}",
                    value.len()
                )));
            }
        }
        for value in wire.machines.as_slice() {
            if value.len() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "SettingsSnapshot.machines: expected length <= 1024, got {:?}",
                    value.len()
                )));
            }
        }
        for value in wire.providers.as_slice() {
            if value.len() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "SettingsSnapshot.providers: expected length <= 1024, got {:?}",
                    value.len()
                )));
            }
        }
        for value in wire.usage.as_slice() {
            if value.len() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "SettingsSnapshot.usage: expected length <= 1024, got {:?}",
                    value.len()
                )));
            }
        }
        Ok(Self {
            about: wire.about,
            capacity: wire.capacity,
            machines: wire.machines,
            providers: wire.providers,
            usage: wire.usage,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SignOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<WaitingMachines>,
}
impl<'de> serde::Deserialize<'de> for SignOut {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            waiting: Option<WaitingMachines>,
        }
        let wire: Wire = object(d)?;
        for value in wire.waiting.as_slice() {
            if value.len() > 1024 {
                return Err(serde::de::Error::custom(format!(
                    "SignOut.waiting: expected length <= 1024, got {:?}",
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
                        "SignOut.waiting[]: expected Id token up to 128, got {:?}",
                        item
                    )));
                }
            }
        }
        Ok(Self {
            waiting: wire.waiting,
        })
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

#[derive(Clone, PartialEq, Eq, serde::Serialize)]
pub struct SubmitLoginCode {
    pub tag: CodeTag,
    pub request_id: Id,
    pub code: LoginCode,
}
impl std::fmt::Debug for SubmitLoginCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubmitLoginCode")
            .field("tag", &self.tag)
            .field("request_id", &self.request_id)
            .field("code", &format_args!("hidden"))
            .finish()
    }
}
impl<'de> serde::Deserialize<'de> for SubmitLoginCode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: CodeTag,
            request_id: Id,
            code: LoginCode,
        }
        let wire: Wire = object(d)?;

        if wire.request_id.len() > 128
            || !wire.request_id.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.request_id.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SubmitLoginCode.request_id: expected Id token up to 128, got {:?}",
                wire.request_id
            )));
        }
        if wire.code.chars().count() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "SubmitLoginCode.code: expected length <= 4096, got {:?}",
                wire.code.chars().count()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            request_id: wire.request_id,
            code: wire.code,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TurnReading {
    pub read_ms: Count,
    pub total: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_size: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for TurnReading {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            read_ms: Count,
            total: Count,
            #[serde(default, deserialize_with = "present")]
            context_size: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            input: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            output: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            cached: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            reasoning: Option<Count>,
        }
        let wire: Wire = object(d)?;
        if !(0..=9007199254740991).contains(&wire.read_ms) {
            return Err(serde::de::Error::custom(format!(
                "TurnReading.read_ms: expected 0..=9007199254740991, got {:?}",
                wire.read_ms
            )));
        }
        if !(0..=9007199254740991).contains(&wire.total) {
            return Err(serde::de::Error::custom(format!(
                "TurnReading.total: expected 0..=9007199254740991, got {:?}",
                wire.total
            )));
        }
        for value in wire.context_size.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "TurnReading.context_size: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.input.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "TurnReading.input: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.output.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "TurnReading.output: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.cached.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "TurnReading.cached: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        for value in wire.reasoning.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "TurnReading.reasoning: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            read_ms: wire.read_ms,
            total: wire.total,
            context_size: wire.context_size,
            input: wire.input,
            output: wire.output,
            cached: wire.cached,
            reasoning: wire.reasoning,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UiBatch {
    pub digest: UiDigest,
    pub surface: UiSurface,
    pub build: UiBuild,
    pub items: UiFailures,
}
impl<'de> serde::Deserialize<'de> for UiBatch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            digest: UiDigest,
            surface: UiSurface,
            build: UiBuild,
            items: UiFailures,
        }
        let wire: Wire = object(d)?;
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
                "UiBatch.digest: expected UiDigest token up to 64, got {:?}",
                wire.digest
            )));
        }

        if wire.build.len() > 128
            || !wire.build.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:+-".contains(c)
            })
            || !wire.build.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:+-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "UiBatch.build: expected UiBuild token up to 128, got {:?}",
                wire.build
            )));
        }
        if wire.items.len() > 64 {
            return Err(serde::de::Error::custom(format!(
                "UiBatch.items: expected length <= 64, got {:?}",
                wire.items.len()
            )));
        }
        Ok(Self {
            digest: wire.digest,
            surface: wire.surface,
            build: wire.build,
            items: wire.items,
        })
    }
}

pub type UiBuild = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum UiCode {
    #[serde(rename = "delivery_dot_anomaly_dot_current_turn_failed")]
    DeliveryDotAnomalyDotCurrentTurnFailed,
    #[serde(rename = "delivery_dot_anomaly_dot_delayed")]
    DeliveryDotAnomalyDotDelayed,
    #[serde(rename = "delivery_dot_anomaly_dot_failed")]
    DeliveryDotAnomalyDotFailed,
    #[serde(rename = "delivery_dot_anomaly_dot_outbox_persist_failed")]
    DeliveryDotAnomalyDotOutboxPersistFailed,
    #[serde(rename = "delivery_dot_anomaly_dot_parked")]
    DeliveryDotAnomalyDotParked,
    #[serde(rename = "delivery_dot_anomaly_dot_send_error")]
    DeliveryDotAnomalyDotSendError,
    #[serde(rename = "delivery_dot_anomaly_dot_settle_skipped")]
    DeliveryDotAnomalyDotSettleSkipped,
    #[serde(rename = "delivery_dot_anomaly_dot_timeout")]
    DeliveryDotAnomalyDotTimeout,
    #[serde(rename = "delivery_dot_current_turn")]
    DeliveryDotCurrentTurn,
    #[serde(rename = "delivery_dot_echo_dot_reconcile")]
    DeliveryDotEchoDotReconcile,
    #[serde(rename = "delivery_dot_outbox_dot_persist")]
    DeliveryDotOutboxDotPersist,
    #[serde(rename = "delivery_dot_send_dot_attempt")]
    DeliveryDotSendDotAttempt,
    #[serde(rename = "delivery_dot_send_dot_blocked")]
    DeliveryDotSendDotBlocked,
    #[serde(rename = "delivery_dot_send_dot_captured")]
    DeliveryDotSendDotCaptured,
    #[serde(rename = "delivery_dot_settle")]
    DeliveryDotSettle,
    #[serde(rename = "delivery_dot_ws_dot_dispatch")]
    DeliveryDotWsDotDispatch,
    #[serde(rename = "draft_dot_anomaly_dot_idb_write_failed")]
    DraftDotAnomalyDotIdbWriteFailed,
    #[serde(rename = "draft_dot_anomaly_dot_restore_orphan_refs")]
    DraftDotAnomalyDotRestoreOrphanRefs,
    #[serde(rename = "draft_dot_anomaly_dot_server_action_failed")]
    DraftDotAnomalyDotServerActionFailed,
    #[serde(rename = "draft_dot_anomaly_dot_source_vanished")]
    DraftDotAnomalyDotSourceVanished,
    #[serde(rename = "draft_dot_anomaly_dot_storage_quota_fallback")]
    DraftDotAnomalyDotStorageQuotaFallback,
    #[serde(rename = "draft_dot_buffer_dot_transition")]
    DraftDotBufferDotTransition,
    #[serde(rename = "draft_dot_local_dot_clear")]
    DraftDotLocalDotClear,
    #[serde(rename = "draft_dot_local_dot_discard")]
    DraftDotLocalDotDiscard,
    #[serde(rename = "draft_dot_local_dot_persist")]
    DraftDotLocalDotPersist,
    #[serde(rename = "draft_dot_local_dot_restore")]
    DraftDotLocalDotRestore,
    #[serde(rename = "draft_dot_server_dot_action")]
    DraftDotServerDotAction,
    #[serde(rename = "network_dot_anomaly_dot_bootstrap_failed")]
    NetworkDotAnomalyDotBootstrapFailed,
    #[serde(rename = "network_dot_anomaly_dot_bootstrap_slow")]
    NetworkDotAnomalyDotBootstrapSlow,
    #[serde(rename = "network_dot_anomaly_dot_bootstrap_timeout")]
    NetworkDotAnomalyDotBootstrapTimeout,
    #[serde(rename = "network_dot_anomaly_dot_delivery_options_failed")]
    NetworkDotAnomalyDotDeliveryOptionsFailed,
    #[serde(rename = "network_dot_anomaly_dot_half_open_recovery")]
    NetworkDotAnomalyDotHalfOpenRecovery,
    #[serde(rename = "network_dot_anomaly_dot_history_page_failed")]
    NetworkDotAnomalyDotHistoryPageFailed,
    #[serde(rename = "network_dot_anomaly_dot_history_page_slow")]
    NetworkDotAnomalyDotHistoryPageSlow,
    #[serde(rename = "network_dot_anomaly_dot_image_load_failed")]
    NetworkDotAnomalyDotImageLoadFailed,
    #[serde(rename = "network_dot_anomaly_dot_image_load_slow")]
    NetworkDotAnomalyDotImageLoadSlow,
    #[serde(rename = "network_dot_anomaly_dot_replica_failed")]
    NetworkDotAnomalyDotReplicaFailed,
    #[serde(rename = "network_dot_anomaly_dot_review_read_failed")]
    NetworkDotAnomalyDotReviewReadFailed,
    #[serde(rename = "network_dot_anomaly_dot_ws_bootstrap_timeout")]
    NetworkDotAnomalyDotWsBootstrapTimeout,
    #[serde(rename = "network_dot_anomaly_dot_ws_close_abnormal")]
    NetworkDotAnomalyDotWsCloseAbnormal,
    #[serde(rename = "network_dot_anomaly_dot_ws_connect_timeout")]
    NetworkDotAnomalyDotWsConnectTimeout,
    #[serde(rename = "network_dot_anomaly_dot_ws_error")]
    NetworkDotAnomalyDotWsError,
    #[serde(rename = "network_dot_anomaly_dot_ws_probe_timeout")]
    NetworkDotAnomalyDotWsProbeTimeout,
    #[serde(rename = "network_dot_connectivity")]
    NetworkDotConnectivity,
    #[serde(rename = "network_dot_http_completed")]
    NetworkDotHttpCompleted,
    #[serde(rename = "network_dot_http_failed")]
    NetworkDotHttpFailed,
    #[serde(rename = "network_dot_load_dot_bootstrap")]
    NetworkDotLoadDotBootstrap,
    #[serde(rename = "network_dot_load_dot_delivery_options")]
    NetworkDotLoadDotDeliveryOptions,
    #[serde(rename = "network_dot_load_dot_history_page")]
    NetworkDotLoadDotHistoryPage,
    #[serde(rename = "network_dot_load_dot_image")]
    NetworkDotLoadDotImage,
    #[serde(rename = "network_dot_load_dot_replica")]
    NetworkDotLoadDotReplica,
    #[serde(rename = "network_dot_load_dot_review")]
    NetworkDotLoadDotReview,
    #[serde(rename = "network_dot_ws_dot_lifecycle")]
    NetworkDotWsDotLifecycle,
    #[serde(rename = "queue_dot_anomaly_dot_edit_hold_lost")]
    QueueDotAnomalyDotEditHoldLost,
    #[serde(rename = "queue_dot_anomaly_dot_hydrate_failed")]
    QueueDotAnomalyDotHydrateFailed,
    #[serde(rename = "queue_dot_anomaly_dot_mutation_failed")]
    QueueDotAnomalyDotMutationFailed,
    #[serde(rename = "queue_dot_anomaly_dot_orphan_rescued")]
    QueueDotAnomalyDotOrphanRescued,
    #[serde(rename = "queue_dot_anomaly_dot_parked_stale_edit")]
    QueueDotAnomalyDotParkedStaleEdit,
    #[serde(rename = "queue_dot_anomaly_dot_resync_stale")]
    QueueDotAnomalyDotResyncStale,
    #[serde(rename = "queue_dot_edit_hold")]
    QueueDotEditHold,
    #[serde(rename = "queue_dot_mutation")]
    QueueDotMutation,
    #[serde(rename = "queue_dot_outbox_dot_hydrate")]
    QueueDotOutboxDotHydrate,
    #[serde(rename = "queue_dot_sync_patch")]
    QueueDotSyncPatch,
    #[serde(rename = "richtext_dot_anomaly_dot_caret_repair")]
    RichtextDotAnomalyDotCaretRepair,
    #[serde(rename = "richtext_dot_anomaly_dot_caret_zero_after_paste")]
    RichtextDotAnomalyDotCaretZeroAfterPaste,
    #[serde(rename = "richtext_dot_anomaly_dot_caret_zero_after_swap")]
    RichtextDotAnomalyDotCaretZeroAfterSwap,
    #[serde(rename = "richtext_dot_anomaly_dot_caret_zero_unexpected")]
    RichtextDotAnomalyDotCaretZeroUnexpected,
    #[serde(rename = "richtext_dot_anomaly_dot_cursor_missing")]
    RichtextDotAnomalyDotCursorMissing,
    #[serde(rename = "richtext_dot_anomaly_dot_focus_lost_after_swap")]
    RichtextDotAnomalyDotFocusLostAfterSwap,
    #[serde(rename = "richtext_dot_anomaly_dot_ime_session")]
    RichtextDotAnomalyDotImeSession,
    #[serde(rename = "richtext_dot_anomaly_dot_mdlive_error")]
    RichtextDotAnomalyDotMdliveError,
    #[serde(rename = "richtext_dot_anomaly_dot_mdlive_slow")]
    RichtextDotAnomalyDotMdliveSlow,
    #[serde(rename = "richtext_dot_anomaly_dot_slow_update")]
    RichtextDotAnomalyDotSlowUpdate,
    #[serde(rename = "richtext_dot_cm6_dot_activity")]
    RichtextDotCm6DotActivity,
    #[serde(rename = "richtext_dot_cm6_dot_focus")]
    RichtextDotCm6DotFocus,
    #[serde(rename = "richtext_dot_cm6_dot_step")]
    RichtextDotCm6DotStep,
    #[serde(rename = "richtext_dot_cm6_dot_transaction")]
    RichtextDotCm6DotTransaction,
    #[serde(rename = "richtext_dot_command")]
    RichtextDotCommand,
    #[serde(rename = "richtext_dot_host_swap")]
    RichtextDotHostSwap,
    #[serde(rename = "richtext_dot_ime_dot_session")]
    RichtextDotImeDotSession,
    #[serde(rename = "richtext_dot_mdlive_dot_composing_defer")]
    RichtextDotMdliveDotComposingDefer,
    #[serde(rename = "richtext_dot_mdlive_dot_composing_resume")]
    RichtextDotMdliveDotComposingResume,
    #[serde(rename = "richtext_dot_mdlive_dot_rebuild")]
    RichtextDotMdliveDotRebuild,
    #[serde(rename = "richtext_dot_mdlive_dot_summary")]
    RichtextDotMdliveDotSummary,
    #[serde(rename = "richtext_dot_mode_dot_source")]
    RichtextDotModeDotSource,
    #[serde(rename = "richtext_dot_paste")]
    RichtextDotPaste,
    #[serde(rename = "richtext_dot_remote_sync")]
    RichtextDotRemoteSync,
    #[serde(rename = "richtext_dot_vim_dot_mode")]
    RichtextDotVimDotMode,
    #[serde(rename = "signals_dot_action_completed")]
    SignalsDotActionCompleted,
    #[serde(rename = "signals_dot_action_failed")]
    SignalsDotActionFailed,
    #[serde(rename = "signals_dot_client_dropped")]
    SignalsDotClientDropped,
    #[serde(rename = "signals_dot_continuity_dot_blank_page")]
    SignalsDotContinuityDotBlankPage,
    #[serde(rename = "signals_dot_continuity_dot_layout_jump")]
    SignalsDotContinuityDotLayoutJump,
    #[serde(rename = "signals_dot_continuity_dot_placeholder_flash")]
    SignalsDotContinuityDotPlaceholderFlash,
    #[serde(rename = "signals_dot_continuity_dot_placeholder_reentry")]
    SignalsDotContinuityDotPlaceholderReentry,
    #[serde(rename = "signals_dot_spool_unavailable")]
    SignalsDotSpoolUnavailable,
    #[serde(rename = "signals_dot_unknown_code")]
    SignalsDotUnknownCode,
    #[serde(rename = "transcript_dot_scroll_dot_anchor")]
    TranscriptDotScrollDotAnchor,
    #[serde(rename = "transcript_dot_scroll_dot_anomaly_dot_detach_snapback")]
    TranscriptDotScrollDotAnomalyDotDetachSnapback,
    #[serde(rename = "transcript_dot_scroll_dot_anomaly_dot_follow_drift")]
    TranscriptDotScrollDotAnomalyDotFollowDrift,
    #[serde(rename = "transcript_dot_scroll_dot_anomaly_dot_prepend_jump_recovered")]
    TranscriptDotScrollDotAnomalyDotPrependJumpRecovered,
    #[serde(rename = "transcript_dot_scroll_dot_anomaly_dot_render_pause_stuck")]
    TranscriptDotScrollDotAnomalyDotRenderPauseStuck,
    #[serde(rename = "transcript_dot_scroll_dot_anomaly_dot_restore_timeout")]
    TranscriptDotScrollDotAnomalyDotRestoreTimeout,
    #[serde(rename = "transcript_dot_scroll_dot_anomaly_dot_scrollback_failed")]
    TranscriptDotScrollDotAnomalyDotScrollbackFailed,
    #[serde(rename = "transcript_dot_scroll_dot_anomaly_dot_stalled_swipe")]
    TranscriptDotScrollDotAnomalyDotStalledSwipe,
    #[serde(rename = "transcript_dot_scroll_dot_anomaly_dot_unexpected_jump")]
    TranscriptDotScrollDotAnomalyDotUnexpectedJump,
    #[serde(rename = "transcript_dot_scroll_dot_follow")]
    TranscriptDotScrollDotFollow,
    #[serde(rename = "transcript_dot_scroll_dot_gesture")]
    TranscriptDotScrollDotGesture,
    #[serde(rename = "transcript_dot_scroll_dot_gesture_start")]
    TranscriptDotScrollDotGestureStart,
    #[serde(rename = "transcript_dot_scroll_dot_live_window")]
    TranscriptDotScrollDotLiveWindow,
    #[serde(rename = "transcript_dot_scroll_dot_scrollback")]
    TranscriptDotScrollDotScrollback,
    #[serde(rename = "transcript_dot_scroll_dot_viewport_restore")]
    TranscriptDotScrollDotViewportRestore,
    #[serde(rename = "transcript_dot_viewport_restore_dot_offset_fallback")]
    TranscriptDotViewportRestoreDotOffsetFallback,
    #[serde(rename = "transcript_dot_viewport_restore_dot_timeout")]
    TranscriptDotViewportRestoreDotTimeout,
}
impl TryFrom<String> for UiCode {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "delivery_dot_anomaly_dot_current_turn_failed" => {
                Ok(Self::DeliveryDotAnomalyDotCurrentTurnFailed)
            }
            "delivery_dot_anomaly_dot_delayed" => Ok(Self::DeliveryDotAnomalyDotDelayed),
            "delivery_dot_anomaly_dot_failed" => Ok(Self::DeliveryDotAnomalyDotFailed),
            "delivery_dot_anomaly_dot_outbox_persist_failed" => {
                Ok(Self::DeliveryDotAnomalyDotOutboxPersistFailed)
            }
            "delivery_dot_anomaly_dot_parked" => Ok(Self::DeliveryDotAnomalyDotParked),
            "delivery_dot_anomaly_dot_send_error" => Ok(Self::DeliveryDotAnomalyDotSendError),
            "delivery_dot_anomaly_dot_settle_skipped" => {
                Ok(Self::DeliveryDotAnomalyDotSettleSkipped)
            }
            "delivery_dot_anomaly_dot_timeout" => Ok(Self::DeliveryDotAnomalyDotTimeout),
            "delivery_dot_current_turn" => Ok(Self::DeliveryDotCurrentTurn),
            "delivery_dot_echo_dot_reconcile" => Ok(Self::DeliveryDotEchoDotReconcile),
            "delivery_dot_outbox_dot_persist" => Ok(Self::DeliveryDotOutboxDotPersist),
            "delivery_dot_send_dot_attempt" => Ok(Self::DeliveryDotSendDotAttempt),
            "delivery_dot_send_dot_blocked" => Ok(Self::DeliveryDotSendDotBlocked),
            "delivery_dot_send_dot_captured" => Ok(Self::DeliveryDotSendDotCaptured),
            "delivery_dot_settle" => Ok(Self::DeliveryDotSettle),
            "delivery_dot_ws_dot_dispatch" => Ok(Self::DeliveryDotWsDotDispatch),
            "draft_dot_anomaly_dot_idb_write_failed" => Ok(Self::DraftDotAnomalyDotIdbWriteFailed),
            "draft_dot_anomaly_dot_restore_orphan_refs" => {
                Ok(Self::DraftDotAnomalyDotRestoreOrphanRefs)
            }
            "draft_dot_anomaly_dot_server_action_failed" => {
                Ok(Self::DraftDotAnomalyDotServerActionFailed)
            }
            "draft_dot_anomaly_dot_source_vanished" => Ok(Self::DraftDotAnomalyDotSourceVanished),
            "draft_dot_anomaly_dot_storage_quota_fallback" => {
                Ok(Self::DraftDotAnomalyDotStorageQuotaFallback)
            }
            "draft_dot_buffer_dot_transition" => Ok(Self::DraftDotBufferDotTransition),
            "draft_dot_local_dot_clear" => Ok(Self::DraftDotLocalDotClear),
            "draft_dot_local_dot_discard" => Ok(Self::DraftDotLocalDotDiscard),
            "draft_dot_local_dot_persist" => Ok(Self::DraftDotLocalDotPersist),
            "draft_dot_local_dot_restore" => Ok(Self::DraftDotLocalDotRestore),
            "draft_dot_server_dot_action" => Ok(Self::DraftDotServerDotAction),
            "network_dot_anomaly_dot_bootstrap_failed" => {
                Ok(Self::NetworkDotAnomalyDotBootstrapFailed)
            }
            "network_dot_anomaly_dot_bootstrap_slow" => Ok(Self::NetworkDotAnomalyDotBootstrapSlow),
            "network_dot_anomaly_dot_bootstrap_timeout" => {
                Ok(Self::NetworkDotAnomalyDotBootstrapTimeout)
            }
            "network_dot_anomaly_dot_delivery_options_failed" => {
                Ok(Self::NetworkDotAnomalyDotDeliveryOptionsFailed)
            }
            "network_dot_anomaly_dot_half_open_recovery" => {
                Ok(Self::NetworkDotAnomalyDotHalfOpenRecovery)
            }
            "network_dot_anomaly_dot_history_page_failed" => {
                Ok(Self::NetworkDotAnomalyDotHistoryPageFailed)
            }
            "network_dot_anomaly_dot_history_page_slow" => {
                Ok(Self::NetworkDotAnomalyDotHistoryPageSlow)
            }
            "network_dot_anomaly_dot_image_load_failed" => {
                Ok(Self::NetworkDotAnomalyDotImageLoadFailed)
            }
            "network_dot_anomaly_dot_image_load_slow" => {
                Ok(Self::NetworkDotAnomalyDotImageLoadSlow)
            }
            "network_dot_anomaly_dot_replica_failed" => Ok(Self::NetworkDotAnomalyDotReplicaFailed),
            "network_dot_anomaly_dot_review_read_failed" => {
                Ok(Self::NetworkDotAnomalyDotReviewReadFailed)
            }
            "network_dot_anomaly_dot_ws_bootstrap_timeout" => {
                Ok(Self::NetworkDotAnomalyDotWsBootstrapTimeout)
            }
            "network_dot_anomaly_dot_ws_close_abnormal" => {
                Ok(Self::NetworkDotAnomalyDotWsCloseAbnormal)
            }
            "network_dot_anomaly_dot_ws_connect_timeout" => {
                Ok(Self::NetworkDotAnomalyDotWsConnectTimeout)
            }
            "network_dot_anomaly_dot_ws_error" => Ok(Self::NetworkDotAnomalyDotWsError),
            "network_dot_anomaly_dot_ws_probe_timeout" => {
                Ok(Self::NetworkDotAnomalyDotWsProbeTimeout)
            }
            "network_dot_connectivity" => Ok(Self::NetworkDotConnectivity),
            "network_dot_http_completed" => Ok(Self::NetworkDotHttpCompleted),
            "network_dot_http_failed" => Ok(Self::NetworkDotHttpFailed),
            "network_dot_load_dot_bootstrap" => Ok(Self::NetworkDotLoadDotBootstrap),
            "network_dot_load_dot_delivery_options" => Ok(Self::NetworkDotLoadDotDeliveryOptions),
            "network_dot_load_dot_history_page" => Ok(Self::NetworkDotLoadDotHistoryPage),
            "network_dot_load_dot_image" => Ok(Self::NetworkDotLoadDotImage),
            "network_dot_load_dot_replica" => Ok(Self::NetworkDotLoadDotReplica),
            "network_dot_load_dot_review" => Ok(Self::NetworkDotLoadDotReview),
            "network_dot_ws_dot_lifecycle" => Ok(Self::NetworkDotWsDotLifecycle),
            "queue_dot_anomaly_dot_edit_hold_lost" => Ok(Self::QueueDotAnomalyDotEditHoldLost),
            "queue_dot_anomaly_dot_hydrate_failed" => Ok(Self::QueueDotAnomalyDotHydrateFailed),
            "queue_dot_anomaly_dot_mutation_failed" => Ok(Self::QueueDotAnomalyDotMutationFailed),
            "queue_dot_anomaly_dot_orphan_rescued" => Ok(Self::QueueDotAnomalyDotOrphanRescued),
            "queue_dot_anomaly_dot_parked_stale_edit" => {
                Ok(Self::QueueDotAnomalyDotParkedStaleEdit)
            }
            "queue_dot_anomaly_dot_resync_stale" => Ok(Self::QueueDotAnomalyDotResyncStale),
            "queue_dot_edit_hold" => Ok(Self::QueueDotEditHold),
            "queue_dot_mutation" => Ok(Self::QueueDotMutation),
            "queue_dot_outbox_dot_hydrate" => Ok(Self::QueueDotOutboxDotHydrate),
            "queue_dot_sync_patch" => Ok(Self::QueueDotSyncPatch),
            "richtext_dot_anomaly_dot_caret_repair" => Ok(Self::RichtextDotAnomalyDotCaretRepair),
            "richtext_dot_anomaly_dot_caret_zero_after_paste" => {
                Ok(Self::RichtextDotAnomalyDotCaretZeroAfterPaste)
            }
            "richtext_dot_anomaly_dot_caret_zero_after_swap" => {
                Ok(Self::RichtextDotAnomalyDotCaretZeroAfterSwap)
            }
            "richtext_dot_anomaly_dot_caret_zero_unexpected" => {
                Ok(Self::RichtextDotAnomalyDotCaretZeroUnexpected)
            }
            "richtext_dot_anomaly_dot_cursor_missing" => {
                Ok(Self::RichtextDotAnomalyDotCursorMissing)
            }
            "richtext_dot_anomaly_dot_focus_lost_after_swap" => {
                Ok(Self::RichtextDotAnomalyDotFocusLostAfterSwap)
            }
            "richtext_dot_anomaly_dot_ime_session" => Ok(Self::RichtextDotAnomalyDotImeSession),
            "richtext_dot_anomaly_dot_mdlive_error" => Ok(Self::RichtextDotAnomalyDotMdliveError),
            "richtext_dot_anomaly_dot_mdlive_slow" => Ok(Self::RichtextDotAnomalyDotMdliveSlow),
            "richtext_dot_anomaly_dot_slow_update" => Ok(Self::RichtextDotAnomalyDotSlowUpdate),
            "richtext_dot_cm6_dot_activity" => Ok(Self::RichtextDotCm6DotActivity),
            "richtext_dot_cm6_dot_focus" => Ok(Self::RichtextDotCm6DotFocus),
            "richtext_dot_cm6_dot_step" => Ok(Self::RichtextDotCm6DotStep),
            "richtext_dot_cm6_dot_transaction" => Ok(Self::RichtextDotCm6DotTransaction),
            "richtext_dot_command" => Ok(Self::RichtextDotCommand),
            "richtext_dot_host_swap" => Ok(Self::RichtextDotHostSwap),
            "richtext_dot_ime_dot_session" => Ok(Self::RichtextDotImeDotSession),
            "richtext_dot_mdlive_dot_composing_defer" => {
                Ok(Self::RichtextDotMdliveDotComposingDefer)
            }
            "richtext_dot_mdlive_dot_composing_resume" => {
                Ok(Self::RichtextDotMdliveDotComposingResume)
            }
            "richtext_dot_mdlive_dot_rebuild" => Ok(Self::RichtextDotMdliveDotRebuild),
            "richtext_dot_mdlive_dot_summary" => Ok(Self::RichtextDotMdliveDotSummary),
            "richtext_dot_mode_dot_source" => Ok(Self::RichtextDotModeDotSource),
            "richtext_dot_paste" => Ok(Self::RichtextDotPaste),
            "richtext_dot_remote_sync" => Ok(Self::RichtextDotRemoteSync),
            "richtext_dot_vim_dot_mode" => Ok(Self::RichtextDotVimDotMode),
            "signals_dot_action_completed" => Ok(Self::SignalsDotActionCompleted),
            "signals_dot_action_failed" => Ok(Self::SignalsDotActionFailed),
            "signals_dot_client_dropped" => Ok(Self::SignalsDotClientDropped),
            "signals_dot_continuity_dot_blank_page" => Ok(Self::SignalsDotContinuityDotBlankPage),
            "signals_dot_continuity_dot_layout_jump" => Ok(Self::SignalsDotContinuityDotLayoutJump),
            "signals_dot_continuity_dot_placeholder_flash" => {
                Ok(Self::SignalsDotContinuityDotPlaceholderFlash)
            }
            "signals_dot_continuity_dot_placeholder_reentry" => {
                Ok(Self::SignalsDotContinuityDotPlaceholderReentry)
            }
            "signals_dot_spool_unavailable" => Ok(Self::SignalsDotSpoolUnavailable),
            "signals_dot_unknown_code" => Ok(Self::SignalsDotUnknownCode),
            "transcript_dot_scroll_dot_anchor" => Ok(Self::TranscriptDotScrollDotAnchor),
            "transcript_dot_scroll_dot_anomaly_dot_detach_snapback" => {
                Ok(Self::TranscriptDotScrollDotAnomalyDotDetachSnapback)
            }
            "transcript_dot_scroll_dot_anomaly_dot_follow_drift" => {
                Ok(Self::TranscriptDotScrollDotAnomalyDotFollowDrift)
            }
            "transcript_dot_scroll_dot_anomaly_dot_prepend_jump_recovered" => {
                Ok(Self::TranscriptDotScrollDotAnomalyDotPrependJumpRecovered)
            }
            "transcript_dot_scroll_dot_anomaly_dot_render_pause_stuck" => {
                Ok(Self::TranscriptDotScrollDotAnomalyDotRenderPauseStuck)
            }
            "transcript_dot_scroll_dot_anomaly_dot_restore_timeout" => {
                Ok(Self::TranscriptDotScrollDotAnomalyDotRestoreTimeout)
            }
            "transcript_dot_scroll_dot_anomaly_dot_scrollback_failed" => {
                Ok(Self::TranscriptDotScrollDotAnomalyDotScrollbackFailed)
            }
            "transcript_dot_scroll_dot_anomaly_dot_stalled_swipe" => {
                Ok(Self::TranscriptDotScrollDotAnomalyDotStalledSwipe)
            }
            "transcript_dot_scroll_dot_anomaly_dot_unexpected_jump" => {
                Ok(Self::TranscriptDotScrollDotAnomalyDotUnexpectedJump)
            }
            "transcript_dot_scroll_dot_follow" => Ok(Self::TranscriptDotScrollDotFollow),
            "transcript_dot_scroll_dot_gesture" => Ok(Self::TranscriptDotScrollDotGesture),
            "transcript_dot_scroll_dot_gesture_start" => {
                Ok(Self::TranscriptDotScrollDotGestureStart)
            }
            "transcript_dot_scroll_dot_live_window" => Ok(Self::TranscriptDotScrollDotLiveWindow),
            "transcript_dot_scroll_dot_scrollback" => Ok(Self::TranscriptDotScrollDotScrollback),
            "transcript_dot_scroll_dot_viewport_restore" => {
                Ok(Self::TranscriptDotScrollDotViewportRestore)
            }
            "transcript_dot_viewport_restore_dot_offset_fallback" => {
                Ok(Self::TranscriptDotViewportRestoreDotOffsetFallback)
            }
            "transcript_dot_viewport_restore_dot_timeout" => {
                Ok(Self::TranscriptDotViewportRestoreDotTimeout)
            }
            _ => Err(format!("expected UiCode, got {:?}", value)),
        }
    }
}

pub type UiDigest = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UiFailure {
    pub index: UiIndex,
    pub ts_ms: Count,
    pub code: UiCode,
    pub level: UiLevel,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<UiDigest>,
}
impl<'de> serde::Deserialize<'de> for UiFailure {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            index: UiIndex,
            ts_ms: Count,
            code: UiCode,
            level: UiLevel,
            #[serde(default, deserialize_with = "present")]
            trace_id: Option<UiDigest>,
        }
        let wire: Wire = object(d)?;
        if !(0..=63).contains(&wire.index) {
            return Err(serde::de::Error::custom(format!(
                "UiFailure.index: expected 0..=63, got {:?}",
                wire.index
            )));
        }
        if !(0..=9007199254740991).contains(&wire.ts_ms) {
            return Err(serde::de::Error::custom(format!(
                "UiFailure.ts_ms: expected 0..=9007199254740991, got {:?}",
                wire.ts_ms
            )));
        }

        for value in wire.trace_id.as_slice() {
            if value.len() > 64
                || !value.starts_with(|c: char| "0123456789abcdef".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "0123456789abcdef".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "UiFailure.trace_id: expected UiDigest token up to 64, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            index: wire.index,
            ts_ms: wire.ts_ms,
            code: wire.code,
            level: wire.level,
            trace_id: wire.trace_id,
        })
    }
}

pub type UiFailures = Vec<UiFailure>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UiHistory {
    pub items: UiRecords,
    pub truncated: Flag,
}
impl<'de> serde::Deserialize<'de> for UiHistory {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            items: UiRecords,
            truncated: Flag,
        }
        let wire: Wire = object(d)?;
        if wire.items.len() > 1024 {
            return Err(serde::de::Error::custom(format!(
                "UiHistory.items: expected length <= 1024, got {:?}",
                wire.items.len()
            )));
        }
        Ok(Self {
            items: wire.items,
            truncated: wire.truncated,
        })
    }
}

pub type UiIndex = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum UiLevel {
    #[serde(rename = "warning")]
    Warning,
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "critical")]
    Critical,
}
impl TryFrom<String> for UiLevel {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "warning" => Ok(Self::Warning),
            "error" => Ok(Self::Error),
            "critical" => Ok(Self::Critical),
            _ => Err(format!("expected UiLevel, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UiRecord {
    pub digest: UiDigest,
    pub surface: UiSurface,
    pub build: UiBuild,
    pub item: UiFailure,
}
impl<'de> serde::Deserialize<'de> for UiRecord {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            digest: UiDigest,
            surface: UiSurface,
            build: UiBuild,
            item: UiFailure,
        }
        let wire: Wire = object(d)?;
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
                "UiRecord.digest: expected UiDigest token up to 64, got {:?}",
                wire.digest
            )));
        }

        if wire.build.len() > 128
            || !wire.build.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:+-".contains(c)
            })
            || !wire.build.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:+-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "UiRecord.build: expected UiBuild token up to 128, got {:?}",
                wire.build
            )));
        }
        Ok(Self {
            digest: wire.digest,
            surface: wire.surface,
            build: wire.build,
            item: wire.item,
        })
    }
}

pub type UiRecords = Vec<UiRecord>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum UiSurface {
    #[serde(rename = "desktop")]
    Desktop,
    #[serde(rename = "mobile")]
    Mobile,
    #[serde(rename = "tablet")]
    Tablet,
    #[serde(rename = "other")]
    Other,
}
impl TryFrom<String> for UiSurface {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "desktop" => Ok(Self::Desktop),
            "mobile" => Ok(Self::Mobile),
            "tablet" => Ok(Self::Tablet),
            "other" => Ok(Self::Other),
            _ => Err(format!("expected UiSurface, got {:?}", value)),
        }
    }
}

pub type WaitingMachines = Vec<Id>;
