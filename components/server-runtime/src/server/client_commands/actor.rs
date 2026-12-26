//! The queue and draft commands of clients for a session whose queue an actor
//! has. Each becomes one command of that actor. If it cannot be reached, the
//! client hears so, and nothing is queued anywhere else.
use super::*;
use crate::{
    core::{ACTOR_REFUSAL, Retry},
    matrix_session_rules::{
        session::{
            Command as Rule, Context, Delivery as RuleDelivery, Event, Kind, New, Refusal, Text,
        },
        trash,
    },
    model::Delivery,
    prompt_origin::{DeliveryOrigin, RequestCaller},
    server::{
        actor_commands::{self, ActorCommand, Answer, Moved},
        actor_settings,
        session_actor::returning::{DRAFT_WAITS, Draft},
    },
};

type Held = HashMap<String, (String, u64)>;
type Content = Vec<serde_json::Value>;

/// Where a new prompt goes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Back,
    /// Before everything that waits.
    First,
    /// The same, and a turn that runs is stopped for it.
    Now,
    /// The same as `First`, and it leaves at once if nothing holds it. A pause
    /// does, and so does a turn that runs.
    Next,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Admission {
    Accepted,
    /// Taken before. Nothing was done now.
    Repeated,
    Refused(&'static str),
    /// It certainly was not stored.
    NotStored,
    /// Nobody knows. The same message ID is safe to give again.
    Unknown,
}

/// The items that clients name with this prefix may have been sent before.
const RECOVERY: &str = "recovery-";

/// The session that this command is about, if an actor has it.
pub(super) fn concerned<'a>(
    state: &AppState,
    cmd: &'a Inbound,
    session: Option<&'a str>,
) -> Option<&'a str> {
    let has = |session: &str| state.hub.is_actor_session(session);
    let session = session.or(match cmd {
        Inbound::Sync {
            state, name, args, ..
        } => actor_settings::renamed(state, name, args),
        _ => None,
    })?;
    let other = matches!(cmd, Inbound::MoveDraft { to_session, .. } if has(to_session));
    (other || has(session)).then_some(session)
}

struct Client<'a> {
    state: &'a Arc<AppState>,
    caller: &'a RequestCaller,
    session: &'a str,
    cmid: Option<&'a str>,
}

