# Rust checks in the composed checkout

In the pinned shell, from next/ after `just setup`, use
`python3 -B tools/native.py desk HEAD` for edits, or replace HEAD with
the composed base. Landing uses overlay/related, which calls `related`.

Every cargo command in next/ compiles with Cranelift and links with Wild, from
.cargo/config.toml. The pinned shell holds both. LLVM builds what goes live
(the Nix packages do not read that file), and the release gate runs behind
`tools/with-llvm CMD...`, which gives cargo the flags of before. What differs:

- A package that Cranelift does not serve is listed there with its reason. To
  find one, run `strings` on a test program: a missing instruction is the text
  "is not yet supported", and reaching it aborts.
- It does not unwind. After a panic no destructor runs and nothing catches it,
  so a panic in a task ends its test program instead of the task. The tests
  about a caught panic are named in .config/nextest.toml. Only the release
  gate runs them.
- The two kinds share no build: profile and flags are part of every name that
  Cargo and sccache use, and the warm build holds Cranelift only.

A one-line edit of service-core spends 0.2 s of 5 s on code generation. The
rest is expansion (1 s), loading and saving the incremental state, and linking
(0.5 s). In an empty target service-core takes 20 s, because one thread
translates all of it. Only a smaller crate makes either faster.

Tests of the service are chosen by area. areas.toml says which files belong to
an area and which tests start the whole service for it. Those run only for a
name: `python3 -B tools/native.py desk HEAD calls`.

| Change | Tests |
| --- | --- |
| Files of areas, desk | quick tests of their modules, tests through the service of the areas named |
| Files of areas, landing | all quick tests, the fixed set, and the recorded answers if skills or control changed |
| A file without an area, a crate below the service | all quick tests it reaches, the fixed set |
| Release candidate | everything, by release/tests.sh alone |

The fixed set holds at most 40 tests, for what only the whole service can show.
A new one needs an old one to go. More than 60 tests through the service are
refused outside a release; the run prints how many it chose. What needs its own
harness or the installed release stands in staged-filter and never runs here. Tests listed as late wait 12 s and longer and
run only at a release. `staged` and `full` are the full regression: they are
refused unless NEXT_CANDIDATE names the commit and the release holds its lock.
A direct nextest run of more than 200 such tests is refused by the tests.

service-core only shrinks. Its number of lines stands in areas.toml. Formatting
and all-target Clippy cover the changed crates.

Manifest removal or changes to the shared build inputs select the workspace.

Only a clean related Rust run can save a success in the user cache. Its key
uses the entire Git tree, selection, compiler, nextest and build settings.
Even on a hit the source checks run. Staged tests depend on the previous
installation and always run. Use tools/test-source-checks only in a disposable
checkout, alone, because it adds a temporary crate and restores Cargo.lock.

On Hawk, read one UTC day with
`vela query --file "$STORE/$(date -u +%F).ndjson" --json`, where `STORE` is the
directory of that name in `next/tools/build_log.py`.
The writer appends privately in a detached child and prunes files older than
90 days on subsequent writes. Missing history never authorizes reuse.
Each row covers one native invocation. seconds is wall time, feedback_s ends
at test completion, compiled_s sums Cargo unit times including Clippy,
test_s sums parallel test durations by package, and cache counts come from
the invocation's private sccache servers. Missing measurements stay absent
or null. For the three service packages, case_ms maps the first 24 hex digits of
SHA-256 of the nextest binary ID, one space and the Rust test name to
milliseconds. Sum each key across rows to rank daily costs. Match keys
against the corresponding nextest list locally. A null tree identifies a dirty checkout. No test text is retained.

build_s ends when the test binaries are ready, cpu_s counts all child
processes, peak_gib is the largest single process, scratch says where the
tests kept their files.

Tests keep their files in /dev/shm/next-tests, one directory per run,
removed with it. A run holds a lock on its directory, and every run first
removes those that nobody holds. With less than 12 GiB of free memory, or with
NEXT_TESTS_PLAIN=1, the files stay on disk.

Do not raise the number of staged tests at a time to shorten a release. They
wait on protocol times (2250 test seconds use 500 CPU seconds), so 64 at a
time once took 47 s instead of 96 s, but four of five runs went red on
deadlines while other sessions compiled.

The facade keeps the service binary and integration targets. The former
service library tests retain their Rust names in service-core (including
transaction owners and source readers) or service-mcp (the gateway).
Select both libraries together even when only the gateway changes.

## Every worktree starts warm

In the pinned shell, from next/, tools/native.py and `tools/bin/cargo test -p X`
(instead of `cargo`; also clippy, build, nextest) start warm. They give the
worktree a reflink copy of the build of main (`next/target/warm`, one second,
no space until something changes) and runs Cargo with the worktree mounted at
one fixed path. So an unchanged crate is never built again. After a landing
`tools/warm.py keep` makes the next build of main, in the background. Without
one, or with a broken one, Cargo builds as usual. After a merge of
main the next command takes the newer one. tools/warm.py says why it works.

- The build goes with its worktree. A worktree that wrote more than 15 GB, or
  the oldest ones while all together wrote more than 60 GB, start again from
  the build of main. Nobody has to clean. `python3 -B tools/warm.py show` tells
  the sizes.
- Paths in messages begin with the mount path. A finished program stands in
  next/target/debug as before. A test program runs only through cargo, because
  it knows its helpers by the mount path.
- In the mount files of root belong to nobody: an ordinary user can map only
  itself. The service trusts a Machine floor only from a file of root, so the
  tests with a floor run outside, one by one, by `tools/outside`. Nextest calls
  it for the tests named in .config/nextest.toml. A new one that is missing
  there fails with a sentence that says so. `cargo test` has no such way.
- CARGO_TARGET_DIR, --target-dir, --manifest-path and tools/with-llvm go past
  all this.
- .cargo/config.toml gives a dependency the features of the whole workspace,
  whatever packages are named. A crate that forgets to ask for a feature is
  therefore noticed by the release build, not here. It names that crate.
