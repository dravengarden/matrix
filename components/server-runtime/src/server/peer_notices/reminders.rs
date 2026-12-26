//! Bounded advisory reminder state of one peer watch.
use super::*;
use crate::core::WorkOwner;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reminder {
    Approval,
    Question,
    Idle,
}

/// Bounded reminder state of one watch. Each pending request is reminded
/// once, timed from when the watch first saw that request id; the idle
/// reminder counts only unheld time and is sent once per watch; never more
/// than [`MAX_REMINDERS`]. A reminder still queued in the sender when its
/// condition clears (or the watch ends) is withdrawn, so a stale reminder
/// never starts a sender turn.
#[derive(Default)]
pub(super) struct Reminders {
    pub(super) sent: usize,
    pub(super) first_seen: std::collections::HashMap<String, Instant>,
    pub(super) reminded: std::collections::HashSet<String>,
    pub(super) unheld_since: Option<Instant>,
    pub(super) idle_sent: bool,
    /// Reminders that may still sit in the sender's queue.
    pub(super) outstanding: Vec<(Reminder, Vec<String>, String)>,
    /// The way to a sender that has an actor.
    pub(super) actors: Option<work_commands::Sessions>,
}

impl Reminders {
    pub(super) fn from_saved(saved: &[SavedReminder]) -> Self {
        Self {
            sent: saved
                .iter()
                .filter_map(SavedReminder::index)
                .max()
                .unwrap_or(0),
            reminded: saved
                .iter()
                .flat_map(|entry| entry.ids.iter().cloned())
                .collect(),
            idle_sent: saved.iter().any(|entry| entry.kind == Reminder::Idle),
            ..Self::default()
        }
    }

    pub(super) fn next(
        &mut self,
        seen: &Observed,
        now: Instant,
    ) -> Option<(Reminder, Vec<String>)> {
        let pending: std::collections::HashSet<&String> =
            seen.approvals.iter().chain(&seen.questions).collect();
        self.first_seen.retain(|id, _| pending.contains(id));
        for id in &pending {
            self.first_seen.entry((*id).clone()).or_insert(now);
        }
        self.unheld_since = seen.idle.map(|_| self.unheld_since.unwrap_or(now));
        let due = |ids: &[String], this: &Self| -> Vec<String> {
            ids.iter()
                .filter(|id| !this.reminded.contains(*id))
                .filter(|id| {
                    this.first_seen
                        .get(*id)
                        .is_some_and(|at| now.duration_since(*at) >= ATTENTION_REMINDER_AFTER)
                })
                .cloned()
                .collect()
        };
        let (reminder, ids) = {
            let approvals = due(&seen.approvals, self);
            let questions = due(&seen.questions, self);
            if !approvals.is_empty() {
                (Reminder::Approval, approvals)
            } else if !questions.is_empty() {
                (Reminder::Question, questions)
            } else {
                // Idle counts only the current unheld stretch.
                let unheld = self.unheld_since.map(|at| now.duration_since(at));
                let idle = seen.idle.zip(unheld).map(|(idle, unheld)| idle.min(unheld));
                if self.sent >= MAX_REMINDERS
                    || self.idle_sent
                    || idle.is_none_or(|idle| idle < IDLE_REMINDER_AFTER)
                {
                    return None;
                }
                self.idle_sent = true;
                (Reminder::Idle, Vec::new())
            }
        };
        self.reminded.extend(ids.iter().cloned());
        self.sent += usize::from(reminder == Reminder::Idle);
        Some((reminder, ids))
    }

    pub(super) fn track(&mut self, reminder: Reminder, ids: Vec<String>, cmid: Option<String>) {
        if let Some(cmid) = cmid {
            self.outstanding.push((reminder, ids, cmid));
        }
    }

    /// Withdraw queued reminders whose condition no longer holds: every
    /// request they named was answered, or the idle turn showed activity.
    /// An unclaimed reminder retires its ledger row atomically with its
    /// queue copy; a claimed or echoed one is left to reconciliation.
    pub(super) async fn withdraw_resolved(
        &mut self,
        hub: &crate::core::Hub,
        store: Option<&Store>,
        sender: &str,
        seen: &Observed,
    ) {
        let mut kept = Vec::new();
        for (reminder, ids, cmid) in std::mem::take(&mut self.outstanding) {
            let holds = match reminder {
                Reminder::Approval => ids.iter().any(|id| seen.approvals.contains(id)),
                Reminder::Question => ids.iter().any(|id| seen.questions.contains(id)),
                Reminder::Idle => seen.idle.is_some_and(|idle| idle >= IDLE_REMINDER_AFTER),
            };
            if holds {
                kept.push((reminder, ids, cmid));
            } else {
                self.withdraw(hub, store, sender, &cmid).await;
            }
        }
        self.outstanding = kept;
    }

    /// The watch moves to another session: a reminder still queued for the old
    /// one is stale there, and a child that stays idle is reported anew.
    pub(super) async fn release(
        &mut self,
        hub: &crate::core::Hub,
        store: Option<&Store>,
        sender: &str,
    ) {
        if !self.outstanding.is_empty() {
            self.withdraw_all(hub, store, sender).await;
            self.idle_sent = false;
        }
    }

    pub(super) async fn withdraw_all(
        &mut self,
        hub: &crate::core::Hub,
        store: Option<&Store>,
        sender: &str,
    ) {
        for (_, _, cmid) in std::mem::take(&mut self.outstanding) {
            self.withdraw(hub, store, sender, &cmid).await;
        }
    }

    async fn withdraw(&self, hub: &Hub, store: Option<&Store>, sender: &str, cmid: &str) {
        let (Some(store), Some(actors), WorkOwner::Actor) =
            (store, &self.actors, hub.work_owner(sender))
        else {
            return durable::withdraw_reminder(hub, store, sender, cmid).await;
        };
        let because = (crate::store::NoticeDeliveryState::Unknown, "withdrawn");
        if let Err(error) = leased::take_back(actors, store, sender, cmid, because).await {
            let error = format!("{error:#}");
            tracing::warn!(sender, cmid, error, "peer reminder was not taken back");
        }
    }
}

pub(super) fn reminder_text(target: &str, title: &str, prompt: &str, reminder: Reminder) -> String {
    let what = match reminder {
        Reminder::Approval => {
            "has been waiting over 2 minutes for a tool approval. Only the human can \
             approve it, in that session; tell them if they should"
        }
        Reminder::Question => {
            "has been waiting over 2 minutes for an answer to a question it asked the \
             human in that session. Only the human can answer it there"
        }
        Reminder::Idle => {
            "has shown no activity for 30 minutes while busy. It may be stuck; Matrix \
             does not stop it"
        }
    };
    format!(
        "[Matrix] Reminder: session {target}{title}, running your message {prompt}, {what}. \
         This is not the end of its turn: your completion notice still follows. Inspect it \
         with matrix_read: matrix.sessions.history(\"{target}\",{{limit:6,chars:2000}})."
    )
}
