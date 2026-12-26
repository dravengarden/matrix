# Rehearse Store moves offline

This Linux test tool exercises existing movers. It enables no release writer.
It uses two matching Rust test executables from the same checkout, with test
support enabled. They must list the ignored tests
`store::move_rehearsal_tests::step` and
`server::session_actor::import::tests::drill::step`. Never run the ignored
workers separately. They accept only a challenge in a private scratch tree.

From the repository root, use the pinned shell. Start with synthetic data.
The shell variables below name the compiled test executables.

```sh
nix develop -c python3 -IB components/store/tests/move-rehearsal/test_run.py
nix develop -c python3 -IB components/store/tests/move-rehearsal/run.py - "$STORE_TEST" "$RUNTIME_TEST"
```

Add `--group` with the Store group adapters. For an approved offline rehearsal,
replace `-` with the absolute path of a sealed backup directory on the same
host. Use only trusted executables and backups. Keep the backup and TMPDIR
on private local storage. Never send the backup to a build machine.

* The owner-only directory must contain `main.sqlite` and `ledger/home.sqlite3`.
  Each file must have the backup application ID and exactly one origin row.
  Daily copies share one UTC run stamp (`YYYYMMDDTHHMMSSZ`). Main starts
  first, then Home, within the service's 75-minute timeout. Each file keeps
  its own millisecond timestamp. Matching runs do not imply a simultaneous
  database snapshot. Coordinated rehearsal pairs use a shared
  `rehearsal-` UUIDv4 in compact lowercase hex and one barrier timestamp.
* Include `ledger/objects`, `ledger/packs`, `artifacts`, returned image directories,
  the placement file and mark, and a matching sealed `auth.sqlite3` when present.
  Leave the backup untouched for the entire run. Links, WAL sidecars,
  unmarked databases and unmatched pairs are refused. Never stamp a file to
  make it pass. The source databases open only in immutable read-only mode.
* The parent makes private disposable copies, disables core dumps, discards
  worker output and removes the scratch tree on exit. Allow space for the
  working copy, comparisons and a restore probe. After loss of the parent
  process or power, remove its private scratch tree before another run.

Library installs its fence before Catalog moves. The plan attempts transcripts before sessions in provider order, then work,
widgets, Machines, usage, holds, journals and policy. It lists domains outside the plan under
`not_rehearsed` and missing return APIs under `without_return`. It never fabricates a prerequisite. A blocked
domain does not stop the other attempts. The reverse pass targets only
moves made by the run, in reverse order. It cannot restore a one-way domain.

Each JSON line gives a step, a finding or a summary. Elapsed milliseconds
and peak resident KiB include process startup and location. The peak comes
from the parked worker's Linux `VmHWM` and is null if unavailable. Known
refusals have fixed reasons. Settings additions are counted by public key
prefix, with unrecognized keys grouped under `other`. A worker signals
a boundary and parks. The parent sends SIGKILL and checks the exit status.
A new process verifies the owner. This tests kills between domain steps,
not every internal commit of a mover. The older probe pairs post-move Main
with the pre-move ledger and its objects on an independent tree per domain.
Only an observed refusal counts as a verified refusal. Auth uses a separate
file and has no ledger restore probe.

The database comparisons cover every table, including metadata, in the
input, restored baseline, forward and return snapshots. They compare SQLite
types, primary keys, every column and duplicate multiplicities. Keyless
changes appear as missing and extra rows. Direct projections and the Rust
movers' decoders check logical transfers where the two schemas differ.
Some adapters can report only a domain-level refusal or mismatch. Evidence
such as new generations, restore records, installed tables, receipts and
one-way transfers can legitimately remain. Review these differences even
when the logical move and return succeed. No row values or identifiers
belong in the report.

Exit 2 means the run could not proceed. Exit 1 means a step needs attention
or the returned databases differ, including retained evidence. Exit 0 means
the performed checks passed. Empty or already moved groups give no evidence
about their forward mover.
