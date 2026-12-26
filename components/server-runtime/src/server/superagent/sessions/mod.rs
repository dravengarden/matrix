//! Dark adapter for already authorized work. No Hub, scheduler, policy grants or
//! worker calls. Metadata and controller gates belong to the caller. Keep the
//! policy reservation through admission and check it again before delivery.
use anyhow::{Context as _, Result, ensure};
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;
use serde_json::Value;

use crate::{
    actor_ledger::{Connection, LedgerReads as _, TransitionPriority},
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost, Turn},
    core::{ActorFacts, SessionMeta},
    home_admission::AdmissionOrigin,
    matrix_session_rules::session::{Command as Rule, Kind, New, Origin, State, Text as Given},
    server::{
        external_intake::dispatch_id_for,
        session_actor::{self, Command, Reply, Text},
        session_maintenance::actor_queues::{ActorDrain, ActorHead},
    },
    session_import::{MARK, PROVIDERS, StoredSession},
    session_rows,
    superagent::{DispatchContext, PROMPT_PREFIX},
    trigger_rules,
};

mod rules;
#[cfg(test)]
mod tests;

pub(in crate::server) struct Sessions<'a, B, E> {
    pub host: &'a ActorRuntimeHost<B, E>,
    pub scope: &'a str,
}

/// Retained fields and admission facts for this incarnation only.
pub(in crate::server) struct Member<'a> {
    meta: &'a SessionMeta,
    generation: u64,
    facts: ActorFacts,
}

struct Stamp {
    id: String,
    generation: u64,
    revision: i64,
}

impl Stamp {
    fn check(&self, db: &Connection, scope: &str) -> Result<()> {
        let current: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM actors WHERE actor=?1 AND owner_scope=?2 AND revision=?3
             AND NOT EXISTS (SELECT 1 FROM deleted WHERE actor=?1))",
            (format!("session:{}", self.id), scope, self.revision),
            |row| row.get(0),
        )?;
        ensure!(
            current && session_rows::generation(db, &self.id)? == Some(self.generation),
            "peer changed"
        );
        Ok(())
    }
}

// The actor has inserted its own request row and effect in this transaction.
// If the context held the prompt, do not leave an automatic prompt queued.
// A changed correlation route must not claim the same incident.
fn check_intake(db: &Connection, receipt: i64, target: &str, key: &str) -> Result<()> {
    let sent: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM effects WHERE receipt=?)",
        [receipt],
        |row| row.get(0),
    )?;
    ensure!(sent, "trigger did not leave immediately");
    let elsewhere: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_session_commands
         WHERE kind='request' AND id=? AND session_id<>?)",
        (key, target),
        |row| row.get(0),
    )?;
    ensure!(!elsewhere, "trigger already handled elsewhere");
    Ok(())
}

pub(in crate::server) struct View<'a> {
    ledger: &'a crate::actor_ledger::Ledger,
    scope: &'a str,
    meta: &'a SessionMeta,
    facts: ActorFacts,
    state: State,
    stamp: Stamp,
    head: Option<ActorHead>,
}

impl<'a> Member<'a> {
    /// Bind the retained projection to the Store snapshot that supplied it.
    /// Moving, held, missing or older marks give no admission.
    pub fn from_store(
        meta: &'a SessionMeta,
        stored: &StoredSession,
        facts: ActorFacts,
    ) -> Result<Self> {
        ensure!(
            stored.id == meta.id
                && stored.columns.get("provider").and_then(Value::as_str)
                    == Some(meta.provider.as_str())
                && stored.columns.get("owner_user_id")
                    == Some(&serde_json::to_value(&meta.owner_user_id)?)
                && !stored.providers.is_empty()
                && stored
                    .providers
                    .iter()
                    .all(|provider| PROVIDERS.contains(&provider.as_str())),
            "stale session metadata"
        );
        let mark = stored.settings.get(MARK).context("missing session mark")?;
        let generation = mark
            .get("generation")
            .and_then(Value::as_u64)
            .context("missing generation")?;
        ensure!(
            mark == &serde_json::json!({"state":"moved","generation":generation}),
            "session unavailable"
        );
        let key = crate::core::settings::RetainedKey::from_prefix(
            crate::core::settings_keys::SESSION_TRIGGER_PREFIX,
        )
        .context("trigger is no longer a retained setting")?;
        let trigger = stored
            .settings
            .get(key.prefix())
            .filter(|v| !v.is_null())
            .cloned()
            .map(serde_json::from_value::<crate::core::TriggerSessionMeta>)
            .transpose()?;
        ensure!(trigger == meta.trigger, "trigger changed");
        Ok(Self {
            meta,
            generation,
            facts,
        })
    }

