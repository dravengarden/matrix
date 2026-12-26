# Releasing the upgrade overview

**Keep signing disabled and the view off until rollout is authorized.**
The Controller and signer run on the same host. These checks guard against
mistakes. They cannot protect against a malicious agent with shell access.
The shared login has passwordless sudo. An agent can write the rules, get
both reviews and request a signature. With sudo it can reset the review
budget, sign and switch rules without a person. A person and an agent use
the same login, so these records cannot distinguish them. A privileged
shell can also change the journal, replace programs or obtain the key.
Only the `view-release mode` command records changes to the serving mode.
Anyone with write access can change serving or signing without a mode
record by editing `upgrade-view.toml`, `view-signer.toml` or the
`view-signing-enabled` marker by hand.

## Two reviews of one tree

The dark Controller path accepts
`review.start({purpose:"view_release",commit:"<full main tip>"})`.
It fetches the pinned remote itself and checks main and ancestry. Each
operation starts one fresh read-only call. A second operation for that
commit can take the second slot only after the first approval. Automatic
selection excludes the first model vendor for that slot. A missing vendor,
missing answer, reused call, changed document or refusal blocks signing.

Only the dedicated action sets the persisted release marker. An ordinary
`release_commit` label has no release meaning. The Controller filters the
pinned presets by model vendor, then checks the dispatched model against
that preset and records both model and vendor. Claude through either
adapter counts as Anthropic. Unknown models cannot qualify. The signer
rechecks both models and requires different vendors. For any one
writer at least one reviewer is independent. Git attribution and the
requesting session cannot establish authorship. Both calls use the same
fixed prompt and document digest. They receive both versions of the rules
and up to 20 most recent refusals as untrusted data. For every earlier
finding except exact `low` or `medium` each reviewer must answer its `finding_id` once
with `solved` or `not present`. Missing, duplicate and `open` answers
refuse, as do new high or critical findings.

Each tree has one claim per slot, across commit aliases and restarts.
Changing even a comment creates another tree but never clears the view's
budget. Three refused verdicts block further starts. A separate five-start
limit counts pending and lost calls, including interrupted starts. A confirmed
admission refusal or a terminal call without text settles as lost. Missing
calls and unpublished claims remain pending until recovery or operator reset.
Before resetting, stop admission and confirm outstanding reviewers have ended.
The reset settles remaining starts as lost and starts a fresh counting period.
The signer waits for all pending calls. Cut or malformed answers become
refusals with the available text presented as a finding requiring an answer. Durable issuance authorization begins a new counting
period. The reset records the time, effective UID, login UID when available
and reason. The root operator runs `"$controller" view-review-reset "why the calls were abandoned"`
after stopping new reviews and confirming all earlier calls have ended. The
command requires the existing Controller journal, records the reason and
preserves Controller ownership. It never starts a review or erases findings.
A reset invalidates existing approvals. Use a new tree for the next review.
Neither a reset nor a release reopens a used tree.
All refusal text remains in the journal, even beyond the last 20. If the
review document would be too large the review stops without truncation.

## Signing procedure

On the signing machine the only request is 40 lowercase hex digits and EOF.
After approval, a member of the request group can run

```sh
printf %s "$commit" | socat -t 180 STDIO UNIX-CONNECT:/run/matrix-view-sign.sock > release.json
```

A refused or interrupted job may return no bytes. Only use a complete
release verified by the receiving operator. The signer checks both Controller
approvals, model vendors, distinct call IDs, prompt and document
digests, findings, commit, tree and approved base. It checks the journal
again under lock before issuing the release.
It compares its own main tip, tree and host ref to the approvals before tests.
After testing and rebuilding, it checks the remote tip and local enable
setting again. The private journal assigns increasing numbers and records
the review, gate, digests and signed release before output. Never delete or roll
back the journal to retry a request. Review claims protect both slots of a tree.
The signer reserves by commit and number. A crash after reservation may consume a number.

The signer opens a durable attempt in its private directory before reading
settings or input. Disabled, malformed and refused requests have an outcome
with a fixed stage and reason. These records reserve nothing. If the audit
directory cannot be trusted or written, the operation fails before signing.
An intent without an outcome, a lost response or failure during signing or
delivery needs manual reconciliation with the reservations and signed receipt.

## Host prerequisites and service templates

Keep policy files and parents root-owned without group or other write
access. Protect the review store, worker and review inputs. Preserve the journal and disable signing after
any loss or restore until the records are reconciled.

