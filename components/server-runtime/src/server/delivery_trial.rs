//! Which sessions and which producers take part in the delivery trial.
//!
//! The list is positive: what is not named here does not enter. A plan names at most
//! two sessions, for good: one that came back from its actor never goes again, and no
//! third one takes its place. The plan is only in memory, so every start begins closed,
//! and a session of the trial takes no new work until its plan was compared with both
//! databases again. Nothing in this release gives a plan.
//!
//! Only new work is asked about. Evidence, a stop, a pause and the way back to the Hub
//! never depend on the trial.
use std::{collections::BTreeSet, fmt};

use anyhow::{Context as _, Result, ensure};
use parking_lot::Mutex;
use serde_json::Value;

use crate::{
    actor_ledger::Ledger,
    agent_model::{SCHED_PREFIX, WAKEUP_PREFIX, is_reserved_call_notice_cmid},
    core::Hub,
    session_import::StoredSession,
    session_rows as rows,
    store::{NoticeDeliveryState, Store, background_commands::completion_id_for_bg_command},
};

/// The only Provider and account.
const PROVIDER: &str = "codex";
const ACCOUNT: &str = "default";
const SESSIONS: usize = 2;

/// How something reaches a session.
#[derive(Clone, Copy, PartialEq)]
pub enum Route<'a> {
    /// The owner sends a prompt through the ordinary submit of a client.
    OwnerPrompt {
        cmid: &'a str,
        text: &'a str,
        content: &'a [Value],
    },
    /// A background command of the session, which holds it as its owner.
    CommandLease { command: &'a str },
    /// A background command of the session ended, and its stored notice is told.
    CommandNotice {
        notice: &'a str,
        text: &'a str,
        clear_generation: Option<u64>,
        /// The command whose lease ends with it.
        ends: Option<&'a str>,
    },
    /// Anything else, by name.
    Other(&'static str),
}

/// Never the text: this is for logs.
impl fmt::Debug for Route<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OwnerPrompt { .. } => "OwnerPrompt",
            Self::CommandLease { .. } => "CommandLease",
            Self::CommandNotice { .. } => "CommandNotice",
            Self::Other(name) => name,
        })
    }
}

/// Why something does not enter. Said before anything is accepted or reserved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotInTrial(pub &'static str);

impl fmt::Display for NotInTrial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not part of the delivery trial: {}", self.0)
    }
}

impl std::error::Error for NotInTrial {}

/// One session and its birth, so that another one under the same ID is not taken for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approved {
    pub session: String,
    pub born_at_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Waits,
    Moves,
    /// Its actor has it.
    Runs,
    /// The Hub has it again, for good.
    Over,
}

/// Lets one thing in, once.
struct Permit {
    number: u64,
    session: String,
    text: String,
    what: What,
}

#[derive(PartialEq)]
enum What {
    /// A prompt, by its message ID.
    Prompt(String),
    Notice {
        command: String,
        clear_generation: u64,
    },
}

#[derive(Default)]
struct Plan {
    /// In the order in which they move.
    sessions: Vec<(Approved, Step)>,
    permits: Vec<Permit>,
    /// Of the last permit.
    number: u64,
    ended: Option<&'static str>,
}

/// The actor may take one thing for as long as somebody holds this. Hold it until the
/// actor has answered: what was not used up then lets nothing in later.
#[must_use = "it ends at once"]
pub struct Allowed<'a> {
    trial: &'a Trial,
    /// `None`: a test without limits.
    number: Option<u64>,
}

impl Drop for Allowed<'_> {
    fn drop(&mut self) {
        if let Some(number) = self.number {
            let mut plan = self.trial.plan.lock();
            plan.permits.retain(|one| one.number != number);
        }
    }
}

/// The one plan of this process.
#[derive(Default)]
pub struct Trial {
    plan: Mutex<Plan>,
    /// A release does not have this field.
    #[cfg(test)]
    for_test: Option<ForTest>,
}

