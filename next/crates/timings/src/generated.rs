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
pub struct Action {
    pub tag: ActionTag,
    pub n: Count,
    pub at: Time,
    pub trace: Trace,
    pub name: ActionName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<Id>,
    pub ms: Ms,
    pub outcome: Word,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Word>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Word>,
    pub stages: Stages,
}
impl<'de> serde::Deserialize<'de> for Action {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ActionTag,
            n: Count,
            at: Time,
            trace: Trace,
            name: ActionName,
            #[serde(default, deserialize_with = "present")]
            session: Option<Id>,
            ms: Ms,
            outcome: Word,
            #[serde(default, deserialize_with = "present")]
            reason: Option<Word>,
            #[serde(default, deserialize_with = "present")]
            source: Option<Word>,
            stages: Stages,
        }
        let wire: Wire = object(d)?;

        if !(0..=1000000).contains(&wire.n) {
            return Err(serde::de::Error::custom(format!(
                "Action.n: expected 0..=1000000, got {:?}",
                wire.n
            )));
        }
        if !(0..=9007199254740991).contains(&wire.at) {
            return Err(serde::de::Error::custom(format!(
                "Action.at: expected 0..=9007199254740991, got {:?}",
                wire.at
            )));
        }
        if wire.trace.len() > 32
            || !wire
                .trace
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .trace
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Action.trace: expected Trace token up to 32, got {:?}",
                wire.trace
            )));
        }

        for value in wire.session.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Action.session: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        if !(0..=86400000).contains(&wire.ms) {
            return Err(serde::de::Error::custom(format!(
                "Action.ms: expected 0..=86400000, got {:?}",
                wire.ms
            )));
        }
        if wire.outcome.len() > 32
            || !wire
                .outcome
                .starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
            || !wire
                .outcome
                .chars()
                .skip(1)
                .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Action.outcome: expected Word token up to 32, got {:?}",
                wire.outcome
            )));
        }
        for value in wire.reason.as_slice() {
            if value.len() > 32
                || !value.starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Action.reason: expected Word token up to 32, got {:?}",
                    value
                )));
            }
        }
        for value in wire.source.as_slice() {
            if value.len() > 32
                || !value.starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Action.source: expected Word token up to 32, got {:?}",
                    value
                )));
            }
        }
        if wire.stages.len() > 16 {
            return Err(serde::de::Error::custom(format!(
                "Action.stages: expected length <= 16, got {:?}",
                wire.stages.len()
            )));
        }
        Ok(Self {
            tag: wire.tag,
            n: wire.n,
            at: wire.at,
            trace: wire.trace,
            name: wire.name,
            session: wire.session,
            ms: wire.ms,
            outcome: wire.outcome,
            reason: wire.reason,
            source: wire.source,
            stages: wire.stages,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ActionName {
    #[serde(rename = "app_open")]
    AppOpen,
    #[serde(rename = "line_open")]
    LineOpen,
    #[serde(rename = "session_switch")]
    SessionSwitch,
    #[serde(rename = "scrollback")]
    Scrollback,
}
impl TryFrom<String> for ActionName {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "app_open" => Ok(Self::AppOpen),
            "line_open" => Ok(Self::LineOpen),
            "session_switch" => Ok(Self::SessionSwitch),
            "scrollback" => Ok(Self::Scrollback),
            _ => Err(format!("expected ActionName, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ActionTag {
    #[serde(rename = "action")]
    Action,
}
impl TryFrom<String> for ActionTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "action" => Ok(Self::Action),
            _ => Err(format!("expected ActionTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Asked {
    pub tag: AskedTag,
    pub n: Count,
    pub at: Time,
    pub trace: Trace,
    pub span: Span,
    pub route: Route,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<Word>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waited: Option<Ms>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stalled: Option<Ms>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connecting: Option<Ms>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<Ms>,
    pub ms: Ms,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<Bytes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    pub outcome: Word,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Word>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purpose: Option<Word>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub way: Option<Word>,
}
impl<'de> serde::Deserialize<'de> for Asked {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: AskedTag,
            n: Count,
            at: Time,
            trace: Trace,
            span: Span,
            route: Route,
            #[serde(default, deserialize_with = "present")]
            kind: Option<Word>,
            #[serde(default, deserialize_with = "present")]
            session: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            operation: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            attempt: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            waited: Option<Ms>,
            #[serde(default, deserialize_with = "present")]
            stalled: Option<Ms>,
            #[serde(default, deserialize_with = "present")]
            connecting: Option<Ms>,
            #[serde(default, deserialize_with = "present")]
            first: Option<Ms>,
            ms: Ms,
            #[serde(default, deserialize_with = "present")]
            bytes: Option<Bytes>,
            #[serde(default, deserialize_with = "present")]
            status: Option<Status>,
            outcome: Word,
            #[serde(default, deserialize_with = "present")]
            reason: Option<Word>,
            #[serde(default, deserialize_with = "present")]
            purpose: Option<Word>,
            #[serde(default, deserialize_with = "present")]
            way: Option<Word>,
        }
        let wire: Wire = object(d)?;

        if !(0..=1000000).contains(&wire.n) {
            return Err(serde::de::Error::custom(format!(
                "Asked.n: expected 0..=1000000, got {:?}",
                wire.n
            )));
        }
        if !(0..=9007199254740991).contains(&wire.at) {
            return Err(serde::de::Error::custom(format!(
                "Asked.at: expected 0..=9007199254740991, got {:?}",
                wire.at
            )));
        }
        if wire.trace.len() > 32
            || !wire
                .trace
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .trace
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Asked.trace: expected Trace token up to 32, got {:?}",
                wire.trace
            )));
        }
        if wire.span.len() > 16
            || !wire
                .span
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .span
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Asked.span: expected Span token up to 16, got {:?}",
                wire.span
            )));
        }
        if wire.route.len() > 48
            || !wire
                .route
                .starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
            || !wire
                .route
                .chars()
                .skip(1)
                .all(|c| "abcdefghijklmnopqrstuvwxyz/-_".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Asked.route: expected Route token up to 48, got {:?}",
                wire.route
            )));
        }
        for value in wire.kind.as_slice() {
            if value.len() > 32
                || !value.starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Asked.kind: expected Word token up to 32, got {:?}",
                    value
                )));
            }
        }
        for value in wire.session.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Asked.session: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.operation.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Asked.operation: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.attempt.as_slice() {
            if !(0..=1000000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Asked.attempt: expected 0..=1000000, got {:?}",
                    value
                )));
            }
        }
        for value in wire.waited.as_slice() {
            if !(0..=86400000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Asked.waited: expected 0..=86400000, got {:?}",
                    value
                )));
            }
        }
        for value in wire.stalled.as_slice() {
            if !(0..=86400000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Asked.stalled: expected 0..=86400000, got {:?}",
                    value
                )));
            }
        }
        for value in wire.connecting.as_slice() {
            if !(0..=86400000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Asked.connecting: expected 0..=86400000, got {:?}",
                    value
                )));
            }
        }
        for value in wire.first.as_slice() {
            if !(0..=86400000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Asked.first: expected 0..=86400000, got {:?}",
                    value
                )));
            }
        }
        if !(0..=86400000).contains(&wire.ms) {
            return Err(serde::de::Error::custom(format!(
                "Asked.ms: expected 0..=86400000, got {:?}",
                wire.ms
            )));
        }
        for value in wire.bytes.as_slice() {
            if !(0..=1073741824).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Asked.bytes: expected 0..=1073741824, got {:?}",
                    value
                )));
            }
        }
        for value in wire.status.as_slice() {
            if !(100..=599).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Asked.status: expected 100..=599, got {:?}",
                    value
                )));
            }
        }
        if wire.outcome.len() > 32
            || !wire
                .outcome
                .starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
            || !wire
                .outcome
                .chars()
                .skip(1)
                .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Asked.outcome: expected Word token up to 32, got {:?}",
                wire.outcome
            )));
        }
        for value in wire.reason.as_slice() {
            if value.len() > 32
                || !value.starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Asked.reason: expected Word token up to 32, got {:?}",
                    value
                )));
            }
        }
        for value in wire.purpose.as_slice() {
            if value.len() > 32
                || !value.starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Asked.purpose: expected Word token up to 32, got {:?}",
                    value
                )));
            }
        }
        for value in wire.way.as_slice() {
            if value.len() > 32
                || !value.starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Asked.way: expected Word token up to 32, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            n: wire.n,
            at: wire.at,
            trace: wire.trace,
            span: wire.span,
            route: wire.route,
            kind: wire.kind,
            session: wire.session,
            operation: wire.operation,
            attempt: wire.attempt,
            waited: wire.waited,
            stalled: wire.stalled,
            connecting: wire.connecting,
            first: wire.first,
            ms: wire.ms,
            bytes: wire.bytes,
            status: wire.status,
            outcome: wire.outcome,
            reason: wire.reason,
            purpose: wire.purpose,
            way: wire.way,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum AskedTag {
    #[serde(rename = "asked")]
    Asked,
}
impl TryFrom<String> for AskedTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "asked" => Ok(Self::Asked),
            _ => Err(format!("expected AskedTag, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Batch {
    pub page: Span,
    pub sent: Time,
    pub build: Build,
    pub engine: Engine,
    pub platform: Platform,
    pub dropped: Count,
    pub events: Events,
}
impl<'de> serde::Deserialize<'de> for Batch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            page: Span,
            sent: Time,
            build: Build,
            engine: Engine,
            platform: Platform,
            dropped: Count,
            events: Events,
        }
        let wire: Wire = object(d)?;
        if wire.page.len() > 16
            || !wire
                .page
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .page
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Batch.page: expected Span token up to 16, got {:?}",
                wire.page
            )));
        }
        if !(0..=9007199254740991).contains(&wire.sent) {
            return Err(serde::de::Error::custom(format!(
                "Batch.sent: expected 0..=9007199254740991, got {:?}",
                wire.sent
            )));
        }
        if wire.build.len() > 64
            || !wire
                .build
                .starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz0123456789".contains(c))
            || !wire
                .build
                .chars()
                .skip(1)
                .all(|c| "abcdefghijklmnopqrstuvwxyz0123456789.-".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Batch.build: expected Build token up to 64, got {:?}",
                wire.build
            )));
        }

        if !(0..=1000000).contains(&wire.dropped) {
            return Err(serde::de::Error::custom(format!(
                "Batch.dropped: expected 0..=1000000, got {:?}",
                wire.dropped
            )));
        }
        if wire.events.len() > 64 {
            return Err(serde::de::Error::custom(format!(
                "Batch.events: expected length <= 64, got {:?}",
                wire.events.len()
            )));
        }
        Ok(Self {
            page: wire.page,
            sent: wire.sent,
            build: wire.build,
            engine: wire.engine,
            platform: wire.platform,
            dropped: wire.dropped,
            events: wire.events,
        })
    }
}