    fn read(
        self,
        db: &Connection,
        ledger: &'a crate::actor_ledger::Ledger,
        scope: &'a str,
    ) -> Result<View<'a>> {
        let Self {
            meta,
            generation,
            facts,
        } = self;
        ensure!(
            PROVIDERS.contains(&meta.provider.as_str()),
            "provider stays outside the actor"
        );
        ensure!(
            generation > 0 && session_rows::generation(db, &meta.id)? == Some(generation),
            "stale session owner"
        );
        let (revision, bytes): (i64, Vec<u8>) = db.query_row(
            "SELECT revision,state FROM actors WHERE actor=?1 AND owner_scope=?2
             AND NOT EXISTS (SELECT 1 FROM deleted WHERE actor=?1)",
            (format!("session:{}", meta.id), scope),
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut envelope: Value = serde_json::from_slice(&bytes)?;
        let state = session_actor::load(envelope.get_mut("state").map(Value::take))?;
        ensure!(rules::available(meta, &state), "session unavailable");
        let stamp = Stamp {
            id: meta.id.clone(),
            generation,
            revision,
        };
        let account = (meta.provider.clone(), meta.provider_account_id.as_str().to_owned());
        let payer = crate::actor_ledger::PromptPayer::new(format!("session:{}", meta.id), Some(account));
        let head = session_actor::queue::projected_head(db, &state, &facts.context, &payer)?;
        Ok(View {
            head,
            ledger,
            scope,
            meta,
            facts,
            state,
            stamp,
        })
    }
}

impl View<'_> {
    pub fn head(&self) -> Option<ActorHead> {
        self.head.clone()
    }

    pub fn active(&self, key: &str) -> bool {
        trigger_rules::active(self.meta, key)
    }

    pub fn expired(&self, pins: Option<u32>, now_ms: i64) -> bool {
        !self.state.stop_asked
            && self.state.sent.is_none()
            && self.state.status != crate::matrix_session_rules::Status::Busy
            && trigger_rules::expired(
                self.meta,
                !self.state.flight.free(),
                self.state.queue.len(),
                pins,
                now_ms,
            )
    }

    fn decide(&self, rule: Rule, text: Option<String>, request: Option<String>) -> Command {
        Command::Decide {
            rule,
            open: self.facts.open,
            unread: self.facts.unread,
            context: self.facts.context.clone(),
            text: text.map(|text| Text {
                text,
                content: Vec::new(),
            }),
            request,
            again: false,
        }
    }
}

