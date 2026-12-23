# Session rules

The decisions of one Matrix session, without anything that runs them. A rule
family takes its state, a command and the caller's clock, and returns the new
state, the events that happened and the effects to carry out, all as data:

```rust
R::decide(&state, command, now) -> Result<Outcome<State, Event, Effect>, Refusal>
```

The Controller's Hub calls the rules under its session lock and writes its store
as it always did. Later the same rules run as a session actor on the ledger, and
the Hub goes away. Until then a rule lives here and nowhere else: moving a family
deletes the Hub's copy.

## Rules of the crate

- Only `serde` and `serde_json` (tests also use `proptest`). No clock, file,
  socket, lock, thread or global state. `tools/check-session-rules.ts` checks the
  manifest and the source; `just session-rules-check` builds and tests the crate
  alone, so a rule cannot lean on the Controller by accident.
- Time comes in as `Now` or as a measured duration, IDs come in as values.
- State, commands, events, effects and refusals serialize. `snapshot` names,
  versions and bounds a stored state: 8 KiB is the target for a whole session,
  64 KiB the hard limit. Text that can grow is kept as a reference or under a
  fixed limit in its family.
- Paths inside the crate start with `super::`, never `crate::` (next section).
- Behaviour does not change while a rule moves. A defect gets its own commit with
  a test that fails first.

## Why it has a workspace of its own

Retained workers pin the root `Cargo.toml` and `Cargo.lock` byte for byte, and
both are inputs of the worker generation (`flake.nix`). A workspace member or a
path dependency would change them and ask for new workers, although no worker
uses these rules. So the crate has its own lock, and `src/lib.rs` compiles its
sources by path as `crate::matrix_session_rules`.

When a worker pin advances for another reason, turn it into an ordinary
dependency in that change: delete `[workspace]` and this lock, add the member and
the dependency, and replace the `#[path]` module with
`pub use matrix_session_rules;`. No caller changes.

## Moving a family

1. Describe the state in the family's own words; map Hub types in
   `src/core/rule_inputs.rs` or in the Hub file that remains as the adapter.
2. Move the decision and its unit tests. Hub tests stay as they are and must pass.
3. Add property tests where the rule promises an order, idempotency or a limit.
4. Keep the lock order and the point where the store write is queued.

## Map

