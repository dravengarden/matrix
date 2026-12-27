//! What a Controller may send to Claude, checked at the Machine's socket.
//!
//! `cases` holds the rules. It knows only [`Controller`], a durable directory
//! and a fake [`machine::Machine`], so every Session runtime runs the same
//! cases: `hub` is today's, and the Session actor adds its own implementation
//! and one `suite!` line (specs/changes/chg-zvd8v2-actor-abi-v1, req-ev1a11).
//! Nothing here starts a Provider or opens a network connection.

mod actor;
mod aside;
mod automation;
mod broken;
mod cases;
mod cleared;
mod clock;
mod continued_run;
mod crash_loop;
mod cut_sends;
mod hub;
mod interrupt;
mod interrupted;
mod launch;
mod left_for_person;
mod left_out;
mod library;
mod live_move;
mod login;
mod lost_workers;
mod machine;
mod moved_holds;
mod moved_session;
mod not_stored;
mod notice_replay;
mod real_start;
mod refused_notice;
mod refused_start;
mod released_hold;
mod renewed;
mod restored;
mod returned_draft;
mod settled_pause;
mod start_again;
mod trashed_move;
mod turn;
mod unreadable;
mod unreadable_rows;
mod wakeups;
mod with_incidents;
mod without_worker;

use std::path::Path;

/// How a Controller process ends.
#[derive(Clone, Copy, Debug)]
enum End {
    /// Killed: nothing more is written.
    Crash,
    /// Stopped the way a release stops it.
    Release,
    /// Stopped like that, but its dispatcher hung until the deadline.
    Cut,
}

