# The transcript switch (Stage 6)

## Plan

State of 2026-12-24, on top of `19ffec329`. The rules are in "Moving a transcript"
and "Worker output of a moved session" of [spec.md](spec.md). This section says what
exists, what is missing and in which order it is built.

**Nothing here is in effect.** `READER` is 5 and `WRITES` does not name format 11,
so every way into the ledger refuses. No release raises either in this slice.

### What exists

| Part | Where |
| --- | --- |
| Tables, writer, durable worker positions | `transcript/sqlite.rs`, `transcript/writer.rs` |
| Ownership: `importing=0` in the ledger decides, a mark in the main Store closes the old rows | `transcript/import.rs`, `store/transcripts.rs` |
| Copy in steps of 1 MiB, comparison by digest, the deciding commit | `import::copy`, `import::finish` |
| One writer for the output of a moved session, with pause, hold, Clear and fork | `store_writer/moved_lane.rs`, `src/core/moved_output.rs` |
| Effects in the main Store after a commit, catch-up at a start | `moved_rows.rs` |
| Reads of a moved session | The tables below, except the gaps |

### What is missing

| | Gap | Why it blocks |
| --- | --- | --- |
| 1 | A session can only be moved for the next start. The queue, the Hub and the holds for forks learn of it at a start | A move while the Controller runs would have two writers |
| 2 | `finish` reads the whole transcript twice under the session's gate. The largest live one has 68 MB. The connection of a Machine waits at that gate when the session's worker sends anything | It would hold up all sessions of that Machine |
| 3 | The conditions for a move (idle, position of the worker known, no fork, no Clear) and the open rows are not collected anywhere | `finish` trusts its caller |
| 4 | No command, no status, no check before a move | |
| 5 | No way back | |
| 6 | Only `claude-code` is refused. `matrix-pi-anthropic` and `claude-deepseek` are not | Both have to stay as well: the first is on Anthropic accounts, the second runs the same agent |
| 7 | `TranscriptTables` are installed in tests only, and the collector of images is not connected to the ledger | |
| 8 | Reads that still use the old rows of a moved session: the two anchor indexes at a start, `calls_missing_anchor`, `transcript_anchor`, `subagent_anchor_row*` | Wrong or missing anchors, not wrong text |
| 9 | An advance to another agent writes its row directly to `events` | It has to be refused for a moved session. Nothing in production starts one yet |
| 10 | Rows of a purged session stay in the ledger | Data that the owner deleted |
| 11 | The owner cannot delete a held session whose history stays broken | See the open list in spec.md |
| 12 | The echo test that the guard in `moved_rows.rs` waits for | `READER` cannot reach 11 before |
| 13 | Every Machine with moved sessions needs `Frame::Replay` and the snapshot answer | A pause could last until the next connection |

### The move of one session

1. **Check**, without writing anything: provider, transcript, reasons against a move.
2. **Copy** in steps, without any gate and while the Hub goes on. The store queue
   notes from the beginning of the copy which old sequences it writes.
3. **Verify** the copy by reading all rows again, also without a gate.
4. **Take the gate** of the session, check that it is idle, and let the store queue
   set aside its writes for the session. All earlier ones are stored then.
5. **Catch up.** Only rows after the verified end are copied and compared. When an
   older row was changed, or too much is new, the move gives up here, the
   writes that were set aside go to the main Store, and it starts again at 2, at most three times.
6. **One commit decides.** Then the queue hands the session to its lane, the Hub
   counts from the ledger, and the gate opens.

An error before 6 leaves everything with the Hub. When nobody can say whether 6
happened, the session is held, and the next start asks the ledger.

### The way back

The same with the sides exchanged. The rows go to `events` in steps while the mark
still hides them, and are compared. Under the gate the lane writes its last commit and
the rest is copied. The main Store then notes "returning" in the transaction that
makes its rows complete, the ledger gives the session up in the commit that
decides, and the note goes. After a crash the ledger tells which it is. A
restored older ledger cannot bring the session back to it: the note is only
written when the main Store has everything.

