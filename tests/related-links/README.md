# Recorded links

Which test executed which line, recorded once by coverage. The store in `recorded/` belongs to the revision in its name. It is evidence for choosing tests. It is never a test result: recording runs the cases once as a baseline of links, not as a release test, and is not repeated as a whole.

```sh
python3 -B tests/related-links/links.py select BASE HEAD    # cases, reasons, gaps
python3 -B tests/related-links/links.py refresh HEAD        # only the cases a change makes stale
python3 -B tests/related-links/test_links.py
```

Selection code imports `links.py`: `load()`, then `choose(store, base, head)`. The result has `why` (every case that executes a changed block, with the block), `compact()` (all cases of a block that few execute, one witness for start and set-up code that most execute) and `gaps` (changed code that no recorded case executes). An empty set of cases is a recorded fact, not missing data.

## What is recorded

* Page: `instrument.mjs` puts a counter at the entry of every function and block of the page sources in a disposable checkout. The ordinary build follows unchanged. Lines keep their numbers. `cases.mjs` is a preload for the harness. It keeps the counters of all tabs, the executed harness lines, the endpoints that the stand-in or the edge answered and the offers a case switched on.
* Rust: LLVM counters for workspace members (`cov-rustc`), one profile set per test. Counters live in a mapped file, so a killed service child keeps its lines.
* Unit tests of the page: `unit.ts` as a Bun preload in a checkout instrumented with `--tests`.

## Refresh after a change

Use an isolated checkout of the new head, the pinned shell and fakes only. Take the names from `refresh HEAD`.

```sh
node tests/related-links/instrument.mjs "$page" "$out/functions.json"      # then assemble() of tests/next-release/browser.py there
PAGES=... LINKS_OUT="$out/browser" python3 -B .../browser.py chromium-desktop,chromium-phone CASE...
RUSTC_WORKSPACE_WRAPPER=$PWD/tests/related-links/cov-rustc cargo test --locked --workspace --no-run --message-format json >"$out/bins.json"
SESSION_FIXTURE=... python3 -B .../rust.py --bins "$out/bins.json" --out "$out/rust" gate joined websocket --only '(NAME|NAME)$'
python3 -B .../links.py build --revision HEAD --functions ... --browser ... --rust ... --out fresh.json.gz
python3 -B .../links.py merge HEAD --fresh fresh.json.gz --out tests/related-links/recorded/HEAD.json.gz
```

`merge` keeps all other cases and moves their lines to the new head. New cases have no link before their first recording, name them yourself.

## What it cannot see

* Service workers and the page code of earlier releases have no counter. `facts` says which cases had a worker.
* The staged Pack runs as Wasm and JavaScript outside LLVM. Its sources reach every test that opens `SESSION_FIXTURE`.
* Code of a module outside functions (constants, tables) reaches the executed lines that name it. Types are left to the type check.
* Shell, Python, Nix, the worker of the main workspace and guest tests are not recorded. They appear as gaps.
* An executed line does not prove an assertion about it.
