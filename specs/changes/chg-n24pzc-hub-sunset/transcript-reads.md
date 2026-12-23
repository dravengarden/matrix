# Queries of `events` and `transcript_anchors`

Every query of the two tables outside `store/transcripts.rs`, as of the commit
that adds that interface. A moved session has no current rows there, so each one
has to go through `Store::transcript` before the first session moves. Paths are
under `components/store/src/store/`. Most queries exist twice, for PostgreSQL and
SQLite; the interface covers both.

The test `store/transcripts/direct_reads.rs` fails when a Store module gets a new
query of the tables, and holds the number left in each file. Lower it together
with the query. It does not see `copy.rs`, which has the table in a list, nor the
tools outside the Store.

## How to move a query

- `Store::transcript(session)` is one snapshot. Ask all related questions of one
  value. `Store::forked_transcript(parent, fork)` reads what a fork shows of its
  parent.
- `find` returns rows, `outline` the same rows without content, `bounds` count,
  first and last, `anchor` and `anchored` the rows of anchor keys, `row` one row.
- `Find` selects by sequence range, event kind, update kind and `cmid`, because
  the ledger has these as columns. Test any other field in Rust on the returned
  rows. A large row is a file, so SQL cannot look into it.
- A join with a table of the main Store becomes two steps: ask the main Store,
  then the transcript of each session. The ledger is another database.
- **T** marks a query inside a transaction that also writes the main Store. A
  moved session cannot have that transaction. The row is durable first, and the
  write must be repeatable and find out by itself what it missed.
- Keep an error an error. An unavailable transcript is not an empty one.

## Half (a): Hub, session start, forks, paging, images

| File, function | Purpose | Method |
| --- | --- | --- |
| `../store.rs`, `sqlite.rs`: `history_page` | One page back | `find` newest, `bounds` |
| the same: `question_page_before`, `question_page_at`, `question_page_summaries` | Pages by question | `outline` for the roots, `find` for their text and the page |
| `restore.rs`, `sqlite/startup.rs`: `load_restore_index` | Per session at start: count, first, last, context marker, turn evidence, sign-in needed, last activity | `bounds`, `outline`, `find` newest by kind |
| the same: `load_restore_tail` | Newest rows up to a byte limit | `find` newest with `bytes` |
| `session_lineage/explore.rs`: summaries, bounds, `lineage_question_page_at` | Questions over a chain of forks | `forked_transcript`, then as above |
| `session_lineage/sqlite.rs`, `pg.rs`: `session_has_live_events_before`, `read_history_page_in_tx` | Paging into a parent | `forked_transcript`, `bounds`, `find` |
| the same: `seal_session_prefix_*` | Copy a parent's rows to the archive before a clear or delete. **T** | None: the ledger holds the rows for the fork |
| the same: `prune_*_artifacts` | Images that rows name | `Store::ledger_images` (done) |
| `session_lineage/turns_and_receipts.rs`: `find_message_turn_before_seq`, `latest_context_clear_seq` | Where a fork starts | `outline` by kind, `find` for the message ID |
| `context_start.rs`: `latest_context_boundary`, `context_opening_prompt_rows` | Start of the current context | `find` newest by kind; `find` by kind |
| `transcript_anchors.rs`: `transcript_anchor`, `subagent_anchor_row`, `subagent_anchor_page` | The row of a key | `anchor`, `anchored` |
| the same: `recent_transcript_anchors`, `recent_subagent_snapshots` | Anchor index at start, over all sessions | A method over all moved sessions is missing |
| the same: `calls_missing_anchor` | Calls without a row, joined with calls | Two steps, `anchor` |
| the same: `backfill_subagent_anchors` | Repair of old rows. **T** | None: the import has settled the anchors |
| `session_widgets.rs`: `clear_transcript_projections_*` | Forget anchors on a clear. **T** | None for the anchors: the writer clears. The widget part stays |
| `session_metadata.rs`, `sqlite/session_metadata.rs`: `clear_conversation_inner` | Delete rows on a clear. **T** | `HubChange::Clear` in the writer |
| `session_agents/advance.rs`: commit of an advance | Inserts the row of an agent switch. **T** | A writer operation with the operation's ID. An advance of a moved session to `claude-code` must be refused |
| `../store.rs`, `sqlite.rs`: `upsert_event_batch`, `turn_cache_facts/queries.rs`: `upsert_event_row_*` | The Hub's row writer. **T** | The transcript writer, see below |
| `transcript_source.rs` | The import reads the old rows | Stays on `events` |

### What the row writer commits together with the rows

For a session in `events`, `upsert_event_batch` also writes these in the same
transaction. They stay in the main Store, so a moved session needs another way to
bring them up to date after each commit of the ledger, also after a crash between
the two:

