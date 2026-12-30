# Offline release selection

This is a candidate verification tool for the new system. It never installs a release or authorizes a switch. The existing application gate is unchanged. See the check contracts in [core principles](../../specs/architecture/core-principles.md#req-cp1a06-a-check-says-what-it-needs-what-it-makes-and-what-it-proves).

From the repository root, inspect the exact two trees, or run in a clean dedicated checkout of the second revision. Use the last accepted base, including all intervening changes. A plan needs only Git and Python. Execution uses the pinned developer shell, the Wasm toolchain and the usual offline test inputs.

```sh
python3 -B tests/next-release/release.py "$base" "$head" --plan
fleet run --profile full-gate --require-isolation --time-limit-secs 18000 -- nix develop "git+file://$PWD" -c python3 -B tests/next-release/release.py "$base" "$head" --out "$evidence"
```

Use an absolute new evidence directory outside the checkout. Keep checkout and TMPDIR on the designated build volume. Start without a target directory. The runner may reuse its own top-level target and temporarily moves it inside next for the workspace isolation check. Give the checkout exclusive use of loopback port 34871 for the bundle server. Use fakes only. No production settings or provider credentials are inputs.

* Every class builds the affected release artifacts first. A failed package leaves a red receipt with no long suites started. A page or GUI change builds cowboy-web and assembles the store page with the earlier chunks. A service edit builds the real next workspace. A session Pack change stages Wasm and JavaScript and builds the installer. A provider manifest feeds both the workspace and installer. Session-core changes build service, Pack and installer. E builds all of these plus the workers, isolated worker and Machine. The component list is in the plan and packages/components.txt. The six legacy pins stay in packages/pins.txt.
* Every selection includes types, all adapter tests, serial Claude guards, an actual staged Stop with a waiting prompt and the core browser cases in selection.py on desktop Chromium and phone WebKit. The joined suite supplies Stop when selected. The short cut checks the two original operations and their accepted order after a real five seconds offline.
* A adds web, source parity and the union of browser areas for the reviewed leaves. B adds session stories, native host and provider registry tests, Wasm replay, staged replacement with an occupied lane, rejection of a broken version and return. The external program has no actor replay. Its real directory is admitted against a fake release and the registry tests exercise generation changes with a synthetic plugin.
* C adds binding checks, workspace gate, staged joined and all WebSocket cases. D combines these with web, parity, the exchange checks, all four layouts, all real cuts, bundle transitions, pictures, return tests, seed batches and long conversations. The gate includes session stories and Wasm replay. E includes the full package set and an offline guest rehearsal. Use `--full` to force E.
* The allowlist is intentionally small. A new module, missing path, mixed classes, multiple actors, changed imports on narrow leaves, shared layout, toolchain, empty diff or unknown path requires E. Delivery in the session actor, sign-in, rights and the Machine line get at least D. Only version-only edits to the named manifests qualify for B. Recheck transitive readers and add a regression before widening any list. This is a conservative mapping, not a general program analysis.

## Evidence and fixtures

The initial result.json stays failed until all selected jobs finish successfully. Each step records seconds and a log. Each browser group records exact labels, duration, output and any failure screenshots. A red run stays red. Inspect picture differences separately against the approved visual exceptions. Keep the evidence and immutable roots through acceptance, then retire unneeded roots under the normal retention policy.

The full browser inventory in cases.txt must match the executable harness including bundle cases. Update it deliberately when adding a case. Each outage runs in a fresh Node process with its own stand-in, OS-assigned TLS port, browser profile and scratch directory. Only assembled files are shared. Real timers in gap.mts are unchanged. The ordinary cases use disjoint shards with fresh browser contexts. Bundle tests have a dedicated serial lane. Adjust `--wait-jobs` and `--shards` for admitted memory. Defaults allow twelve cut processes, eight ordinary groups and one bundle group at once on four layouts. Lower concurrency leaves all checks and deadlines intact.

For any page build, supply PAGE_INSTALLED and PAGE_OLDER for chunk retention. For narrow installer builds, supply unchanged installer inputs by their exact accepted store paths. RETAINED_PAGE is the earlier assembled page, RETAINED_SERVICE the unchanged service for a Pack edit, and RETAINED_SESSION the staged session for a provider edit. Any missing input fails closed.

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
```

The second command needs the repair commits and their first parents. It verifies routing with the current checks. A selected regression can only catch a fault if it asserts the failing behavior. An old revision may predate its regression test.
