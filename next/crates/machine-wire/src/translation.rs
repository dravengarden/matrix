//! Refresh-free translation request from components/wire at 444e09200a.
use serde::{Deserialize, Serialize};
/// Machine protocol of `TranslatePortableBlocks`.
pub const PORTABLE_TRANSLATION_PROTOCOL_VERSION: u16 = 75;
/// At most this many blocks per translation request (as the HTTP route).
pub const MAX_TRANSLATION_BLOCKS: usize = 64;
/// At most this many bytes of source Markdown per request (as the HTTP route).
pub const MAX_TRANSLATION_SOURCE_BYTES: usize = 256 * 1024;
/// At most this many bytes of serialized translation reply leave the Machine.
pub const MAX_TRANSLATION_REPLY_BYTES: usize = 512 * 1024;

/// One source block of a translation request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableTranslationBlock {
    pub id: String,
    pub en_markdown: String,
}

/// One document translation batch on a named portable account (protocol
/// 75). The Machine stages a private copy of the account's sealed credential
/// at exactly `auth_generation`, runs the exact release's collector with
/// `"operation": "translate"` and `"token_refresh": false` (the release must
/// declare refresh-free usage and `"translation": "ephemeral_turn"`), and
/// removes the copy on every exit. Only the bounded reply
/// `{"translations": {id: markdown}, "tokens_used": n}` or a closed reason
/// code leaves the Machine. Answered only by `MachineEvent::PluginHostResponse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableTranslationRequest {
    pub account_id: crate::ProviderAccountId,
    /// The exact selected release; the Machine refuses any other.
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
    /// The vault generation the Controller admitted under the account lock.
    pub auth_generation: u64,
    pub model: String,
    pub effort: String,
    pub target_lang: String,
    pub prompt_version: String,
    pub blocks: Vec<PortableTranslationBlock>,
    /// Absolute Unix ms after which the Machine never starts the turn.
    pub expires_at_ms: i64,
}

fn bounded_token(value: &str, max: usize) -> bool {
    (1..=max).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
}

impl PortableTranslationRequest {
    /// Every bound the HTTP route enforces, again: block count, total source
    /// bytes, unique bounded IDs and bounded route fields.
    #[must_use]
    pub fn valid(&self) -> bool {
        let mut ids = std::collections::BTreeSet::new();
        !self.blocks.is_empty()
            && self.blocks.len() <= MAX_TRANSLATION_BLOCKS
            && self
                .blocks
                .iter()
                .map(|block| block.en_markdown.len())
                .sum::<usize>()
                <= MAX_TRANSLATION_SOURCE_BYTES
            && self
                .blocks
                .iter()
                .all(|block| bounded_token(&block.id, 128) && ids.insert(block.id.as_str()))
            && bounded_token(&self.model, 128)
            && bounded_token(&self.effort, 32)
            && bounded_token(&self.target_lang, 32)
            && bounded_token(&self.prompt_version, 32)
    }

    /// The collector input; the Machine adds `operation` and
    /// `token_refresh: false`.
    #[must_use]
    pub fn collector_input(&self) -> serde_json::Value {
        serde_json::json!({
            "model": self.model,
            "effort": self.effort,
            "target_lang": self.target_lang,
            "prompt_version": self.prompt_version,
            "blocks": self.blocks,
            "token_refresh": false,
        })
    }
}

/// Project a collector's translation reply onto the bounded reply: only
/// requested IDs with string Markdown and a nonnegative token count, at most
/// [`MAX_TRANSLATION_REPLY_BYTES`] serialized. `None` when the reply has no
/// translation object or exceeds the bound.
#[must_use]
pub fn project_translation_reply(
    request: &PortableTranslationRequest,
    reply: &serde_json::Value,
) -> Option<serde_json::Value> {
    let translations = reply.get("translations")?.as_object()?;
    let wanted: std::collections::BTreeSet<&str> = request
        .blocks
        .iter()
        .map(|block| block.id.as_str())
        .collect();
    let kept: serde_json::Map<String, serde_json::Value> = translations
        .iter()
        .filter(|(id, value)| wanted.contains(id.as_str()) && value.is_string())
        .map(|(id, value)| (id.clone(), value.clone()))
        .collect();
    let tokens = reply
        .get("tokens_used")
        .and_then(serde_json::Value::as_i64)
        .filter(|tokens| *tokens >= 0)
        .unwrap_or(0);
    let projected = serde_json::json!({"translations": kept, "tokens_used": tokens});
    (serde_json::to_vec(&projected).ok()?.len() <= MAX_TRANSLATION_REPLY_BYTES).then_some(projected)
}
