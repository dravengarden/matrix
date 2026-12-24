//! What only the Hub's memory knows of a session that should leave it for an
//! actor (`chg-n24pzc-hub-sunset`). It is only read here.
use std::collections::BTreeSet;

use super::rule_inputs::rule_status;
use super::{Hub, QueuedMessage, Session, Status};
use crate::matrix_session_rules::{Status as RuleStatus, stop};

/// The Hub's side of the comparison before a move.
#[derive(Clone, Debug)]
pub struct Leaving {
    /// Why the session cannot go now, each by a short name.
    pub reasons: Vec<&'static str>,
    pub queue: Vec<QueuedMessage>,
    pub drafts: Vec<QueuedMessage>,
    pub title: String,
    pub config_preferences: serde_json::Value,
    pub paused: bool,
    pub status: Status,
    pub rule_status: RuleStatus,
    pub stop: stop::State,
    /// The message IDs that the Hub takes for a repeat.
    pub known: BTreeSet<String>,
}

impl Hub {
    /// `None` when the Hub has no such session.
    #[must_use]
    pub fn session_leaving(&self, session_id: &str) -> Option<Leaving> {
        let actor = self.is_actor_session(session_id);
        let paused_output = self.output_is_behind(session_id);
        let in_ledger = self.output_is_in_ledger(session_id);
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let mut reasons = held(s);
        let elsewhere = [
            (actor, "actor"),
            (paused_output, "output_paused"),
            (!in_ledger, "transcript"),
            (self.has_unsaved_rows(session_id), "unsaved_rows"),
        ];
        reasons.extend(elsewhere.iter().filter(|(is, _)| *is).map(|(_, why)| *why));
        let mut known = known(s);
        let claims = self.inner.notice_claims.lock();
        let parked = claims.parked_recovery_cmids.get(session_id);
        known.extend(parked.into_iter().flatten().cloned());
        Some(Leaving {
            reasons,
            queue: s.queue.clone(),
            drafts: s.drafts.clone(),
            title: s.meta.title.clone(),
            config_preferences: s.config_preferences.clone(),
            paused: s.meta.paused,
            status: s.meta.status,
            rule_status: rule_status(s.meta.status),
            stop: s.exit_flags,
            known,
        })
    }
}

fn held(s: &Session) -> Vec<&'static str> {
    let running = matches!(s.meta.status, Status::Starting | Status::Busy);
    let on_its_way = s.in_flight
        || s.dispatch_pending.is_some()
        || s.durable_handoff_head.is_some()
        || !s.in_flight_dispatch_cmids.is_empty()
        || !s.pending_echoes.is_empty()
        || !s.pending_retired_dispatches.is_empty()
        || s.active_echo.is_some();
    // One that another session took over may go: its actor is told so each time.
    let fences = &s.handoff_fences;
    let handoff = fences.cancel_pending || fences.transfer_pending || fences.waiting_wake.is_some();
    let drafts = !s.reserved_recovery_cmids.is_empty() || s.activating_recovery_drafts.locks_any();
    let wakeup = s.pending_wakeup_generation.is_some() || s.committed_wakeup.is_some();
    [
        (running || s.active_turn_id.is_some(), "turn"),
        (on_its_way, "prompt_in_flight"),
        (s.meta.background_tasks > 0, "background_tasks"),
        (s.meta.awaiting.is_some(), "awaits_answer"),
        (s.clear_pending, "clear_pending"),
        (s.meta.trashed_at_ms.is_some(), "in_trash"),
        (s.trash_pending || s.meta.closing, "closing"),
        (s.meta.system, "system"),
        (s.lineage_pins > 0, "capture"),
        (handoff, "handoff"),
        (s.native_fork_staging, "fork_staging"),
        (s.cold_tail.is_some(), "not_resident"),
        (s.history_unavailable, "history_unavailable"),
        (s.output_pause.is_some(), "output_paused"),
        (s.unpersisted_min_seq.is_some(), "transcript"),
        (!s.steer_reservations.is_empty(), "steer"),
        (s.delivery_hold.is_some(), "delivery_hold"),
        (s.editing.is_some(), "editing"),
        (!s.deferred_scheduled_drafts.is_empty(), "deferred_draft"),
        (drafts, "draft_activation"),
        (wakeup, "wakeup"),
    ]
    .into_iter()
    .filter_map(|(is, why)| is.then_some(why))
    .collect()
}