/// How a test gets around the plan. Not a word of it is in a release.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ForTest {
    Everything,
    /// Every session may move, and only what the trial allows comes in.
    AnySession,
}

impl Trial {
    /// No session is approved.
    #[must_use]
    pub fn closed() -> Self {
        Self::default()
    }

    /// A test of something else: no limit at all, for as many sessions as it likes.
    #[cfg(test)]
    #[must_use]
    pub fn unlimited_for_test() -> Self {
        Self {
            for_test: Some(ForTest::Everything),
            ..Self::default()
        }
    }

    /// Any session may move, whatever is in it. Then only the producers of the trial
    /// bring it new work.
    #[cfg(test)]
    #[must_use]
    pub fn guarded_for_test() -> Self {
        Self {
            for_test: Some(ForTest::AnySession),
            ..Self::default()
        }
    }

    /// Whether the plan says nothing about this session, because a test wants it so.
    const fn is_free(&self) -> bool {
        #[cfg(test)]
        return self.for_test.is_some();
        #[cfg(not(test))]
        false
    }

    /// Take a plan that a person approved, after both databases agree with it. Also after
    /// a restart, with the same sessions: what the ledger knows of an earlier plan counts.
    ///
    /// # Errors
    /// [`NotInTrial`] when the plan is not one, or does not fit what is stored. The trial
    /// stays closed.
    pub async fn approve(
        &self,
        (ledger, hub, store): (&Ledger, &Hub, &Store),
        sessions: Vec<Approved>,
    ) -> Result<()> {
        let names: BTreeSet<_> = sessions.iter().map(|one| one.session.as_str()).collect();
        ensure!(
            (1..=SESSIONS).contains(&sessions.len()) && names.len() == sessions.len(),
            NotInTrial("a plan names one or two different sessions")
        );
        ensure!(
            self.plan.lock().is_new(),
            NotInTrial("there was a plan before")
        );
        nothing_restored(store).await?;
        let ever = ledger.read(rows::ever_owned)?;
        ensure!(
            ever.iter().all(|session| names.contains(session.as_str())),
            NotInTrial("another session had an actor")
        );
        let mut steps = Vec::new();
        for one in sessions {
            let has = ledger.read(|db| rows::generation(db, &one.session))?;
            let step = match (has, ever.contains(&one.session)) {
                (Some(_), _) => Step::Runs,
                (None, true) => Step::Over,
                (None, false) => Step::Waits,
            };
            if step != Step::Over {
                same_session(hub, store, &one).await?;
            }
            steps.push((one, step));
        }
        let runs = steps.iter().filter(|(_, step)| *step == Step::Runs);
        ensure!(runs.count() <= 1, NotInTrial("two sessions have an actor"));
        let mut plan = self.plan.lock();
        ensure!(plan.is_new(), NotInTrial("there was a plan before"));
        plan.sessions = steps;
        Ok(())
    }

    /// No new work comes in and no session moves any more, until the next start and
    /// another approval. The way back stays open.
    pub fn end(&self, why: &'static str) {
        let mut plan = self.plan.lock();
        plan.ended.get_or_insert(why);
        plan.permits.clear();
    }

    /// Whether this one session is the next that may move to its actor.
    ///
    /// # Errors
    /// [`NotInTrial`] with the reason.
    pub fn may_move(&self, session: &str) -> Result<(), NotInTrial> {
        if self.is_free() {
            return Ok(());
        }
        self.plan.lock().next(session).map(drop)
    }