| Effect | Where |
| --- | --- |
| `sessions.next_seq` | the batch itself |
| Notification intents (`task_notifications`) | the batch itself |
| States of managed-call notices, from prompt echoes and turn ends | `managed_calls/notice_delivery/projection.rs`: `project_events_*` |
| Cache facts of a turn | `turn_cache_facts/queries.rs`: `project_events_*` |
| Refusal of a row that names a purged child conversation | `native_conversation_purges/writers.rs`: `guard_session_child_uuids_*` |

The first four can follow from the stored rows with a mark of the last sequence
that was applied. The last one is a check before the write, and needs an answer
before the ledger's commit.

## Half (b): read-only consumers

| File, function | Purpose | Method |
| --- | --- | --- |
| `agent_api_operations/peer_watches.rs`: `has_peer_notice_echo`, `startup_notice_consumed` | Was a notice delivered, did its turn end | `find` by `cmid`; `find` by `turn_end` after it. The dispatch proof is a second query |
| `agent_api_operations/prompt_evidence.rs`: evidence of a prompt | Echo, end of turn, tool count, final answer | `find` by `cmid`, by kind, and newest in steps, all in one `Transcript` |
| `restore.rs`: `automation_turn_evidence` | The same for an automation | `find` by `cmid` and by kind |
| `prompt_dispatches.rs`: `operation_id_used_in_history_raw`, and its SQLite form | Is an operation ID used | `outline` by `cmid`, limit 1 |
| `session_widgets/interactions.rs`: `prompt_echoed` | Did a prompt arrive | `outline` by `cmid`, limit 1 |
| the same: `undelivered_widget_decisions` | Decisions without an echo, joined with widgets | Two steps, `outline` by `cmid` |
| `managed_calls/notice_delivery.rs`: `adopt_legacy_call_notice_atomic`, `update_pending_with_notice_ops`, with `notice_delivery/echo.rs` | What became of a notice. **T** | `find` by `cmid` and by kind. For a moved session before the transaction, and after an adoption again (done) |
| `managed_calls/wait_observation.rs`: counts | Notices with an echo, joined with calls, under a time limit | Two steps, `outline` by `cmid` |
| `native_conversation_purges/queries.rs`: `check_references_*` | Is a native conversation still named, over all sessions. **T** | The transaction asks the rows it can read. Moved sessions are asked before it and again after the claim, `anchor`, `find` by kind. An error keeps the conversation (done) |
| `native_conversation_purges/writers.rs`: scopes of a purge | Child conversations of a session. **T** | `anchored`, `find` by kind; a moved session before the transaction (done) |
| `session_pinned_docs/queries.rs`: message lookup | First row of a message | `find` by kind, message ID in Rust |
| `card_reads.rs`: `card_event_bounds`, `card_positions` | Bounds and positions of a card | `bounds`; `outline` |
| `workflows/agent_queries.rs`: `durable_session_events_after` | Rows after a sequence, in steps | `find` |
| the same: `record_workflow_agent_dispatch` | Highest sequence at a dispatch. **T** | `bounds` before the write, and the Hub's newest sequence (done) |
| `turn_cache_facts/queries.rs`: `project_one`, `project_missing_for_session_*`, `backfill_turn_cache_facts_batch` | Facts of a turn, live, before a delete, and backfill over all sessions. **T** | `find` by kind; the agent of a row from `session_agent_segments` in Rust. `Store::project_turn_end` is for a moved session, after the commit of the ledger (done) |
| `eval_sources/events.rs`: turn, event and previous-turn pages | Evals, joined with sessions and facts | `find` with `limit`, session and facts first |
| `eval_sources/pre_delete.rs`: `completed_turn_query` | Last turn before a delete, and for a moved session all that the delete needs from its transcript. **T** | `outline` newest by `turn_end`. A clear without an answer fails, a purge leaves out the session (done) |
| `provider_accounts/legacy_cleanup.rs` | Sessions without any row. **T** | `bounds`. An error keeps the session (done) |
| `copy.rs` | Copy of a whole Store to another backend | Must refuse a Store with moved sessions |

`managed_calls/notice_delivery/projection.rs` reads and writes in the Hub's own
transaction. It belongs to the effects above, so half (a) takes it.

### Outside the Store

These open the database file themselves, so they cannot use the interface. They
stop with `transcript_unavailable` when a session that they would read has moved:

- `tools/context-rollover-report.ts`
- `tools/claude_permission_replay.py`. Open for Stage 8: it reads only sessions
  of `claude-code`, which move then, and needs a reader of the ledger by that time.

`.agents/skills/model-intel/scripts/cache-telemetry.ts` does not stop, because one
moved session would then end the whole periodic audit. It reports what it can
read, how many sessions have moved, and that the numbers are not complete.

`tools/background-tasks-live-repro.ts` writes `events` of its own test database.

There is no full-text search over `events`.
`components/machine/src/provider_usage_spool.rs` has an unrelated table `events`.
