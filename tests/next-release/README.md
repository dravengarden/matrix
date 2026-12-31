# Offline release selection

Run only the tests reached by the change. Use `--plan` before execution. It prints the comparison revisions, files, recorded links, estimated minutes, unrecorded links and omitted lanes and cases. Each missing link gets a named local group. A missing runner leaves that group red. It cannot silently succeed or trigger a wider suite. Each release includes a short walk with the real page and service, a synthetic ledger and a scripted Machine. Safety checks follow the same evidence rule as other tests.

Read `summary.txt` first. A run prints one pass line or at most ten failure lines. The evidence directory contains the complete `plan.json`, `result.json`, `runner.log`, group logs and browser shard details. Open the named log for a failure. Use `ROUNDS` only for intentional repetitions. The 51 cases in `tests/session-choice/paired.txt` use desktop Chromium and phone WebKit. A historical link to a merged scenario follows its surviving witnesses.

A person must check what each selected assertion would catch. Compact selection is the default. Every case stays selected for an executed block reached by at most a quarter of its suite. For shared browser blocks the planner covers the observed startup conditions, preferring a quick case that covers several. It reports missing WebKit coverage, service-worker behavior and Pack internals separately. Check those groups, the exact layouts and changed tests before relying on a result. A missing group driver stays red.

A new head needs no recording to print a plan. Removed or replaced lines use the old recording. An insertion uses the nearest surviving lines on either side and the enclosing block. There is no execution proof for newly introduced behavior. Check new code, changed declarations and startup order against the actual assertions. Use the [recorder](../related-links/README.md) to refresh stale links separately. The earlier evidence can miss new branches, timing changes and behavior on another engine.

Run at the repository root. Planning needs Python, Git and the reference history. Execution requires a clean, dedicated checkout of the candidate in the pinned shell with offline fixtures. Use a fresh absolute evidence directory outside the checkout. Keep the checkout and a short writable parent on the build volume for the temporary Unix sockets. Do not supply real provider credentials.

```sh
python3 -B tests/next-release/release.py "$base" "$head" --plan
python3 -B tests/next-release/release.py "$base" "$head" --edges "$links" --out "$evidence"
python3 -B tests/next-release/release.py "$base" "$fix" --repair "$evidence/result.json" --edges "$links" --plan
```

Review `assignments`, `unknown`, `gap_checks` and omissions. The default is one layout per case. Layout, geometry and engine branches add a second viewport. Shared test helpers sample up to six callers. Repairs also rerun previous assignments exposed to the edit, including callers outside that sample. Above 100 browser runs the preview sets `needs_wide_reason`. Execution requires a reason naming an actual selected input, for example `--wide-reason "line.ts feeds every visible conversation and pending question"`. This grants no permission to run a complete round.

Omit `--plan` to run the printed choices. Use Fleet isolation for heavy jobs. The first comparison starts at the last accepted base. For a repair supply the previous release receipt, including a failed one. The command takes its head as the comparison base and requires the next head to descend from it. The positional base must match the original base or tested head. Chain each subsequent repair from the latest receipt. Unaffected results retain their tested revision and evidence path. An unrelated failure stays red. A changed group replaces the prior result. Test-only repairs reuse a successful walk unless its inputs changed. A skipped check cannot count as a pass. A nightly receipt cannot serve as repair evidence.

The plan lists `stale` results and carries unresolved findings forward. Receipts predating candidate build verification are for planning only. A gap closes when its associated check passes. A gap without a check stays red. A named reviewer can accept a specific gap with `--sign-off decisions.json`, a JSON list of objects with `head` (full revision), `gap` and `finding` (the exact key and value from `unknown`), `person` and `reason` (at least four words). This records an attestation. The coordinator verifies the identity. No decision waives a failed test.

The coordinator tells the owner **before** starting a complete release round. Only an explicit `--full --reason "The compiler toolchain replacement affects every executable and test binary"` can request it. Supply the actual shared input or changed filename and explain the impact on every check. Generic precaution, uncertainty and repair are insufficient. The reason is the first field on the first output line and in result.json, even on failure. The command checks wording. The coordinator is responsible for the truth of the explanation. A repair cannot use this override.

## Evidence and execution

