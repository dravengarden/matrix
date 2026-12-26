//! Brings to the actors of sessions what the Hub sees of their workers, in the
//! order in which it saw it, and asks them for the superagent.
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::Duration,
};

use anyhow::{Result, bail};
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;
use tokio::{
    sync::{mpsc::UnboundedReceiver, oneshot, watch},
    time::{Instant, sleep_until},
};

use super::{Command, PREFIX, Refused, Reply, State, Text, give, load, queue::now_ms, shown, view};
use crate::{
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost},
    core::{ActorFacts, ActorReport, Hub, Late},
    matrix_session_rules::session::Command as Rule,
    server::QUEUE_EDIT_RECONNECT_GRACE,
    session_rows as rows,
    superagent::DispatchContext,
};

/// Between two tries while the ledger does not take a report.
const RETRY: Duration = Duration::from_secs(2);

struct Report {
    op: String,
    at_ms: i64,
    rule: Rule,
    text: Option<Text>,
    /// See [`ActorReport`].
    generation: Option<u64>,
    quiet: bool,
    late: Option<Box<Late>>,
    stored: Option<oneshot::Sender<()>>,
    /// Made at the first try. The same operation must not change.
    command: Option<Command>,
}

impl Report {
    /// Give what is left to do for a prompt that the actor has forgotten.
    fn fall_back(&mut self) -> bool {
        let Some(late) = self.late.take() else {
            return false;
        };
        let Late {
            rule,
            text,
            content,
        } = *late;
        (self.rule, self.text) = (rule, Some(Text { text, content }));
        self.op.push_str("/late");
        self.command = None;
        true
    }
}

/// What one session's actor has not taken yet.
#[derive(Default)]
struct Backlog {
    reports: VecDeque<Report>,
    again: Option<Instant>,
}

pub struct Reports<B, E> {
    host: Arc<ActorRuntimeHost<B, E>>,
    scope: String,
    hub: Hub,
    heard: UnboundedReceiver<ActorReport>,
    /// Names this process in the operations.
    boot: String,
    count: u64,
    /// A report that fails holds back its own session and no other.
    waiting: BTreeMap<String, Backlog>,
}

