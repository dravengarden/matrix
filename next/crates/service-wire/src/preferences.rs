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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_tools: Option<Flag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_recall: Option<Flag>,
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
            #[serde(default, deserialize_with = "present")]
            memory_tools: Option<Flag>,
            #[serde(default, deserialize_with = "present")]
            memory_recall: Option<Flag>,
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
            memory_tools: wire.memory_tools,
            memory_recall: wire.memory_recall,
            provider: wire.provider,
            revision: wire.revision,
            settings: wire.settings,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BlockInput {
    pub id: Id,
    pub block_hash: Id,
    pub en_markdown: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sessions: Option<BlockSessions>,
}
impl<'de> serde::Deserialize<'de> for BlockInput {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            block_hash: Id,
            en_markdown: Source,
            #[serde(default, deserialize_with = "present")]
            sessions: Option<BlockSessions>,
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
                "BlockInput.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.block_hash.len() > 128
            || !wire.block_hash.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.block_hash.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "BlockInput.block_hash: expected Id token up to 128, got {:?}",
                wire.block_hash
            )));
        }
        if wire.en_markdown.chars().count() > 65536 {
            return Err(serde::de::Error::custom(format!(
                "BlockInput.en_markdown: expected length <= 65536, got {:?}",
                wire.en_markdown.chars().count()
            )));
        }
        if wire.en_markdown.trim().is_empty() {
            return Err(serde::de::Error::custom(format!(
                "BlockInput.en_markdown: expected nonblank text, got {:?}",
                wire.en_markdown.chars().count()
            )));
        }
        for value in wire.sessions.as_slice() {
            if value.len() > 16 {
                return Err(serde::de::Error::custom(format!(
                    "BlockInput.sessions: expected length <= 16, got {:?}",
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
                        "BlockInput.sessions[]: expected Id token up to 128, got {:?}",
                        item
                    )));
                }
            }
        }
        Ok(Self {
            id: wire.id,
            block_hash: wire.block_hash,
            en_markdown: wire.en_markdown,
            sessions: wire.sessions,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BlockReader {
    pub enabled: Flag,
    pub default_mode: Id,
    pub target_lang: Id,
    pub reasoning_effort: Id,
    pub model_name: Id,
}
impl<'de> serde::Deserialize<'de> for BlockReader {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            enabled: Flag,
            default_mode: Id,
            target_lang: Id,
            reasoning_effort: Id,
            model_name: Id,
        }
        let wire: Wire = object(d)?;

        if wire.default_mode.len() > 128
            || !wire.default_mode.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.default_mode.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "BlockReader.default_mode: expected Id token up to 128, got {:?}",
                wire.default_mode
            )));
        }
        if wire.target_lang.len() > 128
            || !wire.target_lang.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.target_lang.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "BlockReader.target_lang: expected Id token up to 128, got {:?}",
                wire.target_lang
            )));
        }
        if wire.reasoning_effort.len() > 128
            || !wire.reasoning_effort.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.reasoning_effort.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "BlockReader.reasoning_effort: expected Id token up to 128, got {:?}",
                wire.reasoning_effort
            )));
        }
        if wire.model_name.len() > 128
            || !wire.model_name.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.model_name.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "BlockReader.model_name: expected Id token up to 128, got {:?}",
                wire.model_name
            )));
        }
        Ok(Self {
            enabled: wire.enabled,
            default_mode: wire.default_mode,
            target_lang: wire.target_lang,
            reasoning_effort: wire.reasoning_effort,
            model_name: wire.model_name,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BlockReaderView {
    pub account_id: Id,
    pub account_label: Description,
    pub account_available: Flag,
    pub dataset: Id,
    pub revision: Count,
    pub values: BlockReader,
    pub route_hash: Id,
    pub daily_tokens_used: Count,
    pub daily_token_budget: Count,
    pub total_rows: Count,
    pub total_bytes: Count,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted_rows: Option<Count>,
}
impl<'de> serde::Deserialize<'de> for BlockReaderView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            account_id: Id,
            account_label: Description,
            account_available: Flag,
            dataset: Id,
            revision: Count,
            values: BlockReader,
            route_hash: Id,
            daily_tokens_used: Count,
            daily_token_budget: Count,
            total_rows: Count,
            total_bytes: Count,
            #[serde(default, deserialize_with = "present")]
            deleted_rows: Option<Count>,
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
                "BlockReaderView.account_id: expected Id token up to 128, got {:?}",
                wire.account_id
            )));
        }
        if wire.account_label.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "BlockReaderView.account_label: expected length <= 256, got {:?}",
                wire.account_label.chars().count()
            )));
        }

        if wire.dataset.len() > 128
            || !wire.dataset.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.dataset.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "BlockReaderView.dataset: expected Id token up to 128, got {:?}",
                wire.dataset
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "BlockReaderView.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }

        if wire.route_hash.len() > 128
            || !wire.route_hash.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.route_hash.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "BlockReaderView.route_hash: expected Id token up to 128, got {:?}",
                wire.route_hash
            )));
        }
        if !(0..=9007199254740991).contains(&wire.daily_tokens_used) {
            return Err(serde::de::Error::custom(format!(
                "BlockReaderView.daily_tokens_used: expected 0..=9007199254740991, got {:?}",
                wire.daily_tokens_used
            )));
        }
        if !(0..=9007199254740991).contains(&wire.daily_token_budget) {
            return Err(serde::de::Error::custom(format!(
                "BlockReaderView.daily_token_budget: expected 0..=9007199254740991, got {:?}",
                wire.daily_token_budget
            )));
        }
        if !(0..=9007199254740991).contains(&wire.total_rows) {
            return Err(serde::de::Error::custom(format!(
                "BlockReaderView.total_rows: expected 0..=9007199254740991, got {:?}",
                wire.total_rows
            )));
        }
        if !(0..=9007199254740991).contains(&wire.total_bytes) {
            return Err(serde::de::Error::custom(format!(
                "BlockReaderView.total_bytes: expected 0..=9007199254740991, got {:?}",
                wire.total_bytes
            )));
        }
        for value in wire.deleted_rows.as_slice() {
            if !(0..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "BlockReaderView.deleted_rows: expected 0..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            account_id: wire.account_id,
            account_label: wire.account_label,
            account_available: wire.account_available,
            dataset: wire.dataset,
            revision: wire.revision,
            values: wire.values,
            route_hash: wire.route_hash,
            daily_tokens_used: wire.daily_tokens_used,
            daily_token_budget: wire.daily_token_budget,
            total_rows: wire.total_rows,
            total_bytes: wire.total_bytes,
            deleted_rows: wire.deleted_rows,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BlockReaderWrite {
    pub dataset: Id,
    pub operation: Id,
    pub expected_revision: Count,
    pub values: BlockReader,
}
impl<'de> serde::Deserialize<'de> for BlockReaderWrite {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            dataset: Id,
            operation: Id,
            expected_revision: Count,
            values: BlockReader,
        }
        let wire: Wire = object(d)?;
        if wire.dataset.len() > 128
            || !wire.dataset.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.dataset.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "BlockReaderWrite.dataset: expected Id token up to 128, got {:?}",
                wire.dataset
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
                "BlockReaderWrite.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if !(0..=9007199254740991).contains(&wire.expected_revision) {
            return Err(serde::de::Error::custom(format!(
                "BlockReaderWrite.expected_revision: expected 0..=9007199254740991, got {:?}",
                wire.expected_revision
            )));
        }
        Ok(Self {
            dataset: wire.dataset,
            operation: wire.operation,
            expected_revision: wire.expected_revision,
            values: wire.values,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BlockResult {
    pub id: Id,
    pub block_hash: Id,
    pub status: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translated_md: Option<Source>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unverified_reason: Option<Description>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<Id>,
}
impl<'de> serde::Deserialize<'de> for BlockResult {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            block_hash: Id,
            status: Id,
            #[serde(default, deserialize_with = "present")]
            translated_md: Option<Source>,
            #[serde(default, deserialize_with = "present")]
            unverified_reason: Option<Description>,
            #[serde(default, deserialize_with = "present")]
            failure_code: Option<Id>,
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
                "BlockResult.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.block_hash.len() > 128
            || !wire.block_hash.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.block_hash.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "BlockResult.block_hash: expected Id token up to 128, got {:?}",
                wire.block_hash
            )));
        }
        if wire.status.len() > 128
            || !wire.status.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.status.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "BlockResult.status: expected Id token up to 128, got {:?}",
                wire.status
            )));
        }
        for value in wire.translated_md.as_slice() {
            if value.chars().count() > 65536 {
                return Err(serde::de::Error::custom(format!(
                    "BlockResult.translated_md: expected length <= 65536, got {:?}",
                    value.chars().count()
                )));
            }
            if value.trim().is_empty() {
                return Err(serde::de::Error::custom(format!(
                    "BlockResult.translated_md: expected nonblank text, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.unverified_reason.as_slice() {
            if value.chars().count() > 256 {
                return Err(serde::de::Error::custom(format!(
                    "BlockResult.unverified_reason: expected length <= 256, got {:?}",
                    value.chars().count()
                )));
            }
        }
        for value in wire.failure_code.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "BlockResult.failure_code: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            id: wire.id,
            block_hash: wire.block_hash,
            status: wire.status,
            translated_md: wire.translated_md,
            unverified_reason: wire.unverified_reason,
            failure_code: wire.failure_code,
        })
    }
}

