# Offline cutover probes

Use only disposable guests and synthetic profiles. The VM has no network
card. Before running the probes the driver requires only loopback and no
outside route. The local HTTPS endpoint uses a fresh guest certificate.
It handles JSON and event streams, never forwards traffic and records only
the selected response mode. Each POST counts before a reply, including a
retry after a listener restart. The fixture does not contain a provider CLI.

The component probes open the protected name with a thread-local boolean
in the disposable Rust library test. It starts false, applies only to
`claude-code`, and stays false on other threads. The intake probe runs the
real session Pack with a synthetic catalog and no dispatch connection.
The standard guest server is built separately before instrumentation.
A parser check requires it to reject both a guest flag and the Claude kind.

## Reproduce

From a clean checkout in the pinned shell, use an empty private output
directory. The real-program fixture commit pinned in `build.sh` must be
available locally. Supply a private Nix file returning the same inputs as
the split execution guest (`pkgs`, `candidate`, `acpWorker`, `workerd`,
`pack`, `executor`, `packages.codex`). Use the accepted Machine copy,
release worker, staged session Pack, matching immutable executor and signed
package content. Supply no profile, credential or external URL.

```sh
bash next/tests/claude/build.sh "$out"
bash next/tests/claude/run.sh repeat "$out" "$inputs"
bash next/tests/claude/run.sh cut "$out" "$inputs"
bash next/tests/claude/run.sh signals "$out" "$inputs"
bash next/tests/claude/run.sh agent "$out" "$inputs"
```

Run each separately. The deliberate `repeat` break must fail with
`duplicate invocation`. The other scenarios fail on any unmet assertion.
Setup failures count as no evidence. The common checks run deliberately
broken controls first and require the exact failure from each. The
`cut` case uses two enrolled Machines in one guest, a release Codex worker
and a fake ACP program. It repeats the same invocation with a new transport
ID, cuts the code link before the answer reaches the service, then checks
the remote file, the call count, the local directories and the visible hold.

## The whole way

`whole/` runs one moved account from the frozen first service to daily
use, refusals and the way back. `cuts` stops each part during an answer.
It uses the opened installation, both real Machines, the release worker,
the transfer tool and a signed package made from the reviewed manifest.
Every program of the provider in it is a fake. What counts is the number
of requests at the local endpoint.

Supply the opened installation and a private Nix file with `pkgs`, `previous`
(an ordinary service package), `machine`, `worker` and `executor`.

```sh
bash next/tests/claude/whole/run.sh whole "$installation" "$inputs"
bash next/tests/claude/whole/run.sh cuts "$installation" "$inputs"
bash next/tests/claude/whole/run.sh crash "$installation" "$inputs"
bash next/tests/claude/whole/run.sh empty "$installation" "$inputs"
bash next/tests/claude/whole/run.sh shared "$installation" "$inputs"
bash next/tests/claude/whole/run.sh chain "$installation" "$inputs"
```

`chain` follows one press from the sender of the page to the program. At six
moments it kills or cuts one part, starts it again, opens a new page on the old
journal, sends the same bytes again and lets an hour pass. No cell may show two
hand-overs. `CELLS=accepted/service` runs a part of the table. `chain-control`
is its control: a page that repeats under a new number must turn it red.

`crash` kills the worker during its turn. The account stays closed after it,
because no Machine can prove how that worker ended. `empty` runs T14 alone. `shared` is its control.
It restores just the empty-stream retry flag and succeeds only when
the counter reports the duplicate request. The page cases `closed`, `claudeRetry`
and `moved` of `tests/session-choice/select.sh` cover phone and desktop. The
broken variants of the service rules run with
`next/crates/service/test-claude-open.sh --breaks`.
`just claude-guards` runs the service rules and then
`next/crates/service/tests/claude_safety_tests/run.sh`, the suite for "no message
reaches the program twice". That script names each of its tests, so add a new one there.

## The official program, counted

`official/` is a guest for the unaltered official CLI without an account. It
has no network card, no driver for one and no route, and it stops before any
program starts if one of these is not true. All names lead to a counter in the
guest, which writes a request down before it answers. The CLI is not part of
the build. `host.sh` packs it, read-only and without any file of a sign-in,
from the installed package on the one host that may hold it. `rehearse.sh`
runs the same guest with fakes: `none` must be all as expected, with and without
`STRICT=1`, and `repeat`, `chatty`, `linger`, `wakes`, `deaf` and `CONTROL=card`
must each be noticed.

```sh
nix build --impure -f next/tests/claude/official/build.nix --out-link bundle
bash next/tests/claude/official/rehearse.sh bundle "$node" "$out" none
```

## Evidence required for each case

| Case | Probe or remaining integration |
|---|---|
| T1 | `signals` checks account codes, unknown errors, plain updates and session refusal. Verify stored holds with the installed package. |
| T2 | `signals` checks crash reports. Also require refused start, snapshot and a crash before the acknowledgement. |
| T3 | Reconnect with a refusal pending and two queued items. Verify the hold precedes dispatch and preserves order. |
| T4 | The authority tests both account orders and restart. The joined multi-account route must also show no fallback. |
| T5 | The endpoint detects a duplicate across restarts. Sweep service, Machine, worker and line cuts with the installed provider. |
| T6 | The authority exercises pacing, crash brake and zero automatic budget. Repeat with the approved policy loaded. |
| T7 | Check signed freshness, vendor, address, placement and login generation. Exercise all missing or wrong bindings and portable login at Machine start. |
| T8 | `repeat` and `cut` cover operation identity, foreign session, wrong epoch, interrupted command, visible hold and no local execution. |
| T9 | Compare the launch to the frozen signed package, including environment, arguments and update settings. |
| T10 | Check eight absent command tags. `agent` requires person creation to work and agent creation to leave no registration or attempt. |
| T11 | Exercise the transfer with copied synthetic state, competing owners, the exclusive lock and adoption without another login. The guest exports the account, Machine and login that it adopts later. Nothing is recorded without the import. |
| T12 | Exercise both return paths with a hold and the previous release on the transferred state. |
| T13 | Omit each serialized account and session field independently. Check the strict state through the authority handover. |
| T14 | Empty reply, 429 and 529 fixtures are available. Only the official CLI in the isolated guest can prove request counts. |

A passing component probe covers only that component. The fakes in `whole/`
prove what this repository does around the provider, not how often the
official program itself asks. That last part of T9 and T14 needs the official
program in an isolated guest. Keep the release closed until it passes.
