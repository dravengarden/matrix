//! What only the Hub's memory knows of a session that should leave it for an
//! actor (`chg-n24pzc-hub-sunset`). It is only read here.
use std::collections::BTreeSet;

use super::rule_inputs::rule_status;
use super::{Hub, QueuedMessage, Session, Status, hub_queue, settings_keys as keys};
use crate::matrix_session_rules::{Status as RuleStatus, stop};
use crate::prompt_origin::PromptDispatchRecord;

/// The settings that an actor takes over.
const SETTINGS: &[&str] = &[
    keys::SESSION_QUEUE_PAUSED_PREFIX,
    keys::SESSION_PAUSE_REASON_PREFIX,
    keys::SESSION_HIBERNATED_PREFIX,
    keys::SESSION_FAILURE_HOLD_PREFIX,
    keys::SESSION_STOP_ASKED_PREFIX,
    keys::SESSION_AUTOMATIC_RESTART_PREFIX,
    keys::SESSION_RESOURCE_WAIT_PREFIX,
    keys::SESSION_HELD_SENDS_PREFIX,
    keys::SESSION_REMOVED_PROMPTS_PREFIX,
    keys::SESSION_DELIVERY_HOLD_PREFIX,
];

/// The Hub's side of the comparison before a move.
#[derive(Clone, Debug)]
pub struct Leaving {
    /// Why the session cannot go now, each by a short name. See also `awaited`.
    pub reasons: Vec<&'static str>,
    pub queue: Vec<QueuedMessage>,
    pub drafts: Vec<QueuedMessage>,
    pub title: String,
    pub config_preferences: serde_json::Value,
    pub paused: bool,
    pub status: Status,
    pub rule_status: RuleStatus,
    /// Only a restart ended its last turn, so its work may go on.
    pub interrupted_by_restart: bool,
    pub stop: stop::State,
    /// The row that a client edits, and its token.
    pub editing: Option<(String, Option<String>)>,
    /// It counts on wherever the session is: a client that is gone releases its
    /// row by this number, and must not release that of another.
    pub editing_epoch: u64,
    /// When the agent wants to be woken, and with which words.
    pub wakeup: Option<(i64, String)>,
    /// See [`Hub::unattended_wakeups`].
    pub unattended: u32,
    /// Those that move, by prefix, without the ones that say nothing.
    pub settings: Vec<(&'static str, Option<serde_json::Value>)>,
    /// The message IDs that the Hub takes for a repeat.
    pub known: BTreeSet<String>,
    /// Prompts whose echo the Hub did not see. After a restart it has only the end
    /// of a transcript, so only the whole one tells whether they arrived.
    pub awaited: BTreeSet<String>,
}

impl Leaving {
    /// A new session that the Hub never had.
    #[must_use]
    pub fn of_a_birth(
        queue: Vec<QueuedMessage>,
        drafts: Vec<QueuedMessage>,
        (title, config_preferences): (String, serde_json::Value),
        paused: bool,
        status: Status,
    ) -> Self {
        let ids = queue.iter().chain(&drafts);
        Self {
            known: ids.filter_map(|row| row.cmid.clone()).collect(),
            reasons: Vec::new(),
            queue,
            drafts,
            title,
            config_preferences,
            paused,
            status,
            rule_status: rule_status(status),
            interrupted_by_restart: false,
            stop: stop::State::default(),
            editing: None,
            editing_epoch: 0,
            wakeup: None,
            unattended: 0,
            settings: Vec::new(),
            awaited: BTreeSet::new(),
        }
    }

    /// Whether nothing happened between two looks.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        let rows = |s: &Self| serde_json::json!([s.queue, s.drafts]);
        let rest = |s: &Self| Self {
            queue: Vec::new(),
            drafts: Vec::new(),
            ..s.clone()
        };
        rows(self) == rows(other) && format!("{:?}", rest(self)) == format!("{:?}", rest(other))
    }
}