A return is refused while a fork reads rows that the session has cleared since,
because only the ledger has them.

### Order by provider

Possible, because each session moves alone. The Hub still owns the session, so
**no transcript has to wait for the state of its session** (Stage 7). Forks work across
both places: a fork reads its parent where the parent is.

A release names the providers it may move, and refuses all others. A session counts
with every provider it ever used. First Codex, then Antigravity, then the smaller
ones, each in a release of its own. `claude-code`, `matrix-pi-anthropic` and
`claude-deepseek` are not on the list before Stage 8.

Live on 2026-12-24, content only:

| Provider | Sessions | Rows | MB | Largest MB |
| --- | --- | --- | --- | --- |
| Codex | 807 | 287,514 | 396 | 24 |
| Antigravity | 215 | 131,929 | 1,151 | 68 |
| Claude Code | 266 | 139,255 | 200 | 9 |
| All others | 44 | 3,479 | 11 | 1 |

### What can go live before the switch

- The check of step 1, with counts and reasons per provider. It reads only.
- The refusals of 6 and 9, and the reads of 8. They change nothing while no session has moved.

**What the switch itself needs from others.** The formats are one sequence, and
reader N reads all up to N. So `READER` can reach 11 only in a release that also
serves formats 6 to 10, among them the catalog (10). No released reader claims 10 or 11,
so the two numbers could still be exchanged. That is not decided.

`subagent_events` stay in the main Store in this slice and are written as today.
Their second timeline in the ledger follows as a step of its own.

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
| `restore.rs`, `sqlite/startup.rs`: `load_restore_index` | Per session at start: count, first, last, context marker, turn evidence, sign-in needed, last activity | `bounds`, `outline`, `find` newest by kind |
| the same: `load_restore_tail` | Newest rows up to a byte limit | `find` newest with `bytes` |
| `session_lineage/explore.rs`: summaries, bounds, `lineage_question_page_at` | Questions over a chain of forks | `Store::ledger_lineage` for a moved parent; the query stays for others (done) |
| `session_lineage/sqlite.rs`, `pg.rs`: `session_has_live_events_before`, `read_history_page_in_tx` | Paging into a parent | The same. The edge is read again after the rows, which are in the other database (done) |
| the same: `seal_session_prefix_*` | Copy a parent's rows to the archive before a clear or delete. **T** | None for a moved parent: the ledger holds the rows for each fork (done) |
| the same: `prune_*_artifacts` | Images that rows name | `Store::ledger_images` (done) |
| `session_lineage/turns_and_receipts.rs`: `find_message_turn_before_seq`, `latest_context_clear_seq` | Where a fork starts | `Store::ledger_transcript`: `outline` by kind, `find` for the message ID (done) |
| `context_start.rs`: `latest_context_boundary`, `context_opening_prompt_rows` | Start of the current context | The same: `find` newest by kind; `find` by kind (done) |
| `transcript_anchors.rs`: `transcript_anchor`, `subagent_anchor_row`, `subagent_anchor_page` | The row of a key | `anchor`, `anchored` |
| the same: `recent_transcript_anchors`, `recent_subagent_snapshots` | Anchor index at start, over all sessions | A method over all moved sessions is missing |
| the same: `calls_missing_anchor` | Calls without a row, joined with calls | Two steps, `anchor` |
| the same: `backfill_subagent_anchors` | Repair of old rows. **T** | None: the import has settled the anchors |
| `session_widgets.rs`: `clear_transcript_projections_*` | Forget anchors on a clear. **T** | None for the anchors: the writer clears. The widget part stays |
| `session_metadata.rs`, `sqlite/session_metadata.rs`: `clear_conversation_inner` | Delete rows on a clear. **T** | The same transaction notes the Clear, and the store queue clears the ledger (done) |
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