pub type BlockResults = Vec<BlockResult>;

pub type BlockSessions = Vec<Id>;

pub type Budget = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CallDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codex_preset: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antigravity_preset: Option<Id>,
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
            #[serde(default, deserialize_with = "present")]
            codex_preset: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            antigravity_preset: Option<Id>,
            enabled: Flag,
            targets: Providers,
            preferred: Id,
            concurrent: Count,
            per_turn: Count,
        }
        let wire: Wire = object(d)?;
        for value in wire.codex_preset.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallDefaults.codex_preset: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.antigravity_preset.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CallDefaults.antigravity_preset: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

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
            codex_preset: wire.codex_preset,
            antigravity_preset: wire.antigravity_preset,
            enabled: wire.enabled,
            targets: wire.targets,
            preferred: wire.preferred,
            concurrent: wire.concurrent,
            per_turn: wire.per_turn,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Candidate {
    pub provider: Id,
    pub family: Id,
    pub effort: EffortName,
}
impl<'de> serde::Deserialize<'de> for Candidate {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            provider: Id,
            family: Id,
            effort: EffortName,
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
                "Candidate.provider: expected Id token up to 128, got {:?}",
                wire.provider
            )));
        }
        if wire.family.len() > 128
            || !wire.family.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.family.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Candidate.family: expected Id token up to 128, got {:?}",
                wire.family
            )));
        }
        if wire.effort.chars().count() > 16 {
            return Err(serde::de::Error::custom(format!(
                "Candidate.effort: expected length <= 16, got {:?}",
                wire.effort.chars().count()
            )));
        }
        Ok(Self {
            provider: wire.provider,
            family: wire.family,
            effort: wire.effort,
        })
    }
}