pub type Build = String;

pub type Bytes = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Change {
    pub tag: ChangeTag,
    pub n: Count,
    pub at: Time,
    pub trace: Trace,
    pub name: ChangeName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Word>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ms: Option<Ms>,
}
impl<'de> serde::Deserialize<'de> for Change {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: ChangeTag,
            n: Count,
            at: Time,
            trace: Trace,
            name: ChangeName,
            #[serde(default, deserialize_with = "present")]
            reason: Option<Word>,
            #[serde(default, deserialize_with = "present")]
            ms: Option<Ms>,
        }
        let wire: Wire = object(d)?;

        if !(0..=1000000).contains(&wire.n) {
            return Err(serde::de::Error::custom(format!(
                "Change.n: expected 0..=1000000, got {:?}",
                wire.n
            )));
        }
        if !(0..=9007199254740991).contains(&wire.at) {
            return Err(serde::de::Error::custom(format!(
                "Change.at: expected 0..=9007199254740991, got {:?}",
                wire.at
            )));
        }
        if wire.trace.len() > 32
            || !wire
                .trace
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .trace
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Change.trace: expected Trace token up to 32, got {:?}",
                wire.trace
            )));
        }

        for value in wire.reason.as_slice() {
            if value.len() > 32
                || !value.starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
                || !value
                    .chars()
                    .skip(1)
                    .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Change.reason: expected Word token up to 32, got {:?}",
                    value
                )));
            }
        }
        for value in wire.ms.as_slice() {
            if !(0..=86400000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Change.ms: expected 0..=86400000, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            n: wire.n,
            at: wire.at,
            trace: wire.trace,
            name: wire.name,
            reason: wire.reason,
            ms: wire.ms,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ChangeName {
    #[serde(rename = "line_closed")]
    LineClosed,
    #[serde(rename = "hidden")]
    Hidden,
    #[serde(rename = "shown")]
    Shown,
    #[serde(rename = "online")]
    Online,
    #[serde(rename = "offline")]
    Offline,
}
impl TryFrom<String> for ChangeName {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "line_closed" => Ok(Self::LineClosed),
            "hidden" => Ok(Self::Hidden),
            "shown" => Ok(Self::Shown),
            "online" => Ok(Self::Online),
            "offline" => Ok(Self::Offline),
            _ => Err(format!("expected ChangeName, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum ChangeTag {
    #[serde(rename = "change")]
    Change,
}
impl TryFrom<String> for ChangeTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "change" => Ok(Self::Change),
            _ => Err(format!("expected ChangeTag, got {:?}", value)),
        }
    }
}

pub type Code = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Contract {
    pub command: Batch,
}
impl<'de> serde::Deserialize<'de> for Contract {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            command: Batch,
        }
        let wire: Wire = object(d)?;
        Ok(Self {
            command: wire.command,
        })
    }
}

