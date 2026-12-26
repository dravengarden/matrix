//! Links are references, never native transcripts, credentials, or authority.
#[path = "session_context_digest.rs"]
pub mod handoff_digest;

use serde::{Deserialize, Serialize};

pub const MAX_SOURCES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NextAgent {
    pub provider: String,
    pub provider_account_id: crate::provider_account::ProviderAccountId,
    pub machine_id: String,
    pub cwd: String,
    #[serde(default)]
    pub runtime_machine_id: Option<String>,
    #[serde(default)]
    pub preset: Option<String>,
    /// Copy compatible user configuration at send time, never native identity.
    #[serde(default = "inherit_settings_default")]
    pub inherit_settings: bool,
    /// Explicit options for the new agent (model, reasoning, …), applied over
    /// inherited and preset values before its first launch.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub config: serde_json::Map<String, serde_json::Value>,
}

const fn inherit_settings_default() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub session_id: String,
    /// Exclusive history boundary, captured when the user sends.
    pub before: u64,
}

/// A session this conversation has read. It outlives later edits and its
/// source, so the title is kept for when the source is gone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Link {
    pub session_id: String,
    pub before: u64,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Injection {
    pub cmid: String,
    pub sources: Vec<Source>,
    /// The links go with the first authored prompt dispatched to the agent,
    /// recorded in [`Carrier`] before handoff. Legacy receipts (`false`) keep
    /// exact binding to `cmid`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follows_first_prompt: bool,
}

/// Durable record of the one prompt that carries an injection's links.
/// Written by compare-and-set before that prompt reaches a runtime, under its
/// own key so context edits never race it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Carrier {
    /// The injection's original bootstrap cmid this record belongs to.
    pub injection: String,
    pub cmid: String,
    /// Exact server-generated preamble persisted for restart-safe stripping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preamble: Option<String>,
}

pub fn carrier_key(id: &str) -> String {
    format!(
        "{}{id}",
        crate::model::settings_keys::SESSION_CONTEXT_CARRIER_PREFIX
    )
}

/// The recorded carrier of `injection`, if one was claimed.
pub fn carrier(hub: &crate::core::Hub, id: &str, injection: &Injection) -> Option<Carrier> {
    hub.setting(&carrier_key(id))
        .and_then(|value| serde_json::from_value::<Carrier>(value).ok())
        .filter(|carrier| carrier.injection == injection.cmid)
}

/// The compare-and-set that names `cmid` as the carrier, or `None` when this
/// prompt needs no record: legacy binding, no links, a non-authored prompt or
/// an injection that already has its carrier.
pub fn carrier_claim_sources(
    hub: &crate::core::Hub,
    id: &str,
    cmid: Option<&str>,
) -> Option<Vec<Source>> {
    let cmid = cmid.filter(|cmid| crate::core::Hub::is_authored_cmid(cmid))?;
    let context = read(hub, id).ok()?;
    let injection = context
        .injection
        .filter(|injection| injection.follows_first_prompt && !injection.sources.is_empty())?;
    if context
        .delivery
        .as_ref()
        .is_some_and(|delivery| matches!(delivery.state.as_str(), "preparing" | "unknown"))
        && injection.cmid != cmid
    {
        return None;
    }
    if carrier(hub, id, &injection).is_some() {
        return None;
    }
    Some(injection.sources)
}

pub fn carrier_claim(
    hub: &crate::core::Hub,
    id: &str,
    cmid: Option<&str>,
) -> Option<(String, Option<serde_json::Value>, serde_json::Value)> {
    carrier_claim_with_preamble(hub, id, cmid, None)
}

pub fn carrier_claim_with_preamble(
    hub: &crate::core::Hub,
    id: &str,
    cmid: Option<&str>,
    precomputed_preamble: Option<String>,
) -> Option<(String, Option<serde_json::Value>, serde_json::Value)> {
    let cmid = cmid.filter(|cmid| crate::core::Hub::is_authored_cmid(cmid))?;
    let context = read(hub, id).ok()?;
    let injection = context
        .injection
        .filter(|injection| injection.follows_first_prompt && !injection.sources.is_empty())?;
    // An unresolved send admits only its own bootstrap; preamble refuses others.
    if context
        .delivery
        .as_ref()
        .is_some_and(|delivery| matches!(delivery.state.as_str(), "preparing" | "unknown"))
        && injection.cmid != cmid
    {
        return None;
    }
    if carrier(hub, id, &injection).is_some() {
        return None;
    }
    let key = carrier_key(id);
    let expected = hub.setting(&key);
    let generated_preamble = precomputed_preamble.or_else(|| {
        (!injection.sources.is_empty())
            .then(|| handoff_digest::build_preamble(hub, &injection.sources))
    });
    let value = serde_json::to_value(Carrier {
        injection: injection.cmid,
        cmid: cmid.to_owned(),
        preamble: generated_preamble,
    })
    .expect("carrier serializes");
    Some((key, expected, value))
}

/// Start of the bounded preamble block.
pub const PREAMBLE_PREFIX: &str = "<system-reminder>\nLinked Matrix sessions: ";

/// A prompt returned by a runtime includes the preamble that dispatch added.
/// Requeue the user's own content so a retry receives exactly one copy. Only a
/// block identical to the server-generated preamble for this cmid is removed.
pub fn without_preamble(
    hub: &crate::core::Hub,
    id: &str,
    cmid: Option<&str>,
    mut content: Vec<serde_json::Value>,
) -> Vec<serde_json::Value> {
    if let Some(delivery) = claimed_sol_delivery(hub, id, cmid) {
        crate::sol_delegation_delivery::strip_claimed(&mut content, &delivery);
    }
    // Prefer exact dispatch-time generated preambles (survives source edits/deletion)
    // alongside live rollover/preamble reconstruction as fallback (Finding 11).
    let mut generated = cmid
        .map(|cid| hub.generated_preambles_for(id, cid))
        .unwrap_or_default();
    if let Some(renewal) = read(hub, id)
        .ok()
        .and_then(|context| context.rollover)
        .map(|rollover| renewal_text(id, &rollover))
    {
        generated.push(renewal);
    }
    if let Ok(ctx) = read(hub, id)
        && let Some(inj) = ctx.injection.as_ref()
        && let Some(c) = carrier(hub, id, inj)
        && cmid == Some(c.cmid.as_str())
        && let Some(saved) = c.preamble
    {
        generated.push(saved);
    }
    if let Ok(Some(live)) = preamble(hub, id, cmid) {
        generated.push(live);
    }
    while content.len() > 1
        && content[0].get("type").and_then(serde_json::Value::as_str) == Some("text")
        && let Some(text) = content[0].get("text").and_then(serde_json::Value::as_str)
        && (text.starts_with(PREAMBLE_PREFIX)
            || text.starts_with("<system-reminder>\nLinked Cowboy sessions: "))
        && generated.iter().any(|preamble| preamble == text)
    {
        content.remove(0);
    }
    content
}

