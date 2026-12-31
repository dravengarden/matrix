# Offline release selection

Run only the tests reached by the change. The command prints the comparison revisions, files, recorded links, estimated minutes, unrecorded links and omitted lanes and cases. Each missing link gets a named local group. A missing runner leaves that group red. It cannot silently succeed or trigger a wider suite. Each release includes a short walk with the real page and service, a synthetic ledger and a scripted Machine. Safety checks follow the same evidence rule as other tests.

Run at the repository root. Planning needs Python, Git and the reference history. Execution requires a clean, dedicated checkout of the candidate in the pinned shell with offline fixtures. Use a fresh absolute evidence directory outside the checkout. Keep the checkout and a short writable parent on the build volume for the temporary Unix sockets. Do not supply real provider credentials.

```sh
python3 -B tests/next-release/release.py "$base" "$head" --plan
python3 -B tests/next-release/release.py "$base" "$head" --edges "$links" --out "$evidence"
python3 -B tests/next-release/release.py "$base" "$fix" --repair "$evidence/result.json" --edges "$links" --plan
```

Omit `--plan` to run the printed choices. Use Fleet isolation for heavy jobs. The first comparison starts at the last accepted base. For a repair supply the previous release receipt, including a failed one. The command takes its head as the comparison base and requires the next head to descend from it. The positional base must match the original base or tested head. Chain each subsequent repair from the latest receipt. Unaffected results retain their tested revision and evidence path. An unrelated failure stays red. A changed group replaces the prior result. Test-only repairs reuse a successful walk unless its inputs changed. A skipped check cannot count as a pass. A nightly receipt cannot serve as repair evidence.

The coordinator tells the owner **before** starting a complete release round. Only an explicit `--full --reason "The compiler toolchain replacement affects every executable and test binary"` can request it. Supply the actual shared input or changed filename and explain the impact on every check. Generic precaution, uncertainty and repair are insufficient. The reason is the first field on the first output line and in result.json, even on failure. The command checks wording. The coordinator is responsible for the truth of the explanation. A repair cannot use this override.

## Evidence and execution

* The command uses [the related-test planner](../related/README.md). The old A–E classification is retained for historical experiments and the explicit full inventory. It never chooses the normal release scope. Use `--edges` for additional per-revision JSONL coverage, fixture, setting and screen records. Review incomplete profiles and dynamic dependencies. Test membership alone cannot prove a regression is caught.
* The group estimates use reference phase times and case means. An unmeasured allowance is a scheduling estimate only. Groups may share setup, cases or prerequisites, so do not sum them as wall time. Consult the logged seconds and exact labels after execution.
* Build selected components first. A package failure stops later lanes. The service package builds without cargoCheckHook. The separate `nix:workspace` group builds `workspaceTests` from next/tools/release-package.nix with that hook enabled, including its original inputs, build and flags. It runs for shared check recipe edits, explicit workspace links, nightly or a justified full run. Ordinary Rust edits select their named checks independently. Supply PAGE_INSTALLED and PAGE_OLDER for page builds. Supply RETAINED_SERVICE, RETAINED_PAGE and RETAINED_SESSION as exact accepted store inputs where unchanged. Match all fixtures and binaries to the candidate or to verified unchanged inputs.
* For the real walk set SLOW_LEDGER to a clean seeded five-conversation fixture, HOST_TEST to the matching host test executable and CADDY to the isolated edge executable. Use the [slow-line stand](../slow-line/README.md) prerequisites, including the page's compatible bundle origin. The command reads the candidate service and page pins or the corresponding retained pins. Use the seed’s original absolute directory in `$SLOW_LEDGER/made-at`. The desktop Chromium walk requires delivered history with an empty queue, Send with a matching delivered follow record, visible navigation, delivered history and zero badge after reload, Stop, permission approval and Take back. The last action cuts only the outgoing prompt and checks the real close response and recovered editor text. A missing, extra or out-of-order action or Machine command, a wrong session, a failed host exit or a timeout fails the walk. The reference run took 26.265 seconds excluding fixture preparation. Inspect walk/actions.jsonl and walk/service.log. A selected queueRows check runs in stock desktop Chromium with follow off and on. Supply SERVICE_LIB_TEST for supported exact service-library checks.
* Individual browser cases run on four layouts with exact receipts, using the pinned Playwright and font inputs. PAGE_BEFORE and PAGE_MIGRATION provide the appropriate earlier pages. Bundle cases need PAGE_INSTALLED_HASH, BUNDLE_ORIGIN and exclusive use of port 34871. Long conversation checks need MEASURE_FIXTURES and MEASURE_DATA_TMP. Timing and integrity fixtures must match the reference kit.
* For a group with no built-in runner, `--driver /absolute/offline-runner` receives HEAD, the exact group name and the evidence directory as three arguments. It can read the initial result.json. It must execute only that group, write diagnostics to stderr, exit successfully and emit exactly one JSON object on stdout with head, group and passed=true. Never convert an unresolved group into a pass. The private guest rehearsal uses OFFLINE_REHEARSAL with the revision, package directory and output directory. It must verify pins and write the single line `<revision> passed` in receipt. Neither adapter is installed by this branch.
* Pictures use the 148-pair baseline at 0b670d77b6. No page change means no pictures. A recorded edge can select one exact baseline label such as `picture:phone-dark-approval`. Missing links require local screen mapping. All pictures require a page change and a separate `--pictures-reason` describing the large theme, shared layout, base component or font change. Even `--full` does not imply this permission. Inspect selected differences against the approved exceptions.

## Background comparison only

The inactive Fleet timer template proposes a daily 01:00 UTC job. The builder supplies the private environment with REPO, LINE, TREES, EVIDENCE, WASM_TOOLCHAIN, PATH and the fixtures above. The nightly script locks its own evidence root, resolves one integrated revision and passes its fixed written integration reason. It writes a separate nightly result and status. Its status never gates a release. No timer or service is activated by these files.

## Focused verification

```sh
python3 -B tests/next-release/test_policy.py
python3 -B tests/next-release/test_selection.py
python3 -B tests/related/test_related.py
node tests/related/coverage.test.mjs
```