impl Client<'_> {
    fn op(&self, verb: &str) -> String {
        match self.cmid {
            Some(cmid) => format!("client/{verb}/{cmid}"),
            None => format!("request/{}", uuid::Uuid::new_v4().simple()),
        }
    }

    /// The ID of the item that this operation makes, the same for a repeat.
    fn item(&self, op: &str) -> String {
        let hash = crate::admin::hex_sha256(format!("{}/{op}", self.session).as_bytes());
        format!("i{}", &hash[..24])
    }

    fn new_item(&self, op: &str, kind: Kind, text: Text) -> New {
        New {
            id: self.item(op),
            cmid: self.cmid.map(str::to_owned),
            kind,
            text,
        }
    }

    async fn send(
        &self,
        op: String,
        rule: Rule,
        text: Option<(String, Content)>,
        request: Option<String>,
        again: bool,
    ) -> Answer {
        let command = ActorCommand {
            session: self.session.to_owned(),
            op,
            rule,
            text,
            request,
            again,
        };
        let commands = &self.state.session_maintenance.commands;
        let answer = commands.give(command).await;
        if answer == Answer::Refused(Refusal::Stays(trash::Refusal::Changing)) {
            session_context::changing::look_again(self.state, self.session);
        }
        answer
    }

    async fn give(&self, verb: &str, rule: Rule) -> Answer {
        self.send(self.op(verb), rule, None, None, false).await
    }

    /// An edit without any text removes the item.
    async fn rewrite(
        &self,
        verb: &str,
        text: String,
        content: Content,
        rule: impl FnOnce(Text) -> Rule,
    ) -> Answer {
        let empty = text.trim().is_empty() && content.is_empty();
        let given = (!empty).then_some((text, content));
        let rule = rule(if empty { Text::Empty } else { Text::Given });
        self.send(self.op(verb), rule, given, None, false).await
    }

    fn refuse(&self, message: &str) -> bool {
        let hub = &self.state.hub;
        match self.cmid {
            Some(cmid) => {
                hub.command_result(self.session, cmid, CommandOutcome::Rejected, message);
            }
            None => hub.broadcast_error(Some(self.session.to_owned()), message.to_owned()),
        }
        false
    }

    fn told(&self, done: Result<(), String>) -> bool {
        done.map_or_else(|refusal| self.refuse(&refusal), |()| true)
    }

    /// What the client hears. The events, if this command did something.
    fn settle(&self, answer: Answer) -> Result<Vec<Event>, bool> {
        match answer {
            Answer::Done { events, .. } => Ok(events),
            Answer::Repeated { .. } => {
                if let Some(cmid) = self.cmid {
                    self.state.hub.confirm_proven_delivery(self.session, cmid);
                }
                Err(true)
            }
            Answer::Refused(Refusal::Missing) => {
                report_stale_row(self.state, self.session, self.cmid);
                Err(true)
            }
            Answer::Refused(Refusal::Steered) => {
                report_reserved_row(self.state, self.session, self.cmid);
                Err(true)
            }
            Answer::Refused(refusal) => Err(self.refuse(actor_commands::reason(refusal))),
            Answer::NotStored => Err(self.refuse(actor_commands::NOT_STORED)),
            Answer::Unknown => {
                // No word about the message ID, so the client asks again.
                let session = Some(self.session.to_owned());
                let message = actor_commands::UNKNOWN.to_owned();
                self.state.hub.broadcast_error(session, message);
                Err(false)
            }
        }
    }

    fn done(&self, answer: Answer) -> bool {
        self.settle(answer).map_or_else(|done| done, |_| true)
    }

    fn known_item(&self, id: &str) -> String {
        self.state.hub.actor_item(self.session, id)
    }

    fn known_items(&self, ids: &[String]) -> Vec<String> {
        ids.iter().map(|id| self.known_item(id)).collect()
    }

    fn runs(&self) -> bool {
        let status = self.state.hub.status(self.session);
        matches!(status, Some(Status::Busy | Status::Starting))
    }

    /// The client may drop its copy once the prompt is seen somewhere. On its
    /// way it may still come back, so the client hears nothing yet.
    fn confirm(&self, cmid: &str) {
        let hub = &self.state.hub;
        let view = hub.actor_view(self.session);
        let leaves = view.is_some_and(|view| view.leaving && view.sent.as_deref() == Some(cmid));
        if !leaves || hub.is_delivery_proven_in_hub(self.session, cmid) {
            hub.confirm_proven_delivery(self.session, cmid);
        }
    }
}

/// Why no Provider prompt may start now, as for the sessions of the Hub. The
/// dispatcher asks again before anything leaves.
pub(in crate::server) fn fence_refusal(state: &AppState, session: &str) -> Option<&'static str> {
    let key = provider_fence_key_for_session(&state.hub, session)?;
    let fences = state.plugin_lifecycle_fences.read();
    fences
        .get(&key)
        .and_then(|fence| provider_fence_refusal(*fence))
}

/// Recover only through the actor that can settle the click with its prompt.
pub async fn recover_widget(
    state: &Arc<AppState>,
    admission: &crate::store::session_widgets::order::WidgetAdmission,
    message: String,
    cmid: String,
) -> bool {
    let session = admission.session_id();
    let Some(movement) = admission.movement() else {
        return false;
    };
    if !state.hub.is_actor_session(session)
        || crate::agent_model::is_reserved_call_notice_cmid(&cmid)
        || fence_refusal(state, session).is_some()
    {
        return false;
    }
    let Some(actors) = state.session_maintenance.commands.actors() else {
        return false;
    };
    let client = Client {
        state,
        caller: &RequestCaller::Person,
        session,
        cmid: Some(&cmid),
    };
    let item = client.item(&client.op("submit"));
    let answer = actors
        .deliver_widget(actor_commands::RecoveredClick {
            session: session.to_owned(),
            movement: movement.to_owned(),
            admitted: admission.generation(),
            cmid,
            message,
            item,
        })
        .await;
    matches!(answer, Answer::Done { .. } | Answer::Repeated { .. })
}

