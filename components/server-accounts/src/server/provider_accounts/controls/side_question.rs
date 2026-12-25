//! Side questions and the Claude account they are asked on.
//!
//! A side question reaches a live worker without the queue, the launch gate or
//! a turn. So it passes the checks of steering here, only one runs per session
//! and account, and its ending is read as a turn's ending is: a rejected
//! sign-in holds the account. The worker says no more than a plain sentence
//! about any other failure, which may stand for a refusal by Anthropic. After
//! such an ending the account takes no side question until a person has cleared
//! a conversation that showed it.
//!
//! Kept in memory: a Controller that starts knows of no question that runs and
//! of none that failed. Nothing here sends or repeats anything.
use super::*;
use crate::account_controls::claude_hold::ClaudeRefusal;
use crate::remote_runtime::btw::{Ended, Ending, Listener};

const NO_STORE: &str = "Side questions need the account records, which are unavailable.";
const RUNNING: &str = "Another side question of this account is still running.";
const UNCLEAR: &str = "The last side question of this account ended without a clear answer from \
     Claude. Check the account, then clear this side question to ask again.";

/// The worker gives up after five minutes and says so. Past this its answer
/// was lost, and what Claude said is unknown.
const LOST_AFTER_MS: i64 = 6 * 60 * 1000;

type Account = (Option<String>, String);

fn account(meta: &SessionMeta) -> Account {
    let id = meta.provider_account_id.as_str().to_owned();
    (meta.owner_user_id.clone(), id)
}

struct Question {
    session: String,
    request: String,
    conversation: String,
    since_ms: i64,
}

#[derive(Default)]
struct State {
    running: HashMap<Account, Question>,
    /// Accounts whose last question ended unclearly, with the conversations
    /// that showed it.
    unclear: HashMap<Account, HashSet<String>>,
}

#[derive(Default)]
pub(super) struct SideQuestions(parking_lot::Mutex<State>);

impl SideQuestions {
    fn begin(&self, account: Account, question: Question) -> Result<(), &'static str> {
        let mut state = self.0.lock();
        let lost = |one: &Question| question.since_ms - one.since_ms >= LOST_AFTER_MS;
        if let Some(last) = state.running.remove(&account) {
            if !lost(&last) {
                state.running.insert(account, last);
                return Err(RUNNING);
            }
            let shown = state.unclear.entry(account.clone()).or_default();
            shown.insert(last.conversation);
        }
        if let Some(shown) = state.unclear.get_mut(&account) {
            shown.insert(question.conversation);
            return Err(UNCLEAR);
        }
        // The session may have moved to another account since it asked.
        if (state.running.values()).any(|one| one.session == question.session && !lost(one)) {
            return Err(RUNNING);
        }
        state.running.insert(account, question);
        Ok(())
    }

    /// The question is over. Returns the account it was asked on.
    fn end(&self, session: &str, request: &str, conversation: &str) -> Option<Account> {
        let mut state = self.0.lock();
        let ended = state.running.iter().find(|(_, one)| {
            (one.session.as_str(), one.request.as_str()) == (session, request)
                && one.conversation == conversation
        });
        let account = ended?.0.clone();
        state.running.remove(&account);
        Some(account)
    }

    fn unclear(&self, account: Account, conversation: String) {
        let mut state = self.0.lock();
        let shown = state.unclear.entry(account).or_default();
        shown.insert(conversation);
    }

    /// A person cleared `conversation`. `dropped`: its worker was told, which
    /// ends what it still ran.
    fn clear(&self, account: &Account, session: &str, conversation: &str, dropped: bool) {
        let mut state = self.0.lock();
        if (state.unclear.get(account)).is_some_and(|shown| shown.contains(conversation)) {
            state.unclear.remove(account);
        }
        if dropped {
            (state.running)
                .retain(|_, one| one.session != session || one.conversation != conversation);
        }
    }
}

fn claude(state: &Arc<AppState>, session: &str) -> Option<SessionMeta> {
    let meta = state.hub.session_info(session)?.meta;
    (meta.provider == "claude-code").then_some(meta)
}

