//! What a Controller may send to Claude, checked at the Machine's socket.
//!
//! `cases` holds the rules. It knows only [`Controller`], a durable directory
//! and a fake [`machine::Machine`], so every Session runtime runs the same
//! cases: `hub` is today's, and the Session actor adds its own implementation
//! and one `suite!` line (specs/changes/chg-zvd8v2-actor-abi-v1, req-ev1a11).
//! Nothing here starts a Provider or opens a network connection.

mod cases;
mod hub;
mod login;
mod machine;

use std::path::Path;

/// How a Controller process ends.
#[derive(Clone, Copy, Debug)]
enum End {
    /// Killed: nothing more is written.
    Crash,
    /// Stopped the way a release stops it.
    Release,
}

/// One Controller process over the durable state in a directory.
trait Controller: Sized {
    /// Start on whatever an earlier process left there, with the Machine connected.
    async fn start(directory: &Path, machine: &machine::Machine) -> Self;
    /// Create a `claude-code` session that has not been used yet.
    async fn add_session(&self, session: &str);
    /// A person's send, or a client repeating one it saw no answer to.
    async fn submit(&self, session: &str, id: &str, text: &str);
    /// The agent asked to be woken, and that time has already passed.
    async fn store_overdue_wakeup(&self, session: &str, text: &str);
    /// The owner completes a new sign-in to the account.
    async fn sign_in_again(&self);
    /// The owner releases the account's hold.
    async fn release_account(&self);
    /// Lose the Machine connection and connect again.
    async fn reconnect(&mut self, machine: &machine::Machine);
    /// What the Controller knows about its sessions, for a failure message.
    async fn explain(&self) -> String;
    async fn end(self, how: End);
}

/// Run every case against one Session runtime.
macro_rules! suite {
    ($name:ident, $controller:ty) => {
        mod $name {
            use super::cases;
            type Subject = $controller;

            #[tokio::test]
            async fn an_uncertain_send_is_never_repeated() {
                cases::an_uncertain_send_is_never_repeated::<Subject>().await;
            }
            #[tokio::test]
            async fn a_restart_or_a_mass_move_sends_no_more_than_before() {
                cases::a_restart_or_a_mass_move_sends_no_more_than_before::<Subject>().await;
            }
            #[tokio::test]
            async fn restarting_and_reconnecting_send_nothing_by_themselves() {
                cases::restarting_and_reconnecting_send_nothing_by_themselves::<Subject>().await;
            }
            #[tokio::test]
            async fn an_overdue_wakeup_fires_once() {
                cases::an_overdue_wakeup_fires_once::<Subject>().await;
            }
            #[tokio::test]
            async fn a_rejected_sign_in_holds_the_account_until_the_next_one() {
                cases::a_rejected_sign_in_holds_the_account_until_the_next_one::<Subject>().await;
            }
            #[tokio::test]
            async fn a_requested_verification_holds_until_a_person_releases_it() {
                cases::a_requested_verification_holds_until_a_person_releases_it::<Subject>().await;
            }
            #[tokio::test]
            async fn an_ordinary_failure_holds_no_other_session() {
                cases::an_ordinary_failure_holds_no_other_session::<Subject>().await;
            }
        }
    };
}

suite!(hub_runtime, super::hub::HubController);