/// What the main Store has again of a session that comes back.
#[derive(Clone, Debug, Default)]
pub struct Returning {
    pub queue: Vec<QueuedMessage>,
    pub drafts: Vec<QueuedMessage>,
    pub title: Option<String>,
    pub config_preferences: Option<serde_json::Value>,
    pub paused: bool,
    pub stop: stop::State,
    /// See [`Leaving::editing`].
    pub editing: Option<(String, Option<String>)>,
    pub editing_epoch: u64,
    pub wakeup: Option<(i64, String)>,
    pub unattended: u32,
    /// Those that changed, by prefix.
    pub settings: Vec<(&'static str, serde_json::Value)>,
    pub dispatches: Vec<PromptDispatchRecord>,
    /// The draft of a prompt that may have arrived after all, and the message IDs under
    /// which it left. Its echo takes the draft away, unless somebody changed it.
    pub parked: Option<(QueuedMessage, Vec<String>)>,
    /// The message IDs of prompts of the actor whose text is in these rows or was shown.
    pub settled: BTreeSet<String>,
}

impl Hub {
    /// `None` when the Hub has no such session.
    #[must_use]
    pub fn session_leaving(&self, session_id: &str) -> Option<Leaving> {
        self.look_at_leaving(session_id, false)
    }

    /// The same, and if nothing keeps the session here, nobody gives the Hub
    /// anything for it from now on: it looks like one whose actor was not read
    /// yet, which is paused and busy for everyone. Until its actor has it, a
    /// client hears that its command was not stored.
    pub fn fence_for_actor(&self, session_id: &str) -> Option<Leaving> {
        self.look_at_leaving(session_id, true)
    }

    /// The same again, behind that fence.
    #[must_use]
    pub fn fenced_leaving(&self, session_id: &str) -> Option<Leaving> {
        let mut seen = self.look_at_leaving(session_id, false)?;
        if self.actor_view(session_id).is_none() {
            seen.reasons.retain(|why| *why != ACTOR);
        }
        Some(seen)
    }

    fn look_at_leaving(&self, session_id: &str, fence: bool) -> Option<Leaving> {
        let paused_output = self.output_is_behind(session_id);
        let in_ledger = self.output_is_in_ledger(session_id);
        let unattended = self.unattended_wakeups(session_id);
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let mut reasons = held(s);
        let elsewhere = [
            (self.is_actor_session(session_id), ACTOR),
            (paused_output, "output_paused"),
            (!in_ledger, "transcript"),
            (self.has_unsaved_rows(session_id), "unsaved_rows"),
            (
                s.delivery_hold != self.restored_delivery_hold(session_id),
                "delivery_hold",
            ),
            (self.execution_changing(session_id), "agent_advance"),
            (
                self.inner.context_edits.lock().contains(session_id),
                "context_edit",
            ),
        ];
        reasons.extend(elsewhere.iter().filter(|(is, _)| *is).map(|(_, why)| *why));
        let mut known = known(s);
        {
            let claims = self.inner.notice_claims.lock();
            let parked = claims.parked_recovery_cmids.get(session_id);
            known.extend(parked.into_iter().flatten().cloned());
        }
        let setting =
            |prefix: &&'static str| (*prefix, self.setting(&format!("{prefix}{session_id}")));
        let seen = Leaving {
            queue: s.queue.clone(),
            drafts: s.drafts.clone(),
            title: s.meta.title.clone(),
            config_preferences: s.config_preferences.clone(),
            paused: s.meta.paused,
            status: s.meta.status,
            rule_status: rule_status(s.meta.status),
            interrupted_by_restart: self.cut_off_by_restart(s),
            stop: s.exit_flags,
            editing: (s.editing.clone()).map(|row| (row, s.editing_token.clone())),
            editing_epoch: s.editing_epoch,
            wakeup: (s.committed_wakeup.clone()).map(|(_, at_ms, prompt)| (at_ms, prompt)),
            unattended,
            settings: SETTINGS.iter().map(setting).collect(),
            known,
            awaited: s.pending_echoes.keys().cloned().collect(),
            reasons,
        };
        if fence && seen.reasons.is_empty() {
            // Still under the session lock, so nothing comes in between.
            let mut actors = self.inner.actor_sessions.lock();
            actors.views.insert(session_id.to_owned(), None);
        }
        Some(seen)
    }

    /// The session stays after all.
    pub fn lift_actor_fence(&self, session_id: &str) {
        {
            let mut actors = self.inner.actor_sessions.lock();
            if !matches!(actors.views.get(session_id), Some(None)) {
                return;
            }
            actors.views.remove(session_id);
        }
        // Those that went off meanwhile found no queue.
        let (wakeup, drafts) = {
            let sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get(session_id) else {
                return;
            };
            (s.committed_wakeup.clone(), due(&s.drafts))
        };
        if let Some((generation, at_ms, prompt)) = wakeup {
            self.arm_wakeup_timer(session_id, generation, at_ms, prompt);
        }
        for (draft, at_ms) in drafts {
            self.arm_draft_timer(session_id, &draft, at_ms);
        }
        self.publish_pending_snapshot(session_id, &[]);
        self.broadcast_session(session_id);
    }

