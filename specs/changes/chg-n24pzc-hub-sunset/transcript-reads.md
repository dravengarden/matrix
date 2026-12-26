# The transcript switch (Stage 6)

## Plan

State of 2026-12-24, on top of `19ffec329`. The rules are in "Moving a transcript"
and "Worker output of a moved session" of [spec.md](spec.md). This section says what
exists, what is missing and in which order it is built.

**Nothing moves by itself.** This release names `TRANSCRIPTS` (6) in `WRITES`. Its
activation raises the floor of the host to 6, and only then a person can move sessions,
with the command below and as [The first moves](#the-first-moves) says. The release
before it reads the format and moves nothing.

### What exists

| Part | Where |
| --- | --- |
| Tables, writer, durable worker positions | `transcript/sqlite.rs`, `transcript/writer.rs` |
| Ownership: `importing=0` in the ledger decides, a mark in the main Store closes the old rows | `transcript/import.rs`, `store/transcripts.rs` |
| Copy in steps of 1 MiB, comparison by digest, the deciding commit | `import::copy`, `import::finish` |
| One writer for the output of a moved session, with pause, hold, Clear and fork | `store_writer/moved_lane.rs`, `src/core/moved_output.rs` |
| Effects in the main Store after a commit, catch-up at a start | `moved_rows.rs` |
| Reads of a moved session | The tables below |
| The move and the way back while the Controller runs | `import/moving.rs`, `import/returning.rs`, `src/core/output_handover.rs` |

### What is missing

| | Gap | Why it blocks |
| --- | --- | --- |
| 1 | Every Machine with moved sessions needs `Frame::Replay` and the snapshot answer | A pause could last until the next connection |

### The command

`matrix operator transcript-moves` shows what moved and how the last run ended.
`--to home` or `--to main` with `--count N` or `--session ID` begins a run, and
`--stop` ends it (`transcript_moves.rs`, `transcript_moves/service.rs`).

A session's worker waits at its gate, and with it the connection of its Machine. So a
run takes one session at a time and rests two seconds between two gates. It ends by
itself, and only a new command goes on, when a gate was held for more than a second, a
decision got no answer in three seconds, or several sessions failed in a row. A
session that is not idle, or whose worker has said nothing since the Controller
started, stays and is counted. Nothing is sent to a worker for this.

**Sessions that stay.** A session that cannot move now is skipped. That is no failure,
does not end the run and does not count towards `--count`, which goes on to the next
one. The status has the number for each reason in `waits`, and every such session with
its reason in `left`. The list is that of the latest run and is gone after a restart of
the Controller. Nothing is retried by itself: the same command again takes up what
is left, and a session that has moved already is only counted in `already` when it is
named.

| Reason | What it is waiting for |
| --- | --- |
| `busy`, `background_work` | The end of the turn, the prompts in its queue, a permission, or work in the background |
| `worker_position_unknown` | The next output of its worker. That comes with the next prompt that a person sends; none is sent for this. Or its worker ends |
| `machine_not_connected` | Its Machine. A session without a worker needs it too |
| `output_not_stored`, `output_unresolved`, `rows_not_stored` | The Store, or the Machine, to catch up |
| `changing` | A Clear, a deletion, a fork or a change of the agent |
| `too_slow`, `too_much_output` | A quieter moment |
| `history_unavailable`, `rows_lost` | A restart of the Controller |
| `no_session` | Nothing. It was deleted, and the purge takes it three days after that |

A session in the Trash moves like any other without a worker: the Controller has it
until it is deleted. It can be restored or deleted while it moves. The same holds for
one whose worker crashed.

On the way back a worker whose position the Controller does not know is no obstacle,
because the ledger has it.

With 68 MB in a debug build and a fake Machine the gate was held for 36 to 106 ms on
the way in and 149 to 401 ms on the way back, which reads all rows again.

### A purge

The main Store purges a session first and notes it in `session_purges`. After each
purge pass `forget_purged_transcripts` (`store/transcripts/purges.rs`) deletes from
the ledger what has this note, 500 rows per commit, and then its notes in the main
Store. A pass that a crash stopped is repeated. A session that is missing without the
note stays: the main Store can be an older copy. Rows that a fork shows stay until the
fork goes.

### A session that stays broken

A held session refuses every deletion, also by the retention. When a start has tried
it in vain, its owner can give it up:

`matrix operator delete-broken-session --session ID --lose-unstored-output`

"In vain" means that its history still cannot be read, while the ledger itself can, or
that its output was held by the Controller before and is held again. The worker gets
the stop of every deletion. No worker is started and no prompt sent. The confirmation
is noted in the main Store, so the later purge may take a transcript that cannot be
read; the facts of its last turns and its child conversations are then not collected.

### At a start

`open_persistence` finds the ledger and settles the marks right after the migrations,
before anything reads or writes a transcript, and before the Hub is restored. So:

- The SQL migrations of the main Store run before that. One that changes `events` or
  `transcript_anchors` does not reach the rows of a moved session.
- Until the Home is open the rows of moved sessions wait in the lane. No Machine
  is connected then. The tables of the ledger are prepared before the first row.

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

The three are also in a list of their own, `ANTHROPIC` in `store/transcript_source.rs`,
which refuses them whatever else a release may move. A request that names one of their
sessions does nothing at all, for the other sessions in it neither.

Live on 2026-12-24, content only:

| Provider | Sessions | Rows | MB | Largest MB |
| --- | --- | --- | --- | --- |
| Codex | 807 | 287,514 | 396 | 24 |
| Antigravity | 215 | 131,929 | 1,151 | 68 |
| Claude Code | 266 | 139,255 | 200 | 9 |
| All others | 44 | 3,479 | 11 | 1 |

`subagent_events` stay in the main Store in this slice and are written as today.
Their second timeline in the ledger follows as a step of its own.

## The first moves

On Workshop only, Codex first, and each step on the owner's word. Read
"Raising the floor" in [domains.md](domains.md#raising-the-floor) first: the same holds
here with 6 in place of 3, and no release that reads less can run on the host again.

### Before

1. The reader release is accepted and has served for a while, a restart included.
2. The Controller bootstrap release of NixOS reads 6, and so does the release that a
   rollback selects.
3. The writer release is active, and `actor-ledger-reader-floor.json` says 6.
4. The newest backup set is complete and younger than a day.
5. Every Machine that runs a Codex worker accepts `Frame::Replay` and answers a request
   for a worker that it does not have with its snapshot. Where that is not so, only
   sessions without a worker may move, by name. Such a session gets a worker with its
   next prompt. If the ledger is slow then, it can stay paused until its Machine
   connects again, so the sessions used last go last.
6. The model audit reads `moved_turns_without_facts`.
7. A rehearsal on a private copy of the real transcripts found no difference and no
   failure (below).
8. `matrix transcript-check --rows --provider codex` refuses no session.
9. `matrix operator transcript-moves` says `may_move` true, `in_home` 0 and nothing
   running.

### Steps

| | Move | Then wait |
| --- | --- | --- |
| 1 | One session named with `--session`: small, without a worker, done | 1 hour, with a restart of the Controller in it |
| 2 | The same session back, `--to main`, and there again | Nothing |
| 3 | One session named with `--session` that is used, with an idle worker. Its owner sends it a prompt | 1 hour, and three turns |
| 4 | `--count 10` | 1 day, with a restart |
| 5 | `--count 100`, then the largest one alone by name | 1 day |
| 6 | `--count 1000`, at a quiet time. What waits is asked for again later | A week before the next Provider |

No other release is activated between the first move and the end of step 4.

After each run read `transcript-moves`: `ended` is `done`, `failed` is 0, and
`longest_gate_ms` below 1000. Five minutes after the last turn that it should cover, run
`matrix model-audit cache-facts` with `--since-ms` before the first of them. It leaves
out the last five minutes, so its `until_ms` has to be later than that last turn. Open one moved session, page back to its beginning, open a
fork of one, and search for a word in it.

### The Antigravity transcripts

The second Provider on the list, with the same commands and the same reasons to stop.
Before it: the release that lists it is live, a full rehearsal with
`MATRIX_REHEARSAL_PROVIDER=antigravity` found no difference and no failure, and
`transcript-check --rows --provider antigravity` refuses none.

Only sessions named with `--session` move. `--count` takes any session of a listed
Provider, crashed ones and those of every Machine too. Left out are sessions that
crashed, that wait with a queued prompt, that were used in the last day, and all on the Machine that
runs the Claude workers.

| | Move | Then |
| --- | --- | --- |
| 1 | The 5 smallest that ended, without a fork | Compare rows and pages at once, and again after the next go-live. No restart only for this |
| 2 | The others that ended, by Machine, 25 at a time | Compare after each run |
| 3 | The Trash without the parents of living Claude forks | Compare. Restore one, read it, and put it back |
| 4 | One parent of a living Claude fork | Compare the rows and pages of the parent, 1 hour |
| 5 | The other parents | Compare |

Almost every parent with a living fork is in the Trash, and those forks are Claude
sessions. They stay in the main Store and only read their beginning from the ledger, so
they come last, and each run of steps 4 and 5 needs the owner's word. Nothing there
sends to a Claude session, wakes it or starts it.

### Stop

A run stops by itself after a gate of more than a second, after a decision without an
answer in three seconds, and after three failures in a row. `--stop` ends it at any
time, between two sessions or in a copy.

Move nothing more, and find out why, when one of these is seen:

| Seen | Then |
| --- | --- |
| `ended` is `unknown_outcome` | The session is held. The next start asks the ledger; do not send it a prompt |
| `ended` is `slow_gate`, or `longest_gate_ms` is above 500 twice in a run | Look at the load of the disk first |
| Any `failed` | The session stayed where it was. Read its error |
| Log: "the output of a moved session is held" or "a row of a moved session is lost" | Nothing is acknowledged, so the worker keeps it. A restart tries again |
| Log: "the rows of a moved session are not applied" or "cannot be compared" | Notifications and cache facts of the session are late |
| Log: "a moved session is paused" more than a few times an hour, or for longer than two minutes | The ledger is slow or full |
| `moved_turns_without_facts` is not 0 | The audit cannot be trusted for these turns |
| A session shows less, or something twice, or its turn does not end | Way back for this session |
| Any Claude session behaves differently, or its Machine reconnects | Stop, and tell the owner at once |
| Less than 100 GB free where the ledger is | The rows are there twice for now |

### The way back

| What | Command |
| --- | --- |
| One session | `matrix operator transcript-moves --to main --session ID` |
| Some | The same with `--session` more than once |
| All | `matrix operator transcript-moves --to main --count 100000`, again until `in_home` no longer falls |

`in_home` in the status says how many are still in the ledger, and `left` which of them
stayed and why. The run is as slow and stops for the same reasons as the way in: about
half an hour for all of Codex. It needs neither the format in `WRITES` nor the floor, takes the new rows along, and has the same
limits on its pauses. It is refused for a session that is held or busy. The floor stays
at 6, so the release that a rollback selects reads what is still in the ledger.

A held session is not moved in either direction. A restart tries it again. If it is
held again its owner can only give it up (see "A session that stays broken").

### Rehearsal

`transcript/tests/rehearsal.rs` moves real Codex transcripts there and back in a copy
that nobody else can read and that is deleted afterwards. It opens the live database
read-only and leaves out titles, paths, accounts, drafts and native IDs. Each session
gets new rows while it is copied, in both directions, and what readers, forks and a
start see is compared before and after. Those that are in the Trash or deleted then
move once more. They are read again after a restore without their old rows, and purged:
nothing of them may be left, unless a fork shows it, and the others stay the same. It prints counts, sizes and times only. It has
no Hub, no worker and no Machine, so its gate times leave out the wait for the store
queue.

## Known limits

- Storage metrics count the rows of a moved session once, in the ledger. The size of the
  database is that of the main Store alone, and the old rows stay in it.
- A moved session cannot change its agent.
- A main Store with moved sessions cannot be copied from PostgreSQL to SQLite, and only
  sessions of an SQLite Store can move.
- `tools/context-rollover-report.ts` refuses to run and `cache-telemetry.ts` says that it
  is incomplete while a session has moved.
- A migration of the main Store that rewrites `events` or `transcript_anchors` does not
  reach moved rows.
- A fork recorded without a hold in the ledger cannot show its beginning.
- While a copy is unfinished no image is collected. A Controller from before the note in
  the main Store would delete images of the ledger; the floor excludes it.
- There is no way back while a fork shows rows from before a Clear of its parent.
- Archived rows of deleted parents stay in the main Store.
- A row that is decided a second time is recognized among the last 1,024 of its session.
  An older one is refused, and holds the session.
- Waiting for the rows of one moved session waits for those of all moved sessions.
- The owner's cancel or stop of a held session does not reach its worker.
- An idle worker of an older release that does not say whether something runs in the
  background keeps its session in the main Store.
- For a session that has not moved, the Controller acknowledges a row to the Machine
  while the row still waits in memory for the main Store. If the Controller dies hard in
  between (kill, crash, loss of power), the row is lost for good, because the Machine
  has already deleted it. The move closes this session by session: rows of a moved
  session are acknowledged only once the ledger has them. A planned stop first takes no
  more events from the Machines and then writes out the pending rows; it loses rows only
  if the main Store refuses them or the writer needs more than its 10 seconds.
- A hard death of the Controller between the marker of a context renewal and the
  forgotten context completes the renewal, but does not record the old conversation for
  deletion on its Machine. It is so for sessions in either place, and was before the move.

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
- `tools/guard-load.py` refuses any transcript, session or domain move mark.
  Missing events, prompts or calls would understate the load.
- `tools/claude_permission_replay.py`. Historical snapshots only (SQLite migrations
  67–123). It also refuses archived forks, whose parents may already be gone.
  The supervisor strategy replay has the same schema limit for incident history.

`.agents/skills/model-intel/scripts/cache-telemetry.ts` does not stop, because one
moved session would then end the whole periodic audit. It reports what it can
read, how many sessions have moved, and that the numbers are not complete.

The direct call queries in `.agents/skills/model-intel/scripts/field.ts` refuse
a move mark for calls. With `--controller` and `--home`, the audit asks the
Controller binary for completed calls and counts from the authoritative rows.

The old background-task reproduction that wrote `events` directly is retired.

There is no full-text search over `events`.
`components/machine/src/provider_usage_spool.rs` has an unrelated table `events`.
