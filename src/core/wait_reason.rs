//! The reasons a queue shows for a wait that is no hold of the account, and
//! what kind of wait each one is.
//!
//! A refusal travels to the queue as text, so the text is the identity of the
//! wait. Code that refuses for one of these reasons takes the constant; clients
//! read [`kind`] and never the text.
pub use super::{MACHINE_CONNECTION_WAIT, TARGET_WAIT_REASON};
use crate::model::{ResourceWaitAction, ResourceWaitKind};

/// Another session of the account started just now (`claude_pace`).
pub const START_TURN: &str = "other sessions of this account start first";

/// As many turns of the account run as ever may (`account_queue`).
pub const TURNS_FULL: &str = "as many turns of this account run as ever do; this one waits";

/// The Controller crashed again shortly after a crash (`crash_brake`).
pub const CRASH_LOOP: &str =
    "Matrix restarted unexpectedly more than once; Claude starts again within 10 minutes";

/// An automatic prompt came back, and more than a restart interrupted the
/// session: nobody but a person sends it.
pub const STOPPED: &str = "this session was interrupted; send the queued message to go on";

/// An automatic prompt waits because the session failed again after an automatic
/// restart: nobody but a person sends it.
pub const FAILED_AGAIN: &str =
    "this session failed again after an automatic restart; send the queued message to go on";

/// The Machine refused the start: the worker it still has is of the same
/// account and login, but of another Provider release.
pub const OTHER_RELEASE: &str =
    "an earlier worker of this session still runs on another Provider release";
/// The Machine refused the start, and this Controller has not seen what differs.
pub const OTHER_WORKER: &str =
    "the Machine cannot match this session's Provider release or account with its earlier worker";
/// A reload was cut off, and its worker or its undo cannot be judged.
pub const UNCLEAR_RELOAD: &str =
    "the connection ended during a reload, and what it left cannot be told";

/// Whether `reason` says that a start waits for a person because of a worker the
/// Machine has.
/// It has no [`kind`]: each of them would say something else to a client that
/// does not know [`action`], and without one it shows the reason itself.
#[must_use]
pub fn refused_start(reason: &str) -> bool {
    [OTHER_RELEASE, OTHER_WORKER, UNCLEAR_RELOAD].contains(&reason)
}

/// What a person can do about `reason`.
#[must_use]
pub fn action(reason: &str) -> Option<ResourceWaitAction> {
    refused_start(reason).then_some(ResourceWaitAction::Reload)
}

/// The store took no record of the prompt, so it never left. The Hub does not send it
/// again by itself; a person can.
pub use crate::matrix_session_rules::request::NOT_STORED;

pub const DISPATCH_FULL: &str = "the dispatch queue is full";
/// A held send whose wait record was lost.
pub const EXPLICIT_RETRY: &str = "waiting to send";
pub const WORKSPACE: &str = "preparing the workspace";
/// The Machine is connected but must prove its egress again first.
pub const MACHINE_EVIDENCE: &str = "waiting for the Machine network check";
pub const MACHINE_CAPACITY_UNKNOWN: &str = "checking Machine capacity";
pub const MACHINE_DRAINING: &str = "Machine is draining";
pub const WORKER_SLOTS: &str = "all worker slots are occupied";
pub const MEMORY_UNKNOWN: &str = "waiting for a fresh memory observation";
pub const MEMORY: &str = "waiting for memory; idle sessions can release resources";
pub const MAINTENANCE: &str = "maintenance is finishing";

/// The account's record is not read yet. No verdict on the account.
pub const CONTROLS_LOADING: &str = "account controls are loading";
/// A backend signal is being written. The state it leads to has its own reason.
pub const SIGNAL_PENDING: &str = "a backend signal of this account is being recorded";
pub const ACCOUNT_CHANGED: &str = "the account's state changed; send again";
pub const LIMIT_CHANGED: &str = "the account's rate limit changed; send again";
pub const LIMIT_ENDED: &str = "the account's rate limit ended; send again";