/// Give a new prompt to the actor of `session`.
pub async fn submit(
    state: &Arc<AppState>,
    caller: &RequestCaller,
    session: &str,
    (text, content): (String, Content),
    cmid: Option<String>,
    place: Place,
) -> Admission {
    let cmid = cmid.filter(|cmid| !cmid.is_empty());
    let origin = actor_commands::by(caller);
    let prompt = Prompt {
        text,
        content,
        origin: Some(origin),
        again: false,
    };
    let client = Client {
        state,
        caller,
        session,
        cmid: cmid.as_deref(),
    };
    client.prompt(prompt, place).await
}

struct Prompt {
    text: String,
    content: Content,
    origin: Option<crate::matrix_session_rules::session::Origin>,
    /// See [`ActorCommand::again`].
    again: bool,
}

impl Client<'_> {
    async fn prompt(&self, prompt: Prompt, place: Place) -> Admission {
        let state = self.state;
        if (self.cmid).is_some_and(crate::agent_model::is_reserved_call_notice_cmid) {
            return Admission::Refused("reserved completion notice message id is not allowed");
        }
        if let Some(refusal) = fence_refusal(state, self.session) {
            return Admission::Refused(refusal);
        }
        // A retry has the same message ID each time, and each is a new command.
        let op = if prompt.again {
            format!("request/{}", uuid::Uuid::new_v4().simple())
        } else {
            self.op("submit")
        };
        let kind = match prompt.again {
            true => crate::core::prompt_kind(self.cmid),
            false => Kind::Prompt,
        };
        let new = self.new_item(&op, kind, Text::Given);
        let (origin, by) = (prompt.origin, actor_commands::by(self.caller));
        let now = place == Place::Now;
        let rule = if matches!(place, Place::Back | Place::Next) {
            Rule::Submit {
                new,
                origin,
                by,
                front: place == Place::Next,
                managed: false,
            }
        } else {
            Rule::SubmitFirst {
                new,
                origin,
                by,
                now,
            }
        };
        let text = Some((prompt.text, prompt.content));
        let (events, sent) = match self.send(op, rule, text, None, prompt.again).await {
            Answer::Done { events, sent } => (events, sent),
            Answer::Repeated { .. } => {
                self.cmid.inspect(|cmid| self.confirm(cmid));
                return Admission::Repeated;
            }
            Answer::Refused(refusal) => {
                return Admission::Refused(actor_commands::reason(refusal));
            }
            Answer::NotStored => return Admission::NotStored,
            Answer::Unknown => return Admission::Unknown,
        };
        let duplicate = |event: &Event| matches!(event, Event::Duplicate { .. });
        if events.iter().any(duplicate) {
            self.cmid.inspect(|cmid| self.confirm(cmid));
            return Admission::Repeated;
        }
        state
            .hub
            .promote_trigger_if_person(self.session, self.caller);
        if now && !sent && self.runs() && self.may_interrupt() {
            self.interrupt();
        }
        Admission::Accepted
    }

    /// Stop the turn for the prompt that is first in the queue. If that fails, the
    /// prompt goes when the turn ends.
    fn interrupt(&self) {
        if let Err(error) = force_cancel_with_watchdog(self.state, self.session) {
            let session = Some(self.session.to_owned());
            self.state.hub.broadcast_error(session, error);
        }
    }

    /// A turn is not stopped for a prompt that the context would hold back.
    fn may_interrupt(&self) -> bool {
        match self.state.hub.actor_facts(self.session).context {
            Context::Open | Context::TakenOver => true,
            Context::Held { except } => except.is_some() && except.as_deref() == self.cmid,
        }
    }

    fn report(&self, admission: Admission) -> bool {
        match admission {
            Admission::Accepted | Admission::Repeated => true,
            Admission::Refused(message) => self.refuse(message),
            Admission::NotStored => self.refuse(actor_commands::NOT_STORED),
            Admission::Unknown => self.done(Answer::Unknown),
        }
    }

    async fn submitted(&self, text: String, content: Content, place: Place) -> bool {
        let origin = Some(actor_commands::by(self.caller));
        let prompt = Prompt {
            text,
            content,
            origin,
            again: false,
        };
        self.report(self.prompt(prompt, place).await)
    }

    /// Send a queued row now. `interrupts` stops a turn that runs.
    async fn send_now(&self, id: &str, issued_ms: Option<i64>, interrupts: bool) -> bool {
        let state = self.state;
        let reply = |message: &str| {
            if let Some(cmid) = self.cmid {
                let outcome = CommandOutcome::Rejected;
                (state.hub).command_result(self.session, cmid, outcome, message);
            }
        };
        if send_now_outside_window(issued_ms, chrono::Utc::now().timestamp_millis()) {
            reply(SEND_NOW_EXPIRED_REPLY);
            return true;
        }
        if (self.cmid).is_some_and(|cmid| cmid.len() > crate::core::MAX_HELD_COMMAND_BYTES) {
            reply(SEND_NOW_REFUSED_REPLY);
            return true;
        }
        let command = self.cmid.map(str::to_owned);
        let rule = Rule::SendNow {
            id: self.known_item(id),
            by: actor_commands::by(self.caller),
            command: command.clone(),
        };
        let answer = (self.send(self.op("send-now"), rule, None, command, false)).await;
        let sent = match answer {
            Answer::Done { sent, .. } => sent,
            Answer::Repeated { waiting } => {
                reply(if waiting.unwrap_or_else(|| self.waits_as_asked()) {
                    HELD_SEND_REPLY
                } else {
                    SEND_NOW_HANDLED_REPLY
                });
                return true;
            }
            // The row is gone, which the client sees.
            Answer::Refused(Refusal::Missing) => return true,
            refused => return self.done(refused),
        };
        crate::server::colocated_preparation::retry_queued_admitted(state, self.session);
        let info = state.hub.session_info(self.session);
        let waits = info.is_some_and(|info| {
            provider_accounts::controls::parked_reason(&state.accounts, &info.meta).is_some()
                || !session_maintenance::execution_target_connected(state, &info.meta)
        });
        if waits {
            // The dispatcher gives it back to the front of the queue.
            reply(HELD_SEND_REPLY);
        } else if interrupts && !sent && self.runs() {
            self.interrupt();
        }
        true
    }

    /// Whether the row that this Send now is about still waits with it. The
    /// ledger only says that it knows the command.
    fn waits_as_asked(&self) -> bool {
        let rows = self.state.hub.queue_and_drafts(self.session, |_| true);
        rows.is_some_and(|(queue, _)| {
            (queue.iter().filter_map(|row| row.explicit.as_ref()))
                .any(|asked| asked.command.is_some() && asked.command.as_deref() == self.cmid)
        })
    }

    async fn edit(&self, held: &mut Held, id: Option<String>, token: Option<String>) -> bool {
        let Some(id) = id else {
            if let Some((item, epoch)) = held.remove(self.session) {
                let id = self.known_item(&item);
                let answer = self.give("edit", Rule::AbandonEdit { id, epoch }).await;
                if matches!(answer, Answer::NotStored | Answer::Unknown) {
                    let hub = &self.state.hub;
                    hub.release_edit(self.session, item, epoch);
                }
            }
            return true;
        };
        let item = self.known_item(&id);
        // The first reply may be lost, and only the reply has the number.
        for _ in 0..2 {
            let rule = Rule::Edit {
                id: Some(item.clone()),
                token: token.clone(),
            };
            match self.give("edit", rule).await {
                Answer::Repeated { .. } => {}
                answer => match self.settle(answer) {
                    Ok(events) => {
                        let epoch = events.iter().find_map(|event| match event {
                            Event::Editing { epoch } => Some(*epoch),
                            _ => None,
                        });
                        if let Some(epoch) = epoch {
                            held.insert(self.session.to_owned(), (item, epoch));
                        }
                        return true;
                    }
                    Err(done) => return done,
                },
            }
        }
        self.refuse(actor_commands::UNKNOWN)
    }

    async fn cancel_submitted(&self, cmid: &str) -> bool {
        let rule = Rule::CancelQueued {
            cmid: cmid.to_owned(),
        };
        match self.give("cancel", rule).await {
            Answer::Done { events, .. } => {
                // One on its way is answered when it is known what became of it.
                let noted = |event: &Event| matches!(event, Event::CancelNoted { .. });
                if !events.iter().any(noted) {
                    self.state.hub.report_cancelled(self.session, cmid);
                }
                true
            }
            Answer::Refused(Refusal::TooLate) => {
                (self.state.hub).report_uncertain_cancel(self.session, cmid);
                true
            }
            // The queue does not have it. The client looks for its echo.
            Answer::Refused(Refusal::Missing) => true,
            answer => self.done(answer),
        }
    }

    async fn pause(&self, on: bool) -> bool {
        if !on && self.caller.is_person() {
            // The actor hears it here first, so that this resume lets the queue
            // go on, and then again with the reports of the Hub.
            self.state.hub.end_stop(self.session);
            if let Err(done) = self.settle(self.give("pause", Rule::StopOver).await) {
                return done;
            }
        }
        let rule = match (on, self.caller.is_person()) {
            (false, true) => Rule::PersonResumes,
            _ => Rule::Pause { on },
        };
        self.done(self.give("pause", rule).await)
    }

    async fn retry(&self, resolved: Option<(String, DeliveryOrigin)>) -> bool {
        let (state, session) = (self.state, self.session);
        if crate::server::colocated_preparation::pending(&state.hub, session).is_some() {
            crate::server::colocated_preparation::retry_admitted(state, session);
            return true;
        }
        if let Err(error) = super::retry::prepare(state, self.caller, session, resolved.as_ref()) {
            return self.refuse(&format!("command failed: {error}"));
        }
        let done = match state.hub.plan_retry(session, self.caller, resolved) {
            Retry::Nothing => true,
            Retry::SendHead => match state.hub.first_queued(session) {
                Some(id) => self.send_now(&id, None, false).await,
                None => true,
            },
            Retry::SendQueued(id) => self.send_now(&id, None, false).await,
            Retry::Again {
                text,
                content,
                cmid,
                origin,
            } => {
                let prompt = Prompt {
                    text,
                    content,
                    origin: origin.map(actor_commands::origin),
                    again: true,
                };
                let cmid = Some(cmid.as_str());
                let again = Client { cmid, ..*self };
                let admission = again.prompt(prompt, Place::Now).await;
                self.report(admission)
            }
        };
        if done && self.caller.is_person() {
            state.hub.lift_automatic_hold(session);
        }
        done
    }
}