pub type Count = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Engine {
    #[serde(rename = "blink")]
    Blink,
    #[serde(rename = "webkit")]
    Webkit,
    #[serde(rename = "gecko")]
    Gecko,
    #[serde(rename = "other")]
    Other,
}
impl TryFrom<String> for Engine {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "blink" => Ok(Self::Blink),
            "webkit" => Ok(Self::Webkit),
            "gecko" => Ok(Self::Gecko),
            "other" => Ok(Self::Other),
            _ => Err(format!("expected Engine, got {:?}", value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Event {
    Asked(Asked),
    Action(Action),
    Change(Change),
    Fault(Fault),
    Smooth(Smooth),
}

pub type Events = Vec<Event>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Fault {
    pub tag: FaultTag,
    pub n: Count,
    pub at: Time,
    pub trace: Trace,
    pub code: Code,
    pub level: Word,
    pub count: Count,
}
impl<'de> serde::Deserialize<'de> for Fault {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: FaultTag,
            n: Count,
            at: Time,
            trace: Trace,
            code: Code,
            level: Word,
            count: Count,
        }
        let wire: Wire = object(d)?;

        if !(0..=1000000).contains(&wire.n) {
            return Err(serde::de::Error::custom(format!(
                "Fault.n: expected 0..=1000000, got {:?}",
                wire.n
            )));
        }
        if !(0..=9007199254740991).contains(&wire.at) {
            return Err(serde::de::Error::custom(format!(
                "Fault.at: expected 0..=9007199254740991, got {:?}",
                wire.at
            )));
        }
        if wire.trace.len() > 32
            || !wire
                .trace
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .trace
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Fault.trace: expected Trace token up to 32, got {:?}",
                wire.trace
            )));
        }
        if wire.code.len() > 64
            || !wire
                .code
                .starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
            || !wire
                .code
                .chars()
                .skip(1)
                .all(|c| "abcdefghijklmnopqrstuvwxyz0123456789_.".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Fault.code: expected Code token up to 64, got {:?}",
                wire.code
            )));
        }
        if wire.level.len() > 32
            || !wire
                .level
                .starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
            || !wire
                .level
                .chars()
                .skip(1)
                .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Fault.level: expected Word token up to 32, got {:?}",
                wire.level
            )));
        }
        if !(0..=1000000).contains(&wire.count) {
            return Err(serde::de::Error::custom(format!(
                "Fault.count: expected 0..=1000000, got {:?}",
                wire.count
            )));
        }
        Ok(Self {
            tag: wire.tag,
            n: wire.n,
            at: wire.at,
            trace: wire.trace,
            code: wire.code,
            level: wire.level,
            count: wire.count,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum FaultTag {
    #[serde(rename = "fault")]
    Fault,
}
impl TryFrom<String> for FaultTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "fault" => Ok(Self::Fault),
            _ => Err(format!("expected FaultTag, got {:?}", value)),
        }
    }
}