/// One Controller process over the durable state in a directory.
trait Controller: Sized {
    /// Start on whatever an earlier process left there, with the Machine connected.
    async fn start(directory: &Path, machine: &machine::Machine) -> Self;
    /// Create a `claude-code` session that has not been used yet.
    async fn add_session(&self, session: &str);
    /// The same for another Provider, on its default account.
    async fn add_session_of(&self, provider: &str, session: &str);
    /// A person's send, or a client repeating one it saw no answer to.
    async fn submit(&self, session: &str, id: &str, text: &str);
    /// The owner removes a queued message.
    async fn cancel(&self, session: &str, id: &str);
    /// The agent asked to be woken, and that time has already passed.
    async fn store_overdue_wakeup(&self, session: &str, text: &str);
    /// A person scheduled this message, and that time has already passed. Call it
    /// before anything else of the session is queued.
    async fn store_overdue_draft(&self, session: &str, text: &str);
    /// A wakeup and a scheduled draft of the session, both due at `at_ms`.
    async fn set_timers(&self, session: &str, at_ms: i64);
    /// Move the session to the Trash, or restore it, and store that.
    async fn trash(&self, session: &str, trashed: bool);
    /// The owner completes a new sign-in to the account.
    async fn sign_in_again(&self);
    /// Start that sign-in; its result comes with [`Self::finish_sign_in`].
    async fn begin_sign_in(&self) -> login::Started;
    async fn finish_sign_in(&self, started: login::Started);
    /// Send a queued message into the turn that runs now.
    async fn steer(&self, session: &str, id: &str);
    /// Cancel the turn that runs now and send this instead. Returns why this was
    /// refused, or nothing once the Machine has been told to cancel.
    async fn interrupt(&self, session: &str, text: &str) -> Option<String>;
    /// Ask something beside the turn that runs now.
    async fn ask_aside(&self, session: &str, question: &str);
    /// The store takes no change of an account until the result is dropped.
    async fn stall_account_writes(&self) -> Box<dyn std::any::Any>;
    /// Every waiting session waits for memory now, whatever it waited for.
    async fn run_short_of_memory(&self);
    /// Sessions of one account need not start in turn after an outage. For the
    /// cases that count what many sessions send.
    fn start_without_gap(&self);
    /// The owner releases the account's hold.
    async fn release_account(&self);
    /// The store loses the records of all holds.
    async fn lose_holds(&self);
    /// Lose the Machine connection and connect again.
    async fn reconnect(&mut self, machine: &machine::Machine);
    /// How many messages only the owner can send.
    fn drafts(&self, session: &str) -> usize;
    /// How often the owner finds `text`, as (queued, drafts, transcript).
    fn seen(&self, session: &str, text: &str) -> (usize, usize, usize);
    /// The owner changes every draft of `session`.
    fn edit_drafts(&self, session: &str, text: &str);
    /// Look after the prompts of the process before, as `serve` does once the
    /// Machine reported all it has, or was `absent` for too long. Whether the
    /// fate of one is still open.
    async fn settle_handoffs(&self, absent: bool) -> bool;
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
            async fn prompts_queued_before_the_trash_are_not_sent_after_the_restore() {
                cases::prompts_queued_before_the_trash_are_not_sent_after_the_restore::<Subject>()
                    .await;
            }
            #[tokio::test]
            async fn timers_missed_in_the_trash_send_nothing_after_restore_and_restart() {
                cases::timers_missed_in_the_trash_send_nothing_after_restore_and_restart::<Subject>()
                    .await;
            }
            #[tokio::test]
            async fn a_rejected_sign_in_holds_the_account_until_the_next_one() {
                cases::a_rejected_sign_in_holds_the_account_until_the_next_one::<Subject>().await;
            }
            #[tokio::test]
            async fn a_lost_hold_sends_nothing_until_it_is_really_released() {
                cases::a_lost_hold_sends_nothing_until_it_is_really_released::<Subject>().await;
            }
            #[tokio::test]
            async fn a_requested_verification_holds_until_a_person_releases_it() {
                cases::a_requested_verification_holds_until_a_person_releases_it::<Subject>().await;
            }
            #[tokio::test]
            async fn steering_waits_for_the_hold_in_the_queue() {
                cases::steering_waits_for_the_hold_in_the_queue::<Subject>().await;
            }
            #[tokio::test]
            async fn a_command_past_the_account_gate_still_waits_for_the_hold() {
                cases::a_command_past_the_account_gate_still_waits_for_the_hold::<Subject>().await;
            }
            #[tokio::test]
            async fn a_live_worker_is_not_interrupted_or_asked_aside_while_held() {
                cases::a_live_worker_is_not_interrupted_or_asked_aside_while_held::<Subject>()
                    .await;
            }
            #[tokio::test]
            async fn a_refusal_found_on_reconnect_comes_before_waiting_work() {
                cases::a_refusal_found_on_reconnect_comes_before_waiting_work::<Subject>().await;
            }
            #[tokio::test]
            async fn a_crash_before_the_hold_is_stored_loses_no_refusal() {
                cases::a_crash_before_the_hold_is_stored_loses_no_refusal::<Subject>().await;
            }
            #[tokio::test]
            async fn a_worker_refused_while_it_starts_holds_the_account() {
                cases::a_worker_refused_while_it_starts_holds_the_account::<Subject>().await;
            }
            #[tokio::test]
            async fn released_sessions_start_in_turn_whatever_they_wait_for() {
                cases::released_sessions_start_in_turn_whatever_they_wait_for::<Subject>().await;
            }
            #[tokio::test]
            async fn after_an_outage_the_sessions_of_an_account_start_in_turn_crash() {
                let how = Some(super::End::Crash);
                cases::after_an_outage_the_sessions_of_an_account_start_in_turn::<Subject>(how)
                    .await;
            }
            #[tokio::test]
            async fn after_an_outage_the_sessions_of_an_account_start_in_turn_release() {
                let how = Some(super::End::Release);
                cases::after_an_outage_the_sessions_of_an_account_start_in_turn::<Subject>(how)
                    .await;
            }
            #[tokio::test]
            async fn after_an_outage_the_sessions_of_an_account_start_in_turn_connection() {
                let how = None;
                cases::after_an_outage_the_sessions_of_an_account_start_in_turn::<Subject>(how)
                    .await;
            }
            #[tokio::test]
            async fn a_prompt_returned_after_the_gate_goes_out_when_released() {
                cases::a_prompt_returned_after_the_gate_goes_out_when_released::<Subject>().await;
            }
            #[tokio::test]
            async fn a_prompt_returned_from_a_lost_claude_launch_goes_out_once() {
                cases::a_prompt_returned_from_a_lost_launch_goes_out_once::<Subject>(None).await;
            }
            #[tokio::test]
            async fn a_prompt_returned_from_a_lost_launch_of_another_provider_goes_out_once() {
                cases::a_prompt_returned_from_a_lost_launch_goes_out_once::<Subject>(Some(
                    "matrix-pi-openai",
                ))
                .await;
            }
            #[tokio::test]
            async fn a_returned_prompt_the_owner_cancelled_stays_away() {
                cases::a_returned_prompt_the_owner_cancelled_stays_away::<Subject>().await;
            }
            #[tokio::test]
            async fn a_crash_before_the_worker_answers_leaves_the_prompt_in_the_transcript() {
                cases::a_crash_before_the_worker_answers_leaves_the_prompt_in_the_transcript::<
                    Subject,
                >()
                .await;
            }
            #[tokio::test]
            async fn a_crash_after_a_lost_prompt_leaves_one_draft() {
                cases::a_crash_after_a_lost_prompt_leaves_one_draft::<Subject>().await;
            }
            #[tokio::test]
            async fn a_crash_without_a_worker_leaves_one_draft_of_claude() {
                cases::a_crash_without_a_worker_leaves_one_draft::<Subject>(None).await;
            }
            #[tokio::test]
            async fn a_crash_without_a_worker_leaves_one_draft_of_another_provider() {
                cases::a_crash_without_a_worker_leaves_one_draft::<Subject>(Some(
                    "matrix-pi-openai",
                ))
                .await;
            }
            #[tokio::test]
            async fn a_crash_and_an_absent_machine_leave_one_draft() {
                cases::a_crash_and_an_absent_machine_leave_one_draft::<Subject>().await;
            }
            #[tokio::test]
            async fn a_late_echo_takes_an_unchanged_draft_away() {
                cases::a_late_echo_takes_an_unchanged_draft_away::<Subject>().await;
            }
            #[tokio::test]
            async fn prompts_returned_together_go_out_in_turn() {
                cases::prompts_returned_together_go_out_in_turn::<Subject>().await;
            }
            #[tokio::test]
            async fn prompts_returned_together_wait_for_the_hold() {
                cases::prompts_returned_together_wait_for_the_hold::<Subject>().await;
            }
            #[tokio::test]
            async fn a_prompt_whose_transmission_began_stays_a_draft() {
                cases::a_prompt_whose_transmission_began_stays_a_draft::<Subject>().await;
            }
            #[tokio::test]
            async fn a_lost_launch_and_a_release_send_the_prompt_once() {
                cases::a_lost_launch_and_a_release_send_the_prompt_once::<Subject>().await;
            }
            #[tokio::test]
            async fn a_lost_launch_and_a_crash_send_nothing() {
                cases::a_lost_launch_and_a_crash_send_nothing::<Subject>().await;
            }
            #[tokio::test]
            async fn an_ordinary_failure_holds_no_other_session() {
                cases::an_ordinary_failure_holds_no_other_session::<Subject>().await;
            }
        }
    };
}

suite!(hub_runtime, super::hub::HubController);