/// Every reason of [`ResourceWaitKind::Transient`].
const TRANSIENT: &[&str] = &[
    CRASH_LOOP,
    TURNS_FULL,
    MACHINE_CONNECTION_WAIT,
    TARGET_WAIT_REASON,
    NOT_STORED,
    DISPATCH_FULL,
    EXPLICIT_RETRY,
    WORKSPACE,
    MACHINE_EVIDENCE,
    MACHINE_CAPACITY_UNKNOWN,
    MACHINE_DRAINING,
    WORKER_SLOTS,
    MEMORY_UNKNOWN,
    MEMORY,
    MAINTENANCE,
    CONTROLS_LOADING,
    SIGNAL_PENDING,
    ACCOUNT_CHANGED,
    LIMIT_CHANGED,
    LIMIT_ENDED,
];

/// What `reason` waits for. `None` for every reason not listed here: it may
/// need a person, so clients keep showing it as a warning about the account.
#[must_use]
pub fn kind(reason: &str) -> Option<ResourceWaitKind> {
    if reason == START_TURN {
        Some(ResourceWaitKind::StartTurn)
    } else if [STOPPED, FAILED_AGAIN].contains(&reason) {
        Some(ResourceWaitKind::Stopped)
    } else if TRANSIENT.contains(&reason) {
        Some(ResourceWaitKind::Transient)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_controls::{AccountState, claude_hold};
    use crate::core::Hub;

    #[test]
    fn a_turn_to_start_is_no_hold_of_the_account() {
        assert_eq!(kind(START_TURN), Some(ResourceWaitKind::StartTurn));
        assert_eq!(kind(STOPPED), Some(ResourceWaitKind::Stopped));
        assert_eq!(kind(FAILED_AGAIN), Some(ResourceWaitKind::Stopped));
        for refused in [OTHER_RELEASE, OTHER_WORKER] {
            assert_eq!(kind(refused), None);
            assert_eq!(action(refused), Some(ResourceWaitAction::Reload));
        }
        assert_eq!(action(STOPPED), None);
        assert_eq!(kind(MEMORY), Some(ResourceWaitKind::Transient));
        assert_eq!(kind(CRASH_LOOP), Some(ResourceWaitKind::Transient));
        assert_eq!(kind(CONTROLS_LOADING), Some(ResourceWaitKind::Transient));
    }

    /// Whatever a person has to act on keeps its warning.
    #[test]
    fn every_hold_of_an_account_stays_unclassified() {
        let states = [
            AccountState::VerificationRequired,
            AccountState::LocationUnsupported,
            AccountState::RateLimited,
            AccountState::Suspended,
            AccountState::Blocked,
            AccountState::UnknownRefusal,
            AccountState::NeedsAttention,
        ];
        for state in states {
            for provider in ["claude-code", "antigravity", "codex"] {
                assert_eq!(kind(state.describe_for(provider)), None, "{state:?}");
            }
        }
        let login = claude_hold::login_reason("machine", 3);
        for reason in [
            login.as_str(),
            claude_hold::UNKNOWN_LOGIN,
            "account_on_hold",
        ] {
            let shown = claude_hold::describe(reason).unwrap();
            assert_eq!(kind(shown), None, "{shown}");
        }
        assert_eq!(kind("a reason nobody listed"), None);
    }

    /// The kind follows the reason through every change and ends with it.
    #[test]
    fn a_session_shows_the_kind_of_its_present_wait() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "claude-code".to_owned(),
            "/tmp".to_owned(),
            "t".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let shown = || {
            let meta = hub.session_info("s").unwrap().meta;
            (meta.resource_wait, meta.resource_wait_kind)
        };
        for (reason, kind) in [
            (START_TURN, Some(ResourceWaitKind::StartTurn)),
            ("this account is suspended", None),
            (WORKER_SLOTS, Some(ResourceWaitKind::Transient)),
        ] {
            hub.set_resource_wait("s", Some(reason.into()));
            assert_eq!(shown(), (Some(reason.into()), kind));
        }
        hub.set_resource_wait("s", None);
        assert_eq!(shown(), (None, None));
    }
}