    /// The session moves until this is dropped or [`Moving::done`].
    ///
    /// # Errors
    /// As [`Self::may_move`].
    pub(super) fn begin(&self, session: &str) -> Result<Moving<'_>, NotInTrial> {
        if self.is_free() {
            return Ok(Moving {
                trial: self,
                approved: Approved {
                    session: session.to_owned(),
                    born_at_ms: 0,
                },
            });
        }
        let mut plan = self.plan.lock();
        let one = plan.next(session)?;
        one.1 = Step::Moves;
        let approved = one.0.clone();
        Ok(Moving {
            trial: self,
            approved,
        })
    }

    /// Whether a session has to be empty for its way back.
    pub(super) const fn wants_empty(&self) -> bool {
        !self.is_free()
    }

    /// The Hub has it again. It never moves again.
    pub(super) fn is_back(&self, session: &str) {
        self.plan.lock().goes_on(session, Step::Over);
    }

    /// Whether `route` may bring new work to a session with an actor. A prompt and a notice
    /// use up what [`Self::allow_prompt`] and [`Self::allow_notice`] gave them, so a way
    /// that asked neither is closed. The actor knows a repeat of what it took before, and
    /// does not ask for one.
    ///
    /// # Errors
    /// [`NotInTrial`] for everything that is not on the list.
    pub fn may_enter(&self, session: &str, route: Route<'_>) -> Result<(), NotInTrial> {
        #[cfg(test)]
        if self.for_test == Some(ForTest::Everything) {
            return Ok(());
        }
        let mut plan = self.plan.lock();
        if !self.is_free() {
            plan.runs(session)?;
        }
        match route {
            Route::OwnerPrompt {
                cmid,
                text,
                content,
            } => {
                plain(cmid, text, content)?;
                let known = |what: &What| matches!(what, What::Prompt(id) if id == cmid);
                plan.use_up(session, text, known)
                    .ok_or(NotInTrial("nobody saw that a person typed this"))
            }
            Route::CommandLease { command } if !command.is_empty() => Ok(()),
            Route::CommandLease { .. } => Err(NotInTrial("a lease without a command")),
            Route::CommandNotice {
                notice,
                text,
                clear_generation,
                ends,
            } => {
                let known = |what: &What| {
                    matches!(what, What::Notice { command, clear_generation: at }
                        if completion_id_for_bg_command(command) == notice
                            && Some(*at) == clear_generation
                            && ends.is_none_or(|ends| ends == command))
                };
                plan.use_up(session, text, known)
                    .ok_or(NotInTrial("no stored command has this notice"))
            }
            Route::Other(name) => Err(NotInTrial(name)),
        }
    }

    /// Before a prompt of a client is given to the actor: whether it is one that the owner
    /// typed. Then exactly this one may enter, once. A click in a widget comes by the same
    /// way, and only its record tells. The caller says by [`Route::Other`] when anybody
    /// else sends it, or not to the back.
    ///
    /// # Errors
    /// [`NotInTrial`], or when the Store cannot be read. Nothing was taken now, but the
    /// actor may have it from before. So still give it to the actor, which answers a repeat
    /// and refuses everything else, and show this reason when it refuses.
    pub async fn allow_prompt(
        &self,
        (hub, store): (&Hub, &Store),
        session: &str,
        route: Route<'_>,
    ) -> Result<Allowed<'_>> {
        #[cfg(test)]
        if self.for_test == Some(ForTest::Everything) {
            return Ok(Allowed {
                trial: self,
                number: None,
            });
        }
        let (cmid, text) = match route {
            Route::OwnerPrompt {
                cmid,
                text,
                content,
            } => {
                plain(cmid, text, content)?;
                (cmid, text)
            }
            Route::Other(name) => anyhow::bail!(NotInTrial(name)),
            _ => anyhow::bail!(NotInTrial("not a prompt")),
        };
        self.still_fits(hub, store, session).await?;
        let click = store.widget_interaction(session, cmid).await?;
        ensure!(click.is_none(), NotInTrial("a click in a widget"));
        Ok(self.permit(session, text, What::Prompt(cmid.to_owned()))?)
    }

    /// Only the last one for the same thing counts.
    fn permit(&self, session: &str, text: &str, what: What) -> Result<Allowed<'_>, NotInTrial> {
        let mut plan = self.plan.lock();
        if !self.is_free() {
            plan.runs(session)?;
        }
        plan.permits
            .retain(|old| old.session != session || old.what != what);
        plan.number += 1;
        let number = plan.number;
        plan.permits.push(Permit {
            number,
            session: session.to_owned(),
            text: text.to_owned(),
            what,
        });
        Ok(Allowed {
            trial: self,
            number: Some(number),
        })
    }

    /// Before the notice of a command is told: it is there, with its command and its full
    /// text, so exactly this one may enter, once.
    ///
    /// # Errors
    /// [`NotInTrial`], or when the Store cannot be read. The notice stays where it is.
    pub async fn allow_notice(
        &self,
        store: &Store,
        session: &str,
        command: &str,
    ) -> Result<Allowed<'_>> {
        if !self.is_free() {
            self.plan.lock().runs(session)?;
        }
        nothing_restored(store)
            .await
            .inspect_err(|_| self.end(RESTORED))?;
        let record = store.background_command(session, command).await?;
        let record = record.context(NotInTrial("no such command"))?;
        let id = completion_id_for_bg_command(command);
        let notice = store.background_command_notice(session, &id).await?;
        let notice = notice.context(NotInTrial("the command has no notice"))?;
        ensure!(record.state.is_terminal(), NotInTrial("the command runs"));
        ensure!(
            notice.command_id == command
                && notice.completion_id == id
                && notice.parent_session_id == session
                && record.session_id == session
                && notice.clear_generation == record.clear_generation,
            NotInTrial("the notice belongs to something else")
        );
        ensure!(
            notice.state == NoticeDeliveryState::Enqueued && !notice.notice_text.is_empty(),
            NotInTrial("the notice does not wait")
        );
        let what = What::Notice {
            command: command.to_owned(),
            clear_generation: u64::try_from(notice.clear_generation)?,
        };
        Ok(self.permit(session, &notice.notice_text, what)?)
    }

    /// The conversation of this session was cleared. What was allowed before is not.
    pub fn cleared(&self, session: &str) {
        self.plan
            .lock()
            .permits
            .retain(|one| one.session != session);
    }

    /// Whether the session is still the one that was approved, with the same agent and
    /// account. Ask at a start, at every change, and before something is taken or sent.
    ///
    /// # Errors
    /// Either way nothing was sent: what was to leave goes back to where it waited, and
    /// stays visible with the reason. Nobody asks again by a clock or because of another
    /// prompt, only when a person resumes the session.
    /// [`NotInTrial`] lasts: only another start with another approval lets something in.
    /// Any other error says only that a side could not be asked just now, so a later
    /// Resume can succeed.
    pub async fn still_fits(&self, hub: &Hub, store: &Store, session: &str) -> Result<()> {
        if self.is_free() {
            return Ok(());
        }
        let approved = self.plan.lock().runs(session)?.clone();
        nothing_restored(store)
            .await
            .inspect_err(|_| self.end(RESTORED))?;
        let same = same_session(hub, store, &approved).await;
        if let Err(error) = &same
            && error.is::<NotInTrial>()
        {
            self.end("a session is not the approved one any more");
        }
        same
    }
}

