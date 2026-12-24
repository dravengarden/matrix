//! Moving a session between the Hub and its actor (Slice 4 of Stage 7 in
//! `chg-n24pzc-hub-sunset`). [`super::returning`] brings one back.

/// Commands that the actor of a session cannot do yet. A moved session first
/// goes back to the Hub for one, and the command runs there. The names are those
/// of the table "Commands per Provider" of the design. Whoever makes a command
/// work on the actor removes it here in the same commit.
///
/// `sessions.context_send` needs the Hub only when a new agent is chosen: then
/// queue and drafts go to a new session, which is one of the Hub's. A message
/// with links goes to the actor, see `session_context::dispatch_prepared_context`.
pub const RUNS_IN_THE_HUB: &[&str] = &["move_draft", "drafts.move", "sessions.context_send"];