The Controller experiment uses `/etc/matrix/review-record.toml` with the
public HTTPS `remote`, fully gated `approved_base`, `controller_uid` and
`reader_uid`. Its private claims belong in `/var/lib/matrix-reviews`.
Set `reader_uid` to the distinct signer UID. The Controller owns both
`/var/lib/matrix-reviews` (0700) and `/run/matrix-reviews` (0755).
The protected `/run/matrix-reviews/record.sock` checks the peer UID.
The signer checks the socket owner and parent before connecting.
The Controller reconciles unfinished calls, checks both stored records and
sends the complete approval pair. The signer checks the pair independently.
It releases the lock during build, then asks again and compares under lock.
The signer reserves a number and chooses a fresh issuance ID. It submits
the number and a digest binding the public key, signature type and exact
claims including that ID. Within the five-second handover the Controller
checks the pair under the journal lock and durably records the digest,
commit, number and call IDs before acknowledging. Only then can the signer
sign or save a signed receipt. A disconnect can consume the authorization
without producing a release. Inspect both journals before proceeding.
Init and forward switch require the exact Controller record. Older
number-only records do not qualify. Keep this journal across upgrades.
The signer never writes the Controller journal directly.

`/etc/matrix/view-signer.toml` sets the same `approved_base`, the dedicated
`signer_uid` and `enabled = false`. The host must apply the following as
one switch. Keep the socket stopped, the encrypted credential absent and
`/etc/matrix/view-signing-enabled` absent while disabled.

- Only when enabling, install the encrypted credential, set `enabled = true`,
  create the root-owned marker in the protected directory last, then start
  the socket. Both units check the marker before service credentials load.
- To disable, remove the marker first, stop the socket, set `enabled = false`
  and stop any active instances before withdrawing the credential. The
  binary rechecks the policy after the build. Editing TOML alone cannot
  stop systemd from decrypting a credential while the marker remains.
- While enabled, systemd prepares credentials before the binary can check
  input, including malformed requests. The binary only opens the seed
  after review and both sandboxes succeed. Never put a seed in Git, an
  argument or an environment variable.

Install the following as `matrix-view-sign.socket` and
`matrix-view-sign@.service` with the host's protected paths and identities.

```ini
[Unit]
ConditionPathExists=/etc/matrix/view-signing-enabled
ConditionPathExists=/etc/matrix/view-signer.toml

[Socket]
ListenStream=/run/matrix-view-sign.sock
Accept=yes
SocketMode=0660
SocketGroup=view-request
MaxConnections=1

[Install]
WantedBy=sockets.target
```

```ini
[Unit]
ConditionPathExists=/etc/matrix/view-signing-enabled
ConditionPathExists=/etc/matrix/view-signer.toml

[Service]
User=view-signer
Group=view-signer
StateDirectory=matrix-view-signer
StateDirectoryMode=0700
LoadCredentialEncrypted=view-seed:/etc/credstore.encrypted/view-seed
EnvironmentFile=/etc/matrix/view-tools
ExecStart=/opt/matrix-views/bin/controller view-release sign
StandardInput=socket
StandardOutput=socket
StandardError=journal
RuntimeMaxSec=150
UMask=0077
LimitCORE=0
PrivateTmp=yes
ProtectSystem=strict
ProtectHome=yes
NoNewPrivileges=yes
```

Set `controller` to the same installed binary for operator commands.
Pin PATH, NIX_LD, SSL_CERT_FILE and TMPDIR in the tools file. Use a private
`/var/lib/matrix-view-signer/source` clone of the same HTTPS origin with
`refs/matrix/view-host` pinned to the approved host. Preinstall actor tools
there at that revision before provisioning secrets. Both sandboxes use
only the reviewed archive, pinned dependencies, tool store and scratch
space, with separate process and network namespaces. They cannot see
service credentials or SSH files.

The embedded script permits only regular, unchanged-mode edits to
`actors/upgrade-overview/rules.ts` and `plugins.ts`. An identical tree can
supply a baseline. It runs `just check-actors actors/upgrade-overview`,
including typecheck, typed lint, Rust comparison cases, generation check,
health and replay. A second sandbox rebuilds without importing the worker.
The signer checks the gate receipt against the exact rebuilt bytes and
signs the issuance ID, component, contract digest, artifact digest, number, full commit and both review call IDs.

**Why the Rust gate can be reused.** These two source files are outside the
Controller build inputs. The host, its sandbox, the query and user checks,
the descriptor, generated readers, test cases, preflight and ceilings are
unchanged. The worker only gets scoped facts and can return a bounded answer.
It has no bindings, effects, state or outbound network. Rust compares the complete rows against its built-in projection from
the same snapshot. Display order can change within each collection.
Changing evidence, moving a row to another parent, omitting or duplicating
rows or changing handoff targets causes a visible fallback. Any other tree change,
including a test, manifest, dependency, generated file, worker, second view,
Rust, web UI, host policy or tool change, leaves this route. Run the full
gate and install the reviewed host before advancing its protected ref.
Never move that ref just to get a change through.

## Switch or return

Both Controller and operator read view settings from `/etc/matrix/upgrade-view.toml`.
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
file by atomic rename. An absent file or an inaccessible parent keeps Rust
active. If a visible file fails the trust or contents check, the dashboard
shows the built-in overview with a warning. Use a separate unprivileged
Controller with only read, traversal and worker execution access. It rejects
writable paths.
The root operator creates `home/` (0755) and atomically publishes its
public records (0644). Protect durable storage from restoring old records.