const RESTORED: &str = "a file was restored";

/// The place of one session while it moves.
pub(super) struct Moving<'a> {
    trial: &'a Trial,
    approved: Approved,
}

impl Moving<'_> {
    /// Whether the session has to be one that has nothing in it.
    pub const fn wants_quiet(&self) -> bool {
        !self.trial.is_free()
    }

    pub fn done(&self) {
        let mut plan = self.trial.plan.lock();
        plan.goes_on(&self.approved.session, Step::Runs);
    }

    /// Everything that the trial wants of a session, beside what every move wants. Ask
    /// behind the fence, and once more right before the commit.
    ///
    /// # Errors
    /// [`NotInTrial`], or when a side cannot be read.
    pub async fn fits(&self, hub: &Hub, store: &Store, stored: &StoredSession) -> Result<()> {
        if self.trial.is_free() {
            return Ok(());
        }
        {
            let plan = self.trial.plan.lock();
            ensure!(plan.ended.is_none(), NotInTrial("the trial has ended"));
        }
        nothing_restored(store).await?;
        same_session(hub, store, &self.approved).await?;
        quiet(stored)?;
        let session = &self.approved.session;
        let widgets = store.session_widgets(session, None, true, 1).await?;
        ensure!(widgets.is_empty(), NotInTrial("the session has widgets"));
        let watched = store.all_session_supervisor_opt_ins().await?;
        ensure!(
            watched
                .iter()
                .all(|(_, sessions)| !sessions.contains(session)),
            NotInTrial("somebody supervises the session")
        );
        Ok(())
    }
}

