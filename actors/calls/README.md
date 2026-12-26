# Calls and tasks

Dark read-only view for a future WORK integration. Run
`nix develop -c just check-actors actors/calls` from the repository root.
Send one owner-scoped snapshot to `POST /view`. For example

```json
{"nowMs":1,"facts":[{"tag":"review_line","unknown":false,"code":"same_agent"}]}
```

The closed shapes live in `contract.tsp`. Each request and answer must fit
within 1 MiB. Never split a ranking or turn across requests.

- `preferences` chooses the preference list and returns original pool indices.
  Rust supplies family names, the ordered family list, and the conservation
  flag. Standard ordering applies to legacy economy only. The Operations
  actor matches rows within a provider.
- `rank` orders eligible bindings across providers. Target, row priority and
  delegation preference are zero-based ordinals. Omit priority or preference
  for an unmatched row. Rust supplies the previous binding for an escalation.
  Returned indices refer to the original pool, even after deduplication.
- `routing` displays the scoped Operations picks for each purpose and the
  remaining routine alternatives. Omit priority for table fallback. Costs
  are opaque JSON text or the literal unknown, never a selection weight.
- `rounds` takes the active and completed reviews of one owner turn in ledger
  order. Rust resolves child origins and supplies the lifetime count. The
  last matching completion determines cleanliness. Hints are advisory.
- `outcome` describes a reported stop with preclassified error facts.
  `display` and `review_line` render sanitized codes and counts. A notice is
  preview text only. Rust builds and delivers authoritative notices.
- `tasks` takes scoped IDs, timestamps, state and liveness evidence. Rust
  determines worker exit and owner availability, and retains control of
  terminal handles, actions and worker retirement.

Rust checks all results and owns permits, account limits, holds, effort
ceilings, round enforcement, approvals, storage, start, stop and every
decision about sending a prompt. There is no live route or release key.

## Reference cases and count

At the combined base `60d4777240`, a temporary standalone Rust harness
ran the original stop_code, completion_error, apply_turn_outcome,
check_rounds and logged_rounds functions with synthetic records. The first
22 turns of `tests/replay.json` contain those answers. Round inputs 0 and 1
use the counts from the Store test for separate purposes and continuations.
The next turn expects refusal. The retained Rust tests named `calls_vector_*`
exercise rank, preferences, routing, tasks, display, review lines, rounds
and outcome with synthetic records. They emit 30 cases using the real
rule functions. The recorder replaces only turns whose IDs start with
`rust-`. The Bun test decodes each input and compares the complete view
answer with the replay. This checks those examples offline and does not
exercise live dispatch.

To refresh the cases from the repository root, use a successful run of
all eight focused tests. Keep both output streams in the log. A grouped
log also works when it includes the successful Rust test output for each
of the eight names. The recorder checks those results independently of
unrelated tests in the group.

```sh
log=$(mktemp) &&
  nix develop -c just test-rust-focus matrix-store,matrix-server-runtime calls_vector_ --no-capture --color=never >"$log" 2>&1 &&
  python3 actors/calls/tests/record.py "$log" &&
  nix develop -c just check-actors actors/calls
```

The following 300 production lines are candidates for later replacement.
Counts include internal comments and blank lines. They exclude tests,
admission and transition guards, authoritative counting, prompt delivery,
and any future glue. Paths are relative to the server runtime's
`src/server/managed_calls` except for the last three rows.

| Rust file | Inclusive lines | Count |
| --- | --- | ---: |
| selection.rs | 971, 978–990 | 14 |
| selection/resolve.rs | 410–419, 604–628, 747–758, 784–792 | 56 |
| selection/skills.rs | 31–33, 41–47, 280–299, 301–307, 309, 318–323 | 44 |
| selection/rounds.rs | 92–101 | 10 |
| runner/outcome.rs | 112–134, 596–605 | 33 |
| ../session_tasks/projection.rs | 92–101, 128–142, 169–178, 218–222, 229–233, 248–255, 316–332, 476–481 | 76 |
| components/store/src/managed_calls/cli.rs | 506–543 | 38 |
| components/store/src/managed_calls/notice.rs | 26–54 | 29 |