After provisioning, use the root command for every serving mode change.
The command replaces the TOML atomically,
preserving the settings but dropping comments. It records the old and new
modes, time, effective UID, login UID when available and reason in the
release directory before replacement, then records the outcome. If the
intent cannot be written, shadow and serve are refused. Off still proceeds
and reports the audit failure on stderr. Check the file if an outcome is
missing.

```sh
"$controller" view-release mode shadow "compare signed answers"
"$controller" view-release mode serve "comparison passed"
"$controller" view-release mode off "return to Rust"
```

### Provisioning still required on the host

The group-writable Nix store parent fails the path checks. At installation,
root must copy the pinned workerd and bubblewrap executables into
`/opt/matrix-views/bin/` as `workerd` and `bwrap` (0555, no setuid).
Copy the pinned public CA bundle from the build's cacert package into
`/opt/matrix-views/ca-bundle.crt` as a root-owned regular file (0444).
Workerd requires it at startup even on loopback. The checker receives this
single file read-only at `/etc/ssl/certs/ca-certificates.crt`.
Resolve input links first. Stage and verify the bytes against the reviewed
release before publishing them. Populate `/opt/matrix-views/runtime/` with
only the Controller and worker runtime libraries and loaders at their Nix
store relative paths. Keep the tree root-owned and read-only to others.
Never put state, policies or credentials there. Keep the matching copies
for rollback. Test both execution and rollback before enabling the view.

Run the commands below separately as root. The operator keeps the journal
lock. It drops to UID and GID 65534 before launching bubblewrap and sends
only the verified module and memory limit over a pipe. The checker sees a
read-only runtime, checker and worker, private temporary space and private
loopback for the health and sample requests. No host network, state or key
directory is mounted. The checker refuses UID 0. If isolation or preflight
fails, publication fails. Never fall back to a direct worker launch.

```sh
"$controller" view-release init 0 "establish baseline" < baseline.json
"$controller" view-release status
"$controller" view-release switch 1 "publish reviewed rules" < release-42.json
"$controller" view-release rollback 2 "restore previous rules"
```

Each selection write requires the expected generation and a nonempty reason. After
preflight, init and switch compare the signed commit with the current main
tip of the HTTPS remote pinned in `review-record.toml`. A mismatch or a failed
lookup refuses publication. Rollback and baseline work offline. They select
only earlier signed bytes already retained in this Home and recheck the
current key, contract, floor, limits and preflight.

The release directory retains immutable `attempt-<id>.intent`, `.candidate`
and `.outcome` files. Intent precedes processing. A verified candidate
includes the signed artifact, both review calls and the previous selection.
The outcome includes timestamps, effective UID, login UID when available,
reason and result. A refusal before verification may have no candidate.
If the outcome is missing or uncertain, check selection before proceeding.
Keep these records through rollback. The API and dashboard identify the
release number and full commit from the same snapshot as the answer.
Off preserves the original response and page without attribution.
Shadow identifies the built-in Rust rules. Agent diagnostics and automation
always use the original built-in projection, even during serve. Inventory
collection is part of the cache key for both stored and in-flight reads.

 The examples assume a new Home. `baseline` in place of `rollback`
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

**First run the mode command with `off` and verify Rust answers before
rolling back the Controller.** Restore the previous host and its matching
directory and floor while off. Verify status and an authenticated shadow
comparison before resuming service. Never restore a revoked pin or a
disallowed version. Keep Rust active if the old pair is unsafe. Before
retiring Rust, retain and test a signed rollback version compatible with
the new contract in its own Home, and rehearse returning to the previous
host with its signed version. Both returns must work without Rust.

## First cutover

1. Leave the Rust reader, scope, redaction, admission and cursor authority in
   place. Under the one-time authorization use the mode command with `shadow`. Signed-in
   dashboard requests see Rust while a bounded background comparison runs
   on the same cached fleet, history page, offers, unresolved rows and fences.
   The admin-cookie path stays in Rust.
2. For at least three days compare counts of `match`, `different`, `busy`
   and `unavailable` in the Controller's `upgrade overview comparison` log.
   Cover both the full dashboard and compact requests, paged operations,
   lifecycle changes and a signed switch. Investigate every mismatch and
   unavailable sample. Do not count skipped requests as matches. Start the
   observation period again after a change. Never log user facts or answers.
3. Once comparison passes under that authorization, set the mode to `serve`.
   With both slots occupied, another reader gets HTTP 429 and
   `Retry-After: 2`. The dashboard shows **Busy · press Refresh** and keeps
   any previous snapshot visible. If the worker, policy or answer fails,
   the dashboard shows the built-in projection with a visible warning.
   Use Refresh after recovery or return to off. If Rust cannot read or
   project the underlying facts either, the request can still fail.
4. Retain the built-in projection for Agent diagnostics, fallback and
   evidence checks. Treat Signals as a separate release decision.