pub type Id = String;

pub type Ms = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Platform {
    #[serde(rename = "ios")]
    Ios,
    #[serde(rename = "macos")]
    Macos,
    #[serde(rename = "web")]
    Web,
}
impl TryFrom<String> for Platform {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "ios" => Ok(Self::Ios),
            "macos" => Ok(Self::Macos),
            "web" => Ok(Self::Web),
            _ => Err(format!("expected Platform, got {:?}", value)),
        }
    }
}

pub type Route = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Smooth {
    pub tag: SmoothTag,
    pub n: Count,
    pub at: Time,
    pub trace: Trace,
    pub during: Word,
    pub ms: Ms,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tasks: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<Ms>,
    pub worst: Ms,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frames: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late: Option<Count>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Ms>,
}
impl<'de> serde::Deserialize<'de> for Smooth {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tag: SmoothTag,
            n: Count,
            at: Time,
            trace: Trace,
            during: Word,
            ms: Ms,
            #[serde(default, deserialize_with = "present")]
            tasks: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            blocked: Option<Ms>,
            worst: Ms,
            #[serde(default, deserialize_with = "present")]
            frames: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            late: Option<Count>,
            #[serde(default, deserialize_with = "present")]
            input: Option<Ms>,
        }
        let wire: Wire = object(d)?;

        if !(0..=1000000).contains(&wire.n) {
            return Err(serde::de::Error::custom(format!(
                "Smooth.n: expected 0..=1000000, got {:?}",
                wire.n
            )));
        }
        if !(0..=9007199254740991).contains(&wire.at) {
            return Err(serde::de::Error::custom(format!(
                "Smooth.at: expected 0..=9007199254740991, got {:?}",
                wire.at
            )));
        }
        if wire.trace.len() > 32
            || !wire
                .trace
                .starts_with(|c: char| "0123456789abcdef".contains(c))
            || !wire
                .trace
                .chars()
                .skip(1)
                .all(|c| "0123456789abcdef".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Smooth.trace: expected Trace token up to 32, got {:?}",
                wire.trace
            )));
        }
        if wire.during.len() > 32
            || !wire
                .during
                .starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
            || !wire
                .during
                .chars()
                .skip(1)
                .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Smooth.during: expected Word token up to 32, got {:?}",
                wire.during
            )));
        }
        if !(0..=86400000).contains(&wire.ms) {
            return Err(serde::de::Error::custom(format!(
                "Smooth.ms: expected 0..=86400000, got {:?}",
                wire.ms
            )));
        }
        for value in wire.tasks.as_slice() {
            if !(0..=1000000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Smooth.tasks: expected 0..=1000000, got {:?}",
                    value
                )));
            }
        }
        for value in wire.blocked.as_slice() {
            if !(0..=86400000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Smooth.blocked: expected 0..=86400000, got {:?}",
                    value
                )));
            }
        }
        if !(0..=86400000).contains(&wire.worst) {
            return Err(serde::de::Error::custom(format!(
                "Smooth.worst: expected 0..=86400000, got {:?}",
                wire.worst
            )));
        }
        for value in wire.frames.as_slice() {
            if !(0..=1000000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Smooth.frames: expected 0..=1000000, got {:?}",
                    value
                )));
            }
        }
        for value in wire.late.as_slice() {
            if !(0..=1000000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Smooth.late: expected 0..=1000000, got {:?}",
                    value
                )));
            }
        }
        for value in wire.input.as_slice() {
            if !(0..=86400000).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "Smooth.input: expected 0..=86400000, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            tag: wire.tag,
            n: wire.n,
            at: wire.at,
            trace: wire.trace,
            during: wire.during,
            ms: wire.ms,
            tasks: wire.tasks,
            blocked: wire.blocked,
            worst: wire.worst,
            frames: wire.frames,
            late: wire.late,
            input: wire.input,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum SmoothTag {
    #[serde(rename = "smooth")]
    Smooth,
}
impl TryFrom<String> for SmoothTag {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        match value.as_str() {
            "smooth" => Ok(Self::Smooth),
            _ => Err(format!("expected SmoothTag, got {:?}", value)),
        }
    }
}

pub type Span = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Stage {
    pub name: Word,
    pub ms: Ms,
}
impl<'de> serde::Deserialize<'de> for Stage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            name: Word,
            ms: Ms,
        }
        let wire: Wire = object(d)?;
        if wire.name.len() > 32
            || !wire
                .name
                .starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz".contains(c))
            || !wire
                .name
                .chars()
                .skip(1)
                .all(|c| "abcdefghijklmnopqrstuvwxyz_".contains(c))
        {
            return Err(serde::de::Error::custom(format!(
                "Stage.name: expected Word token up to 32, got {:?}",
                wire.name
            )));
        }
        if !(0..=86400000).contains(&wire.ms) {
            return Err(serde::de::Error::custom(format!(
                "Stage.ms: expected 0..=86400000, got {:?}",
                wire.ms
            )));
        }
        Ok(Self {
            name: wire.name,
            ms: wire.ms,
        })
    }
}

pub type Stages = Vec<Stage>;

pub type Status = u64;

pub type Time = u64;

pub type Trace = String;

pub type Word = String;