pub type Candidates = Vec<Candidate>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CodexDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_recall: Option<Flag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_search: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<Flag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal_token_budget: Option<Budget>,
}
impl<'de> serde::Deserialize<'de> for CodexDefaults {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            memory_recall: Option<Flag>,
            #[serde(default, deserialize_with = "present")]
            web_search: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            fast_mode: Option<Flag>,
            #[serde(default, deserialize_with = "present")]
            service_tier: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            goal_token_budget: Option<Budget>,
        }
        let wire: Wire = object(d)?;

        for value in wire.web_search.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CodexDefaults.web_search: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

        for value in wire.service_tier.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "CodexDefaults.service_tier: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.goal_token_budget.as_slice() {
            if !(1..=9007199254740991).contains(value) {
                return Err(serde::de::Error::custom(format!(
                    "CodexDefaults.goal_token_budget: expected 1..=9007199254740991, got {:?}",
                    value
                )));
            }
        }
        Ok(Self {
            memory_recall: wire.memory_recall,
            web_search: wire.web_search,
            fast_mode: wire.fast_mode,
            service_tier: wire.service_tier,
            goal_token_budget: wire.goal_token_budget,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Configs {
    pub review: Review,
    pub delegation: Delegation,
}
impl<'de> serde::Deserialize<'de> for Configs {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            review: Review,
            delegation: Delegation,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            review: wire.review,
            delegation: wire.delegation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Conserve {
    pub routine: Candidates,
}
impl<'de> serde::Deserialize<'de> for Conserve {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            routine: Candidates,
        }
        let wire: Wire = object(d)?;
        if wire.routine.len() > 6 {
            return Err(serde::de::Error::custom(format!(
                "Conserve.routine: expected length <= 6, got {:?}",
                wire.routine.len()
            )));
        }
        Ok(Self {
            routine: wire.routine,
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Delegation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codex: Option<CodexDefaults>,
    pub executors: Executors,
    pub explicit_only: Candidates,
    pub keep_in_planner: Slugs,
    pub quota_min_remaining_percent: Percent,
    pub default_max_parallel: Parallel,
    pub availability_fallback: Id,
    pub post_delivery_review: Id,
}
impl<'de> serde::Deserialize<'de> for Delegation {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            codex: Option<CodexDefaults>,
            executors: Executors,
            explicit_only: Candidates,
            keep_in_planner: Slugs,
            quota_min_remaining_percent: Percent,
            default_max_parallel: Parallel,
            availability_fallback: Id,
            post_delivery_review: Id,
        }
        let wire: Wire = object(d)?;

        if wire.explicit_only.len() > 6 {
            return Err(serde::de::Error::custom(format!(
                "Delegation.explicit_only: expected length <= 6, got {:?}",
                wire.explicit_only.len()
            )));
        }
        if wire.keep_in_planner.len() > 12 {
            return Err(serde::de::Error::custom(format!(
                "Delegation.keep_in_planner: expected length <= 12, got {:?}",
                wire.keep_in_planner.len()
            )));
        }
        for item in &wire.keep_in_planner {
            if item.len() > 36
                || !item.starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz0123456789_-".contains(c))
                || !item
                    .chars()
                    .skip(1)
                    .all(|c| "abcdefghijklmnopqrstuvwxyz0123456789_-".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Delegation.keep_in_planner[]: expected Slug token up to 36, got {:?}",
                    item
                )));
            }
        }
        if !(0..=100).contains(&wire.quota_min_remaining_percent) {
            return Err(serde::de::Error::custom(format!(
                "Delegation.quota_min_remaining_percent: expected 0..=100, got {:?}",
                wire.quota_min_remaining_percent
            )));
        }
        if !(1..=12).contains(&wire.default_max_parallel) {
            return Err(serde::de::Error::custom(format!(
                "Delegation.default_max_parallel: expected 1..=12, got {:?}",
                wire.default_max_parallel
            )));
        }
        if wire.availability_fallback.len() > 128
            || !wire.availability_fallback.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.availability_fallback.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Delegation.availability_fallback: expected Id token up to 128, got {:?}",
                wire.availability_fallback
            )));
        }
        if wire.post_delivery_review.len() > 128
            || !wire.post_delivery_review.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.post_delivery_review.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Delegation.post_delivery_review: expected Id token up to 128, got {:?}",
                wire.post_delivery_review
            )));
        }
        Ok(Self {
            codex: wire.codex,
            executors: wire.executors,
            explicit_only: wire.explicit_only,
            keep_in_planner: wire.keep_in_planner,
            quota_min_remaining_percent: wire.quota_min_remaining_percent,
            default_max_parallel: wire.default_max_parallel,
            availability_fallback: wire.availability_fallback,
            post_delivery_review: wire.post_delivery_review,
        })
    }
}