fn claimed_sol_delivery(
    hub: &crate::core::Hub,
    id: &str,
    cmid: Option<&str>,
) -> Option<crate::sol_delegation_delivery::DeliveryState> {
    let state: crate::sol_delegation_delivery::DeliveryState =
        serde_json::from_value(hub.setting(&crate::sol_delegation_delivery::key(id))?).ok()?;
    state.claim_for(cmid)?;
    Some(state)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Delivery {
    pub operation: String,
    pub fingerprint: String,
    pub session_id: String,
    /// Preparing/unknown are observation-only after a restart or lost reply.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The handoff moved its source to Trash, reported once to undo it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub source_trashed: bool,
    /// Why the handoff left its source out of Trash, as read-only history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kept: Option<String>,
    /// A cancelled handoff keeps the message it took back, so a lost Cancel
    /// reply can be replayed instead of losing what was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned: Option<Returned>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Returned {
    pub source_session_id: String,
    pub text: String,
    #[serde(default)]
    pub content: Vec<serde_json::Value>,
}

/// A returned message retained across a restore choice. This is never a send.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveredHandoff {
    pub operation: String,
    pub returned: Returned,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedAgent {
    /// Replay compares the original selector. Execution always uses id and revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_revision: Option<i64>,
    /// A null preset was admitted intentionally. Older records omit this marker.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inherited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<(serde_json::Value, serde_json::Value)>,
    pub id: String,
    pub revision: i64,
    pub overrides: serde_json::Value,
    pub preset: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Context {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_agent: Option<StagedAgent>,
    pub revision: u64,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub next_agent: Option<NextAgent>,
    #[serde(default)]
    pub applied_revision: u64,
    #[serde(default)]
    pub delivery: Option<Delivery>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovered_handoffs: Vec<RecoveredHandoff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub injection: Option<Injection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    /// Sessions the next authored prompt will read. They hold nothing: a
    /// dispatch turns them into a new [`Injection`] and records them as links.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Link>,
    /// The session whose worktree state this continuation starts from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_base: Option<String>,
    /// When `Some(false)`, branch from `workspace_base`'s committed HEAD only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_include_uncommitted: Option<bool>,
    /// The latest context renewal; its self-link carries the renewal preamble.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollover: Option<crate::context_rollover::Rollover>,
    /// Queued row IDs carried from the source session on Replace; Cancel Switch
    /// may undo the handoff while only the bootstrap prompt and a subset of
    /// these carried rows remain queued.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carried_queue_ids: Vec<String>,
}

impl Context {
    /// Record delivered links; a session linked again moves to its new point.
    pub fn remember_links(&mut self, links: Vec<Link>) {
        for link in links {
            match self
                .links
                .iter_mut()
                .find(|known| known.session_id == link.session_id)
            {
                Some(known) => *known = link,
                None => self.links.push(link),
            }
        }
    }

    /// Every link, including one whose send has not been recorded as links:
    /// the injection alone names those.
    pub fn known_links(&self) -> Vec<Link> {
        let mut known = self.clone();
        let carried = self
            .injection
            .iter()
            .flat_map(|injection| &injection.sources)
            .filter(|source| {
                !self
                    .links
                    .iter()
                    .any(|link| link.session_id == source.session_id)
            })
            .map(|source| Link {
                session_id: source.session_id.clone(),
                before: source.before,
                title: String::new(),
            })
            .collect();
        known.remember_links(carried);
        known.links
    }
}

/// The session whose worktree state this new session starts from: a fork's
/// source or a continuation's.
pub fn workspace_base(hub: &crate::core::Hub, id: &str) -> Option<String> {
    hub.session_fork(id)
        .map(|record| record.source_session_id)
        .or_else(|| read(hub, id).ok()?.workspace_base)
}

/// Whether `workspace_base` should also copy uncommitted files (`None`/`Some(true)`)
/// or branch cleanly from its committed HEAD (`Some(false)`).
pub fn workspace_include_uncommitted(hub: &crate::core::Hub, id: &str) -> Option<bool> {
    read(hub, id).ok()?.workspace_include_uncommitted
}

/// A slash command, such as `/compact`, addresses the agent rather than the
/// conversation: it neither starts a new agent's work nor carries links. A
/// path like `/tmp/x` is not one.
#[must_use]
pub fn is_command(text: &str) -> bool {
    crate::wrap_up::is_command_text_cowboy_ws(text)
}

/// Normalized `COWBOY_WS` slash-command and `/compact` check across ACP blocks.
#[must_use]
pub fn is_command_blocks(blocks: &[serde_json::Value]) -> bool {
    crate::wrap_up::is_command_blocks_cowboy_ws(blocks)
}

/// Sessions the next prompt will read.
pub fn pending_links(context: &Context) -> Vec<String> {
    if context.revision != context.applied_revision {
        return context.sources.clone();
    }
    context
        .waiting
        .iter()
        .map(|link| link.session_id.clone())
        .collect()
}

/// Turn waiting links into the injection this prompt will carry, or `None`
/// when there is nothing to do. A claimed injection stays while its prompt is
/// queued for retry, and that prompt is not a new one to carry links.
pub fn promotion(hub: &crate::core::Hub, id: &str, cmid: Option<&str>) -> Option<Context> {
    let cmid = cmid.filter(|cmid| crate::core::Hub::is_authored_cmid(cmid))?;
    let mut context = read(hub, id).ok()?;
    if context.waiting.is_empty() || context.revision != context.applied_revision {
        return None;
    }
    if let Some(claimed) = context
        .injection
        .as_ref()
        .and_then(|injection| carrier(hub, id, injection))
        && (claimed.cmid == cmid || hub.has_queued_cmid(id, &claimed.cmid))
    {
        return None;
    }
    let owner = hub.session_info(id)?.meta.owner_user_id;
    let waiting = std::mem::take(&mut context.waiting);
    // A session deleted while waiting must not refuse the prompt.
    let auth_parent = hub.auth_parent(id);
    let links: Vec<_> = waiting
        .into_iter()
        .filter(|link| {
            auth_parent.as_deref() == Some(link.session_id.as_str())
                || hub.session_info(&link.session_id).is_some_and(|info| {
                    !info.meta.system && !info.meta.closing && info.meta.owner_user_id == owner
                })
        })
        .collect();
    context.links = context.known_links();
    context.revision = context.revision.checked_add(1)?;
    context.applied_revision = context.revision;
    if !links.is_empty() {
        context.injection = Some(Injection {
            cmid: format!("context-links-{id}-{}", context.revision),
            sources: links
                .iter()
                .map(|link| Source {
                    session_id: link.session_id.clone(),
                    before: link.before,
                })
                .collect(),
            follows_first_prompt: true,
        });
        context.remember_links(links);
    }
    Some(context)
}

pub fn key(id: &str) -> String {
    format!(
        "{}{id}",
        crate::model::settings_keys::SESSION_CONTEXT_PREFIX
    )
}

pub fn announce(hub: &crate::core::Hub, id: &str, context: &Context) {
    if let Some(owner) = hub
        .session_info(id)
        .and_then(|info| info.meta.owner_user_id)
    {
        let phase = context.delivery.as_ref().map_or(
            u64::from(context.applied_revision == context.revision) * 2,
            |delivery| match delivery.state.as_str() {
                "preparing" => 1,
                "accepted" => 2,
                _ => 3,
            },
        );
        let revision = context.revision.saturating_mul(4).saturating_add(phase);
        hub.announce_preferences(
            &owner,
            &format!("session_context:{id}"),
            i64::try_from(revision).unwrap_or(i64::MAX),
        );
    }
}

pub fn restore_announcements(hub: &crate::core::Hub) {
    for session in hub.session_list() {
        if let Ok(context) = read(hub, &session.id)
            && context.revision > 0
        {
            announce(hub, &session.id, &context);
        }
    }
}

pub fn read(hub: &crate::core::Hub, id: &str) -> Result<Context, String> {
    let context: Context = hub.setting(&key(id)).map_or_else(
        || Ok(Context::default()),
        |value| {
            serde_json::from_value(value)
                .map_err(|_| "Session context is unreadable; no agent was changed".to_owned())
        },
    )?;
    context.validate()?;
    Ok(context)
}

impl Context {
    pub fn validate(&self) -> Result<(), String> {
        if self.applied_revision > self.revision
            || validate_sources(&self.sources).is_err()
            || self.delivery.as_ref().is_some_and(|delivery| {
                !matches!(
                    delivery.state.as_str(),
                    "preparing" | "accepted" | "failed" | "unknown" | "cancelled"
                )
            })
        {
            return Err(
                "Session context has an invalid revision or receipt; no agent was changed".into(),
            );
        }
        Ok(())
    }

    pub fn pending(&self) -> bool {
        self.revision != self.applied_revision
            || self
                .delivery
                .as_ref()
                .is_some_and(|delivery| matches!(delivery.state.as_str(), "preparing" | "unknown"))
    }
}

pub fn pending(hub: &crate::core::Hub, id: &str) -> bool {
    read(hub, id).map_or(true, |context| context.pending())
}

/// Queue admission uses the same fence as dispatch, without reading sessions
/// (the caller already owns the Hub session lock). Only the admitted bootstrap
/// may pass a preparing receipt; scheduled and manually queued work waits.
pub fn allows_dispatch(hub: &crate::core::Hub, id: &str, cmid: Option<&str>) -> bool {
    read(hub, id).is_ok_and(|context| {
        context.revision == context.applied_revision
            && (context
                .delivery
                .as_ref()
                .is_none_or(|delivery| !matches!(delivery.state.as_str(), "preparing" | "unknown"))
                || context
                    .injection
                    .as_ref()
                    .is_some_and(|injection| Some(injection.cmid.as_str()) == cmid))
    })
}

/// A continuation's first message waits in its queue, where every device can
/// see it and still take the handoff back, until its new agent is running.
pub fn waits_for_agent(hub: &crate::core::Hub, id: &str, cmid: Option<&str>) -> bool {
    cmid.is_some_and(|cmid| {
        hub.session_info(id)
            .is_some_and(|info| info.meta.continued_from.is_some())
            && read(hub, id).is_ok_and(|context| {
                context
                    .injection
                    .is_some_and(|injection| injection.cmid == cmid)
            })
    })
}

pub fn validate_sources(ids: &[String]) -> Result<(), String> {
    let unique: std::collections::HashSet<_> = ids.iter().collect();
    if ids.len() > MAX_SOURCES
        || unique.len() != ids.len()
        || ids.iter().any(|id| !crate::managed_calls::valid_id(id))
    {
        return Err(format!("Choose up to {MAX_SOURCES} distinct sessions"));
    }
    Ok(())
}

/// The renewal preamble every prompt sent to a renewed context carries until
/// the fresh agent has answered: the latest context boundary must be this
/// renewal's marker (a Clear retires it) and no agent output may follow it
/// (a prompt withdrawn before delivery leaves it pending). Deterministic for
/// a given record, so a returned prompt can be recognized and stripped.
#[must_use]
pub fn renewal_preamble(hub: &crate::core::Hub, id: &str) -> Option<String> {
    let rollover = read(hub, id).ok()?.rollover?;
    hub.renewal_pending(id, rollover.before)
        .then(|| renewal_text(id, &rollover))
}

/// The preamble text of a renewal record, pending or not.
pub(crate) fn renewal_text(id: &str, rollover: &crate::context_rollover::Rollover) -> String {
    let source = serde_json::to_string(&[Source {
        session_id: id.to_owned(),
        before: rollover.before,
    }])
    .expect("renewal link serializes");
    format!(
        "{PREAMBLE_PREFIX}{source}\n{}</system-reminder>",
        crate::context_rollover::preamble_body(id, rollover)
    )
}

pub fn prompt_content(
    hub: &crate::core::Hub,
    id: &str,
    cmid: Option<&str>,
    blocks: Vec<agent_client_protocol::v1::schema::ContentBlock>,
) -> Result<Vec<serde_json::Value>, String> {
    let (content, sizes) = prompt_content_with_sizes(hub, id, cmid, blocks)?;
    if sizes.iter().any(|(_, count)| count.is_some())
        && crate::store::eval_facts::capture::enabled()
        && let Some(info) = hub.session_info(id)
    {
        for (component, bytes) in sizes {
            if let Some(bytes) = bytes {
                crate::store::eval_facts::capture::observations::prompt_footprint(
                    &info.meta, component, bytes,
                );
            }
        }
    }
    Ok(content)
}

type PreambleSizes = [(&'static str, Option<usize>); 2];

fn prompt_content_with_sizes(
    hub: &crate::core::Hub,
    id: &str,
    cmid: Option<&str>,
    blocks: Vec<agent_client_protocol::v1::schema::ContentBlock>,
) -> Result<(Vec<serde_json::Value>, PreambleSizes), String> {
    let mut sizes = [("session_preamble", None), ("renewal_preamble", None)];
    let mut recorded_preambles = Vec::new();
    let mut json_blocks: Vec<serde_json::Value> = blocks
        .into_iter()
        .map(|block| serde_json::to_value(block).expect("ACP content serializes"))
        .collect();
    if let Some(delivery) = claimed_sol_delivery(hub, id, cmid) {
        // Strip the old generated suffix from a recovered payload, but
        // never append a retired reminder again (even on the same cmid).
        crate::sol_delegation_delivery::strip_claimed(&mut json_blocks, &delivery);
    }
    // Honor any already-claimed pre-upgrade carrier preamble without stranding links.
    if let Some(text) = preamble(hub, id, cmid)? {
        sizes[0].1 = Some(text.len());
        recorded_preambles.push(text.clone());
        json_blocks.insert(
            0,
            serde_json::to_value(agent_client_protocol::v1::schema::ContentBlock::from(text))
                .expect("ACP content serializes"),
        );
    }
    // A normalized slash command (including split-block `/compact`) addresses
    // the agent, not the conversation; the renewal waits for the next message.
    if !is_command_blocks(&json_blocks)
        && let Some(text) = renewal_preamble(hub, id)
    {
        sizes[1].1 = Some(text.len());
        recorded_preambles.push(text.clone());
        json_blocks.insert(
            0,
            serde_json::to_value(agent_client_protocol::v1::schema::ContentBlock::from(text))
                .expect("ACP content serializes"),
        );
    }
    if !recorded_preambles.is_empty()
        && let Some(cid) = cmid
    {
        hub.record_generated_preambles(id, cid, recorded_preambles);
    }
    Ok((json_blocks, sizes))
}

/// Applied only to the admitted message. Retries with its cmid get identical
/// context; later turns do not repeatedly pay for a history preamble.
pub fn preamble(
    hub: &crate::core::Hub,
    id: &str,
    cmid: Option<&str>,
) -> Result<Option<String>, String> {
    let context = read(hub, id)?;
    if context
        .delivery
        .as_ref()
        .is_some_and(|delivery| matches!(delivery.state.as_str(), "preparing" | "unknown"))
        && !context
            .injection
            .as_ref()
            .is_some_and(|injection| Some(injection.cmid.as_str()) == cmid)
    {
        return Err(
            "A context send is unresolved. Inspect its receipt before sending another message."
                .into(),
        );
    }
    if context.revision != context.applied_revision {
        return Err("Session context has pending changes. Send through sessions.context_send or cancel the pending changes.".into());
    }
    let Some(injection) = context.injection else {
        return Ok(None);
    };
    let bound = if injection.follows_first_prompt {
        carrier(hub, id, &injection).map_or_else(|| injection.cmid.clone(), |carrier| carrier.cmid)
    } else {
        injection.cmid.clone()
    };
    if Some(bound.as_str()) != cmid {
        return Ok(None);
    }
    let owner = hub
        .session_info(id)
        .ok_or("Session unavailable")?
        .meta
        .owner_user_id;
    let auth_parent = hub.auth_parent(id);
    for source in &injection.sources {
        if auth_parent.as_deref() == Some(source.session_id.as_str()) {
            continue;
        }
        if hub.session_info(&source.session_id).is_none_or(|info| {
            info.meta.system || info.meta.closing || info.meta.owner_user_id != owner
        }) {
            return Err(
                "A linked session is no longer accessible. Edit context before sending again."
                    .into(),
            );
        }
    }
    if injection.sources.is_empty() {
        return Ok(None);
    }
    if let Some(c) = carrier(hub, id, &injection)
        && cmid == Some(c.cmid.as_str())
        && let Some(saved) = c.preamble
    {
        return Ok(Some(saved));
    }
    Ok(Some(handoff_digest::build_preamble(
        hub,
        &injection.sources,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_told_from_messages_and_paths() {
        for command in ["/compact", " /compact keep the plan", "/mcp:tool-a"] {
            assert!(is_command(command), "{command}");
        }
        for message in ["compact it", "/tmp/x is full", "/", "//", "/1"] {
            assert!(!is_command(message), "{message}");
        }
    }

    #[test]
    fn a_prompt_turns_waiting_links_into_its_injection_once() {
        let (hub, mut rx) = starting_destination();
        accepted(&hub, "first", true);
        let waiting = Link {
            session_id: "source".into(),
            before: 7,
            title: "Source".into(),
        };
        let mut context = read(&hub, "destination").unwrap();
        context.waiting = vec![waiting.clone()];
        put(&hub, &context);
        assert_eq!(pending_links(&context), ["source"]);
        assert!(!pending(&hub, "destination"));

        // The claimed injection's own prompt, or a queued retry of it, keeps it.
        hub.load_settings(vec![(
            carrier_key("destination"),
            serde_json::to_value(Carrier {
                injection: "first".into(),
                cmid: "c-old".into(),
                preamble: None,
            })
            .unwrap(),
        )]);
        assert!(promotion(&hub, "destination", Some("c-old")).is_none());
        hub.submit(
            "destination",
            "retry".into(),
            vec![],
            Some("c-old".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(promotion(&hub, "destination", Some("c-next")).is_none());
        drop(rx.try_recv());
        let row = hub.queue_and_drafts("destination", |_| true).unwrap().0[0]
            .id
            .clone();
        assert!(hub.remove_queued("destination", &row));

        let promoted = promotion(&hub, "destination", Some("c-next")).unwrap();
        put(&hub, &promoted);
        assert!(promoted.waiting.is_empty());
        assert_eq!(promoted.revision, promoted.applied_revision);
        assert_eq!(promoted.revision, context.revision + 1);
        assert_eq!(promoted.links[0].title, "Source");
        assert_eq!(promoted.injection.unwrap().sources[0].before, 7);
        assert!(promotion(&hub, "destination", Some("c-later")).is_none());
    }

    #[test]
    fn a_session_deleted_while_waiting_does_not_refuse_the_prompt() {
        let (hub, _rx) = starting_destination();
        accepted(&hub, "first", true);
        let mut context = read(&hub, "destination").unwrap();
        context.injection = None;
        context.waiting = vec![Link {
            session_id: "gone".into(),
            before: 1,
            title: String::new(),
        }];
        put(&hub, &context);
        let promoted = promotion(&hub, "destination", Some("c-next")).unwrap();
        assert!(promoted.waiting.is_empty() && promoted.injection.is_none());
    }

    #[test]
    fn links_survive_and_a_relinked_session_moves_to_its_new_point() {
        let link = |id: &str, before| Link {
            session_id: id.into(),
            before,
            title: format!("title {id}"),
        };
        let mut context = Context {
            injection: Some(Injection {
                cmid: "cmid".into(),
                sources: vec![Source {
                    session_id: "carried".into(),
                    before: 2,
                }],
                follows_first_prompt: false,
            }),
            ..Context::default()
        };
        context.remember_links(vec![link("a", 3), link("b", 4)]);
        context.remember_links(vec![link("a", 9)]);
        let known = context.known_links();
        let points: Vec<_> = known
            .iter()
            .map(|link| (link.session_id.as_str(), link.before))
            .collect();
        assert_eq!(points, [("a", 9), ("b", 4), ("carried", 2)]);
    }

    fn session(hub: &crate::core::Hub, id: &str, owner: &str) {
        hub.create_session(crate::core::SessionRegistration {
            id: id.into(),
            provider: "claude-code".into(),
            provider_account_id: Default::default(),
            provider_version: "fixture".into(),
            provider_generation_digest: String::new(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "fixture".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/fixture".into(),
            title: id.into(),
            origin: crate::model::SessionOrigin::Web,
            system: false,
            owner_user_id: Some(owner.into()),
            owner_username: None,
        });
    }
    fn put(hub: &crate::core::Hub, context: &Context) {
        hub.load_settings(vec![(
            key("destination"),
            serde_json::to_value(context).unwrap(),
        )]);
    }
    #[test]
    fn a_renewal_preamble_rides_every_prompt_until_the_fresh_agent_answers() {
        let hub = crate::core::Hub::new();
        session(&hub, "destination", "owner");
        let text =
            |text: &str| agent_client_protocol::v1::schema::ContentBlock::from(text.to_owned());
        put(
            &hub,
            &Context {
                rollover: Some(crate::context_rollover::Rollover {
                    before: 12,
                    idle_ms: 2 * 3_600_000,
                    context_used: 300_000,
                    digest: crate::context_rollover::Digest {
                        first_request: Some("ship the feature ✓".into()),
                        recent_requests: vec!["now fix the test".into()],
                        last_reply: Some("I changed x".into()),
                    },
                }),
                ..Context::default()
            },
        );
        // Inert until its marker is published.
        assert_eq!(renewal_preamble(&hub, "destination"), None);
        hub.mark_context_rolled_over("destination", 12, 1, 2);
        let preamble = renewal_preamble(&hub, "destination").unwrap();
        assert!(preamble.starts_with(PREAMBLE_PREFIX), "{preamble}");
        assert!(preamble.contains("Context renewed"), "{preamble}");
        assert!(preamble.contains("<first_request>\nship the feature"));
        assert!(preamble.ends_with("</system-reminder>"));
        // Any prompt, whatever its cmid, carries it; a slash command does not.
        let (content, sizes) =
            prompt_content_with_sizes(&hub, "destination", Some("c-1"), vec![text("hello")])
                .unwrap();
        assert_eq!(content[0]["text"], serde_json::json!(preamble));
        assert_eq!(
            sizes,
            [
                ("session_preamble", None),
                ("renewal_preamble", Some(preamble.len()))
            ]
        );
        let (command, sizes) =
            prompt_content_with_sizes(&hub, "destination", Some("c-2"), vec![text("/compact")])
                .unwrap();
        assert_eq!(command.len(), 1);
        assert_eq!(
            sizes,
            [("session_preamble", None), ("renewal_preamble", None)]
        );
        // A returned prompt is requeued without it.
        assert_eq!(
            without_preamble(&hub, "destination", Some("c-1"), content),
            vec![serde_json::json!({"type":"text","text":"hello"})]
        );
        // A completion notice that woke the renewed session carries it too,
        // and returns to the queue without it (its claim release included).
        let notice_cmid = "session-notice:child:agent-1";
        let notice = prompt_content(
            &hub,
            "destination",
            Some(notice_cmid),
            vec![text("child finished")],
        )
        .unwrap();
        assert_eq!(notice[0]["text"], serde_json::json!(preamble));
        hub.requeue_prompt(
            "destination",
            format!("{preamble}\nchild finished"),
            notice,
            Some(notice_cmid.into()),
            None,
            None,
        );
        let Some(crate::core::Outbound::SyncPatch { value, .. }) = hub.queue_resync("destination")
        else {
            panic!("the returned notice is queued");
        };
        assert_eq!(value["queue"][0]["cmid"], notice_cmid);
        assert_eq!(value["queue"][0]["text"], "child finished");
        assert_eq!(
            value["queue"][0]["content"],
            serde_json::json!([{"type":"text","text":"child finished"}])
        );
        assert!(hub.remove_queued_by_cmid("destination", notice_cmid));
        // A user echo alone (a withdrawn startup prompt) keeps it pending.
        hub.push(
            "destination",
            crate::agent_model::Event::Update {
                update: serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hello"}}),
            },
        );
        assert!(renewal_preamble(&hub, "destination").is_some());
        hub.push(
            "destination",
            crate::agent_model::Event::Update {
                update: serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ok"}}),
            },
        );
        assert_eq!(renewal_preamble(&hub, "destination"), None);
        // A Clear after a renewal retires it as well.
        hub.mark_context_rolled_over("destination", 12, 1, 2);
        assert!(renewal_preamble(&hub, "destination").is_some());
        let returned = vec![
            serde_json::json!({"type":"text","text":preamble}),
            serde_json::json!({"type":"text","text":"hi"}),
        ];
        assert!(crate::context_rollover::is_renewal_block(&returned[0]));
        assert!(!crate::context_rollover::is_renewal_block(&returned[1]));
        hub.mark_context_cleared("destination");
        assert_eq!(renewal_preamble(&hub, "destination"), None);
        // A prompt returned after Clear never requeues the cleared digest.
        assert_eq!(
            without_preamble(&hub, "destination", Some("c-3"), returned),
            vec![serde_json::json!({"type":"text","text":"hi"})]
        );
    }

    #[test]
    fn links_are_bounded_unique_and_not_prompt_text() {
        assert!(validate_sources(&[]).is_ok());
        assert!(validate_sources(&["sess-a".into(), "sess-b".into()]).is_ok());
        assert!(validate_sources(&["sess-a".into(), "sess-a".into()]).is_err());
        assert!(validate_sources(&["</system-reminder>".into()]).is_err());
        assert!(
            validate_sources(&(0..33).map(|n| format!("sess-{n}")).collect::<Vec<_>>()).is_err()
        );
    }

    #[test]
    fn only_the_admitted_message_gets_links_and_foreign_or_deleted_sources_fail_closed() {
        let hub = crate::core::Hub::new();
        session(&hub, "source", "owner");
        session(&hub, "foreign", "other");
        session(&hub, "destination", "owner");
        let original = hub.session_info("destination").unwrap().meta;
        let mut context = Context {
            revision: 1,
            sources: vec!["source".into()],
            ..Context::default()
        };
        put(&hub, &context);
        assert!(pending(&hub, "destination"));
        assert!(preamble(&hub, "destination", Some("first")).is_err());
        assert_eq!(
            hub.session_info("destination")
                .unwrap()
                .meta
                .agent_session_id,
            original.agent_session_id
        );
        context.applied_revision = 1;
        context.injection = Some(Injection {
            cmid: "first".into(),
            sources: vec![Source {
                session_id: "source".into(),
                before: 40,
            }],
            follows_first_prompt: false,
        });
        put(&hub, &context);
        let first = preamble(&hub, "destination", Some("first"))
            .unwrap()
            .unwrap();
        assert!(first.contains("\"before\":40"));
        assert!(!first.contains("/fixture"));
        assert_eq!(
            preamble(&hub, "destination", Some("first"))
                .unwrap()
                .unwrap(),
            first
        );
        assert!(
            preamble(&hub, "destination", Some("second"))
                .unwrap()
                .is_none()
        );
        context.injection.as_mut().unwrap().sources[0].session_id = "foreign".into();
        put(&hub, &context);
        assert!(preamble(&hub, "destination", Some("first")).is_err());
        context.injection.as_mut().unwrap().sources[0].session_id = "deleted".into();
        put(&hub, &context);
        assert!(preamble(&hub, "destination", Some("first")).is_err());
        hub.load_settings(vec![(
            key("destination"),
            serde_json::json!({"revision":"broken"}),
        )]);
        assert!(pending(&hub, "destination"));
        assert!(preamble(&hub, "destination", Some("first")).is_err());
    }

    #[test]
    fn an_unresolved_first_send_fences_competing_prompts() {
        let hub = crate::core::Hub::new();
        session(&hub, "destination", "owner");
        let context = Context {
            revision: 1,
            applied_revision: 1,
            delivery: Some(Delivery {
                operation: "operation".into(),
                fingerprint: "hash".into(),
                session_id: "destination".into(),
                state: "preparing".into(),
                error: None,
                source_trashed: false,
                source_kept: None,
                returned: None,
            }),
            injection: Some(Injection {
                cmid: "admitted".into(),
                sources: vec![],
                follows_first_prompt: false,
            }),
            ..Context::default()
        };
        put(&hub, &context);
        assert!(preamble(&hub, "destination", Some("competing")).is_err());
        assert!(
            preamble(&hub, "destination", Some("admitted"))
                .unwrap()
                .is_none()
        );
    }

    fn accepted(hub: &crate::core::Hub, cmid: &str, follows_first_prompt: bool) {
        put(
            hub,
            &Context {
                revision: 2,
                applied_revision: 2,
                sources: vec!["source".into()],
                delivery: Some(Delivery {
                    operation: "op".into(),
                    fingerprint: "hash".into(),
                    session_id: "destination".into(),
                    state: "accepted".into(),
                    error: None,
                    source_trashed: false,
                    source_kept: None,
                    returned: None,
                }),
                injection: Some(Injection {
                    cmid: cmid.into(),
                    sources: vec![Source {
                        session_id: "source".into(),
                        before: 9,
                    }],
                    follows_first_prompt,
                }),
                ..Context::default()
            },
        );
    }

    /// Hand the prompt to a fake runtime as `dispatch_one` does: record the
    /// carrier first. Dropping the request releases dispatch ownership.
    fn dispatched(
        hub: &crate::core::Hub,
        rx: &mut tokio::sync::mpsc::Receiver<crate::core::DispatchReq>,
    ) -> String {
        let cmid = rx
            .try_recv()
            .expect("a prompt was dispatched")
            .cmid
            .expect("client prompt");
        if let Some((key, _, value)) = carrier_claim(hub, "destination", Some(&cmid)) {
            hub.load_settings(vec![(key, value)]);
        }
        cmid
    }

    fn finish_turn(hub: &crate::core::Hub) {
        hub.set_status("destination", crate::core::Status::Busy, None);
        hub.complete_turn("destination");
        hub.set_status("destination", crate::core::Status::Running, None);
    }

    fn carries_links(hub: &crate::core::Hub, cmid: &str) -> bool {
        preamble(hub, "destination", Some(cmid)).unwrap().is_some()
    }

    fn starting_destination() -> (
        crate::core::Hub,
        tokio::sync::mpsc::Receiver<crate::core::DispatchReq>,
    ) {
        let hub = crate::core::Hub::new();
        session(&hub, "source", "owner");
        session(&hub, "destination", "owner");
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        hub.set_status("destination", crate::core::Status::Starting, None);
        (hub, rx)
    }

    #[test]
    fn a_removed_bootstrap_moves_links_to_the_first_dispatched_prompt_once() {
        // sess-1792554554396: the bootstrap left the queue undispatched while
        // the environment was preparing; the next message lost its links.
        let (hub, mut rx) = starting_destination();
        accepted(&hub, "context-op", true);
        hub.submit_context(
            "destination",
            "original".into(),
            vec![],
            "context-op".into(),
            &crate::prompt_origin::RequestCaller::Person,
        );
        let row = hub.queue_and_drafts("destination", |_| true).unwrap().0[0]
            .id
            .clone();
        assert!(hub.remove_queued("destination", &row));
        hub.submit(
            "destination",
            "继续".into(),
            vec![],
            Some("c-next".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        hub.set_status(
            "destination",
            crate::core::Status::Crashed,
            Some("prep".into()),
        );
        hub.set_status("destination", crate::core::Status::Exited, None);
        hub.retry_resource_wait("destination");
        let first = dispatched(&hub, &mut rx);
        assert_eq!(first, "c-next");
        assert!(carries_links(&hub, &first));
        // The record survives a Controller restart with the settings snapshot.
        let restored = crate::core::Hub::new();
        session(&restored, "source", "owner");
        session(&restored, "destination", "owner");
        restored.load_settings(vec![
            (
                key("destination"),
                hub.setting(&key("destination")).unwrap(),
            ),
            (
                carrier_key("destination"),
                hub.setting(&carrier_key("destination")).unwrap(),
            ),
        ]);
        assert!(carries_links(&restored, "c-next"));
        assert!(!carries_links(&restored, "context-op"));
        assert!(carrier_claim(&restored, "destination", Some("c-other")).is_none());
        // Its retry keeps identical links; nothing else receives them.
        assert!(carries_links(&hub, &first));
        finish_turn(&hub);
        hub.submit(
            "destination",
            "later".into(),
            vec![],
            Some("c-later".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(!carries_links(&hub, &dispatched(&hub, &mut rx)));
    }

    #[test]
    fn a_front_insert_carries_links_and_the_overtaken_bootstrap_does_not_repeat_them() {
        let (hub, mut rx) = starting_destination();
        accepted(&hub, "context-op", true);
        hub.submit_context(
            "destination",
            "original".into(),
            vec![],
            "context-op".into(),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(!hub.force_submit(
            "destination",
            "first".into(),
            vec![],
            Some("c-front".into()),
            false,
            &crate::prompt_origin::RequestCaller::Person
        ));
        hub.set_status("destination", crate::core::Status::Exited, None);
        hub.retry_resource_wait("destination");
        let first = dispatched(&hub, &mut rx);
        assert_eq!(first, "c-front");
        assert!(carries_links(&hub, &first));
        finish_turn(&hub);
        let bootstrap = dispatched(&hub, &mut rx);
        assert_eq!(bootstrap, "context-op");
        assert!(!carries_links(&hub, &bootstrap));
    }

    #[test]
    fn preparation_failure_and_recovery_keep_the_bootstrap_first() {
        let (hub, mut rx) = starting_destination();
        accepted(&hub, "context-op", true);
        hub.submit_context(
            "destination",
            "original".into(),
            vec![],
            "context-op".into(),
            &crate::prompt_origin::RequestCaller::Person,
        );
        hub.submit(
            "destination",
            "queued".into(),
            vec![],
            Some("c-queued".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        hub.set_status(
            "destination",
            crate::core::Status::Crashed,
            Some("prep".into()),
        );
        assert!(
            rx.try_recv().is_err(),
            "a failed preparation dispatches nothing"
        );
        hub.set_status("destination", crate::core::Status::Exited, None);
        hub.retry_resource_wait("destination");
        let first = dispatched(&hub, &mut rx);
        assert_eq!(first, "context-op");
        assert!(carries_links(&hub, &first));
        // An undelivered prompt returns with the preamble that dispatch added.
        let mut content = prompt_content(
            &hub,
            "destination",
            Some("context-op"),
            vec![agent_client_protocol::v1::schema::ContentBlock::from(
                "original".to_owned(),
            )],
        )
        .unwrap();
        assert_eq!(content.len(), 2);
        hub.requeue_prompt(
            "destination",
            "joined".into(),
            std::mem::take(&mut content),
            Some("context-op".into()),
            None,
            None,
        );
        let queue = hub.queue_and_drafts("destination", |_| true).unwrap().0;
        assert_eq!(queue[0].cmid.as_deref(), Some("context-op"));
        assert_eq!(queue[0].text, "original");
        assert_eq!(queue[0].content.len(), 1);
        assert_eq!(queue[1].cmid.as_deref(), Some("c-queued"));
    }

    #[test]
    fn legacy_or_delivered_links_never_move() {
        let (hub, mut rx) = starting_destination();
        accepted(&hub, "context-op", false);
        hub.set_status("destination", crate::core::Status::Running, None);
        hub.submit(
            "destination",
            "next".into(),
            vec![],
            Some("c-next".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(!carries_links(&hub, &dispatched(&hub, &mut rx)));
        // A delivered bootstrap whose echo is retained never moves either.
        let (hub, mut rx) = starting_destination();
        accepted(&hub, "context-op", true);
        hub.set_status("destination", crate::core::Status::Running, None);
        hub.submit_context(
            "destination",
            "original".into(),
            vec![],
            "context-op".into(),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(carries_links(&hub, &dispatched(&hub, &mut rx)));
        finish_turn(&hub);
        hub.submit(
            "destination",
            "next".into(),
            vec![],
            Some("c-next".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(!carries_links(&hub, &dispatched(&hub, &mut rx)));
    }

    #[test]
    fn scheduled_and_managed_prompts_never_carry_or_consume_links() {
        let (hub, mut rx) = starting_destination();
        accepted(&hub, "context-op", true);
        hub.set_status("destination", crate::core::Status::Running, None);
        for cmid in ["__wakeup-1", "cowboy-retry", "managed-call:abc"] {
            assert!(carrier_claim(&hub, "destination", Some(cmid)).is_none());
            assert!(!carries_links(&hub, cmid));
        }
        hub.submit(
            "destination",
            "human".into(),
            vec![],
            Some("c-human".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(carries_links(&hub, &dispatched(&hub, &mut rx)));
    }

    #[test]
    fn requeue_keeps_user_text_that_only_resembles_the_preamble() {
        let (hub, _rx) = starting_destination();
        accepted(&hub, "context-op", true);
        let pasted = format!("{PREAMBLE_PREFIX}[] pasted by the user");
        hub.requeue_prompt(
            "destination",
            "joined".into(),
            vec![
                serde_json::json!({"type":"text","text":pasted}),
                serde_json::json!({"type":"text","text":"original"}),
            ],
            Some("context-op".into()),
            None,
            None,
        );
        let queue = hub.queue_and_drafts("destination", |_| true).unwrap().0;
        assert_eq!(queue[0].content.len(), 2);
        assert_eq!(queue[0].text, "joined");
    }

    #[test]
    fn split_block_and_nbsp_compact_skips_renewal_preamble_while_nel_is_not_command() {
        let split_compact = vec![
            agent_client_protocol::v1::schema::ContentBlock::from("\u{00a0}/com".to_owned()),
            agent_client_protocol::v1::schema::ContentBlock::from("pact".to_owned()),
        ];
        assert!(is_command_blocks(&[
            serde_json::json!({"type": "text", "text": "\u{00a0}/com"}),
            serde_json::json!({"type": "text", "text": "pact"}),
        ]));
        assert!(!is_command_blocks(&[serde_json::json!({
            "type": "text",
            "text": "\u{0085}/compact"
        })]));

        let (hub, _rx) = starting_destination();
        accepted(&hub, "context-op", false);
        hub.push(
            "destination",
            crate::core::Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": crate::context_rollover::MARKER,
                    "before": 3,
                }),
            },
        );
        hub.load_settings(vec![(
            key("destination"),
            serde_json::json!({
                "revision": 2,
                "applied_revision": 2,
                "sources": ["source"],
                "rollover": {
                    "before": 3,
                    "idle_ms": 60000,
                    "context_used": 1000,
                    "digest": { "recent_requests": ["earlier"] },
                },
            }),
        )]);
        let compact_out = prompt_content(
            &hub,
            "destination",
            Some("c-compact"),
            split_compact.clone(),
        )
        .expect("compact prompt allowed");
        assert_eq!(
            compact_out.len(),
            2,
            "split-block /compact must not prepend renewal preamble"
        );

        let ordinary_out = prompt_content(
            &hub,
            "destination",
            Some("c-ordinary"),
            vec![agent_client_protocol::v1::schema::ContentBlock::from(
                "hello".to_owned(),
            )],
        )
        .expect("ordinary prompt allowed");
        assert_eq!(
            ordinary_out.len(),
            2,
            "ordinary prompt gets renewal preamble"
        );
    }

    #[test]
    fn without_preamble_strips_recorded_preamble_after_linked_source_changes() {
        let hub = crate::core::Hub::new();
        hub.create_local_session(
            "destination".into(),
            "antigravity".into(),
            "/tmp".into(),
            "dest".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        hub.set_setting(
            key("destination"),
            serde_json::to_value(Context {
                revision: 1,
                applied_revision: 1,
                rollover: Some(crate::context_rollover::Rollover {
                    before: 12,
                    idle_ms: 2 * 3_600_000,
                    context_used: 300_000,
                    digest: crate::context_rollover::Digest {
                        first_request: Some("ship the feature".into()),
                        recent_requests: vec!["now fix the test".into()],
                        last_reply: Some("I changed x".into()),
                    },
                }),
                ..Default::default()
            })
            .unwrap(),
        );
        hub.mark_context_rolled_over("destination", 12, 1, 2);
        let built = prompt_content(
            &hub,
            "destination",
            Some("c-park"),
            vec![agent_client_protocol::v1::schema::ContentBlock::from(
                "user message".to_owned(),
            )],
        )
        .expect("builds with renewal preamble");
        assert_eq!(built.len(), 2);

        // Mutate/clear context after handoff so live reconstruction no longer matches.
        hub.set_setting(
            key("destination"),
            serde_json::to_value(Context::default()).unwrap(),
        );
        let stripped = without_preamble(&hub, "destination", Some("c-park"), built.clone());
        assert_eq!(stripped.len(), 1);
        assert_eq!(stripped[0]["text"], "user message");

        // A dispatch recorded before the rename must still strip its exact echo.
        let mut legacy = built;
        let saved = legacy[0]["text"].as_str().unwrap().replacen(
            PREAMBLE_PREFIX,
            "<system-reminder>\nLinked Cowboy sessions: ",
            1,
        );
        hub.record_generated_preambles("destination", "c-legacy", vec![saved.clone()]);
        legacy[0]["text"] = serde_json::json!(saved);
        assert_eq!(
            without_preamble(&hub, "destination", Some("c-legacy"), legacy),
            stripped
        );
    }
}
