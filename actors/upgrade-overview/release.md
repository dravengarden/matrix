# Releasing the upgrade overview

The first Controller release goes through the complete Rust and product gate,
independent review and owner approval. It installs the trusted executable,
fixed data descriptor and preflight, the sandboxed build script, and the
host policy reader. The default mode is `off`. Linux only.
No agent or HTTP method can issue a release or change these settings.

## Build one signed release

The command exists. The dedicated signing unit and its access controls
still need to be built and tested before provisioning a credential.

The operator verifies review and records the approved full 40-character
commit ID as `approved_commit`. Only the operator may submit that ID to
the dedicated signer service. The signer checks that exact ID against
main before and after the build. It cannot verify who reviewed the code.

Run this as the signer service, with the next unused positive
release number and a private 64-byte seed stream on standard input.
Only the service manager supplies that stream. Never put a key in the
checkout, environment or argument list. Save standard error in the release
log. Transfer standard output only on success.

```sh
"$controller" view-release build 42 "$approved_commit" > release-42.json
```

Set `controller` to the installed, fully gated Controller binary in its pinned Nix environment. The
service owns a dedicated clone, authenticated origin, tool paths, scratch
space and a protected local ref `refs/matrix/view-host` at the approved full
host revision on main. Provision the pinned actor dependencies once with
`just check-actors actors/upgrade-overview` at that trusted revision before
supplying any credential. Run one signer job at a time. Keep replacement
refs, user Git configuration and local hooks out of this account. The service
fetches main itself. A caller cannot supply the tree, ref or artifact.
Main can move without review. Never derive the approval from its current tip.

The embedded script fetches main and checks ancestry and the entire tree
difference from the approved host. It accepts only regular, unchanged-mode
edits to `actors/upgrade-overview/rules.ts` and `plugins.ts`. An identical
tree can supply a baseline. A sandbox with no network, key, writable source
or inherited environment runs `just check-actors actors/upgrade-overview`.
This includes typecheck, typed lint, Rust comparison cases, generation check,
the Pack gate, health and replay. An independent clean sandbox builds the
same commit again without importing the worker. The signer checks the main
tip, gate receipt, descriptor and exact rebuilt bytes. It signs the component,
contract digest, artifact digest and number. Preserve the build receipt
with the reviewed commit and artifact.

On a local test origin with warm dependencies the isolated checks and
independent rebuild took 2.026 seconds. A separate test with a throwaway
key took 1.54 ms on the final focused run to sign and verify a sample. These measurements exclude
production network latency. Use the build receipt's `elapsed_ms` for the
whole command on the signing service.

**Why the Rust gate can be reused.** These two source files are outside the
Controller build inputs. The host, its sandbox, the query and user checks,
the descriptor, generated readers, test cases, preflight and ceilings are
unchanged. The worker only gets scoped facts and can return a bounded answer.
It has no bindings, effects, state or outbound network. A bad rule can still
misreport evidence, so comparison and review matter. Any other tree change,
including a test, manifest, dependency, generated file, worker, second view,
Rust, web UI, host policy or tool change, leaves this route. Run the full
gate and install the reviewed host before advancing its protected ref.
Never move that ref just to get a change through.

## Switch or return

Both Controller and operator read **only** `/etc/matrix/upgrade-view.toml`.
There are no Service settings for this. Example host file:

```toml
mode = "off"
public_key = "/etc/matrix/overview.pub"
release_dir = "/var/lib/matrix-views/overview-v1"
workerd = "/opt/matrix-views/bin/workerd"
floor = 1
```

Supply an existing release directory, raw hybrid public key and executable.
Use real, absolute paths. Root must own the file, inputs, journal and all
parent directories. No links or group/other writes. Publish the complete
file by atomic rename. An absent file keeps Rust active. An invalid file
refuses product reads. Use a separate unprivileged Controller with only
read, traversal and worker execution access. It rejects writable paths.
The root operator creates `home/` (0755) and atomically publishes its
public records (0644). Protect durable storage from restoring old records.

Run these commands separately as root. Preflight starts the configured
worker under the command's identity. Protect the executable and review
its isolation before any live use.

```sh
"$controller" view-release init 0 < baseline.json
"$controller" view-release status
"$controller" view-release switch 1 < release-42.json
"$controller" view-release rollback 2
```

Each write needs the current selection generation from the previous JSON
receipt. The examples assume a new Home. `baseline` in place of `rollback`
selects the initial version. After a lost response inspect `status` and match
generation, number and artifact before another write. The receipt describes
the durable selection and fixed-sample preflight. Check an actual overview
read as well. An in-flight read can finish on the old selection. The next
read verifies the selected artifact without a Controller restart.

If status reports `preflight` as `unavailable`, retain the generation and
`highest` release number. A broken worker need not start before rollback.
If a higher minimum version disqualifies the selection,
switch forward to an admitted release above `highest`. Never reset the
journal to reuse a number. A rollback must still pass current policy and
preflight.

## Changing contracts or rolling back the Controller

Use a fresh release directory for each new contract or key. Initialize it
with a signed baseline under the matching host, above the old high water.
Keep the previous host, its directory, public pin, floor and receipts
intact. Rehearse the return before switching. A new contract in the old
directory would leave the old Controller without a usable signed release.

**First set `mode = "off"` and verify Rust answers before
rolling back the Controller.** Restore the previous host and its matching
directory and floor while off. Verify status and an authenticated shadow
comparison before resuming service. Never restore a revoked pin or a
disallowed version. Keep Rust active if the old pair is unsafe. Before
retiring Rust, retain and test a signed rollback version compatible with
the new contract in its own Home, and rehearse returning to the previous
host with its signed version. Both returns must work without Rust.

## First cutover

1. Leave the Rust reader, scope, redaction, admission and cursor authority in
   place. After approval set `mode = "shadow"`. Signed-in
   product requests see Rust while a bounded background comparison runs
   on the same cached fleet, history page, offers, unresolved rows and fences.
   The admin-cookie path stays in Rust.
2. For at least three days compare counts of `match`, `different`, `busy`
   and `unavailable` in the Controller's `upgrade overview comparison` log.
   Cover both the full dashboard and compact requests, paged operations,
   lifecycle changes and a signed switch. Investigate every mismatch and
   unavailable sample. Do not count skipped requests as matches. Start the
   observation period again after a change. Never log user facts or answers.
3. After acceptance and the owner's go-ahead set the mode to `serve`.
   With both slots occupied, another reader gets HTTP 429 and
   `Retry-After: 2`. The dashboard shows **Busy · retry in 2s** and keeps
   any previous snapshot visible. A failed view returns HTTP 503 with no stored response. The dashboard
   clears previous evidence and shows **Could not read upgrade evidence**
   with **Upgrade evidence unavailable (HTTP 503).** Use Refresh after
   recovery. Roll back the selection or set the mode to `off` to use Rust.
4. Only after the live switch is proven, retire the old projection in a
   separate reviewed Rust commit. Preserve scope, redaction and authoritative
   facts. Account for the remaining admin caller before removing Rust.
   Treat Signals as a separate release decision.