/// Take the turn of a side question that is sent next, or say why not. Other
/// Providers are not limited here.
pub fn begin(
    state: &Arc<AppState>,
    session: &str,
    request: &str,
    conversation: &str,
) -> Result<(), String> {
    let Some(meta) = claude(state, session) else {
        return Ok(());
    };
    if super::super::retirement::session_retired(state, &meta) {
        return Err(super::super::retirement::SESSION_RETIRED.into());
    }
    let controls = of(state).ok_or(NO_STORE)?;
    if let Some(reason) = controls.refusal(&meta) {
        return Err(reason);
    }
    if let Some(reason) = super::super::usage::launch_hold(state, &meta) {
        // It is refused, not queued.
        let reason = reason.trim_start_matches(crate::server::WAIT_PREFIX);
        return Err(reason.to_owned());
    }
    let question = Question {
        session: session.into(),
        request: request.into(),
        conversation: conversation.into(),
        since_ms: controls.env.now_ms(),
    };
    let questions = &controls.cache.side_questions;
    Ok(questions.begin(account(&meta), question)?)
}

/// The question that just took its turn was not sent.
pub fn unsent(state: &Arc<AppState>, session: &str, request: &str, conversation: &str) {
    let questions = &state.account_controls.side_questions;
    questions.end(session, request, conversation);
}

/// A person cleared a conversation, and has seen what it showed.
pub fn cleared(state: &Arc<AppState>, session: &str, conversation: &str, dropped: bool) {
    let Some(meta) = claude(state, session) else {
        return;
    };
    let questions = &state.account_controls.side_questions;
    questions.clear(&account(&meta), session, conversation, dropped);
}

/// Hears how each side question ended before a person does.
pub fn listener(state: &Arc<AppState>) -> Listener {
    let weak = Arc::downgrade(state);
    Arc::new(move |ended: Ended| {
        let Some(state) = weak.upgrade() else { return };
        let questions = &state.account_controls.side_questions;
        let asked = questions.end(&ended.session_id, &ended.request_id, &ended.conversation_id);
        let Some(meta) = claude(&state, &ended.session_id) else {
            return;
        };
        match ended.ending {
            Ending::Settled => {}
            Ending::SignInRejected
                if claude::hold_now(&state, &meta, ClaudeRefusal::Login, ended.auth_generation)
                    .is_some() => {}
            // Without a hold to set, nothing else would stop the next one.
            Ending::SignInRejected | Ending::Unclear => {
                let account = asked.unwrap_or_else(|| account(&meta));
                questions.unclear(account, ended.conversation_id);
            }
        }
    })
}

/// Hold launches of the account of `session` as its renewal does.
#[cfg(any(test, feature = "test-support"))]
pub fn renew_for_test(state: &AppState, session: &str, until_ms: i64) {
    let meta = state.hub.session_info(session).unwrap().meta;
    super::super::usage::hold_launches_for_test(state, &meta, until_ms);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(session: &str, request: &str, since_ms: i64) -> Question {
        Question {
            session: session.into(),
            request: request.into(),
            conversation: format!("of {request}"),
            since_ms,
        }
    }

    #[test]
    fn a_lost_answer_ends_its_turn_and_counts_as_unclear() {
        let questions = SideQuestions::default();
        let account = |id: &str| (Some("owner".to_owned()), id.to_owned());
        let begin = |id: &str, one| questions.begin(account(id), one);
        assert_eq!(begin("a", question("s", "1", 0)), Ok(()));
        let soon = LOST_AFTER_MS - 1;
        assert_eq!(begin("a", question("t", "2", soon)), Err(RUNNING));
        // The same session on another account, and another account.
        assert_eq!(begin("b", question("s", "3", soon)), Err(RUNNING));
        assert_eq!(begin("b", question("u", "4", soon)), Ok(()));
        let late = LOST_AFTER_MS;
        assert_eq!(begin("a", question("t", "5", late)), Err(UNCLEAR));
        questions.clear(&account("a"), "t", "another", true);
        assert_eq!(begin("a", question("t", "6", late)), Err(UNCLEAR));
        questions.clear(&account("a"), "t", "of 6", true);
        assert_eq!(begin("a", question("t", "7", late)), Ok(()));
    }
}
