//! Side questions and the Claude account they are asked on.
//!
//! A side question reaches a live worker without the queue, the launch gate or
//! a turn. So it passes the checks of steering here, only one runs per session
//! and account, a time limit holds per account, and its ending is read as a
//! turn's ending is: a rejected sign-in holds the account. The worker says no
//! more than a plain sentence about any other failure, which may stand for a
//! refusal by Anthropic. After such an ending the account takes no side
//! question until a person has cleared a conversation that showed it.
//!
//! One lock covers admission, the last look before the write and the ending,
//! so no question passes between an ending and what it says about the account.
//! Kept in memory: a Controller that starts knows of no question that runs and
//! of none that failed. Nothing here sends or repeats anything.
use super::*;
use crate::account_controls::claude_hold::ClaudeRefusal;
use crate::account_protection::{clock_key, covers};
use crate::agent_model::Status;
use crate::remote_runtime::btw::{Ended, Ending, Gate as SendGate, Listener};
use std::collections::VecDeque;

const NO_STORE: &str = "Side questions need the account records, which are unavailable.";
const RUNNING: &str = "Another side question of this session or account is still running.";
const UNCLEAR: &str = "The last side question of this account ended without a clear answer from \
     Claude. Check the account, then clear this side question to ask again.";
const NOT_SENT: &str =
    "This side question was not sent, because the session changed while it waited.";

/// The worker gives up after five minutes and says so. Past this its answer
/// was lost, and what Claude said is unknown.
const LOST_AFTER_MS: i64 = 6 * 60 * 1000;
const HOUR_MS: i64 = 60 * 60 * 1000;

/// How often a Claude account is asked beside its turns.
struct Limits {
    /// After a question was sent, and after a person cleared one that ran: its
    /// worker takes up to 20 seconds to say that the stop failed.
    between_ms: i64,
    /// After one that ended with an error.
    after_error_ms: i64,
    per_hour: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            between_ms: 30 * 1000,
            after_error_ms: 5 * 60 * 1000,
            per_hour: 20,
        }
    }
}

/// When an account was asked, however those questions ended.
#[derive(Default)]
struct Pace {
    asked: VecDeque<i64>,
    next_ms: i64,
}

impl Pace {
    fn take(&mut self, limits: &Limits, now: i64) -> Result<(), String> {
        self.asked.retain(|asked| now - asked < HOUR_MS);
        let first = self.asked.len().checked_sub(limits.per_hour);
        let hour = first.map_or(now, |first| self.asked[first] + HOUR_MS);
        let wait = self.next_ms.max(hour) - now;
        if wait > 0 {
            let seconds = (wait + 999) / 1000;
            return Err(format!(
                "Side questions of a Claude account are limited. Ask again in {seconds} seconds."
            ));
        }
        self.asked.push_back(now);
        self.delay(now + limits.between_ms);
        Ok(())
    }

    fn delay(&mut self, until_ms: i64) {
        self.next_ms = self.next_ms.max(until_ms);
    }
}

type Account = (Option<String>, String);

fn account(meta: &SessionMeta) -> Account {
    let id = clock_key(&meta.provider, &meta.provider_account_id);
    (meta.owner_user_id.clone(), id)
}

/// The account of `meta` if its side questions are counted.
fn claude_account(meta: &SessionMeta) -> Option<Account> {
    let (older, table) = (meta.provider == "claude-code", claude::protection(meta));
    let table = table.counts_side_questions();
    covers("side_questions", &meta.provider, older, table).then(|| account(meta))
}

struct Question {
    session: String,
    request: String,
    conversation: String,
    since_ms: i64,
    account: Option<Account>,
    /// The commands of a person who cleared it. Another question may use the
    /// same conversation before the worker answers them.
    clears: Vec<String>,
    /// It is over, and the hold that it caused is being stored.
    storing: bool,
}

#[derive(Default)]
struct State {
    running: Vec<Question>,
    /// Accounts whose last question ended unclearly, with the conversations
    /// that showed it.
    unclear: HashMap<Account, HashSet<String>>,
    paces: HashMap<Account, Pace>,
    limits: Limits,
}

