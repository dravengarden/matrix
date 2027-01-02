# Offline release selection

This is a candidate verification tool for the new system. It never installs a release or authorizes a switch. The existing application gate is unchanged. See the check contracts in [core principles](../../specs/architecture/core-principles.md#req-cp1a06-a-check-says-what-it-needs-what-it-makes-and-what-it-proves).

From the repository root, inspect the exact two trees, or run in a clean dedicated checkout of the second revision. Use the last accepted base, including all intervening changes. A plan needs only Git and Python. Execution uses the pinned developer shell, the Wasm toolchain and the usual offline test inputs.

```sh
python3 -B tests/next-release/release.py "$base" "$head" --plan
fleet run --profile full-gate --require-isolation --time-limit-secs 18000 -- nix develop "git+file://$PWD" -c python3 -B tests/next-release/release.py "$base" "$head" --out "$evidence"
```

Use an absolute new evidence directory outside the checkout. Use a short, writable parent on the build volume. The runner creates a private temporary sibling of the checkout so staged Unix sockets fit even inside a nested Nix shell. Start without a target directory. The runner may reuse its own top-level target and temporarily moves it inside next for the workspace isolation check. Give the checkout exclusive use of loopback port 34871 for the bundle server. Use fakes only. No production settings or provider credentials are inputs.

* Every class builds the affected release artifacts first. A failed package leaves a red receipt with no long suites started. A page or GUI change builds cowboy-web and assembles the store page with the earlier chunks. A service edit builds the real next workspace. A session Pack change stages Wasm and JavaScript and builds the installer. A provider manifest feeds both the workspace and installer. Session-core changes build service, Pack and installer. E builds all of these plus the workers, isolated worker and Machine. The component list is in the plan and packages/components.txt. The six legacy pins stay in packages/pins.txt.
* Every selection includes types, all adapter tests, serial Claude guards, an actual staged Stop with a waiting prompt and the core browser cases in selection.py on desktop Chromium and phone WebKit. The joined suite supplies Stop when selected. The short cut checks the two original operations and their accepted order after a real five seconds offline.
* A adds web, parity and the affected browser cases. Only the diagnostics test is currently eligible. For each tree the selector checks for incoming edges by looking for the module stem across JS and TS sources, including type imports, re-exports and lazy imports. Any mention blocks A, as do unresolved GUI or Pack loaders. A file with no incoming edge cannot have a transitive caller. It must also pass the whole-file sensitive-path scan on both sides. All production page and adapter code stays D or E.
* B requires a single numeric version edit to the session, Codex or Antigravity manifest. B adds session stories, native host and provider registry tests, Wasm replay, staged replacement with an occupied lane, rejection of a broken version and return. The external program has no actor replay. The registry tests exercise generation changes with a synthetic plugin.
* C requires the isolated translation answer decoder with only reviewed namespaces on both sides. C adds binding checks, workspace gate, staged joined, all WebSocket cases, rollback and long conversations. The join modules that import parent internals are D or E.
* D adds installer verification, web, parity, exchange, the extended open-build suite, all four layouts, real cuts, bundle transitions, pictures and seed batches. The gate includes session stories and Wasm replay. E includes the full package set and an offline guest rehearsal. Use `--full` to force E.
* Changes to Claude, account controls, defaults, rights and provider programs widen D to E. Both removed and added lines and their surrounding context matter. New, moved, deleted or unknown files, mixed classes, multiple actors, changed imports on narrow paths, shared layout, toolchain and empty input also require E. Review imports and add a regression before expanding eligibility. The reverse search assumes the current relative module resolution. New aliases, loaders and code generators need an updated check before any narrow approval.
* All routes require the 43 names in `next/crates/service/claude-guards.txt`. D and E also run the default `test-claude-open.sh` suite and require 39 extended entries plus 40 repeated service checks. The joined run verifies the closed-build restored-session refusal separately. Only exact pass lines count. Update reviewed lists and counts together when a guard changes. The optional fault-injection mode is separate.

## Evidence and fixtures

The initial result.json stays failed until all selected jobs finish successfully. Each step records seconds and a log. Each browser group records exact labels, duration, output and any failure screenshots. A red run stays red. Inspect picture differences separately against the approved visual exceptions. Keep the evidence and immutable roots through acceptance, then retire unneeded roots under the normal retention policy.

The full browser inventory in cases.txt must match the executable harness including bundle cases. Update it deliberately when adding a case. `next/tools/check-page`, and with it a landing, refuses a case that is missing here. Each outage runs in a fresh Node process with its own stand-in, OS-assigned TLS port, browser profile and scratch directory. Only assembled files are shared. Real timers in gap.mts are unchanged. The ordinary cases use disjoint shards with fresh browser contexts. Bundle tests have a dedicated serial lane. Adjust `--wait-jobs` and `--shards` for admitted memory. Defaults allow twelve cut processes, eight ordinary groups and one bundle group at once on four layouts. Lower concurrency leaves all checks and deadlines intact.

For any page build, supply PAGE_INSTALLED and PAGE_OLDER for chunk retention. For B and D installer builds, supply every unchanged input by its exact accepted store path. RETAINED_PAGE is the earlier assembled page, RETAINED_SERVICE the unchanged service for a Pack or GUI edit, and RETAINED_SESSION the staged session for a provider, GUI or service edit. Any missing input fails closed.

For D and E, the builder supplies absolute immutable page roots and the measurement fixtures from the accepted integration kit.

| Input | Meaning |
|---|---|
| PAGE_BEFORE | Prior unbundled page for ordinary updates |
| PAGE_INSTALLED, PAGE_INSTALLED_HASH, BUNDLE_ORIGIN | Installed bundle, expected Nix SHA-256 path hash in base32 and exact asset origin. Only a temporary copy points to loopback. |
| PAGE_MIGRATION | Original joined-draft writer for the four editor migration cases |
| MEASURE_FIXTURES | Directory containing gap.rs and isolation.rs matching the hashes in long |
| MEASURE_DATA_TMP | Private writable directory on the reference test-data filesystem. Keep compilation on the build volume. |

E also needs OFFLINE_REHEARSAL, the absolute path of the private offline guest driver. It receives the exact revision, package directory with pins.txt and generation, and a fresh output path to create. The driver must verify the pins, run the complete accepted guest procedure with synthetic data, retain its evidence, exit zero and write a single line `<revision> passed` in receipt. Absence of that integration blocks green. The guest may start as soon as pins are ready and cannot authorize installation. This interface requires a private adapter before commissioning.

## Nightly preparation only

The proposed Fleet builder timer runs daily at 01:00 UTC and catches up after downtime. No unit is installed by this change. The files are user-unit templates. The builder owner provisions the reviewed nightly script at %h/.local/libexec/matrix-next-nightly and a private %h/.config/matrix-next-nightly.env with the inputs above, REPO, LINE (integrated branch without refs/heads), TREES, EVIDENCE, WASM_TOOLCHAIN and the builder PATH. Ensure Fleet propagates these variables and provides isolation. TREES is the build volume, EVIDENCE survives tree cleanup. The script takes a lock, resolves the integrated head once, fetches the main comparison ref, forces E even for an unchanged tree and removes its private tree on exit.

Once adopted, `--require-green "$EVIDENCE"` checks latest at the end of a candidate run. Running, red, missing, mismatched or unrelated evidence blocks success. The owner investigates red results and requests a full rerun on the repaired integrated head. Check timer delivery separately, since a job that never starts cannot write a new status. Keep the release process independent of this flag until the guest and timer have been verified.

## Selector regression checks

```sh
nix develop "git+file://$PWD" -c python3 -B tests/next-release/test_selection.py
nix develop "git+file://$PWD" -c python3 -B tests/next-release/history.py
nix develop "git+file://$PWD" -c python3 -B tests/next-release/history.py "$head"
```

The second command needs the repair commits and their first parents. It verifies routing with the current checks. A selected regression can only catch a fault if it asserts the failing behavior. An old revision may predate its regression test.

The last command counts the most recent 60 commits against their first parents, then repeats with merges excluded.