fn decide(hub: &Hub, session: &str, rule: Rule, text: Option<Text>, quiet: bool) -> Command {
    let ActorFacts {
        open,
        unread,
        context,
    } = hub.actor_facts(session);
    Command::Decide {
        rule,
        open: open && !quiet,
        unread,
        context,
        text,
        request: None,
        again: false,
    }
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> Reports<B, E> {
    /// The Hub's reports go here from now on.
    #[must_use]
    pub fn new(host: Arc<ActorRuntimeHost<B, E>>, scope: String, hub: Hub) -> Self {
        Self {
            heard: hub.listen_for_actors(),
            host,
            scope,
            hub,
            boot: uuid::Uuid::new_v4().simple().to_string(),
            count: 0,
            waiting: BTreeMap::new(),
        }
    }

    /// Every session of an actor, before anybody asks the Hub whether it is
    /// idle. One that cannot be read stays busy for the Hub's readers. Call it
    /// before the actors take commands.
    ///
    /// # Errors
    /// When nobody knows which sessions have an actor.
    pub fn show_all(&self) -> Result<()> {
        let owned = self.host.ledger().read(rows::owned)?;
        for (session, _) in &owned {
            self.hub.show_actor(session, None);
        }
        for (session, _) in owned {
            let read = |db: &_| rows::generation(db, &session);
            let generation = self.host.ledger().read(read)?;
            let actor = format!("{PREFIX}{session}");
            match self.host.actor_state(&actor, &self.scope).and_then(load) {
                Ok(state) => {
                    let seen = view(&session, generation, &state);
                    self.hub.show_read_actor(&session, seen);
                    self.release_edit(&session, &state);
                    let texts = |db: &_| shown::texts(db, self.host.cas(), &session);
                    // Clients get no queue rather than one without its texts.
                    match self.host.ledger().read(texts) {
                        Ok(texts) => {
                            let rows = shown::rows(&state, texts);
                            self.hub.show_read_actor_rows(&session, rows);
                        }
                        Err(error) => {
                            tracing::error!(session, %error, "texts cannot be read");
                        }
                    }
                }
                Err(error) => tracing::error!(session, %error, "a session actor cannot be read"),
            }
        }
        Ok(())
    }

    /// No client of the process before holds an item any more, unless it comes
    /// back and takes it again.
    fn release_edit(&self, session: &str, state: &State) {
        let Some(open) = &state.editing else {
            return;
        };
        let (hub, session) = (self.hub.clone(), session.to_owned());
        let (id, epoch) = (open.id.clone(), state.editing_epoch);
        tokio::spawn(async move {
            tokio::time::sleep(QUEUE_EDIT_RECONNECT_GRACE).await;
            // The session may be back in the Hub by then.
            hub.release_edit(&session, id, epoch);
        });
    }

    fn hear(&mut self, heard: ActorReport) {
        let ActorReport {
            session,
            rule,
            generation,
            quiet,
            late,
            stored,
        } = heard;
        self.count += 1;
        let mut report = Report {
            op: format!("worker/{}/{}", self.boot, self.count),
            at_ms: now_ms(),
            rule,
            text: None,
            generation,
            quiet,
            late,
            stored,
            command: None,
        };
        let brings_text = matches!(
            report.rule,
            Rule::CameBack { .. } | Rule::Inherited { .. } | Rule::ArmWakeup { .. }
        );
        if brings_text {
            report.fall_back();
        }
        let backlog = self.waiting.entry(session).or_default();
        backlog.reports.push_back(report);
    }

    /// Bring what is due. Returns when the next try is.
    async fn bring(&mut self) -> Option<Instant> {
        while let Ok(report) = self.heard.try_recv() {
            self.hear(report);
        }
        let mut waiting = std::mem::take(&mut self.waiting);
        for (session, backlog) in &mut waiting {
            if backlog.again.is_none_or(|again| again <= Instant::now()) {
                self.bring_to(session, backlog).await;
            }
        }
        waiting.retain(|_, backlog| !backlog.reports.is_empty());
        let next = waiting.values().filter_map(|backlog| backlog.again).min();
        self.waiting = waiting;
        next
    }

    /// Whether the report concerns what the actor owns now.
    fn is_current(&self, session: &str, generation: Option<u64>) -> Result<bool> {
        let Some(generation) = generation else {
            return Ok(true);
        };
        let read = |db: &_| rows::generation(db, session);
        let now = self.host.ledger().read(read)?;
        Ok(now == Some(generation))
    }

    async fn bring_to(&self, session: &str, backlog: &mut Backlog) {
        while let Some(report) = backlog.reports.front_mut() {
            // It was deleted for good, or the Hub has it, which knows the rest.
            if !self.hub.is_actor_session(session) {
                for report in backlog.reports.drain(..) {
                    match (report.rule, report.text) {
                        (Rule::AbandonEdit { id, epoch }, _) => {
                            self.hub.release_edit(session, id, epoch);
                        }
                        (Rule::ArmWakeup { at_ms, .. }, Some(text)) => {
                            self.hub.schedule_wakeup_at(session, at_ms, text.text);
                        }
                        _ => {}
                    }
                }
                backlog.again = None;
                return;
            }
            let current = self.is_current(session, report.generation);
            let (rule, text) = (&report.rule, &report.text);
            let command = (report.command).get_or_insert_with(|| {
                // The queue may go on at once, as it does in the Hub.
                decide(&self.hub, session, rule.clone(), text.clone(), report.quiet)
            });
            let op = (report.op.as_str(), report.at_ms);
            let given = match current {
                Ok(true) => give(&self.host, &self.scope, session, op, command)
                    .await
                    .map(drop),
                Ok(false) => Ok(()),
                Err(error) => Err(error),
            };
            match given {
                Ok(()) => {}
                // It came too late to change anything, or for the prompt as the
                // actor still had it.
                Err(error) if error.is::<Refused>() => {
                    tracing::debug!(session, %error, rule = ?report.rule, "a late report");
                    if report.fall_back() {
                        continue;
                    }
                }
                Err(error) => {
                    if backlog.again.is_none() {
                        tracing::error!(session, %error, "a session actor takes no reports");
                    }
                    backlog.again = Some(Instant::now() + RETRY);
                    return;
                }
            }
            let done = backlog.reports.pop_front();
            if let Some(stored) = done.and_then(|done| done.stored) {
                // Whoever asked may have given up; it will ask again.
                let _ = stored.send(());
            }
            backlog.again = None;
        }
    }

    /// Bring the next one alone. False when there is none.
    #[cfg(test)]
    pub async fn bring_one(&mut self) -> bool {
        while let Ok(report) = self.heard.try_recv() {
            self.hear(report);
        }
        let mut waiting = std::mem::take(&mut self.waiting);
        let next = waiting.iter_mut().find(|(_, all)| !all.reports.is_empty());
        let found = next.is_some();
        if let Some((session, all)) = next {
            let mut one = Backlog::default();
            one.reports.extend(all.reports.pop_front());
            self.bring_to(session, &mut one).await;
            assert!(one.reports.is_empty(), "{session} takes no reports");
        }
        self.waiting = waiting;
        found
    }

    /// Until the Controller stops. What was seen before is still offered once.
    pub async fn run(mut self, mut shutdown: watch::Receiver<bool>) {
        let mut next = None;
        loop {
            let stops = tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => true,
                report = self.heard.recv() => match report {
                    Some(report) => {
                        self.hear(report);
                        false
                    }
                    None => true,
                },
                () = async { sleep_until(next.unwrap_or_else(Instant::now)).await },
                    if next.is_some() => false,
            };
            next = self.bring().await;
            if stops {
                return;
            }
        }
    }
}

/// Ask the actor of the target to send a prompt of the superagent now. False
/// means that it did not leave and never will.
///
/// # Errors
/// When nobody knows whether the actor took it. It must not be given again.
pub async fn supervise<B: PoolBackend, E: ActorPackExecutor>(
    host: &ActorRuntimeHost<B, E>,
    scope: &str,
    hub: &Hub,
    (cmid, text): (String, String),
    supervision: DispatchContext,
) -> Result<bool> {
    let session = supervision.target().to_owned();
    let ActorFacts {
        open,
        unread,
        context,
    } = hub.actor_facts(&session);
    let op = format!("client/{cmid}");
    let command = Command::Supervise {
        cmid,
        text: Text {
            text,
            content: Vec::new(),
        },
        open,
        unread,
        context,
        pair: hub.superagent_pair_ready(&supervision),
        supervision,
    };
    match give(host, scope, &session, (&op, now_ms()), &command).await {
        Ok(Some(reply)) => Ok(matches!(reply, Reply::Done { sent: Some(_), .. })),
        Ok(None) => bail!("this prompt was given before"),
        Err(error) if error.is::<Refused>() => Ok(false),
        Err(error) => Err(error),
    }
}