/// The places that `Hub::prompt_already_accepted` looks at.
fn known(s: &Session) -> BTreeSet<String> {
    let rows = s.queue.iter().chain(&s.drafts);
    rows.filter_map(|row| row.cmid.clone())
        .chain(s.dispatched_cmids.iter().map(|seen| seen.cmid.clone()))
        .chain(s.dispatched_origins.keys().cloned())
        .chain(s.committed_parked_cmids.iter().cloned())
        .chain(s.log.iter().filter_map(|entry| entry.cmid.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Envelope, Event, SessionOrigin};

    /// What becomes of every field of the Hub's session when it leaves. A new
    /// field has to be named here, and in `held` or `known` if the move must
    /// know of it.
    const FIELDS: &[(&str, &str)] = &[
        (
            "refuses while something is open",
            "trash_pending clear_pending active_turn_id lineage_pins unpersisted_min_seq \
             handoff_fences native_fork_staging cold_tail history_unavailable output_pause \
             editing deferred_scheduled_drafts steer_reservations in_flight delivery_hold \
             dispatch_pending durable_handoff_head pending_echoes pending_retired_dispatches \
             reserved_recovery_cmids in_flight_dispatch_cmids activating_recovery_drafts \
             pending_wakeup_generation committed_wakeup active_echo",
        ),
        (
            "goes to the actor",
            "queue drafts config_preferences exit_flags dispatched_cmids dispatched_origins \
             committed_parked_cmids meta log",
        ),
        (
            "goes to the actor from the Store, where each change is written with its rows",
            "explicit",
        ),
        (
            "belongs to an open editor or to a prompt on its way, and there is none",
            "editing_token editing_epoch in_flight_epoch pending_echo_order \
             turn_completion_latched active_turn_compacting wakeup_generation",
        ),
        ("an index of another field", "dispatched_origin_order"),
        (
            "stays with the Hub, which still has the worker and the transcript",
            "worker_background startup_history_only pending_actions usage_evidence \
             compaction_usage history_boundary code_incarnation machine_lineage runtime_epochs \
             provider_auth_recovery_attempt restored_context_has_user_message log_bytes \
             event_count reached_start next_seq owner_turn_seq owner_turn_absent last_activity \
             last_model_activity config_options config_previews restored_last_event_at_ms \
             lifecycle_epoch provider_generation_missing mobile_review",
        ),
    ];

    #[test]
    fn every_field_of_the_hubs_session_is_decided() {
        let source = include_str!("../core.rs");
        let (_, rest) = source.split_once("\nstruct Session {\n").unwrap();
        let (fields, _) = rest.split_once("\n}\n").unwrap();
        let fields: BTreeSet<_> = fields
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .filter_map(|line| line.strip_prefix("    ")?.split_once(':'))
            .map(|(name, _)| name)
            .filter(|name| name.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
            .collect();
        let listed: Vec<_> = FIELDS
            .iter()
            .flat_map(|(_, names)| names.split_whitespace())
            .collect();
        let once: BTreeSet<_> = listed.iter().copied().collect();
        assert_eq!(once.len(), listed.len(), "one entry for each field");
        assert_eq!(fields, once);
    }

    fn hub() -> Hub {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "t".to_owned(),
            SessionOrigin::Web,
            false,
        );
        hub.set_status("s", Status::Running, None);
        hub.keep_output_in_ledger("s");
        hub
    }

    #[test]
    fn an_idle_session_has_nothing_against_it() {
        let hub = hub();
        let leaving = hub.session_leaving("s").unwrap();
        assert_eq!(leaving.reasons, Vec::<&str>::new());
        assert!(hub.session_leaving("other").is_none());
    }

    #[test]
    fn whatever_is_open_in_memory_is_named() {
        type Change = fn(&mut Session);
        let cases: &[(&str, Change)] = &[
            ("turn", |s| s.meta.status = Status::Busy),
            ("turn", |s| s.meta.status = Status::Starting),
            ("turn", |s| s.active_turn_id = Some("t".to_owned())),
            ("prompt_in_flight", |s| s.in_flight = true),
            ("prompt_in_flight", |s| s.dispatch_pending = Some(1)),
            ("background_tasks", |s| s.meta.background_tasks = 1),
            ("clear_pending", |s| s.clear_pending = true),
            ("in_trash", |s| s.meta.trashed_at_ms = Some(1)),
            ("closing", |s| s.trash_pending = true),
            ("capture", |s| s.lineage_pins = 1),
            ("handoff", |s| s.handoff_fences.transfer_pending = true),
            ("fork_staging", |s| s.native_fork_staging = true),
            ("history_unavailable", |s| s.history_unavailable = true),
            ("output_paused", |s| s.output_pause = Some("why")),
            ("transcript", |s| s.unpersisted_min_seq = Some(1)),
            ("delivery_hold", |s| s.delivery_hold = Some("op".to_owned())),
            ("editing", |s| s.editing = Some("row".to_owned())),
            ("deferred_draft", |s| {
                s.deferred_scheduled_drafts.push("d".to_owned());
            }),
            ("draft_activation", |s| {
                s.reserved_recovery_cmids.insert("c".to_owned());
            }),
            ("wakeup", |s| s.pending_wakeup_generation = Some(1)),
        ];
        for (name, change) in cases {
            let hub = hub();
            change(hub.inner.sessions.lock().get_mut("s").unwrap());
            assert_eq!(hub.session_leaving("s").unwrap().reasons, [*name]);
        }
        let hub = hub();
        hub.show_actor("s", None);
        assert_eq!(hub.session_leaving("s").unwrap().reasons, ["actor"]);
    }

    #[test]
    fn every_id_that_the_hub_takes_for_a_repeat_is_known() {
        let hub = hub();
        let row = |cmid: &str| {
            serde_json::from_value::<QueuedMessage>(serde_json::json!({"id": cmid, "cmid": cmid}))
                .unwrap()
        };
        {
            let mut sessions = hub.inner.sessions.lock();
            let s = sessions.get_mut("s").unwrap();
            s.queue.push(row("queued"));
            s.drafts.push(row("draft"));
            Hub::note_dispatched(s, Some("sent"));
            s.committed_parked_cmids.push_back("parked".to_owned());
            s.log.push(Envelope {
                session_id: "s".to_owned(),
                seq: 1,
                cmid: Some("echoed".to_owned()),
                event: Event::Lifecycle {
                    status: Status::Running,
                    detail: None,
                },
            });
        }
        let known = hub.session_leaving("s").unwrap().known;
        for cmid in ["queued", "draft", "sent", "parked", "echoed"] {
            assert!(hub.is_cmid_known_in_hub("s", cmid), "{cmid}");
            assert!(known.contains(cmid), "{cmid}");
        }
    }
}