impl State {
    fn find(&self, session: &str, request: &str, conversation: &str) -> Option<usize> {
        self.running.iter().position(|one| {
            (one.session.as_str(), one.request.as_str()) == (session, request)
                && one.conversation == conversation
        })
    }

    fn is_unclear(&mut self, account: Account, conversation: String) {
        self.unclear
            .entry(account)
            .or_default()
            .insert(conversation);
    }

    fn failed(&mut self, account: Account, now: i64) {
        let until = now + self.limits.after_error_ms;
        self.paces.entry(account).or_default().delay(until);
    }

    /// End the questions whose answer cannot come any more.
    fn end_lost(&mut self, now: i64, gone: impl Fn(&str) -> bool) {
        let lost = |one: &mut Question| {
            !one.storing && (now - one.since_ms >= LOST_AFTER_MS || gone(&one.session))
        };
        let lost: Vec<_> = self.running.extract_if(.., lost).collect();
        for one in lost {
            if let Some(account) = one.account {
                self.failed(account.clone(), now);
                self.is_unclear(account, one.conversation);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct SideQuestions(parking_lot::Mutex<State>);

impl SideQuestions {
    /// `admits` says whether the account is open, `gone` whether a session has
    /// no worker any more.
    fn begin(
        &self,
        question: Question,
        admits: impl FnOnce() -> Result<(), String>,
        gone: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        let mut state = self.0.lock();
        admits()?;
        let now = question.since_ms;
        state.end_lost(now, gone);
        let account = question.account.as_ref();
        if let Some(shown) = account.and_then(|account| state.unclear.get_mut(account)) {
            shown.insert(question.conversation);
            return Err(UNCLEAR.into());
        }
        // The session may have moved to another account since it asked.
        if state.running.iter().any(|one| {
            one.session == question.session
                || (account.is_some() && one.account.as_ref() == account)
        }) {
            return Err(RUNNING.into());
        }
        if let Some(account) = account {
            let State { paces, limits, .. } = &mut *state;
            (paces.entry(account.clone()).or_default()).take(limits, now)?;
        }
        state.running.push(question);
        Ok(())
    }

    /// `ended` is over. `hold` parks the account and returns the write of its
    /// hold; the turn is free only once that is done.
    fn end<T>(
        &self,
        ended: Ended,
        current: Option<Account>,
        now: i64,
        hold: impl FnOnce() -> Option<T>,
    ) -> Option<T> {
        let mut state = self.0.lock();
        let (session, conversation) = (ended.session_id, ended.conversation_id);
        if ended.ending == Ending::Cleared {
            let cleared = |one: &mut Question| {
                !one.storing && one.session == session && one.clears.contains(&ended.request_id)
            };
            let cleared: Vec<_> = state.running.extract_if(.., cleared).collect();
            let until = now + state.limits.between_ms;
            for account in cleared.into_iter().filter_map(|one| one.account) {
                state.paces.entry(account).or_default().delay(until);
            }
            return None;
        }
        let asked = state.find(&session, &ended.request_id, &conversation);
        let asked = asked.filter(|asked| !state.running[*asked].storing);
        let account = match asked {
            Some(asked) => state.running[asked].account.clone(),
            None => current,
        };
        let mut storing = None;
        if let Some(account) = account
            && ended.ending != Ending::Settled
        {
            state.failed(account.clone(), now);
            if ended.ending == Ending::SignInRejected {
                storing = hold();
            }
            // Without a hold to set, nothing else would stop the next one.
            if ended.ending != Ending::Failed && storing.is_none() {
                state.is_unclear(account, conversation);
            }
        }
        if let Some(asked) = asked {
            if storing.is_some() {
                state.running[asked].storing = true;
            } else {
                state.running.remove(asked);
            }
        }
        storing
    }

    /// The hold that a question of `session` caused is stored.
    fn stored(&self, session: &str) {
        let mut state = self.0.lock();
        (state.running).retain(|one| !one.storing || one.session != session);
    }

    /// Whether the question still has its turn on `account`.
    fn admits(
        &self,
        (session, request, conversation): (&str, &str, &str),
        account: Option<&Account>,
        admits: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let state = self.0.lock();
        let asked = state.find(session, request, conversation);
        let asked = asked.map(|asked| &state.running[asked]);
        if !asked.is_some_and(|one| !one.storing && one.account.as_ref() == account) {
            return Err(NOT_SENT.into());
        }
        if account.is_some_and(|account| state.unclear.contains_key(account)) {
            return Err(UNCLEAR.into());
        }
        admits()
    }

    /// A person clears `conversation` with `command`. What it still runs keeps
    /// its turn until the worker has confirmed that command.
    fn clears(&self, session: &str, conversation: &str, command: &str) {
        for one in &mut self.0.lock().running {
            if one.session == session && one.conversation == conversation {
                one.clears.push(command.to_owned());
            }
        }
    }

    fn seen(&self, account: &Account, conversation: &str) {
        let mut state = self.0.lock();
        if (state.unclear.get(account)).is_some_and(|shown| shown.contains(conversation)) {
            state.unclear.remove(account);
        }
    }
}

fn session_meta(state: &AppState, session: &str) -> Option<SessionMeta> {
    Some(state.hub.session_info(session)?.meta)
}

/// Why the account of `meta` takes no side question now.
fn admits(state: &Arc<AppState>, meta: &SessionMeta) -> Result<(), String> {
    if claude_account(meta).is_none() {
        return Ok(());
    }
    if super::super::retirement::session_retired(state, meta) {
        return Err(super::super::retirement::SESSION_RETIRED.into());
    }
    let controls = of(state).ok_or(NO_STORE)?;
    if let Some(reason) = controls.refusal(meta) {
        return Err(reason);
    }
    if let Some(reason) = super::super::usage::launch_hold(state, meta) {
        // It is refused, not queued.
        let reason = reason.trim_start_matches(crate::server::WAIT_PREFIX);
        return Err(reason.to_owned());
    }
    Ok(())
}

/// Take the turn of a side question that is sent next, or say why not.
pub fn begin(
    state: &Arc<AppState>,
    session: &str,
    request: &str,
    conversation: &str,
) -> Result<(), String> {
    let meta = session_meta(state, session).ok_or(NOT_SENT)?;
    let question = Question {
        session: session.into(),
        request: request.into(),
        conversation: conversation.into(),
        since_ms: super::super::browser::now_ms(),
        account: claude_account(&meta),
        clears: Vec::new(),
        storing: false,
    };
    let gone = |session: &str| {
        matches!(
            state.hub.status(session),
            None | Some(Status::Exited | Status::Crashed | Status::Interrupted)
        )
    };
    let questions = &state.account_controls.side_questions;
    questions.begin(question, || admits(state, &meta), gone)
}

/// The question that just took its turn was not sent.
pub fn unsent(state: &Arc<AppState>, session: &str, request: &str, conversation: &str) {
    let ended = Ended {
        session_id: session.into(),
        request_id: request.into(),
        conversation_id: conversation.into(),
        ending: Ending::Settled,
        auth_generation: None,
    };
    let questions = &state.account_controls.side_questions;
    questions.end(ended, None, 0, || None::<()>);
}

/// A person clears a conversation with `command`, which goes to the worker
/// next, and has seen what it showed.
pub fn cleared(state: &Arc<AppState>, session: &str, conversation: &str, command: &str) {
    let questions = &state.account_controls.side_questions;
    questions.clears(session, conversation, command);
    let account = session_meta(state, session).and_then(|meta| claude_account(&meta));
    if let Some(account) = account {
        questions.seen(&account, conversation);
    }
}

/// The last look before a question goes to the Machine: it may have waited in
/// the Controller while its account or session changed.
pub fn send_gate(state: &Arc<AppState>) -> SendGate {
    let weak = Arc::downgrade(state);
    Arc::new(move |session, request, conversation| {
        let state = weak.upgrade().ok_or(NOT_SENT)?;
        let meta = session_meta(&state, session).ok_or(NOT_SENT)?;
        let questions = &state.account_controls.side_questions;
        let account = claude_account(&meta);
        questions.admits((session, request, conversation), account.as_ref(), || {
            admits(&state, &meta)
        })
    })
}

/// Hears how each side question ended before a person does.
pub fn listener(state: &Arc<AppState>) -> Listener {
    let weak = Arc::downgrade(state);
    Arc::new(move |ended: Ended| {
        let Some(state) = weak.upgrade() else { return };
        let session = ended.session_id.clone();
        let generation = ended.auth_generation;
        let meta = session_meta(&state, &session);
        let current = meta.as_ref().and_then(claude_account);
        let hold = || claude::hold_now(&state, &meta?, ClaudeRefusal::Login, generation);
        let now = super::super::browser::now_ms();
        let questions = &state.account_controls.side_questions;
        if let Some(stored) = questions.end(ended, current, now, hold) {
            let cache = Arc::clone(&state.account_controls);
            tokio::spawn(async move {
                if let Err(error) = stored.await {
                    tracing::error!(session, %error, "holding a refused Claude account stopped");
                }
                cache.side_questions.stored(&session);
            });
        }
    })
}

/// Hold launches of the account of `session` as its renewal does.
#[cfg(any(test, feature = "test-support"))]
pub fn renew_for_test(state: &AppState, session: &str, until_ms: i64) {
    let meta = state.hub.session_info(session).unwrap().meta;
    super::super::usage::hold_launches_for_test(state, &meta, until_ms);
}

/// Limit side questions to this instead.
#[cfg(any(test, feature = "test-support"))]
pub fn limit_for_test(state: &AppState, between_ms: i64, after_error_ms: i64, per_hour: usize) {
    state.account_controls.side_questions.0.lock().limits = Limits {
        between_ms,
        after_error_ms,
        per_hour,
    };
}

/// Whether a question of `session` still has its turn.
#[cfg(any(test, feature = "test-support"))]
pub fn has_turn_for_test(state: &AppState, session: &str) -> bool {
    let questions = state.account_controls.side_questions.0.lock();
    questions.running.iter().any(|one| one.session == session)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: fn() -> Result<(), String> = || Ok(());

    fn account(id: &str) -> Account {
        (Some("owner".to_owned()), id.to_owned())
    }

    fn question(on: &str, session: &str, request: &str, since_ms: i64) -> Question {
        Question {
            session: session.into(),
            request: request.into(),
            conversation: format!("of {request}"),
            since_ms,
            account: (!on.is_empty()).then(|| account(on)),
            clears: Vec::new(),
            storing: false,
        }
    }

    fn ended(session: &str, request: &str, ending: Ending) -> Ended {
        Ended {
            session_id: session.into(),
            request_id: request.into(),
            conversation_id: format!("of {request}"),
            ending,
            auth_generation: None,
        }
    }

    fn unlimited() -> SideQuestions {
        let questions = SideQuestions::default();
        questions.0.lock().limits = Limits {
            between_ms: 0,
            after_error_ms: 0,
            per_hour: usize::MAX,
        };
        questions
    }

    #[test]
    fn a_lost_answer_ends_its_turn_and_counts_as_unclear() {
        let questions = unlimited();
        let begin = |id: &str, session: &str, request: &str, at: i64| {
            questions.begin(question(id, session, request, at), OPEN, |one| {
                one == "gone"
            })
        };
        let (running, unclear) = (Err(RUNNING.to_owned()), Err(UNCLEAR.to_owned()));
        assert_eq!(begin("a", "s", "1", 0), Ok(()));
        let soon = LOST_AFTER_MS - 1;
        assert_eq!(begin("a", "t", "2", soon), running);
        // The same session on another account, and another account.
        assert_eq!(begin("b", "s", "3", soon), running);
        assert_eq!(begin("b", "u", "4", soon), Ok(()));
        let late = LOST_AFTER_MS;
        assert_eq!(begin("a", "t", "5", late), unclear);
        questions.seen(&account("a"), "another");
        assert_eq!(begin("a", "t", "6", late), unclear);
        questions.seen(&account("a"), "of 6");
        assert_eq!(begin("a", "t", "7", late), Ok(()));
        // A worker that is gone answers no more.
        assert_eq!(begin("c", "gone", "8", 0), Ok(()));
        assert_eq!(begin("c", "v", "9", 1), unclear);
        // Of another Provider, only the turn of the session ends.
        assert_eq!(begin("", "w", "10", 0), Ok(()));
        assert_eq!(begin("", "w", "11", soon), running);
        assert_eq!(begin("", "x", "12", soon), Ok(()));
        assert_eq!(begin("", "w", "13", late), Ok(()));
    }

    #[test]
    fn a_claude_account_is_asked_at_a_limited_rate() {
        let questions = SideQuestions::default();
        let ask = |id: &str, at: i64| questions.begin(question(id, id, "1", at), OPEN, |_| false);
        let end = |id: &str, ending, at| {
            questions.end(ended(id, "1", ending), None, at, || None::<()>);
        };
        let (second, minute) = (1000, 60 * 1000);
        let mut now = 0;
        for _ in 0..19 {
            assert_eq!(ask("a", now), Ok(()));
            end("a", Ending::Settled, now + 1);
            let early = ask("a", now + 30 * second - 1).unwrap_err();
            assert!(early.ends_with("Ask again in 1 seconds."), "{early}");
            now += 30 * second;
        }
        // Five minutes from the error on. Other accounts are not concerned.
        assert_eq!(ask("a", now), Ok(()));
        end("a", Ending::Failed, now + minute);
        assert!(ask("a", now + 6 * minute - 1).is_err());
        assert_eq!(ask("b", now), Ok(()));
        // Twenty in an hour, and the first leaves it after one.
        assert!(ask("a", HOUR_MS - 1).is_err());
        assert_eq!(ask("a", HOUR_MS), Ok(()));
        // The stop of a cleared one may still fail.
        questions.clears("a", "of 1", "clear");
        questions.end(
            ended("a", "clear", Ending::Cleared),
            None,
            HOUR_MS + minute,
            || None::<()>,
        );
        assert!(ask("a", HOUR_MS + minute + 30 * second - 1).is_err());
        assert_eq!(ask("a", HOUR_MS + minute + 30 * second), Ok(()));
    }

    /// What a refusal says about the account is there before its turn is free.
    #[test]
    fn no_question_passes_between_an_ending_and_its_record() {
        let questions = Arc::new(unlimited());
        let held = Arc::new(AtomicBool::new(false));
        let admits = |held: &AtomicBool| match held.load(Ordering::Acquire) {
            true => Err("held".to_owned()),
            false => Ok(()),
        };
        let first = questions.begin(question("a", "s", "1", 0), OPEN, |_| false);
        assert_eq!(first, Ok(()));
        let (tell, told) = std::sync::mpsc::channel();
        let hold = || {
            let (questions, parked) = (Arc::clone(&questions), Arc::clone(&held));
            let next = tell.clone();
            std::thread::spawn(move || {
                let ask = question("a", "t", "2", 0);
                next.send(questions.begin(ask, || admits(&parked), |_| false))
            });
            let early = told.recv_timeout(std::time::Duration::from_millis(200));
            assert!(early.is_err(), "decided before the record: {early:?}");
            held.store(true, Ordering::Release);
            Some(())
        };
        let rejected = ended("s", "1", Ending::SignInRejected);
        assert_eq!(questions.end(rejected, None, 0, hold), Some(()));
        assert_eq!(told.recv().unwrap(), Err("held".to_owned()));
        // The turn itself is free only once the hold is stored.
        let ask = || questions.begin(question("b", "s", "3", 0), OPEN, |_| false);
        assert_eq!(ask(), Err(RUNNING.to_owned()));
        questions.clears("s", "of 1", "clear");
        questions.end(ended("s", "clear", Ending::Cleared), None, 0, || None::<()>);
        assert_eq!(ask(), Err(RUNNING.to_owned()));
        questions.stored("s");
        assert_eq!(ask(), Ok(()));
    }
}