/// Do what the client asks, if it is about the queue or the drafts. None: the
/// queue has no part in it.
pub(super) async fn handle(
    state: &Arc<AppState>,
    principal: &ProductPrincipal,
    caller: &RequestCaller,
    command_trace: Option<&crate::runtime_trace::SpanTimer>,
    held: &mut Held,
    cmd: &Inbound,
    session: &str,
) -> Option<bool> {
    let cmid = command_authored_cmid(cmd).filter(|cmid| !cmid.is_empty());
    let client = Client {
        state,
        caller,
        session,
        cmid: cmid.as_deref(),
    };
    if plugin_uninstall::requires_runtime_fence(cmd)
        && let Some(refusal) = fence_refusal(state, session)
    {
        return Some(client.refuse(refusal));
    }
    Some(match cmd.clone() {
        cmd @ (Inbound::Submit { wrap_up: true, .. }
        | Inbound::ActivateDraft { wrap_up: true, .. }) => {
            if matches!(cmd, Inbound::Submit { .. }) {
                trace::bind_submit_trace(state, principal, session, client.cmid, command_trace);
            }
            client.wrap_up(cmd).await
        }
        Inbound::RenameSession { title, .. } => {
            client.told(actor_settings::rename(state, session, &title).await)
        }
        Inbound::Sync { id, args, .. } => {
            return actor_settings::sync_rename(state, principal, session, (id, &args)).await;
        }
        Inbound::SetConfigOption {
            config_id, value, ..
        } => {
            let owner = matches!(caller, RequestCaller::Person);
            let choice = (config_id, value);
            client.told(config_revert::choose(state, session, choice, true, owner).await)
        }
        Inbound::MoveDraft { id, to_session, .. } => client.move_draft(&id, to_session).await,
        Inbound::Submit {
            text,
            content,
            force,
            front,
            ..
        } => {
            trace::bind_submit_trace(state, principal, session, client.cmid, command_trace);
            let retired =
                || provider_accounts::retirement::session_refusal(&state.accounts, session);
            if force && let Some(refusal) = retired() {
                return Some(client.refuse(refusal));
            }
            let place = match (force, front) {
                (true, _) => Place::Now,
                (false, true) => Place::First,
                (false, false) => Place::Back,
            };
            crate::server::colocated_preparation::retry_prompt_admitted(
                state, session, &text, &content,
            );
            client.submitted(text, content, place).await
        }
        Inbound::Prompt { text, content, .. } => {
            let retired = provider_accounts::retirement::session_refusal(&state.accounts, session);
            if let Some(refusal) = retired {
                return Some(client.refuse(refusal));
            }
            if text.is_empty() && content.is_empty() {
                return Some(client.refuse("empty prompt: no text or content blocks"));
            }
            config_revert::clear(&state.hub, session);
            crate::server::colocated_preparation::retry_prompt_admitted(
                state, session, &text, &content,
            );
            client.submitted(text, content, Place::Back).await
        }
        Inbound::CancelSubmitted { cmid, .. } => client.cancel_submitted(&cmid).await,
        Inbound::SetPaused { paused, .. } => client.pause(paused).await,
        Inbound::RetryTurn { .. } => client.retry(resolve_retry_original(state, cmd).await).await,
        Inbound::RequestSendQueued { id, issued_ms, .. } => {
            client.send_now(&id, issued_ms, false).await
        }
        Inbound::ForcePushQueued { id, issued_ms, .. } => {
            let retired = provider_accounts::retirement::session_refusal(&state.accounts, session);
            if let Some(refusal) = retired {
                return Some(client.refuse(refusal));
            }
            client.send_now(&id, issued_ms, true).await
        }
        Inbound::SetQueueEditing { id, token, .. } => client.edit(held, id, token).await,
        cmd => return client.rows(cmd).await,
    })
}