pub type Description = String;

pub type Digest = String;

pub type Directory = Vec<Skill>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DocumentReply {
    pub provider_model: Description,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degraded_reason: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degraded_message: Option<Description>,
    pub results: BlockResults,
}
impl<'de> serde::Deserialize<'de> for DocumentReply {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            provider_model: Description,
            #[serde(default, deserialize_with = "present")]
            degraded_reason: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            degraded_message: Option<Description>,
            results: BlockResults,
        }
        let wire: Wire = object(d)?;
        if wire.provider_model.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "DocumentReply.provider_model: expected length <= 256, got {:?}",
                wire.provider_model.chars().count()
            )));
        }
        for value in wire.degraded_reason.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "DocumentReply.degraded_reason: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.degraded_message.as_slice() {
            if value.chars().count() > 256 {
                return Err(serde::de::Error::custom(format!(
                    "DocumentReply.degraded_message: expected length <= 256, got {:?}",
                    value.chars().count()
                )));
            }
        }
        if wire.results.len() > 512 {
            return Err(serde::de::Error::custom(format!(
                "DocumentReply.results: expected length <= 512, got {:?}",
                wire.results.len()
            )));
        }
        Ok(Self {
            provider_model: wire.provider_model,
            degraded_reason: wire.degraded_reason,
            degraded_message: wire.degraded_message,
            results: wire.results,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Documents {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<Id>,
    pub target_lang: Id,
    pub blocks: SourceBlocks,
}
impl<'de> serde::Deserialize<'de> for Documents {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            retry: Option<Id>,
            target_lang: Id,
            blocks: SourceBlocks,
        }
        let wire: Wire = object(d)?;
        for value in wire.retry.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Documents.retry: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        if wire.target_lang.len() > 128
            || !wire.target_lang.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.target_lang.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Documents.target_lang: expected Id token up to 128, got {:?}",
                wire.target_lang
            )));
        }
        if wire.blocks.len() > 512 {
            return Err(serde::de::Error::custom(format!(
                "Documents.blocks: expected length <= 512, got {:?}",
                wire.blocks.len()
            )));
        }
        Ok(Self {
            retry: wire.retry,
            target_lang: wire.target_lang,
            blocks: wire.blocks,
        })
    }
}

pub type EffortName = String;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Executors {
    pub simple: Candidates,
    pub standard: Candidates,
    pub complex: Candidates,
}
impl<'de> serde::Deserialize<'de> for Executors {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            simple: Candidates,
            standard: Candidates,
            complex: Candidates,
        }
        let wire: Wire = object(d)?;
        if wire.simple.len() > 6 {
            return Err(serde::de::Error::custom(format!(
                "Executors.simple: expected length <= 6, got {:?}",
                wire.simple.len()
            )));
        }
        if wire.standard.len() > 6 {
            return Err(serde::de::Error::custom(format!(
                "Executors.standard: expected length <= 6, got {:?}",
                wire.standard.len()
            )));
        }
        if wire.complex.len() > 6 {
            return Err(serde::de::Error::custom(format!(
                "Executors.complex: expected length <= 6, got {:?}",
                wire.complex.len()
            )));
        }
        Ok(Self {
            simple: wire.simple,
            standard: wire.standard,
            complex: wire.complex,
        })
    }
}

pub type Flag = bool;

pub type Id = String;

pub type Indexes = Vec<Count>;

pub type Markdown = String;

pub type Original = String;

pub type Parallel = u64;

pub type Percent = u64;

pub type Place = String;

pub type Policies = Vec<AgentPolicy>;