impl Drop for Moving<'_> {
    fn drop(&mut self) {
        let mut plan = self.trial.plan.lock();
        let at = plan.at(&self.approved.session);
        if let Some(one) = at.filter(|one| one.1 == Step::Moves) {
            one.1 = Step::Waits;
        }
    }
}

impl Plan {
    fn is_new(&self) -> bool {
        self.sessions.is_empty() && self.ended.is_none()
    }

    fn at(&mut self, session: &str) -> Option<&mut (Approved, Step)> {
        self.sessions
            .iter_mut()
            .find(|(one, _)| one.session == session)
    }

    fn goes_on(&mut self, session: &str, to: Step) {
        if let Some(one) = self.at(session) {
            one.1 = to;
        }
        self.permits.retain(|one| one.session != session);
    }

    fn use_up(&mut self, session: &str, text: &str, known: impl Fn(&What) -> bool) -> Option<()> {
        let its = |one: &Permit| one.session == session && one.text == text && known(&one.what);
        let at = self.permits.iter().position(its)?;
        self.permits.swap_remove(at);
        Some(())
    }

    fn open(&self) -> Result<(), NotInTrial> {
        if self.sessions.is_empty() {
            return Err(NotInTrial("no session is approved"));
        }
        if self.ended.is_some() {
            return Err(NotInTrial("the trial has ended"));
        }
        Ok(())
    }

    fn next(&mut self, session: &str) -> Result<&mut (Approved, Step), NotInTrial> {
        self.open()?;
        let busy = |(_, step): &(_, _)| matches!(step, Step::Moves | Step::Runs);
        if self.sessions.iter().any(busy) {
            return Err(NotInTrial("one session at a time"));
        }
        let next = self
            .sessions
            .iter_mut()
            .find(|(_, step)| *step == Step::Waits);
        next.filter(|(one, _)| one.session == session)
            .ok_or(NotInTrial("this is not the next session"))
    }

    fn runs(&self, session: &str) -> Result<&Approved, NotInTrial> {
        self.open()?;
        let runs = self
            .sessions
            .iter()
            .find(|(one, step)| one.session == session && *step == Step::Runs);
        runs.map(|(one, _)| one)
            .ok_or(NotInTrial("this session is not in the trial"))
    }
}

/// Words that a person typed, and nothing else.
fn plain(cmid: &str, text: &str, content: &[Value]) -> Result<(), NotInTrial> {
    let reserved = is_reserved_call_notice_cmid(cmid)
        || cmid.starts_with(SCHED_PREFIX)
        || cmid.starts_with(WAKEUP_PREFIX);
    if cmid.trim().is_empty() || reserved {
        return Err(NotInTrial("the message has no ID of its own"));
    }
    if text.trim().is_empty() {
        return Err(NotInTrial("the message has no text"));
    }
    let same = |block: &Value| *block == serde_json::json!({"type": "text", "text": text});
    match content {
        [] => Ok(()),
        [block] if same(block) => Ok(()),
        _ => Err(NotInTrial("only plain text")),
    }
}

async fn nothing_restored(store: &Store) -> Result<()> {
    let held = store.delivery_hold().await?;
    ensure!(held.is_none(), NotInTrial(RESTORED));
    Ok(())
}