impl Client<'_> {
    async fn wrap_up(&self, cmd: Inbound) -> bool {
        use wrap_up::{Row, Wrapped, new_message, row};
        let (state, caller, session) = (self.state, self.caller, self.session);
        let wrapped = match cmd {
            Inbound::Submit {
                text,
                content,
                force,
                wrap_up_target,
                ..
            } => {
                let refusal = wrap_up_refusal(caller, &text, &content, self.cmid, force);
                let (Some(cmid), None) = (self.cmid, refusal) else {
                    return self.refuse(refusal.unwrap_or(ACTOR_REFUSAL));
                };
                let (text, target) = ((text, content), wrap_up_target.as_ref());
                new_message(state, caller, session, text, cmid.to_owned(), target).await
            }
            Inbound::ActivateDraft {
                id,
                wrap_up_target,
                editing_token,
                ..
            } => {
                if !caller.is_person() {
                    return self.refuse("wrap_up delivery is restricted to the session owner");
                }
                let named = self.cmid.is_some_and(crate::core::Hub::is_authored_cmid);
                if !named && (self.cmid.is_some() || id.starts_with(RECOVERY)) {
                    return self.refuse("wrap_up requires a valid authored client message id");
                }
                let draft = Row {
                    id: &id,
                    cmid: self.cmid,
                    token: editing_token,
                };
                row(state, caller, session, draft, wrap_up_target.as_ref()).await
            }
            _ => return self.refuse(ACTOR_REFUSAL),
        };
        match wrapped {
            Wrapped::Queued { .. } | Wrapped::Dispatched => true,
            Wrapped::Repeated => self.done(Answer::Repeated { waiting: None }),
            Wrapped::Refused(reason) => self.refuse(reason),
            Wrapped::Missing => self.refuse("Draft no longer exists"),
            Wrapped::NotStored => self.done(Answer::NotStored),
            Wrapped::Unknown => self.done(Answer::Unknown),
        }
    }

    /// Edits of the queue and the drafts, where the client hears of a row that
    /// is gone.
    async fn rows(&self, cmd: Inbound) -> Option<bool> {
        let by = actor_commands::by(self.caller);
        let answer = match cmd {
            Inbound::RemoveQueued { id, .. } => {
                let id = self.known_item(&id);
                self.give("remove", Rule::RemoveQueued { id }).await
            }
            Inbound::EditQueued {
                id, text, content, ..
            } => {
                if self.state.hub.is_managed_child(self.session) {
                    return Some(self.done(Answer::Refused(Refusal::Controlled)));
                }
                let id = self.known_item(&id);
                self.rewrite("edit-queued", text, content, |text| Rule::EditQueued {
                    id,
                    text,
                    by,
                })
                .await
            }
            Inbound::ClearQueue { .. } => self.give("clear", Rule::ClearQueue).await,
            Inbound::ReorderQueue { order, .. } => {
                let order = self.known_items(&order);
                self.give("reorder", Rule::ReorderQueue { order }).await
            }
            Inbound::QueuedToDraft { id, .. } => {
                let id = self.known_item(&id);
                let rule = Rule::QueuedToDraft { id, by };
                self.give("to-draft", rule).await
            }
            Inbound::AddDraft { text, content, .. } => {
                return Some(self.add_draft(text, content).await);
            }
            Inbound::EditDraft {
                id, text, content, ..
            } => {
                let id = self.known_item(&id);
                self.rewrite("edit-draft", text, content, |text| Rule::EditDraft {
                    id,
                    text,
                    by,
                })
                .await
            }
            Inbound::RemoveDraft { id, .. } => {
                let id = self.known_item(&id);
                self.give("remove-draft", Rule::RemoveDraft { id }).await
            }
            Inbound::ClearDrafts { .. } => self.give("clear-drafts", Rule::ClearDrafts).await,
            Inbound::ReorderDrafts { order, .. } => {
                let order = self.known_items(&order);
                let rule = Rule::ReorderDrafts { order };
                self.give("reorder-drafts", rule).await
            }
            Inbound::ActivateDraft { id, front, .. } => {
                let recovery = id.starts_with(RECOVERY);
                if recovery && !self.cmid.is_some_and(crate::core::Hub::is_authored_cmid) {
                    let message =
                        "Resending a parked recovery draft requires a new client operation id";
                    return Some(self.refuse(message));
                }
                let rule = Rule::SendDraft {
                    id: self.known_item(&id),
                    cmid: self.cmid.map(str::to_owned),
                    front,
                    by,
                };
                self.give("send-draft", rule).await
            }
            Inbound::ActivateAllDrafts { .. } => {
                let rule = Rule::SendAllDrafts { by };
                self.give("send-all", rule).await
            }
            Inbound::ScheduleDraft {
                id,
                text,
                content,
                fire_at_ms,
                delivery,
                ..
            } => {
                let recovery = |id: &str| id.starts_with(RECOVERY);
                if id.as_deref().is_some_and(recovery) || self.cmid.is_some_and(recovery) {
                    let message = "Parked recovery drafts cannot be scheduled; resend explicitly";
                    return Some(self.refuse(message));
                }
                let op = self.op("schedule");
                // A new time alone comes without the text.
                let empty = text.trim().is_empty() && content.is_empty();
                let given = if empty { Text::Empty } else { Text::Given };
                let rule = Rule::ScheduleDraft {
                    id: id.map(|id| self.known_item(&id)),
                    new: self.new_item(&op, Kind::Prompt, given),
                    at_ms: fire_at_ms,
                    delivery: match delivery {
                        Delivery::Back => RuleDelivery::Queue,
                        Delivery::Front => RuleDelivery::Front,
                    },
                    by,
                };
                let text = Some((text, content));
                self.send(op, rule, text, None, false).await
            }
            Inbound::UnscheduleDraft { id, .. } => {
                let id = self.known_item(&id);
                self.give("unschedule", Rule::UnscheduleDraft { id }).await
            }
            _ => return None,
        };
        Some(self.done(answer))
    }

    /// Two actors can move a draft. Otherwise the Hub needs both sessions.
    async fn move_draft(&self, id: &str, to: String) -> bool {
        let hub = &self.state.hub;
        if self.session == to {
            return true;
        }
        if !hub.is_actor_session(self.session) || !hub.is_actor_session(&to) {
            return self.move_in_the_hub(id, to).await;
        }
        let Some(actors) = self.state.session_maintenance.commands.actors() else {
            return self.refuse(actor_commands::NOT_STORED);
        };
        let draft = Moved {
            from: self.session.to_owned(),
            draft: self.known_item(id),
            to,
            by: actor_commands::by(self.caller),
        };
        match Arc::clone(actors).move_draft(draft).await {
            Ok(answer) => self.done(answer),
            Err(reason) => self.refuse(actor_commands::not_moved(reason)),
        }
    }

    /// The Hub does it, once it has both sessions.
    async fn move_in_the_hub(&self, id: &str, to: String) -> bool {
        let Some(returns) = self.state.session_maintenance.returns.get() else {
            return self.refuse(ACTOR_REFUSAL);
        };
        let draft = Draft {
            from: self.session.to_owned(),
            draft: self.known_item(id),
            to,
            caller: self.caller.clone(),
        };
        match returns.move_draft(self.state, draft).await {
            Ok(true) => true,
            Ok(false) => self.refuse(DRAFT_WAITS),
            Err(reason) => self.refuse(&reason),
        }
    }

    async fn add_draft(&self, text: String, content: Content) -> bool {
        let op = self.op("add-draft");
        let saved = self.cmid.and_then(|cmid| cmid.strip_prefix(RECOVERY));
        let saved = saved.filter(|cmid| !cmid.is_empty());
        let kind = match saved {
            Some(_) => Kind::Recovery,
            None => Kind::Prompt,
        };
        let rule = Rule::AddDraft {
            new: self.new_item(&op, kind, Text::Given),
            by: actor_commands::by(self.caller),
        };
        let answer = self
            .send(op, rule, Some((text, content)), None, false)
            .await;
        let taken = matches!(answer, Answer::Done { .. } | Answer::Repeated { .. });
        let done = self.done(answer);
        if taken && let Some(cmid) = self.cmid {
            // The prompt that it was saved of is settled with it.
            for cmid in saved.into_iter().chain([cmid]) {
                self.state.hub.confirm_proven_delivery(self.session, cmid);
            }
        }
        done
    }
}

#[cfg(test)]
#[path = "actor_tests.rs"]
pub(in crate::server) mod tests;