impl<B: PoolBackend, E: ActorPackExecutor> Sessions<'_, B, E> {
    /// Blocking, like the host's actor_state. Pair reads share a single snapshot.
    pub fn read<'a>(&'a self, member: Member<'a>) -> Result<View<'a>> {
        self.host.ledger().read(|db| {
            let tx = db.unchecked_transaction()?;
            member.read(&tx, self.host.ledger(), self.scope)
        })
    }

    /// Check a pending effect against a fresh snapshot before the worker
    /// boundary. This does not replace the caller's final policy checks.
    pub fn current(
        &self,
        target: Member<'_>,
        epoch: u64,
        cmid: Option<&str>,
        supervision: Option<(Member<'_>, &DispatchContext)>,
    ) -> Result<bool> {
        self.host.ledger().read(|db| {
            let tx = db.unchecked_transaction()?;
            let target = target.read(&tx, self.host.ledger(), self.scope)?;
            if !rules::pending(&target, epoch, cmid) {
                return Ok(false);
            }
            let Some((peer, context)) = supervision else {
                return Ok(!cmid.is_some_and(|id| id.starts_with(PROMPT_PREFIX)));
            };
            let peer = peer.read(&tx, self.host.ledger(), self.scope)?;
            Ok(cmid.is_some_and(|id| id.starts_with(PROMPT_PREFIX))
                && rules::participants(&target, &peer, context)
                && rules::participates(&peer)
                && super::scope::live(target.meta)
                && target.state.queue.is_empty())
        })
    }

    pub fn pair<'a>(
        &'a self,
        target: Member<'a>,
        peer: Member<'a>,
        context: &DispatchContext,
    ) -> Result<(View<'a>, View<'a>)> {
        self.host.ledger().read(|db| {
            let tx = db.unchecked_transaction()?;
            let target = target.read(&tx, self.host.ledger(), self.scope)?;
            let peer = peer.read(&tx, self.host.ledger(), self.scope)?;
            ensure!(rules::pair(&target, &peer, context), "supervision held");
            Ok((target, peer))
        })
    }

    /// Same operation on retry. A replay yields no second delivery. A changed
    /// session or peer aborts the transaction including the proposed effect.
    async fn commit(
        &self,
        target: View<'_>,
        peer: Option<View<'_>>,
        op: &str,
        command: Command,
        intake: Option<String>,
    ) -> Result<Option<Reply>> {
        let here =
            |v: &View<'_>| std::ptr::eq(v.ledger, self.host.ledger()) && v.scope == self.scope;
        ensure!(
            here(&target) && peer.as_ref().is_none_or(here),
            "another Home"
        );
        let target = target.stamp;
        let peer = peer.map(|v| v.stamp);
        let turn = Turn {
            actor: &format!("session:{}", target.id),
            component: Some("session"),
            delivery: None,
            owner_scope: self.scope,
            origin: AdmissionOrigin::LocalLoopback,
            home_epoch: self.host.ledger().epoch(),
            op_id: &format!("session/{}/{op}", target.id),
            created_at_ms: chrono::Utc::now().timestamp_millis(),
            priority: TransitionPriority::Background,
            input: serde_json::to_value(command)?,
        };
        let scope = self.scope.to_owned();
        let guard: crate::actor_runtime::CoreRows = Box::new(move |home, receipt| {
            let db = home.db();
            ensure!(
                target.revision.checked_add(1) == Some(receipt.revision)
                    && session_rows::generation(db, &target.id)? == Some(target.generation),
                "target changed"
            );
            if let Some(peer) = peer {
                peer.check(db, &scope)?;
            }
            if let Some(key) = intake {
                check_intake(db, receipt.id, &target.id, &key)?;
            }
            Ok(())
        });
        let outcome = self.host.turn_reply(&turn, Some(guard)).await?;
        outcome
            .reply
            .map(serde_json::from_value)
            .transpose()
            .map_err(Into::into)
    }

    /// Only the existing intake path supplies prompts. Never revive or force
    /// through a pause, or use another operation after an uncertain outcome.
    pub async fn intake(
        &self,
        target: View<'_>,
        correlation: &str,
        key: &str,
        text: String,
    ) -> Result<Option<Reply>> {
        ensure!(
            !key.trim().is_empty() && target.active(correlation) && rules::idle(&target),
            "trigger held"
        );
        let id = &target.meta.id;
        let cmid = format!("intake:{}", dispatch_id_for(key, id));
        let request = format!("intake/{}", crate::admin::hex_sha256(key.as_bytes()));
        let op = format!("client/submit/{cmid}");
        let hash = crate::admin::hex_sha256(format!("{id}/{op}").as_bytes());
        let rule = Rule::Submit {
            new: New {
                id: format!("i{}", &hash[..24]),
                cmid: Some(cmid),
                kind: Kind::Prompt,
                text: Given::Given,
            },
            by: Origin::Automation,
            origin: Some(Origin::Automation),
            front: false,
            managed: false,
        };
        let command = target.decide(rule, Some(text), Some(request.clone()));
        self.commit(target, None, &op, command, Some(request)).await
    }

    pub async fn supervise(
        &self,
        target: View<'_>,
        peer: View<'_>,
        supervision: DispatchContext,
        operation: &str,
        text: String,
    ) -> Result<Option<Reply>> {
        ensure!(
            !operation.is_empty() && rules::pair(&target, &peer, &supervision),
            "supervision held"
        );
        let cmid = format!("{PROMPT_PREFIX}{operation}");
        let op = format!("client/{cmid}");
        let command = Command::Supervise {
            cmid,
            text: Text {
                text,
                content: Vec::new(),
            },
            open: target.facts.open,
            unread: target.facts.unread,
            context: target.facts.context.clone(),
            pair: true,
            supervision,
        };
        self.commit(target, Some(peer), &op, command, None).await
    }

    /// Only a drain already admitted by the maintenance round. A changed
    /// intent, displaced row or Stop requires a fresh decision.
    pub async fn resume(
        &self,
        target: View<'_>,
        admitted: &ActorHead,
        waits: bool,
    ) -> Result<Option<Reply>> {
        let order = rules::maintenance(&target, admitted, waits).context("queue held")?;
        let op = format!("drain/{}/{}", order.row, target.stamp.revision);
        let command = target.decide(
            Rule::Drain {
                by: order.by,
                row: Some(order.row.clone()),
                revive: order.revive,
            },
            None,
            None,
        );
        self.commit(target, None, &op, command, None).await
    }
}