    /// The actor has the session. The Hub's own rows of it are old from now on.
    pub fn left_for_actor(&self, session_id: &str) {
        let timers: Vec<String> = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            s.queue.clear();
            s.explicit = hub_queue::ExplicitIntent::default();
            (s.editing, s.editing_token) = (None, None);
            s.delivery_hold = None;
            s.committed_wakeup = None;
            // A worker that an actor starts is never started by hand.
            s.sent_by_hand.clear();
            // The timers of the actor find them again.
            s.deferred_scheduled_drafts.clear();
            let scheduled = |draft: QueuedMessage| draft.schedule.is_some().then_some(draft.id);
            s.drafts.drain(..).filter_map(scheduled).collect()
        };
        self.forget_stored_rows(session_id);
        for draft in timers {
            self.cancel_draft_timer(session_id, &draft);
        }
    }

    /// The Hub has the session again. This is what a start would load of it.
    /// Nothing leaves by it.
    pub fn returned_from_actor(&self, session_id: &str, back: Returning) {
        for (prefix, value) in back.settings {
            self.set_setting(format!("{prefix}{session_id}"), value);
        }
        let hold = self.restored_delivery_hold(session_id);
        let needs_person = self.restored_pause_reason(session_id);
        let timers: Vec<(String, i64)> = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            (s.queue, s.drafts) = (back.queue, back.drafts);
            let mut corrected = false;
            s.explicit =
                hub_queue::ExplicitIntent::restored(self, session_id, &mut s.queue, &mut corrected);
            s.meta.title = back.title.unwrap_or_else(|| s.meta.title.clone());
            if let Some(preferences) = back.config_preferences {
                s.config_preferences = preferences;
            }
            s.meta.paused = back.paused || needs_person;
            s.pause_needs_person = needs_person;
            s.exit_flags = back.stop;
            s.delivery_hold = hold;
            let (row, token) = back.editing.unzip();
            (s.editing, s.editing_token) = (row, token.flatten());
            s.editing_epoch = back.editing_epoch;
            self.forget_actor(session_id);
            due(&s.drafts)
        };
        self.hydrate_prompt_dispatches(back.dispatches);
        for (draft, at_ms) in timers {
            self.arm_draft_timer(session_id, &draft, at_ms);
        }
        self.returned_wakeup(session_id, back.wakeup, back.unattended);
        if let Some((draft, left_as)) = back.parked {
            self.note_returned_draft(session_id, &draft, &left_as);
        }
        // Their text is in the main Store by now, or was shown. A start that finds such a
        // record ends it as well.
        self.end_actor_attempts(session_id, &back.settled);
        self.publish_pending_snapshot(session_id, &[]);
        self.broadcast_session(session_id);
    }
}

/// The timers of its drafts.
fn due(drafts: &[QueuedMessage]) -> Vec<(String, i64)> {
    let due = |draft: &QueuedMessage| Some((draft.id.clone(), draft.schedule.as_ref()?.fire_at_ms));
    drafts.iter().filter_map(due).collect()
}

const ACTOR: &str = "actor";

