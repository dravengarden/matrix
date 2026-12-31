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
`vela query --file /srv/storage/fast0/agent/builds/next/$(date -u +%F).ndjson --json`.
The writer appends privately in a detached child and prunes files older than
90 days on subsequent writes. Missing history never authorizes reuse.
Each row covers one native invocation. seconds is wall time, feedback_s ends
at test completion, compiled_s sums Cargo unit times including Clippy,
test_s sums parallel test durations by package, and cache counts come from
the invocation's private sccache servers. Missing measurements stay absent
or null. A null tree identifies a dirty checkout. No test text is retained.

Desk edits confined to existing host Rust files select host units, browser
assembly and service integration binaries. MCP-only edits select MCP units,
top-level host tests, call types and joined tests. Both retain the three
source readers and the tag check. Changes to shared definitions, schema,
features or file layout and mixed host edits fall back to the package graph.
These filters do not run staged Pack tests or replace reverse dependencies
at landing. Formatting and Clippy still cover whole selected crates.