pub type Providers = Vec<Id>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Reader {
    pub enabled: Flag,
    pub default_mode: Id,
}
impl<'de> serde::Deserialize<'de> for Reader {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            enabled: Flag,
            default_mode: Id,
        }
        let wire: Wire = object(d)?;

        if wire.default_mode.len() > 128
            || !wire.default_mode.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.default_mode.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Reader.default_mode: expected Id token up to 128, got {:?}",
                wire.default_mode
            )));
        }
        Ok(Self {
            enabled: wire.enabled,
            default_mode: wire.default_mode,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReaderAgain {
    pub units: Indexes,
}
impl<'de> serde::Deserialize<'de> for ReaderAgain {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            units: Indexes,
        }
        let wire: Wire = object(d)?;
        if wire.units.len() > 1000 {
            return Err(serde::de::Error::custom(format!(
                "ReaderAgain.units: expected length <= 1000, got {:?}",
                wire.units.len()
            )));
        }
        for item in &wire.units {
            if !(0..=9007199254740991).contains(item) {
                return Err(serde::de::Error::custom(format!(
                    "ReaderAgain.units[]: expected 0..=9007199254740991, got {:?}",
                    item
                )));
            }
        }
        Ok(Self { units: wire.units })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReaderDocument {
    pub library: Place,
    pub path: Place,
    pub lineage: Id,
    pub revision: Count,
    pub source: Original,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontmatter: Option<Flag>,
    pub mode: Id,
    pub focus: ReaderFocus,
}
impl<'de> serde::Deserialize<'de> for ReaderDocument {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            library: Place,
            path: Place,
            lineage: Id,
            revision: Count,
            source: Original,
            #[serde(default, deserialize_with = "present")]
            frontmatter: Option<Flag>,
            mode: Id,
            focus: ReaderFocus,
        }
        let wire: Wire = object(d)?;
        if wire.library.chars().count() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "ReaderDocument.library: expected length <= 4096, got {:?}",
                wire.library.chars().count()
            )));
        }
        if wire.path.chars().count() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "ReaderDocument.path: expected length <= 4096, got {:?}",
                wire.path.chars().count()
            )));
        }
        if wire.lineage.len() > 128
            || !wire.lineage.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.lineage.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReaderDocument.lineage: expected Id token up to 128, got {:?}",
                wire.lineage
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "ReaderDocument.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }
        if wire.source.chars().count() > 1048576 {
            return Err(serde::de::Error::custom(format!(
                "ReaderDocument.source: expected length <= 1048576, got {:?}",
                wire.source.chars().count()
            )));
        }

        if wire.mode.len() > 128
            || !wire.mode.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.mode.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReaderDocument.mode: expected Id token up to 128, got {:?}",
                wire.mode
            )));
        }
        Ok(Self {
            library: wire.library,
            path: wire.path,
            lineage: wire.lineage,
            revision: wire.revision,
            source: wire.source,
            frontmatter: wire.frontmatter,
            mode: wire.mode,
            focus: wire.focus,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReaderFocus {
    pub reader: Id,
    pub seq: Count,
    pub visible: Indexes,
    pub nearby: Indexes,
}
impl<'de> serde::Deserialize<'de> for ReaderFocus {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            reader: Id,
            seq: Count,
            visible: Indexes,
            nearby: Indexes,
        }
        let wire: Wire = object(d)?;
        if wire.reader.len() > 128
            || !wire.reader.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.reader.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReaderFocus.reader: expected Id token up to 128, got {:?}",
                wire.reader
            )));
        }
        if !(0..=9007199254740991).contains(&wire.seq) {
            return Err(serde::de::Error::custom(format!(
                "ReaderFocus.seq: expected 0..=9007199254740991, got {:?}",
                wire.seq
            )));
        }
        if wire.visible.len() > 1000 {
            return Err(serde::de::Error::custom(format!(
                "ReaderFocus.visible: expected length <= 1000, got {:?}",
                wire.visible.len()
            )));
        }
        for item in &wire.visible {
            if !(0..=9007199254740991).contains(item) {
                return Err(serde::de::Error::custom(format!(
                    "ReaderFocus.visible[]: expected 0..=9007199254740991, got {:?}",
                    item
                )));
            }
        }
        if wire.nearby.len() > 1000 {
            return Err(serde::de::Error::custom(format!(
                "ReaderFocus.nearby: expected length <= 1000, got {:?}",
                wire.nearby.len()
            )));
        }
        for item in &wire.nearby {
            if !(0..=9007199254740991).contains(item) {
                return Err(serde::de::Error::custom(format!(
                    "ReaderFocus.nearby[]: expected 0..=9007199254740991, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            reader: wire.reader,
            seq: wire.seq,
            visible: wire.visible,
            nearby: wire.nearby,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReaderUsage {
    pub destination: Id,
    pub model_name: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<Id>,
    pub day_micros: Count,
    pub day_limit_micros: Count,
    pub month_micros: Count,
    pub month_limit_micros: Count,
}
impl<'de> serde::Deserialize<'de> for ReaderUsage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            destination: Id,
            model_name: Id,
            #[serde(default, deserialize_with = "present")]
            stopped: Option<Id>,
            day_micros: Count,
            day_limit_micros: Count,
            month_micros: Count,
            month_limit_micros: Count,
        }
        let wire: Wire = object(d)?;
        if wire.destination.len() > 128
            || !wire.destination.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.destination.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReaderUsage.destination: expected Id token up to 128, got {:?}",
                wire.destination
            )));
        }
        if wire.model_name.len() > 128
            || !wire.model_name.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.model_name.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReaderUsage.model_name: expected Id token up to 128, got {:?}",
                wire.model_name
            )));
        }
        for value in wire.stopped.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "ReaderUsage.stopped: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        if !(0..=9007199254740991).contains(&wire.day_micros) {
            return Err(serde::de::Error::custom(format!(
                "ReaderUsage.day_micros: expected 0..=9007199254740991, got {:?}",
                wire.day_micros
            )));
        }
        if !(0..=9007199254740991).contains(&wire.day_limit_micros) {
            return Err(serde::de::Error::custom(format!(
                "ReaderUsage.day_limit_micros: expected 0..=9007199254740991, got {:?}",
                wire.day_limit_micros
            )));
        }
        if !(0..=9007199254740991).contains(&wire.month_micros) {
            return Err(serde::de::Error::custom(format!(
                "ReaderUsage.month_micros: expected 0..=9007199254740991, got {:?}",
                wire.month_micros
            )));
        }
        if !(0..=9007199254740991).contains(&wire.month_limit_micros) {
            return Err(serde::de::Error::custom(format!(
                "ReaderUsage.month_limit_micros: expected 0..=9007199254740991, got {:?}",
                wire.month_limit_micros
            )));
        }
        Ok(Self {
            destination: wire.destination,
            model_name: wire.model_name,
            stopped: wire.stopped,
            day_micros: wire.day_micros,
            day_limit_micros: wire.day_limit_micros,
            month_micros: wire.month_micros,
            month_limit_micros: wire.month_limit_micros,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReaderView {
    pub dataset: Id,
    pub revision: Count,
    pub values: Reader,
    pub destination: Id,
}
impl<'de> serde::Deserialize<'de> for ReaderView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            dataset: Id,
            revision: Count,
            values: Reader,
            destination: Id,
        }
        let wire: Wire = object(d)?;
        if wire.dataset.len() > 128
            || !wire.dataset.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.dataset.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReaderView.dataset: expected Id token up to 128, got {:?}",
                wire.dataset
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "ReaderView.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }

        if wire.destination.len() > 128
            || !wire.destination.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.destination.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReaderView.destination: expected Id token up to 128, got {:?}",
                wire.destination
            )));
        }
        Ok(Self {
            dataset: wire.dataset,
            revision: wire.revision,
            values: wire.values,
            destination: wire.destination,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReaderWrite {
    pub dataset: Id,
    pub operation: Id,
    pub expected_revision: Count,
    pub values: Reader,
}
impl<'de> serde::Deserialize<'de> for ReaderWrite {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            dataset: Id,
            operation: Id,
            expected_revision: Count,
            values: Reader,
        }
        let wire: Wire = object(d)?;
        if wire.dataset.len() > 128
            || !wire.dataset.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.dataset.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "ReaderWrite.dataset: expected Id token up to 128, got {:?}",
                wire.dataset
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
                "ReaderWrite.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if !(0..=9007199254740991).contains(&wire.expected_revision) {
            return Err(serde::de::Error::custom(format!(
                "ReaderWrite.expected_revision: expected 0..=9007199254740991, got {:?}",
                wire.expected_revision
            )));
        }
        Ok(Self {
            dataset: wire.dataset,
            operation: wire.operation,
            expected_revision: wire.expected_revision,
            values: wire.values,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Review {
    pub tiers: Tiers,
    pub quota_conserve_threshold_percent: Percent,
    pub quota_conserve_tiers: Conserve,
    pub avoid_same_family: Flag,
    pub explicit_only: Candidates,
    pub availability_fallback_order: Providers,
    pub rounds: Rounds,
    pub default_skip_categories: Slugs,
    pub default_high_risk_areas: Slugs,
}
impl<'de> serde::Deserialize<'de> for Review {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            tiers: Tiers,
            quota_conserve_threshold_percent: Percent,
            quota_conserve_tiers: Conserve,
            avoid_same_family: Flag,
            explicit_only: Candidates,
            availability_fallback_order: Providers,
            rounds: Rounds,
            default_skip_categories: Slugs,
            default_high_risk_areas: Slugs,
        }
        let wire: Wire = object(d)?;

        if !(0..=100).contains(&wire.quota_conserve_threshold_percent) {
            return Err(serde::de::Error::custom(format!(
                "Review.quota_conserve_threshold_percent: expected 0..=100, got {:?}",
                wire.quota_conserve_threshold_percent
            )));
        }

        if wire.explicit_only.len() > 6 {
            return Err(serde::de::Error::custom(format!(
                "Review.explicit_only: expected length <= 6, got {:?}",
                wire.explicit_only.len()
            )));
        }
        if wire.availability_fallback_order.len() > 2 {
            return Err(serde::de::Error::custom(format!(
                "Review.availability_fallback_order: expected length <= 2, got {:?}",
                wire.availability_fallback_order.len()
            )));
        }
        for item in &wire.availability_fallback_order {
            if item.len() > 128
                || !item.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !item.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "Review.availability_fallback_order[]: expected Id token up to 128, got {:?}",
                    item
                )));
            }
        }

        if wire.default_skip_categories.len() > 12 {
            return Err(serde::de::Error::custom(format!(
                "Review.default_skip_categories: expected length <= 12, got {:?}",
                wire.default_skip_categories.len()
            )));
        }
        for item in &wire.default_skip_categories {
            if item.len() > 36
                || !item.starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz0123456789_-".contains(c))
                || !item
                    .chars()
                    .skip(1)
                    .all(|c| "abcdefghijklmnopqrstuvwxyz0123456789_-".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Review.default_skip_categories[]: expected Slug token up to 36, got {:?}",
                    item
                )));
            }
        }
        if wire.default_high_risk_areas.len() > 12 {
            return Err(serde::de::Error::custom(format!(
                "Review.default_high_risk_areas: expected length <= 12, got {:?}",
                wire.default_high_risk_areas.len()
            )));
        }
        for item in &wire.default_high_risk_areas {
            if item.len() > 36
                || !item.starts_with(|c: char| "abcdefghijklmnopqrstuvwxyz0123456789_-".contains(c))
                || !item
                    .chars()
                    .skip(1)
                    .all(|c| "abcdefghijklmnopqrstuvwxyz0123456789_-".contains(c))
            {
                return Err(serde::de::Error::custom(format!(
                    "Review.default_high_risk_areas[]: expected Slug token up to 36, got {:?}",
                    item
                )));
            }
        }
        Ok(Self {
            tiers: wire.tiers,
            quota_conserve_threshold_percent: wire.quota_conserve_threshold_percent,
            quota_conserve_tiers: wire.quota_conserve_tiers,
            avoid_same_family: wire.avoid_same_family,
            explicit_only: wire.explicit_only,
            availability_fallback_order: wire.availability_fallback_order,
            rounds: wire.rounds,
            default_skip_categories: wire.default_skip_categories,
            default_high_risk_areas: wire.default_high_risk_areas,
        })
    }
}