* The command uses [the related-test planner](../related/README.md). The old A–E classification is retained for historical experiments and the explicit full inventory. It never chooses the normal release scope. The default inputs are tests/related/links.jsonl and tests/related-links/recorded/*.json.gz when present. Only bytes and revisions reviewed together in candidate.py are trusted. Refresh the SHA-256 pin with the recording. To select another approved index, use `--edges` with one JSONL or compact related-links .json.gz file or a directory containing both formats. JSONL records require an exact endpoint. The compact recorder projects both sides onto a recorded endpoint or a common earlier recording in the base history. Read the mapping limits below. The plan reports loaded and matching revision counts. Recorded browser and Rust edges replace their respective source-text inferences on covered ranges. Missing spans, other tree ends and independent checks retain explicitly marked fallbacks. Review incomplete profiles and dynamic dependencies. Test membership alone cannot prove a regression is caught.
* The group estimates use reference phase times and case means. An unmeasured allowance is a scheduling estimate only. Groups may share setup, cases or prerequisites, so do not sum them as wall time. Consult the logged seconds and exact labels after execution.
* Build selected components first. A package failure stops later lanes. The service package builds without cargoCheckHook. The separate `nix:workspace` group builds `workspaceTests` from next/tools/release-package.nix with that hook enabled, including its original inputs, build and flags. It runs for shared check recipe edits, explicit workspace links, nightly or a justified full run. Ordinary Rust edits select their named checks independently. Run the candidate’s own script. It builds the required Nix outputs and native test binaries privately and checks package roots and binary digests. External test programs and RETAINED_SERVICE, RETAINED_PAGE and RETAINED_SESSION overrides are refused. Supply PAGE_INSTALLED and PAGE_OLDER for historical assets, with each corresponding _HASH from the accepted release record (Nix path SHA-256 in base32).
* For the real walk set SLOW_LEDGER to a clean seeded five-conversation fixture and CADDY to the isolated edge executable. Use the [slow-line stand](../slow-line/README.md) prerequisites, including the page's compatible bundle origin. The command reads the candidate service and page pins. Use the seed’s original absolute directory in `$SLOW_LEDGER/made-at`. The desktop Chromium walk requires delivered history with an empty queue, Send with a matching delivered follow record, visible navigation, delivered history and zero badge after reload, Stop, permission approval and Take back. The last action cuts only the outgoing prompt and checks the real close response and recovered editor text. A missing, extra or out-of-order action or Machine command, a wrong session, a failed host exit or a timeout fails the walk. The reference run took 26.265 seconds excluding fixture preparation. Inspect walk/actions.jsonl and walk/service.log. A selected queueRows check runs in stock desktop Chromium with follow off and on.
* The runner requires exact browser receipts for each selected assignment. Update cases use PAGE_BEFORE and migration cases also use PAGE_MIGRATION, with corresponding _HASH values. Bundle cases need both earlier pages, PAGE_INSTALLED with its hash, BUNDLE_ORIGIN and exclusive use of port 34871. Long conversation checks need MEASURE_FIXTURES and MEASURE_DATA_TMP. Timing and integrity fixtures must match the reference kit.
* For a group with no built-in runner, `--driver /absolute/offline-runner` receives HEAD, the exact group name and the evidence directory as three arguments. It can read the initial result.json. It must execute only that group, write diagnostics to stderr, exit successfully and emit exactly one JSON object on stdout with head, group and passed=true. Never convert an unresolved group into a pass. The private guest rehearsal uses OFFLINE_REHEARSAL with the revision, package directory and output directory. It must verify pins and write the single line `<revision> passed` in receipt. Both driver paths must resolve to tracked files in the candidate checkout. Neither adapter is installed by this branch.

## Picture scope and acceptance

The [screen map](../related/picture_links.py) follows the parity scenarios, rendered components, styles, adapter inputs and settings routes. It is a source and fixture map. It does not measure runtime coverage. The retrospective writes picture-links.json for all 148 output labels and pictures-60.json with exact choices and gaps. Explicit picture links in an index can name a frame such as `picture:phone-dark-queue-open`. Unmapped screens and fixture states missing from release 16 stay named in the plan. A local edit never grants permission to compare everything. For example, the desktop EditorKeys panel selects the two desktop settings-editor frames. A service-only edit selects no frames.

For a large shared UI change supply a matching explanation such as `--pictures-reason "Shared layout changed the spacing of both shells"`. The command checks the changed input and the reason for theme, shared layout, base components or fonts. The coordinator checks the actual reach. A complete release round by itself gives no permission to compare pictures.

Set `PICTURE_BASELINE` to the immutable release 16 pictures directory. Both original and accepted PNG hashes are pinned in picture-baseline.json at 0b670d77b6. The release runner reads the accepted new side as the reference and captures only the selected frames of the candidate package. It never fetches a moving original page. Inspect pictures.md, pictures/references.json, PNGs and differences. Any changed pixel needs review. Missing images and wrong hashes fail.

An accepted replacement is an explicit reviewed change. Preserve both original files. Save the accepted PNG separately under `$PICTURE_BASELINE/accepted/<sha256>.png` and append one row to picture-acceptances.json with the exact screen, previous digest, replacement sha256, full candidate revision, accepted set to true and decision pointing to the written acceptance. Check the decision against the image before merging. Software validates the chain and bytes. It cannot establish the authority of the reviewer. No capture, retry or passing comparison writes the reference directory or grants acceptance.

## Background comparison only

The inactive Fleet timer template proposes a daily 01:00 UTC job. The builder supplies the private environment with REPO, LINE, TREES, EVIDENCE, WASM_TOOLCHAIN, PATH and the fixtures above. The nightly script locks its own evidence root, resolves one integrated revision and passes its fixed written integration reason. It writes a separate nightly result and status. Its status never gates a release. No timer or service is activated by these files.

## Focused verification

```sh
python3 -B -m unittest discover -s tests/next-release -p test_review.py
python3 -B tests/next-release/test_policy.py
python3 -B tests/next-release/test_pictures.py
node tests/parity/targets.test.mjs
python3 -B tests/next-release/test_selection.py
python3 -B tests/related/test_related.py
node tests/related/coverage.test.mjs
```

For a stand-in fixture or summary runner correction with unchanged candidate bytes,
use the same head with `--repair` on the failed selective receipt. The plan
retries only failed stand-in labels and summary groups, resolving exact test
identities against the retained passes. Other failures require a descendant.
The ordinary stand-in uses the candidate page package or its own same-origin
assembly.
