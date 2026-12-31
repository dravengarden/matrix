# Related test experiment

This is a read-only planner. Nothing here runs as part of a gate. It compares exact trees, including both ends of deletions. The retrospective uses the release-16 test catalog for comparability. Test commands run at the repository root in the pinned shell.

```sh
python3 -B tests/related/related.py BASE HEAD
python3 -B tests/related/test_related.py
node tests/related/coverage.test.mjs
python3 -B tests/related/replay.py "$release16/evidence/logs" "$report_directory"
```

Use a checkout with full history. The historical run reads no production state. Its four outputs are the worked example, 60 rows, 23 witness comparisons and the per-case evidence ledger. A plan is a research result, never a green receipt. A group with no runnable probe is an explicit evidence gap. The [release runner](../next-release/README.md) dispatches the real walk. Generic contract probes require focused drivers.

## Recording pilot for an isolated offline builder

Keep the checkout, profiles, scratch and output on the builder volume. Supply only synthetic data. The baseline is in tests/related-links/recorded. The following separate JSONL recorders are pilot tools. Do not ship instrumented artifacts. Keep instrumented timing out of the release budget.

1. Build the service test binaries with the same locked features, staged Pack and fake Machine as the reference run. Add `-C instrument-coverage` to the existing Rust flags for a separate build. Use llvm-tools from the matching Rust compiler. The recorder expects llvm-profdata and llvm-cov on PATH. Invoke one exact test per output, passing the instrumented service executable as an extra object for host subprocesses. Use the binaries built from the clean recorded revision. Set SESSION_FIXTURE to the absolute staged fixture path. A missing name, empty profile or failed test is a recording gap.

```sh
python3 -B tests/related/record.py "$service_lib_test" join::gui_read::quiet_record_preserves_notices_and_recovery_text >"$out/history.jsonl"
python3 -B tests/related/record.py "$service_lib_test" join::gui_read::an_open_conversation_is_sent_as_it_grows >"$out/follow.jsonl"
```

2. Build a disposable mapped copy of the same page. Use Vite hidden source maps with sourcesContent and Bun external source maps in the adapter assembly step. Keep maps outside the served assets, keyed by the final JavaScript basename plus .map, including the content-addressed adapter. Verify the digest of each generated asset against the map-producing build. Keep the harness's Playwright dependency, browser paths, font settings, PAGE and earlier page inputs as in the ordinary offline fixture. Use one ordinary Chromium label per run.

```sh
ROUNDS=1 CASE_MAPS="$maps" CASE_EDGES="$out/card.jsonl" node --import ./tests/related/coverage.mjs tests/session-choice/select.mts --exact 'chromium-desktop wholeCard'
cat "$out/history.jsonl" "$out/follow.jsonl" "$out/card.jsonl" >"$out/links.jsonl"
python3 -B tests/related/related.py BASE HEAD --edges "$out/links.jsonl"
```

Keep only successful exact labels. The preload attaches to the existing harness at runtime and emits positive module hits from executed V8 function entries whose source contents match the tree. A late tab, old generation, closed tab, missing map, service worker or unmapped function can cause missing edges. Retain warnings. Never extrapolate absence to WebKit. The next recording step for WebKit is per-context source counters in a separate instrumented test page, including workers. Compare behavior to an ordinary run first.

Each JSONL edge names the exact Git revision in tree, repository-relative input, inclusive first and last lines, qualified case and proof. The planner accepts positive edges only at the matching tree end. For the matching lines, browser records supersede inferred browser cases and native records supersede inferred Rust callers. Unrecorded ranges and the opposite tree retain independently marked source-text fallbacks. A browser profile cannot replace a Bun import, picture, package or contract check. Use an optional third argument to replay.py for a JSONL file, compact .json.gz related-links index or shard directory. A related-links index keeps its revision, case IDs, per-case times and layout suffixes. Nested JS spans select the innermost function and shared declaration boundaries. Release selection uses compact block coverage from the endpoints or an ancestor of the base. It follows both sides of the edit, including the enclosing block for added lines. JSONL remains endpoint-only. The retrospective can additionally use a later reference recording. That projection uses hindsight and cannot serve as release evidence. Neither command runs a recorder. Capture fixture reads, settings, consumer versions and Nix inputs separately as edges. Use the exact consuming test identity and the input's declared source span. Reject incompatible build flags, features, browser or fixture hashes before combining datasets. This prototype has no authenticated trace store or automatic invalidation across revisions.

## Limits

Static helper calls, endpoint literals and module imports approximate dependencies. The parser does not resolve every alias, dynamic registration, overload or generated test. Short Rust names and Bun prefixes need disambiguation before dispatch. An unrecognized input requests a local consumer check and remains unresolved. Recheck removed tests against surviving assertions. The replay compares membership of specific witnesses from prior investigations. A repair may itself add the witness. The second comparison omits standalone test files and retains inline tests. Neither comparison re-executes faulty revisions.
