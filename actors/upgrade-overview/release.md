# Releasing the upgrade overview

The first Controller release goes through the complete Rust and product gate,
independent review and owner approval. It installs the trusted executable,
fixed data descriptor and preflight, the sandboxed build script, and the
host policy reader. The default mode is `off`. Linux only.
The HTTP API cannot sign or switch a release.

## Request one release

The owner decides once whether to provision this key and enable this view.
The code ships disabled. Installing the two services, isolating their users,
pinning the host tools and rehearsing recovery are host work still required.

Request `review.start({purpose:"view_release",commit:"<full main tip>"})`.
The Controller fetches the pinned HTTPS remote, checks main and ancestry,
and gives an independent managed reviewer the approved and candidate
versions of both rules as data in a fresh read-only round. The caller
cannot set the prompt, reviewer, checkout or result. The Controller stores
the actual reviewer account, provider and preset alongside the result and
checks the digest of the document received by the worker. Independence
compares the reviewer’s provider family with the requesting session’s
provider family. It does not establish who wrote the code.

An agent can move main or make a new commit. Moving the tip invalidates a
pending build. A second commit with the same tree cannot buy a second
review. Cancellation, refusal, loss of the managed record or a crash after
reservation also leaves that tree unavailable. A changed tree can request
one new review. Even a comment edit changes the tree. An agent could
repeat such edits until a reviewer misses a defect. The new reviewer
receives no earlier findings. Passing on prior refusals for the same base
would require a bounded, redacted record safe to share across sessions.
Until then, monitor repeated refusals and stop signing if they suggest
repeated attempts to obtain approval. A push alone grants nothing.

On the signing machine the only request is 40 lowercase hex digits and EOF.
After approval, a member of the request group can run

```sh
printf %s "$commit" | socat -t 180 STDIO UNIX-CONNECT:/run/matrix-view-sign.sock > release.json
```

A refused or interrupted job may return no bytes. Only use a complete
release verified by the receiving operator. The signer checks the Controller
record for this purpose, commit and approved base, an independent provider,
an explicit complete approval and zero open high or critical findings.
It compares its own main tip, tree and host ref to that record before tests.
After testing and rebuilding, it checks the remote tip and local enable
setting again. The private journal assigns increasing numbers and records
the review, gate, digests and signed release before output. Never delete or roll
back the journal to retry a request. The Controller enforces one review per tree. The signer reserves by
commit and number. A crash after reservation may consume a number.

Every ordinary refusal emits one JSON line with a stage and fixed reason.
A valid request also gets a separate `refused-*` entry in the private
journal. These entries reserve nothing. An unsafe or unwritable journal
leaves only the line with `journal` set to `unavailable`. Invalid requests
and disabled jobs have no commit and leave no state file. Treat a killed
process, lost output or a refusal during signing or delivery as uncertain.
Inspect the reservation and signed receipt before recovery.

## Host prerequisites and service templates

Keep all policy files and parents root-owned without group or other write
access. Use separate unprivileged identities for Controller, relay, signer
and agents. **Do not enable this on a shared account.** Protect the managed
store, worker and review inputs from shell access. Host administrators or
anyone controlling these identities or the reviewer runtime are trusted.
Back up the Controller claims with its store. Disable signing after a loss
or restore until both journals have been reconciled.

On the Controller, `/etc/matrix/review-record.toml` sets `remote` (public
HTTPS URL), `approved_base` (fully gated host commit), `controller_uid`
and `reader_uid` (dedicated relay). Provision `/var/lib/matrix-reviews`
0700 and `/run/matrix-reviews` 0755 owned by the Controller. Start with
this file in place. The relay login permits only the signer's transport
identity and a forced command equivalent to
`socat -t 5 STDIO UNIX-CONNECT:/run/matrix-reviews/record.sock`, with no
shell access, forwarding, startup scripts or terminal. The socket checks
the kernel peer UID. This returns only approval metadata for one ID.
Agents have neither that identity nor write access to the records.

On the signer, `/etc/matrix/view-reader.ssh` pins the `review-reader`
destination, relay user, dedicated identity file and root-controlled
known-hosts file. Disable password and interactive authentication.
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