pub type RoundLimit = u64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Rounds {
    pub high_max: RoundLimit,
}
impl<'de> serde::Deserialize<'de> for Rounds {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            high_max: RoundLimit,
        }
        let wire: Wire = object(d)?;
        if !(1..=3).contains(&wire.high_max) {
            return Err(serde::de::Error::custom(format!(
                "Rounds.high_max: expected 1..=3, got {:?}",
                wire.high_max
            )));
        }
        Ok(Self {
            high_max: wire.high_max,
        })
    }
}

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
    pub codex_preset: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antigravity_preset: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_tools: Option<Flag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_recall: Option<Flag>,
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
            codex_preset: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            antigravity_preset: Option<Id>,
            #[serde(default, deserialize_with = "present")]
            memory_tools: Option<Flag>,
            #[serde(default, deserialize_with = "present")]
            memory_recall: Option<Flag>,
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
        for value in wire.codex_preset.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "SessionRules.codex_preset: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }
        for value in wire.antigravity_preset.as_slice() {
            if value.len() > 128
                || !value.starts_with(|c: char| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
                })
                || !value.chars().skip(1).all(|c| {
                    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
                })
            {
                return Err(serde::de::Error::custom(format!(
                    "SessionRules.antigravity_preset: expected Id token up to 128, got {:?}",
                    value
                )));
            }
        }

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
            codex_preset: wire.codex_preset,
            antigravity_preset: wire.antigravity_preset,
            memory_tools: wire.memory_tools,
            memory_recall: wire.memory_recall,
            enabled: wire.enabled,
            self_calls: wire.self_calls,
            targets: wire.targets,
            preferred: wire.preferred,
            per_turn: wire.per_turn,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Skill {
    pub id: Id,
    pub description: Description,
    pub config_group: Id,
    pub digest: Digest,
    pub skill_md: Markdown,
}
impl<'de> serde::Deserialize<'de> for Skill {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            id: Id,
            description: Description,
            config_group: Id,
            digest: Digest,
            skill_md: Markdown,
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
                "Skill.id: expected Id token up to 128, got {:?}",
                wire.id
            )));
        }
        if wire.description.chars().count() > 256 {
            return Err(serde::de::Error::custom(format!(
                "Skill.description: expected length <= 256, got {:?}",
                wire.description.chars().count()
            )));
        }
        if wire.config_group.len() > 128
            || !wire.config_group.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.config_group.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "Skill.config_group: expected Id token up to 128, got {:?}",
                wire.config_group
            )));
        }
        if wire.digest.chars().count() > 80 {
            return Err(serde::de::Error::custom(format!(
                "Skill.digest: expected length <= 80, got {:?}",
                wire.digest.chars().count()
            )));
        }
        if wire.skill_md.chars().count() > 4096 {
            return Err(serde::de::Error::custom(format!(
                "Skill.skill_md: expected length <= 4096, got {:?}",
                wire.skill_md.chars().count()
            )));
        }
        Ok(Self {
            id: wire.id,
            description: wire.description,
            config_group: wire.config_group,
            digest: wire.digest,
            skill_md: wire.skill_md,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SkillPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delegation: Option<Delegation>,
}
impl<'de> serde::Deserialize<'de> for SkillPatch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present")]
            review: Option<Review>,
            #[serde(default, deserialize_with = "present")]
            delegation: Option<Delegation>,
        }
        let wire: Wire = object(d)?;

        Ok(Self {
            review: wire.review,
            delegation: wire.delegation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SkillRead {
    pub dataset: Id,
    pub revision: Count,
    pub configs: Configs,
    pub defaults: Configs,
    pub skills: Directory,
}
impl<'de> serde::Deserialize<'de> for SkillRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            dataset: Id,
            revision: Count,
            configs: Configs,
            defaults: Configs,
            skills: Directory,
        }
        let wire: Wire = object(d)?;
        if wire.dataset.len() > 128
            || !wire.dataset.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.dataset.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SkillRead.dataset: expected Id token up to 128, got {:?}",
                wire.dataset
            )));
        }
        if !(0..=9007199254740991).contains(&wire.revision) {
            return Err(serde::de::Error::custom(format!(
                "SkillRead.revision: expected 0..=9007199254740991, got {:?}",
                wire.revision
            )));
        }

        if wire.skills.len() > 8 {
            return Err(serde::de::Error::custom(format!(
                "SkillRead.skills: expected length <= 8, got {:?}",
                wire.skills.len()
            )));
        }
        Ok(Self {
            dataset: wire.dataset,
            revision: wire.revision,
            configs: wire.configs,
            defaults: wire.defaults,
            skills: wire.skills,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SkillWrite {
    pub dataset: Id,
    pub operation: Id,
    pub expected_revision: Count,
    pub changes: SkillPatch,
}
impl<'de> serde::Deserialize<'de> for SkillWrite {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            dataset: Id,
            operation: Id,
            expected_revision: Count,
            changes: SkillPatch,
        }
        let wire: Wire = object(d)?;
        if wire.dataset.len() > 128
            || !wire.dataset.starts_with(|c: char| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".contains(c)
            })
            || !wire.dataset.chars().skip(1).all(|c| {
                "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".contains(c)
            })
        {
            return Err(serde::de::Error::custom(format!(
                "SkillWrite.dataset: expected Id token up to 128, got {:?}",
                wire.dataset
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
                "SkillWrite.operation: expected Id token up to 128, got {:?}",
                wire.operation
            )));
        }
        if !(0..=9007199254740991).contains(&wire.expected_revision) {
            return Err(serde::de::Error::custom(format!(
                "SkillWrite.expected_revision: expected 0..=9007199254740991, got {:?}",
                wire.expected_revision
            )));
        }
        Ok(Self {
            dataset: wire.dataset,
            operation: wire.operation,
            expected_revision: wire.expected_revision,
            changes: wire.changes,
        })
    }
}

