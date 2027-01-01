# Rust checks in the composed checkout

In the pinned shell, from next/ after `just setup`, use
`python3 -B tools/native.py desk HEAD` for edits, or replace HEAD with
the composed base. This runs the three source checks, tests of the changed
packages, formatting and all-target Clippy. A service source edit gets the
library suite first. Landing and release use overlay/related, which adds
integration tests and all reverse dependencies. Manifest removal or changes
to the shared build inputs select the workspace. A staged release also runs
all ignored tests except the separate harnesses listed in tools/staged-filter.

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

Desk edits confined to host Rust files use both service libraries. Ordinary
edits select host units and browser assembly. MCP-only edits select MCP units
and top-level host tests. Each group and the three source readers must match.
Shared definitions, schema, feature changes and new files use the whole
library. Mixed edits retain package selection. The tag check always runs.
Landing includes integration programs and reverse dependencies. Formatting
and Clippy still cover whole selected crates.

The facade keeps the service binary and integration targets. The former
service library tests retain their Rust names in service-core (including
transaction owners and source readers) or service-mcp (the gateway).
Select both libraries together even when only the gateway changes.

On Hawk, fresh worktrees share one private incremental target for related.
A checkout with local Cargo timings keeps its own warm build. Explicit
target overrides also keep their local behavior.
A nonblocking lock gives concurrent callers their normal local build instead.
A mount namespace gives Cargo a fixed workspace path. Read-only copies of
next and the shared config crate retain times only for identical files.
The slot excludes target and node_modules, binding the caller's installed
modules separately. File additions, removals, manifest changes, backwards
timestamps on new writes and unfinished checks discard the build before
reuse. Inputs are checked again on completion. A target over 12 GiB is
removed after the run. Desk, staged and full keep their local paths.