| Family | Module | Hub adapter | State |
| --- | --- | --- | --- |
| Pending approvals and questions | `attention` | `session_attention.rs` | done |
| Failed first launch and its retirement | `startup` | `startup_failure.rs` | done; finding the consumed notice in the log is a query and stays |
| Context reading, compaction, renewal boundary, hibernation admission | `context` | `context_rollover.rs` | done; the digest that opens a renewed context remains |
| Turn shape: fork points, turn end, renewal still unanswered | `transcript` | `rule_inputs.rs` (`rule_row`) | done |
| Native fork life | `fork` | `session_fork.rs` | done; staging and lineage storage remain in the Hub |
| History capture against Clear and unstored rows | `lineage` | `session_lineage.rs` | done; the authorization parent index remains |
| Selected options, unanswered selections, previews | `configuration` | `hub_config.rs` | done; projecting a Provider's own controls is worker code and stays |
| Provider pins, repins, auth recovery | `release` | `hub_provider_pins.rs` | done; matching a worker's own snapshot compares wire types and stays |
| Reload and rollback | `reload` | `hub_provider_pins/reload_rollback.rs` | done; waiting for storage answers and waking the command pump stay |
| Parents and children in the sidebar | `parent` | `session_parent.rs` | done; which rows are ordinary ones, folder placement and broadcasts stay |
| Trash: moving there, restore, claim for deletion, batches | `trash` | `session_trash.rs` | done; membership of a cascade comes from `parent`; the folder tree has rules of its own (`session_folders.rs`), and store commits and timers stay |
| A draft between a session and the Trash: answer per transfer, hold until it ends | `transfer` | none yet | rules only; the Hub and the session actor are to use the same |
| Replace and handoff | - | `session_continuation.rs` and its directory | remaining, piece E; largest, and it moves queue rows |
| The prompt on its way or running; recent dispatches | `flight` | `hub_in_flight.rs` (`settle_flight`), `hub_queue/turn_lifecycle.rs` | done; the durable handoff and salvage commits stay |
| How the worker stopped, and revival for the queue | `stop` | `hub_queue/turn_lifecycle.rs` | done |
| What holds the queue, who may drain it, where a new prompt goes, what an edit respects | `queue` | `hub_queue.rs`, `hub_queue/submit.rs`, `hub_queue/drafts.rs` | done; the rows, their text and finding a message id among them stay |
| Requests that had to wait, their receipts, the stored wait | `request` | `hub_queue/explicit_intent.rs` | done |
| The whole session as one state: queue, drafts, the prompt on its way, holds | `session` | none; `session_actor.rs` in the server runs it in tests only | started; compared with the Hub in `hub_queue/session_actor_tests.rs` |
| Timers of wakeups and scheduled drafts | `schedule` | `src/scheduler.rs`, `hub_queue/drafts.rs` | done; the timer table spans sessions, so it stays with its task |
| Draft activation, transfer and recovery commits; provenance of a dispatch | - | `hub_queue/drafts.rs`, `hub_queue/draft_transfers.rs`, `hub_dispatch_origin.rs` | not rules yet: they order store commits around rows, and become ledger transitions with the store |
| Wrap-up, wakeups, peer notices | - | `hub_wrap_up.rs`, `hub_wakeup.rs`, `hub_peer_notice.rs` | remaining, piece G; each of them queues or steers |
| Managed calls and subagents | - | `hub_managed_calls.rs` and its directory, `hub_subagents.rs`, `hub_superagent.rs` | remaining, piece H; its many copies of "return this prompt" become `flight::Command::Return` |
| Clear: admission, latch, what stays discarded | `clear` | `clear_conversation.rs`, `runtime_epoch_fence.rs` (stored ids) | done; withdrawing queue rows and the store commit stay |
| Which workers belong to the current native context | `epoch` | `runtime_epoch_fence.rs` | done; the projection guard stays |
| A running turn across a restart | `restart` | `runtime_reconciliation.rs` | done; which worker a Machine reported stays |
| Background work and what pins a worker | `background` | `worker_background.rs` | done |
| Reservation of a dormant session for another agent or for maintenance | `advance` | `session_agent_advance.rs` | done; installing the committed move stays |
| Leases, notices and rounds of work for a session | `work` | none; calls and the session actor | types only |
| Status and lifecycle transitions | - | `hub_events.rs`, `src/core.rs` | remaining, last: every family observes them |

Not rules, and not meant for this crate: broadcast and synchronization
(`session_broadcast.rs`, `hub_sync.rs`), persistence (`persistence_queue.rs`),
residency of the hot tail (`session_residency.rs`), and per-process observations
(`btw.rs`, `lost_execution.rs`, `code_scope.rs`, `product_permissions.rs`, `mcp_launch.rs`).

## Splitting the remaining work

Each piece owns its Hub files, one module and one test file here. E, G and
H touch disjoint Hub files and can run at the same time. Status transitions
come last.

Files that every piece edits, in one or two lines each: `src/lib.rs` here (one
`pub mod`), the table above, and `src/core/rule_inputs.rs`. `src/core.rs` is at
its size limit: replace a field's type there, do not add code.

## Doubtful behaviour that moved unchanged

Each has a test marked "Known gap" in
`src/core/hub_queue/characterization_tests.rs`, or an entry in a rule's table.
Changing one is a decision of its own.

- An automatic prompt (wakeup, scheduled draft) starts a crashed session again
  when the queue is empty, as the owner's own send does. For `claude-code` it
  does so once (`State::unasked` in `stop`); other providers have no limit.
- One prompt per turn is a limit per session. After an outage, sessions of one
  account that still have a worker hand their heads to the dispatcher together.
  For a named Claude account the dispatcher lets them start in turn; other
  providers get them at once, and only overdue timers are spaced.
- Receipts are bounded by 25 hours and 4096 entries, far more than a session
  snapshot may hold. They need a record of their own on the ledger, as they have
  a setting of their own now.