pub type Slug = String;

pub type Slugs = Vec<Slug>;

pub type Source = String;

pub type SourceBlocks = Vec<BlockInput>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Tiers {
    pub routine: Candidates,
    pub high: Candidates,
    pub design: Candidates,
    pub analysis: Candidates,
}
impl<'de> serde::Deserialize<'de> for Tiers {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            routine: Candidates,
            high: Candidates,
            design: Candidates,
            analysis: Candidates,
        }
        let wire: Wire = object(d)?;
        if wire.routine.len() > 6 {
            return Err(serde::de::Error::custom(format!(
                "Tiers.routine: expected length <= 6, got {:?}",
                wire.routine.len()
            )));
        }
        if wire.high.len() > 6 {
            return Err(serde::de::Error::custom(format!(
                "Tiers.high: expected length <= 6, got {:?}",
                wire.high.len()
            )));
        }
        if wire.design.len() > 6 {
            return Err(serde::de::Error::custom(format!(
                "Tiers.design: expected length <= 6, got {:?}",
                wire.design.len()
            )));
        }
        if wire.analysis.len() > 6 {
            return Err(serde::de::Error::custom(format!(
                "Tiers.analysis: expected length <= 6, got {:?}",
                wire.analysis.len()
            )));
        }
        Ok(Self {
            routine: wire.routine,
            high: wire.high,
            design: wire.design,
            analysis: wire.analysis,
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
