# Releasing the upgrade overview

**Do not enable this on either current host.** On both the Controller
machine and the proposed build machine the agent login has passwordless
sudo. Separate service users cannot protect the key, review records, host
policy, executable or the page served there. The code may merge disabled.
Keep the socket stopped, the key absent and the view off.

The owner still has to choose an isolated host. No host selection, direct
signer-managed reviewer calls or provisioning are implemented. The signer
requires its own trusted local review journal. It cannot use the Controller
relay. There is deliberately no production path to populate that journal
yet. Do not copy it from an agent-accessible machine. All operational
examples below describe prerequisites for a future approved installation.

## Two reviews of one tree

The dark Controller path accepts
`review.start({purpose:"view_release",commit:"<full main tip>"})`.
It fetches the pinned remote itself and checks main and ancestry. Each
operation starts one fresh read-only call. A second operation for that
commit can take the second slot only after the first approval. Automatic
selection excludes the first family for that slot. A missing family,
missing answer, reused call, changed document or refusal blocks signing.

The two approvals must have different provider families. For any one
writer at least one reviewer is independent. Git attribution and the
requesting session cannot establish authorship. Both calls use the same
fixed prompt and document digest. They receive both versions of the rules
and up to 20 most recent refusals as untrusted data. For every earlier
high or critical finding each reviewer must answer its `finding_id` once
with `solved` or `not present`. Missing, duplicate and `open` answers
refuse, as do new high or critical findings.

Each tree has one claim per slot, across commit aliases and restarts.
Changing even a comment creates another tree but never clears the view's
budget. Three refused verdicts block further starts. A separate five-start
limit counts unresolved calls, including interrupted starts. A completed
verdict releases its start slot. A signed release begins a new counting
period. Once blocked, only a trusted person can reset the budget. The
journal exposes an operator-only reset with a reason and no agent or relay
route. Neither boundary erases earlier findings or reopens a used tree.
All refusal text remains in the journal, even beyond the last 20. If the
review document would be too large the review stops without truncation.

## Future signing procedure

On the signing machine the only request is 40 lowercase hex digits and EOF.
After approval, a member of the request group can run

```sh
printf %s "$commit" | socat -t 180 STDIO UNIX-CONNECT:/run/matrix-view-sign.sock > release.json
```

A refused or interrupted job may return no bytes. Only use a complete
release verified by the receiving operator. The signer checks both local
approvals, provider families, distinct call IDs, prompt and document
digests, findings, commit, tree and approved base. It checks the journal
again under lock before issuing the release.
It compares its own main tip, tree and host ref to the approvals before tests.
After testing and rebuilding, it checks the remote tip and local enable
setting again. The private journal assigns increasing numbers and records
the review, gate, digests and signed release before output. Never delete or roll
back the journal to retry a request. Review claims protect both slots of a tree.
The signer reserves by commit and number. A crash after reservation may consume a number.

Every ordinary refusal emits one JSON line with a stage and fixed reason.
A valid request also gets a separate `refused-*` entry in the private
journal. These entries reserve nothing. An unsafe or unwritable journal
leaves only the line with `journal` set to `unavailable`. Invalid requests
and disabled jobs have no commit and leave no state file. Treat a killed
process, lost output or a refusal during signing or delivery as uncertain.
Inspect the reservation and signed receipt before recovery.

## Host prerequisites and service templates

Keep policy files and parents root-owned without group or other write
access. The signing host must be outside agent control, including logins,
administration, recovery and hosting credentials. Protect the review store,
worker and review inputs. Preserve the journal and disable signing after
any loss or restore until the records are reconciled.

The Controller experiment uses `/etc/matrix/review-record.toml` with the
public HTTPS `remote`, fully gated `approved_base`, `controller_uid` and
`reader_uid`. Its private claims belong in `/var/lib/matrix-reviews`.
The existing read-only socket has no role in signing. Keep it off.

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
signs the component, contract digest, artifact digest and number.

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
remote = "https://example.invalid/project.git"
```

Supply an existing release directory, raw hybrid public key and executable.
Use real, absolute paths. Root must own the file, inputs, journal and all
parent directories. No links or group/other writes. Publish the complete
file by atomic rename. An absent file or an inaccessible parent keeps Rust
active. A visible file that fails the trust or contents check refuses
product reads. Use a separate unprivileged Controller with only
read, traversal and worker execution access. It rejects writable paths.
The root operator creates `home/` (0755) and atomically publishes its
public records (0644). Protect durable storage from restoring old records.

### Provisioning still required on the host

The group-writable Nix store parent fails the path checks. At installation,
root must copy the pinned workerd and bubblewrap executables into
`/opt/matrix-views/bin/` as `workerd` and `bwrap` (0555, no setuid).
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
"$controller" view-release init 0 < baseline.json
"$controller" view-release status
"$controller" view-release switch 1 < release-42.json
"$controller" view-release rollback 2
```

The signed claims bind the full commit and both review call IDs to the
component, contract, release number and artifact digest. Older unsigned
provenance is inadmissible. For init and forward switch, pin the project's
public HTTPS remote in the host file. Provide trusted Git, CA certificates
and timeout in the operator environment. After preflight the operator
fetches main into a fresh bare repository. The signed commit must be the
tip or an ancestor. An unavailable remote blocks advancement. A later
rewrite cannot change the signed bytes. Rollback and baseline need no
network access.

Keep `history/` beside `home/`. Each verified write attempt has a durable
intent before publication and a separate outcome with the same attempt ID.
Each entry records time, action, generation, number, commit, artifact,
review calls and reason. Early refusals leave unverified fields null.
Inspect selection after an unmatched intent or uncertain outcome. Never
replay blindly. The operator also sends a structured line to the system
journal with stderr as backup. If the directory is unsafe or unavailable,
only the log can record the refusal. Preserve history across upgrades.

The Controller logs observed changes in mode, public key digest and floor.
After wire validation Rust checks handoff references against the scoped
facts, including cursor and component slots, and accepts only its known
next hint. Served answers carry Rust-supplied `rules` metadata from that
selection. The page shows release number, full commit and age at refresh.
Shadow comparisons exclude that metadata and still display Rust.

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
   place. Under the one-time authorization set `mode = "shadow"`. Signed-in
   product requests see Rust while a bounded background comparison runs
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
   any previous snapshot visible. A failed view returns HTTP 503 with no stored response. The dashboard
   clears previous evidence and shows **Could not read upgrade evidence**
   with **Upgrade evidence unavailable (HTTP 503).** Use Refresh after
   recovery. Roll back the selection or set the mode to `off` to use Rust.
4. Only after the live switch is proven, retire the old projection in a
   separate reviewed Rust commit. Preserve scope, redaction and authoritative
   facts. Account for the remaining admin caller before removing Rust.
   Treat Signals as a separate release decision.