fn held(s: &Session) -> Vec<&'static str> {
    let running = matches!(s.meta.status, Status::Starting | Status::Busy);
    let on_its_way = s.in_flight
        || s.dispatch_pending.is_some()
        || s.durable_handoff_head.is_some()
        || !s.in_flight_dispatch_cmids.is_empty()
        || !s.pending_retired_dispatches.is_empty()
        || s.active_echo.is_some();
    // One that another session took over may go: its actor is told so each time.
    let fences = &s.handoff_fences;
    let handoff = fences.cancel_pending || fences.transfer_pending || fences.waiting_wake.is_some();
    let drafts = !s.reserved_recovery_cmids.is_empty() || s.activating_recovery_drafts.locks_any();
    [
        (running || s.active_turn_id.is_some(), "turn"),
        (on_its_way, "prompt_in_flight"),
        (s.meta.background_tasks > 0, "background_tasks"),
        (s.meta.awaiting.is_some(), "awaits_answer"),
        (s.clear_pending, "clear_pending"),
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
        (drafts, "draft_activation"),
        // Its answer from the Store comes in a moment.
        (s.pending_wakeup_generation.is_some(), "wakeup"),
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
            "refuses while something is open, an echo unless the transcript has it",
            "trash_pending clear_pending active_turn_id lineage_pins unpersisted_min_seq \
             handoff_fences native_fork_staging cold_tail history_unavailable output_pause \
             steer_reservations in_flight \
             dispatch_pending durable_handoff_head pending_echoes pending_retired_dispatches \
             reserved_recovery_cmids in_flight_dispatch_cmids activating_recovery_drafts \
             pending_wakeup_generation active_echo",
        ),
        (
            "goes to the actor",
            "queue drafts config_preferences exit_flags dispatched_cmids dispatched_origins \
             committed_parked_cmids meta log editing editing_token editing_epoch \
             delivery_hold committed_wakeup",
        ),
        (
            "is found again by the timers, which start on both ways",
            "deferred_scheduled_drafts",
        ),
        (
            "goes to the actor from the Store, where each change is written with its rows",
            "explicit pause_needs_person",
        ),
        (
            "belongs to a prompt on its way, and there is none",
            "in_flight_epoch pending_echo_order \
             turn_completion_latched active_turn_compacting wakeup_generation",
        ),
        ("an index of another field", "dispatched_origin_order"),
        (
            "ends: neither the actor nor a session that comes back starts by hand",
            "sent_by_hand",
        ),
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
    fn a_session_that_comes_back_ends_the_settled_records_of_its_actor() {
        let hub = hub();
        let row = |command: &str, attempt: Option<&str>| {
            let prompt = serde_json::json!({"cmid": command, "actor_attempt": attempt});
            serde_json::json!({"command_id": command, "prompt": prompt})
        };
        let rows = [
            row("its", Some("attempt")),
            row("open", Some("another")),
            row("of-the-hub", None),
        ];
        let key = format!("{}s", keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX);
        let value = serde_json::json!({"prompts": rows, "seen_receipts": ["seen"]});
        hub.set_setting(key.clone(), value);
        let settled = ["attempt", "of-the-hub"].map(str::to_owned).into();
        let back = Returning {
            settled,
            ..Returning::default()
        };
        hub.returned_from_actor("s", back);
        let left = hub.setting(&key).unwrap();
        let wanted = serde_json::json!({"prompts": rows[1..], "seen_receipts": ["seen"]});
        assert_eq!(left, wanted);
    }

    #[tokio::test]
    async fn what_a_person_sent_by_hand_starts_nothing_once_the_session_left() {
        let hub = hub();
        let session = "s";
        hub.set_paused(session, true);
        let person = crate::prompt_origin::RequestCaller::Person;
        let id = Some("typed".to_owned());
        let send = async { hub.submit(session, "go".to_owned(), Vec::new(), id, &person) };
        assert!(crate::core::signed_in(true, send).await.admitted());
        assert!(hub.sent_by_hand(session, "typed"));

        let left = hub.fence_for_actor(session).unwrap();
        hub.left_for_actor(session);
        assert!(!hub.sent_by_hand(session, "typed"));
        let back = Returning {
            queue: left.queue,
            ..Returning::default()
        };
        hub.returned_from_actor(session, back);
        assert!(hub.has_queued_cmid(session, "typed"));
        assert!(!hub.sent_by_hand(session, "typed"));
    }

    #[test]
    fn an_echo_that_did_not_come_is_named_and_left_to_the_transcript() {
        let hub = hub();
        {
            let mut sessions = hub.inner.sessions.lock();
            let s = sessions.get_mut("s").unwrap();
            let owner = crate::prompt_origin::DeliveryOrigin::Owner;
            s.pending_echoes.insert("sent".to_owned(), (owner, 1));
        }
        let leaving = hub.session_leaving("s").unwrap();
        assert_eq!(leaving.reasons, Vec::<&str>::new());
        assert!(leaving.awaited.iter().eq(["sent"]));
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
            ("closing", |s| s.trash_pending = true),
            ("capture", |s| s.lineage_pins = 1),
            ("handoff", |s| s.handoff_fences.transfer_pending = true),
            ("fork_staging", |s| s.native_fork_staging = true),
            ("history_unavailable", |s| s.history_unavailable = true),
            ("output_paused", |s| s.output_pause = Some("why")),
            ("transcript", |s| s.unpersisted_min_seq = Some(1)),
            // The setting does not say so.
            ("delivery_hold", |s| s.delivery_hold = Some("op".to_owned())),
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