/// The approved birth, and Codex on the default account, now and ever.
async fn same_session(hub: &Hub, store: &Store, approved: &Approved) -> Result<()> {
    let session = approved.session.as_str();
    let stored = store.stored_session(session).await?;
    let stored = stored.context(NotInTrial("no such session"))?;
    let column = |name: &str| stored.columns.get(name).unwrap_or(&Value::Null);
    ensure!(
        column("created_at_ms").as_i64() == Some(approved.born_at_ms),
        NotInTrial("another session under the same ID")
    );
    ensure!(
        column("provider") == PROVIDER && stored.providers == [PROVIDER],
        NotInTrial("only Codex, now and ever")
    );
    let account = (PROVIDER.to_owned(), ACCOUNT.to_owned());
    let accounts = store.session_accounts(session).await?;
    ensure!(
        column("provider_account_id") == ACCOUNT
            && hub.session_account(session) == Some(account)
            && !accounts.is_empty()
            && accounts.iter().all(|one| one == ACCOUNT),
        NotInTrial("only the default account, now and ever")
    );
    Ok(())
}

/// Settings that a session may have without any work or any other owner in them.
/// `session_import` judges them all as well.
const HARMLESS: &[&str] = {
    use crate::model::settings_keys as keys;
    &[
        keys::SESSION_HIBERNATED_PREFIX,
        keys::SESSION_REMOVED_PROMPTS_PREFIX,
        keys::SESSION_TRASH_KEPT_PREFIX,
        keys::SESSION_DELIVERY_POLICY_PREFIX,
        keys::SESSION_CAPABILITIES_PREFIX,
        keys::SESSION_CLEARED_NATIVE_PREFIX,
        keys::SESSION_CLEARED_WORKER_PREFIX,
        keys::SESSION_SIDEBAR_DETACHED_PREFIX,
        keys::SESSION_STARTUP_HISTORY_PREFIX,
        keys::SESSION_TURN_GRANTS_PREFIX,
        keys::SESSION_MCP_BINDINGS_PREFIX,
        keys::SESSION_MCP_DEFAULT_PREFIX,
        keys::SESSION_REVIEW_EFFORT_PREFIX,
        keys::SESSION_TURN_BUDGET_PREFIX,
        keys::SESSION_TOOLS_PREFIX,
        "transcript_ledger:session:",
        "transcript_ledger:restore:",
        crate::session_import::MARK,
    ]
};

/// Nothing waits, nothing is on its way, and nobody else has a part in it.
fn quiet(stored: &StoredSession) -> Result<(), NotInTrial> {
    let none = |rows: Option<Vec<_>>| rows.is_some_and(|rows| rows.is_empty());
    if !none(stored.queue()) || !none(stored.drafts()) {
        return Err(NotInTrial("the session has prompts or drafts"));
    }
    if stored.wakeup.is_some() || !stored.open.is_empty() {
        return Err(NotInTrial("the session has open work"));
    }
    let column = |name: &str| stored.columns.get(name).unwrap_or(&Value::Null);
    if !column("trashed_at_ms").is_null() {
        return Err(NotInTrial("the session is in the Trash"));
    }
    if !column("execution_binding").is_null() {
        return Err(NotInTrial("somebody else runs the session"));
    }
    if !matches!(column("status").as_str(), Some("running" | "exited")) {
        return Err(NotInTrial("the session is not idle"));
    }
    let nothing = |value: &Value| match value {
        Value::Null | Value::Bool(false) => true,
        Value::Array(all) => all.is_empty(),
        Value::Object(all) => all.is_empty(),
        _ => false,
    };
    let harmless =
        |(prefix, value): (&String, &Value)| nothing(value) || HARMLESS.contains(&prefix.as_str());
    if !stored.settings.iter().all(harmless) {
        return Err(NotInTrial("the session has a setting that nobody checked"));
    }
    Ok(())
}
