# Matrix service installation

Before releasing a page, fetch `origin/main` in the full checkout and run
`nix develop -c just -f next/justfile release-gate /absolute/fresh/directory`
from the repository root. Keep the sorted comparison and pictures with the
release evidence. Any difference outside central action dimming blocks
release. The package assembly check alone cannot verify browser rendering.

Assemble the Linux package with `pkgs.callPackage ./next/install { inherit package page session; }`.
Use the checked Rust output for `package`, the standalone old-off GUI for `page`
and the staged session Pack for `session`.
Set `signin.session_seconds` to 43200 in the private configuration as in the
template. Leave execution and agent calls unset. Keep Claude disabled.
Use immutable store inputs. The install output reuses the binaries, includes
the page, session Pack, replay data and Codex manifest, and contains no
operator secrets. Test it with `import ./next/install/guest.nix { inherit pkgs installation; }`.
Here `installation` is the assembled output. The guest uses synthetic data.

`claudeOpen = true` needs a `package` built the same way. Since the service
runs Claude with a sign-in of its own, `next/release/package.nix` names it for
every release. Without a Claude account in the private configuration such a
release runs no Claude. An account of its own uses the signed package of the
first Matrix unchanged, see "Independent subscriptions" below. A moved account
stays closed until its recorded handover is finished and the operator admits
it. It needs the package made from `next/plugins/claude-code/source.py` and a
rehearsal with `next/tests/claude/whole/run.sh`.

The service, the upload and the edge share `matrixnext.slice`. The
service has a 1 GiB hard memory limit and restarts automatically after a cgroup
OOM kill. Leave MemoryHigh at infinity. Remove any old
throttling override and check the effective limits and restart count with
`systemctl show matrix-next -p MemoryHigh -p MemoryMax -p NRestarts`.
Investigate repeated restarts and check health after recovery.

The program refuses work before a limit of the host ends it.

| Reached | Answer | Goes on |
| --- | --- | --- |
| 416 connections with a request | 503 with `Retry-After` for callers that are not signed in | signed-in callers up to 480, Machines and `/healthz` up to 512 |
| 1,024 newer connections while one has not sent a request | that silent one is closed | every connection that sends its request |
| under 1 GiB free, or 2 GiB of ledger | "not accepted: storage is almost full" with 507 for prompts, new uploads and saved drafts, with 409 for new sessions, copies and steers | running turns, stop, approvals, reading, receipts of everything that arrived before |
| insufficient sampled space for both copies, overhead and 1 GiB | skip the local copy and log it, or stop work when a later sample shows too little space | everything else |
| under 64 MiB free, no descriptor left | every change fails before the witness changes | reading, and all of it again without a restart once there is room |

The refusal comes after the receipt check: nothing of that operation is stored. While
another copy of the same operation is under way the answer is "still in progress".
After a 507 the page keeps text, files and operation number, says that storage is
full, and sends the same operation again until there is room, also after a reload.
A 409 is final: the page closes that operation and says why.

The service itself writes the local copy, page by page beside its own work: 1 MiB,
then a pause, at most 25 MiB a second during the online copy. The service compresses
the blocked snapshot on one blocking thread in independent
1 MiB zstd level 1 frames. It syncs and reopens the staged file, decodes every
frame and compares the SHA-256 of the entire SQLite image before publishing.
Only the completed compressed file gets a final name. The service limits apply
throughout. `matrix-next-backup.service` requests a copy and waits for the result.

`/healthz` then also holds `"storage_low": true` and still answers 200, because a
restart does not help. The limits are constants, so no setting closes a way back.

`dispatch_faults` in the same answer, also with 200, says what the dispatcher
leaves out: how many `sessions`, a `mark` for each (the first 8 hex digits of the
SHA-256 of its ID), the failing `steps`, and in `whole` those that fail for every
session of an account, in `stopped` with a mark of the account. The log names the
session once. `records_checked` is false until every stored session record was
read once after the start, also of sessions at rest. All of this comes from
memory: `/healthz` needs no sign-in and never waits for the ledger. If nobody
could read the ledger for 30 seconds, it answers 503.

`release/page.py` and `release/service.py` compare this with the time right
before the change. What is still broken after a short time and was not broken
before sends the release back. A log line alone does not: it only makes them look
for the whole time. If the log or `/healthz` cannot be read, the release stays
and the tool ends with an error. A watch after a release uses the same rules from
`release/kit/faults.py`: `settled`, or the command with the answer of `/healthz`
before and after and the log.

### Daily ledger growth

The first verified backup each UTC day samples the blocked snapshot. The
service keeps the last 35 samples in `backups/growth.json` outside the ledger.
After the baseline, look for `Ledger growth` in the service journal. Each line
gives the UTC day since Unix epoch, elapsed days, total file change in bytes
and signed changes by table, including each table's indexes. Free pages count
in file size only. A gap is one multi-day interval. No conversation text,
row IDs or values are collected. A sampling error is logged independently
and does not prevent publication.

## Before first start

1. Pin the installation and its closure. Install the files in
   `lib/sysusers.d` and `lib/systemd/system` through the system manager,
   run systemd-sysusers and reload systemd. Use the dedicated service user.
2. Start from `share/matrix-next/service.example.json`. Fill all placeholders
   privately. Set `service_id` to the stable Machine enrollment ID
   (`svc-` followed by 32 lowercase hexadecimal digits). Keep it unchanged
   across restarts and DNS changes. Set `public_name` separately to the
   DNS name. Replace the three zero counters with the registration values.
   Check the digests in `share/matrix-next/digests` against the approved
   artifacts and compare the provider with the program installed on the
   Machine. The template deliberately omits account admission. It can serve
   the page and accept enrollment once configured. For work, also supply the
   private account policy and placement described in the service README.
3. Provision root-only `/etc/matrix-next` (0700) with `service.json` and the
   selected sign-in credential (0600). Use `signin-key.json` for v4 (default)
   or `signin-v1-seed` for v1. Both may be staged. Keep the credential paths
   inside the JSON as shipped. Never put these files in the package or store.
4. For a **new installation only**, install the packaged `init.conf` from
   `share/matrix-next` as `/run/systemd/system/matrix-next.service.d/init.conf`.
   Reload systemd and start `matrix-next.service` once. Remove that temporary
   drop-in and reload systemd before normal startup. Stop and investigate any
   failure. Never initialize on restore or discard a witness.
5. Enable and start `matrix-next.service` and `matrix-next-backup.timer`.
   Set Caddy's `PUBLIC_NAME` to the configured HTTPS name. The Caddyfile is
   a complete configuration. On an existing proxy, add only the site block
   and adjust its existing global settings separately. Set both client idle
   and upstream keepalive limits to 60 seconds. Preserve Host and WebSocket upgrades. Keep access
   and error logs containing callback queries or authorization headers off.
   Check the page, `/healthz`, the review block and local backup time.

## Replace the public directory

For a page that checks every file against its digests, as every release does, see [verified files](bundle/README.md).

Build the production web directory once. Build the shared adapter once with
`bash next/install/adapter.sh "$adapter_checkout/next/gui" adapter.js`
from the target service checkout. The adapter must use that service's
generated decoders. Older bindings can reject a history reply containing
the queue and hide open approvals. Choose a numeric generation
above the installed worker. For `off_worker`, join the adapter checkout’s
`next/gui/push-worker.js` and `next/gui/off-worker.js` in this order.

```sh
python3 next/install/assemble.py "$web" adapter.js page "$generation" "$off_worker" "$live_page" "$page_before"
python3 next/install/check-pages.py page
```

Name the pages of the last releases at the end. Open pages of an earlier release
still ask for its parts, and the new page then keeps them.

Serve `share/matrix-next/page` at the new service’s own address. Configure
`signin.public_origin` as HTTPS with that same `public_name`. Leave additional
origins unset. The service serves the GUI, sign-in and API together. The shell
registers the guarded worker at load even when the sign-in check delays the
main module. Check both a cold browser and a returning browser with a draft.
Waiting prompts are read-only in this release.

The service binary and the public directory are independent
inputs. Store only public files in this directory. Use an immutable directory
with no internal symlinks. Keep the previous directory pinned.

The service registers exact paths at startup. Include `index.html` and either
`app.js` and `app.css` or bundled JavaScript and CSS under `assets/`. Nested
assets and app icons, the web manifest and service worker travel together.
To switch without rebuilding the service, change the absolute `page` path
in the private configuration or atomically replace its top-level symlink.
Restart the service and verify the index, its script and stylesheet URLs,
sign-in and health. To return, restore the previous path and restart.
Never overwrite files inside a running release.

## Upgrade and return

After the first automation run, keep a service that understands automation
sessions. The older service cannot list them or start work on the account.
Ending the worker or removing the run from history does not restore compatibility.

Keep the previous installation and its private configuration together.
The existing single-account configuration can start without `projects`.
Adding projects requires the Machine to allow each configured source.
Keep the original account directory for sessions created before the change.

Before returning to the single-account release, finish or cancel open
logins. **End every project session first** on the newer service. Verify
each worker's exit and keep starts closed. If exit is uncertain, postpone
the rollback. The previous service cannot end a running project worker
and may refuse its history while it is active.

Stop the newer service and **restore the old service.json first** using
the newer installation's guarded command. Keep a private copy of the newer
configuration for recovery. Use the saved target settings without
`additional_origins`, `transcript_follow` or `transcript_search`. Remove these
keys entirely, even if disabled.
Keep the unit stopped throughout the change.

```sh
systemctl stop matrix-next.service &&
  "$installation/share/matrix-next/rollback" "$saved_service_json" "$previous_installation"
```

Use the exact pinned installation you will switch to. The command checks
both services with `--check-return` on independent private copies of the
locked snapshot, each with its own settings. Allow disk space for a ledger
copy. The target program supplies its own supported tables and formats.
A missing reader or incompatible data blocks return. In particular, after
the first taken-back operation (`service_closed`), returning to a release
that ignores it could run that message. Keep the newer installation and
never remove rows to get past this check.

The command also checks the automation reader marker in that installation's service package. After
the first run a missing target, missing marker or unknown marker blocks
the return. The offer can be off on a compatible reader. The separate
`--check-call-rollback` check is for legacy releases without these features.

Continue only on success. The command checks the stopped unit, locks the
ledger directory and reads a single snapshot. It names sessions with pending
prompt replacements or unconfirmed project workers. On refusal it leaves
the current configuration in place. Restart the newer version, send or
withdraw the replacements and resolve the named workers before trying again.
If the newer version cannot start, keep the return blocked. An older version
could otherwise send the original text after a person replaced it.

On success the saved configuration is in place. Switch to the previous
unit, binary, Pack and page with the current ledger and witness. Never initialize
the ledger again. Check health and history. Legacy sessions remain usable.
Project sessions and sessions on other accounts remain readable and held.
Their prompts must stay in history until the newer version is available.

The ignored `rollback_with_projects` host test needs `ROLLBACK_INSTALL`
pointing to the previous install output and `SESSION_FIXTURE` pointing to
the staged candidate session Pack. It exercises both versions on one
disposable ledger with synthetic registrations.

## Operations

The service copies the ledger at startup and hourly. Every five minutes the
timer checks for a completed copy less than 65 minutes old. If overdue it
requests a backup via SIGUSR1 from the running service. The oneshot waits
up to 25 minutes for a new, atomically replaced `backups/backup-result`.
A refused copy or timeout fails the unit. A previous failure prompts another
attempt even if a recent copy exists. A blocked ledger skips copies. Confirm completion using
`last_backup_ms`, including after a manual SIGUSR1 before an upgrade.

Issue and revoke CLI credentials **as the service user** while the unit is
running. Running the command as root can leave state the service cannot read.
Use the active unit's credentials and capture the result in a new private file.
For example, with the installation path, session name and destination set locally, run the following command.

```sh
umask 077
set -C
runuser -u matrix-next -- "$installation/bin/service" credentials \
  /run/credentials/matrix-next.service/service.json issue session "$name" > "$destination"
```

The command for people is `matrix-next` (`cargo build -p cli --bin matrix-next`).
It needs `--endpoint` and `--credential-file` each time, has no default and
never falls back to the old Matrix. It refuses the session IDs of that one.
It is not installed on any host.

Alert on HTTP 503, stale local copies and a failed upload unit. If a full disk
allowed the database journal write but prevented the witness write, freeing
space can leave `blocked=true` and 503. Free space and restart the service.
This case needs no restore review. If the block persists or the cause is
unclear, keep sends blocked and investigate before any release.

## Named agents and defaults of the old Matrix

One step brings over the named agents of Codex and Antigravity, the defaults of
folders and the usage bar order. `install/carry.py` reads the old ledger on its
host and writes a plan; it names on stderr what has no counterpart. Take a
backup, stop the service, then run as the service user:

```sh
"$installation/bin/service" carry "$config" check plan.json
"$installation/bin/service" carry "$config" apply plan.json
```

It is one write, and a second `apply` makes nothing again. What exists under
the same name stays as it is. `back` removes what nobody changed or used since.

Updates after four idle hours are the default of the old Matrix and need the
file `config/matrix-service.toml` beside the directory of the ledger:

```toml
schema = 1
[plugins]
auto_update_idle_sessions = true
auto_update_idle_after = "4h"
```

## Permanent deletion and Empty Trash

Both are off by default. Use a service that groups forks moved together
for expiry. Earlier builds could delete a fork while showing its parent
and children as kept. For a standalone installation with Trash already on,
prepare a private candidate from the current configuration. Have an independent
reader check the deletion paths before release. Use a fresh output file.

```sh
umask 077
jq -f next/install/enable-trash-deletion.jq service.json >candidate.json
"$installation/bin/service" --check-config candidate.json
```

This also starts automatic expiry. Check the retention shown in Trash before
switching. It defaults to 30 days and accepts 1 through 365 days. Existing
items can be due already. No manual confirmation appears for expiry.
For manual deletion, check the second question on both a single session
and Empty Trash. A change to the confirmed set must leave it intact.
Test on a disposable copy with a kept session and a second tab changing
the proposed items. Never test deletion on a person's data.

Returning to the previous configuration stops future deletion after restart.
It cannot recover anything already deleted.

## Translation

Off unless `service.json` has `settings_translation`. English text of an
opened document then goes, for each person who turned translation on, to the
program beside this service and from there to the model provider it is set up
with. That program, its settings, limits and units are in
[`next/translator`](../translator/README.md). It is installed apart from a
release of this service.

```json
"settings_translation": {
  "socket": "/run/matrix-next-translator.sock",
  "destination": "api.openai.com"
}
```

`destination` is the host of the translator's `provider`. People agree to that
host. The translator refuses a text when the two differ, and another
destination asks everybody again. The socket belongs to this service's user, so
there is no token.

With a fault in these settings the service runs, writes one journal line and
offers no translation. Let the new installation read a new configuration before
a switch. This names such a fault:

```sh
"$installation/bin/service" --check-config service.json
```

Without the translator, translation is offered and every document stays in its
original.

A pinned document that is deleted, and every document of a session deleted for
good, is erased there too. Each document is a library of its own there. The
deletion here does not wait for it. The ledger notes in `reader_sent` which
documents of which session were sent, by hashes only once they are deleted. An
erase goes out after a minute and is repeated until it answers 204. A copy of
the translator's disk can still have the text, so each erase is sent again
every day for a week, and at every start: **after restoring that disk, restart
this service**. Erases need `settings_translation`, so finish them before you
remove it (`SELECT count(*) FROM reader_sent WHERE session IS NULL AND erased
IS NULL`).

Switch it on with the release tool, never by hand with `setting.sh`. The tool
notes the setting, so `service.py back` takes it out again. Service 40 and older
know another form of it and refuse this one, and the way back with it:

```sh
next/release/service.py on \
  'settings_translation={"socket":"/run/matrix-next-translator.sock","destination":"api.openai.com"}'
```

To switch it off, use `service.py off settings_translation`. Open erases then
wait. A
release from before `reader_sent` refuses a ledger with notes in it, also with
those of finished erases, which stay for a week.

## Shared memory

Off unless `service.json` has `session_memory` with one of two backends:
`memory_home` names a Machine which holds the bindings and relays to Zion, and
`memory_backend` lets the service ask Zion itself, where both run on one host.
With both, `memory_backend` is used, so it alone can be switched on and off.

```json
"session_memory": true,
"memory_backend": {
  "bindings": {
    "codex": "/run/credentials/matrix-next.service/memory-codex.json",
    "antigravity": "/run/credentials/matrix-next.service/memory-antigravity.json"
  },
  "machines": { "<machine-id>": "<name of that host in Zion>" }
}
```

A binding file has the format of `docs/matrix-memory.md`: one client credential
and its projects. Put each in `/etc/matrix-next/memory-<provider>.json` (root,
0600) and restart the service after a change. The endpoint is HTTPS or this
host's loopback. Name each Machine as the old Matrix named its host, otherwise
the host gets a second, separate machine memory. A Machine without a name, and a
missing or wrong binding, mean no memory there. They never stop the service.

Each project here needs its own row in `projects`, with its name in this
`service.json`, the host's name in Zion and the project in Zion. Without that
exact row its sessions have no memory. The old Matrix sends the bare name
instead, which could be the name of another project in Zion.

Only sessions of `signin.owner` in a project have memory, including those a
session delegates. Called reviews and tasks and automations have none. The
session's Machine also needs the signed `zion` plugin. Memory tools and Automatic
recall are off until the person switches them on for an agent, or the operator
sets what counts until then, for the owner only:

```json
"memory_defaults": { "codex": { "tools": true, "recall": true } }
```

A choice in the page goes before it and is kept. Switching on again in the page
still needs a recent sign-in, also with Reset. Settings say at each switch that
the service configuration sets it, until the person chooses. Without the setting only the
person's own choices count.

An unavailable Zion holds a turn for at most five seconds, then later turns
skip it for thirty. The journal has one `memory:` line for each change of the
kind of answer by agent, Machine and project, never its text. Deleting a
session deletes no memory, as in the old Matrix.

## Encrypted off-site copies

Provision two additional root-only files (0600) under `/etc/matrix-next`.
The upload unit loads them as systemd credentials. Keep both outside Nix.
The private age identities stay off the service machine.

- `upload.json` requires `endpoint` (HTTPS origin without a trailing slash),
  `bucket`, `region` (the signing region), `prefix`, `daily_prefix`, and
  `recipients` (an array of
  public native age recipients, hybrid or classic). Check every recipient
  before enabling uploads. Set `"prefix": "hourly/"` and
  `"daily_prefix": "daily/"`. Use separate prefixes that do not overlap.
  Each path segment must contain only ASCII letters, digits, hyphens or
  underscores and end with a slash. There is no bucket-root default.
  Check object lock and expiry on both prefixes before enabling the timer.
  Keep daily copies beyond the two-day hourly retention window.
- `s3.json` contains `access_key_id` and `secret_access_key` for a dedicated
  bucket token. Scope GetObject and conditional PutObject to both prefixes. Require
  support for path-style S3, SigV4, and `If-None-Match: *`. Enforce create-only
  writes at the bucket too. Remote expiry is a separate operator decision.

Before starting the timer, publish the installer as
`/opt/matrix-next/current/service` through the root-owned release link.
The unit starts its uploader through this link. Each launcher pins its own
service reader in PATH. Keep the old closure until its upload finishes.
To check two builds, run `python3 -B next/install/stable-upload-test.py
FIRST_INSTALLER SECOND_INSTALLER GATE_DIRECTORY` with different service
programs and the directory containing the release gate’s `gate.py`.

Start `matrix-next-upload.service` once and check its result. Enable and start
`matrix-next-upload.timer` for hourly runs. The unit stages one encrypted
copy in `/var/cache/matrix-next-upload`. Budget space there for one full
container plus 1% and 16 MiB, preferably on separate storage. The service targets 1 GiB
of free space for running turns. The room estimate includes the raw snapshot,
the container (raw size plus 2% and 8 MiB) and an overlapping encryption
of a container that large (another 1% and 16 MiB on top of its size).
It samples before starting, after each unfinished SQLite step and before
each compression and expansion block. The uploader samples before encryption and before writing
each chunk. Concurrent writes or the last step can take free space below 1 GiB
between checks. No disk space is reserved.

After compression the writer releases the raw snapshot before expanding
the finished container into a private file. Both stages use the same raw space
allowance. The writer flushes each 1 MiB frame, asks the kernel to evict
the synced pages and pauses for 12 ms before continuing. On that expansion it applies the service table list, review block,
generation and full SQLite integrity check (including indexes) used by restore.
It verifies both file digests again and publishes the container SHA-256 as
`.checked2-<digest>.zst1` before the publication number.
An unknown empty table is harmless on return and restore. Rows in an
unknown table prevent both, but the writer still publishes the verified
image with `.needs-newer` immediately before `.checked2-`. The journal
reports the reader requirement and new uploads of that image carry
`x-amz-meta-matrix-restore: newer-release-required`. Use a release that
understands those rows. Keep the matching service and uploader together.
Both pruning passes protect the two newest copies readable by this writer
in addition to the usual protections. This can exceed the size targets.
The uploader hashes each file against that proof before counting it. Keep
the original names and the backup directory private. A digest is not a signature.

For old names (including `.checked1-`) the uploader runs the packaged `service --check-backup` once.
Plain ledgers remain plain. A previous packed container expands temporarily
beside the copies for that check. Leave room for one original ledger there.
A cached digest under `/var/cache/matrix-next-upload/checked2-*` avoids repeating
the check. Losing that cache causes another check. Never construct a proof by hand.

A failed writer check protects older copies until the next attempt succeeds
or reports low space. Low space lets the uploader make room again. The journal names each
failed inspection as `Set apart`, including the newest copy. It counts toward
neither retention nor transfer. Other transfers continue. Uncertain reads stay
on disk. A damaged packed copy and its pending marker stay until free space
falls below the room target and two good copies remain. Then damaged copies
go first, before any good surplus. The unit reports the failure even if it
recovered enough space to resume publication.
The uploader compares all staged ciphertext with the age output
before sending. Only the recovery host can decrypt a remote object.
It uploads the newest published copy first. Each hourly object name contains
the original Unix millisecond timestamp and the ciphertext SHA-256. One PUT
must fit the bucket's single-object limit.
A fresh encryption can produce a different hourly name for the same source.

The first successful run for each UTC backup date also stores the same
ciphertext under `daily_prefix` as `ledger-without-witness-YYYY-MM-DD.sqlite.age`.
Each run reads back the daily object and checks its SHA-256 against the
`x-amz-meta-sha256` object metadata. A missing daily object is created
conditionally on the next run for that date. The unit records pending
source filenames in `/var/lib/matrix-next-upload`. If a daily transfer
fails across UTC midnight, the next run also repairs that day from its
own local copy before pruning. A corrupt object fails the
unit and remains untouched. Investigate it before retrying.

When the store returns, the uploader sends the newest copy, repairs pending
daily transfers and works through every other unverified hourly copy, newest
first. This includes copies that will stay on disk. If the newest copy is over
three hours old, the unit reports failure even after successful uploads and
pruning. The next fresh publication and successful run clear the failure
without a manual reset.

The service adds a P and a 20-digit publication number to each random suffix.
Gaps are fine. Among numbered copies, a future timestamp, equal timestamps,
duplicate numbers or a clock reversal fail the unit before transfer or cleanup.
Older releases wrote no numbers. Those legacy files follow numbered copies in
the upload queue, ordered by timestamp as a best estimate. A future legacy
name waits locally so it cannot mask newer work in remote listings. Check
the clock and the backup schedule if a warning persists.

To recover after a clock error, follow these steps in order.

1. Correct the clock.
2. Move each `ledger-without-witness-<time>-*.sqlite` whose filename time
   is still later than now out of `/var/lib/matrix-next/backups` into a
   separate root-only directory for review.
3. If times conflict, preserve the affected copies separately for review.
   Do not rename them to guess an order. Verify that the backup directory
   contains a fresh, valid copy made after the clock was corrected. Delete nothing.
4. Run `systemctl start matrix-next-upload.service` and confirm that
   `systemctl show matrix-next-upload.service -p Result` reports `Result=success`.

Normal pruning requires full read-back of both remote copies. Keep the
newest dozen completed copies and before them the last one of each hour, at most
48 and at most 2 GiB, but never fewer than three. An older copy goes only after
that very file passed its own read-back. If staging or upload fails, the copy
stays, the journal names it and the unit fails. `/var/lib/matrix-next-upload/remote-*` holds
the proofs.

If the store does not answer for long, unsent copies pile up. The service writes how
much free space its next copy and the encryption of it need into `backups/room`.
Before sending, the unit tries to free that much space and stay within 96 copies
and 4 GiB. It gives priority to copies with their own remote proof. This emergency
pass protects the two newest intact **numbered** copies by publication number.
Legacy copies never count towards those two and can only go with their own
remote proof and no pending daily transfer. Their presence alone does not stop
emergency pruning of numbered copies. An inspection error protects that file.
Other, independently verified surplus can still make room.
While space is short the service skips new copies. If even staging one
encryption cannot fit, free space elsewhere.

For each unsent copy it must abandon, the uploader flushes the name to the
journal as "Given up" before unlinking it. The unit fails even if the transfer
then succeeds. After an interruption, check whether the named file is still
present. The hourly schedule continues.

Temporary files must be over two hours old before cleanup. When space is
short, emergency cleanup can remove them before transfer. Otherwise a failed
transfer or verification leaves them in place and fails the unit. Check the journal,
free space elsewhere if necessary, then start the upload unit again.
Local `last_backup_ms` alone does not prove an off-site copy exists.

To find the newest hourly object by backup timestamp, use a recovery credential
with ListBucket restricted by `s3:prefix` to the configured prefix. The
timer needs no list permission. With `installation` pointing to the install
output, run this command as root.

```sh
systemd-run --pipe --wait --quiet --collect -p User=matrix-next \
  -p LoadCredential=upload.json:/etc/matrix-next/upload.json \
  -p LoadCredential=s3.json:/etc/matrix-next/recovery-s3.json \
  "$installation/share/matrix-next/upload" --newest
```

This prints the matching object key without downloading or pruning copies.
For recovery, verify the ciphertext SHA-256 against the hourly filename
or daily object metadata. Decrypt with a separate
recovery identity, and check SQLite integrity in an isolated directory.
Only restore the ledger copy. Keep the witness, Machine registry and
spent-token records apart from the ledger. Never back up the sign-in
directory. Start with empty sign-in state on restore and
follow the ledger review procedure before allowing sends. A restart or
upgrade uses the normal unit without the initialization drop-in. Recheck
the approved paths and digests before changing the private configuration.

On a new host, after the loss of the old one, no witness and no registry
exist. Two commands of the service replace `--init` there. Run both as the
service user, with the unit stopped.

1. For remote copies verify the ciphertext hash and decrypt with age first.
   Keep a separate copy until recovery succeeds. Put the decrypted SQLite
   file (or a completed local copy) at
   `<ledger>/ledger.sqlite` in an empty directory of mode 0700. The sign-in
   directory must be empty as well, never bring the old one along.
   The service accepts both plain blocked ledgers and Matrix zstd v1
   containers. Leave room to expand the full ledger beside the container.
   Use a release with zstd support for new copies. An older restore refuses
   the format and its uploader skips the new local names.
   `service --restore FILE` opens the copy blocked and prints how many sessions
   it holds and when the last one changed. It refuses, and writes nothing, if
   the structure of the copy is damaged, if files of an earlier service lie
   there, or if the copy has a table that this version does not know. Then
   install the version of the lost service or a newer one. Changed content in
   an intact structure is only found by the hash.
2. A person makes sure that the lost service cannot come back. Then
   `service --release-restored FILE` lets it work. No number and no sign-in
   generation of the copy is used again, also not after a second restore, and
   everything that could act by itself is closed in the same step.
   Translation erasures from the copy stay on hold for manual reconciliation
   with the translator. In `reader_sent`, such a row has the place
   `held:<row id>:here`. Check the current
   library before erasing anything. A later deletion has its own record.
3. Start the unit, sign in and enrol every Machine again.
4. Each account waits with the hold `older_copy` and belongs to nobody. Take
   it with the five steps of a handover, in this order, through
   `service account FILE handover NUMBER STEP`. NUMBER is one more than
   the id of the hold, STEP is
   `{"step":"disabled","proof":"host lost"}`,
   `{"step":"turns_ended","proof":"host lost"}`,
   `{"step":"uncertain","items":[]}`,
   `{"step":"recorded","carried":{"holds":[],"usage_limits":[],"verification_open":false,"admitted":true,"stops_open":false,"logins":[],"starts_last_hour":0,"asides_last_hour":0,"aside_unclear":false}}`
   and `{"step":"enabled"}`.
   Write down there what is known about the account: `usage_limits` and `holds`
   that were open, and the real number of starts. `points_used` and `sessions`
   are left out on purpose. What is left out counts as the worst that could be
   true, so the first starts can wait a little.
5. A signed-in person releases the hold and signs in to each account again.
   The sign-in from before the loss is not accepted.

Claude is not opened by these steps. It stays closed until a person repeats
the import of its cutover with a new number, which also has to stand as
`claude_handover` in the configuration. This was not rehearsed after a restore.

Nothing that waited in the copy starts by itself, because the lost service may
have done it after the copy was made. Look at each conversation, then

- a queue is paused. Resume it, send one prompt now, or remove it
- a draft with a time keeps its text and the missed time. Send it or set a new one
- an automation is paused and needs a new confirmation. A run that was under
  way is unclear
- a call of another agent that was open is unclear, and its notice is not sent
- updates of providers and the automatic policy are off
- an open sign-in has failed, begin it again
- unsent notifications are dropped
- the waiting time before the Trash is emptied begins again

New sessions work then. The old conversations stay readable. Those of Codex are
not continued, because the sign-in changed. Those of Antigravity continue when
a person resumes them or sends a prompt. What happened after the copy was made
is lost.

## A second provider

The output also contains the Antigravity manifest at
`share/matrix-next/provider-antigravity`, listed in `digests`. The example
configuration does not name it, so an installation without the provider stays
as it was. To add it, extend the private configuration in one change.

- `plugins`: the manifest directory with its digest and the same `effects` as Codex
- `provider_kinds`: that digest as `antigravity`
- `floors`: the network rule of its Machine, see `NEXT_FLOOR` below
- `accounts`: a scope of its own with its own account identifier and limits

The person signs in on the account page and types the code back. The sign-in
belongs to this service and Machine only. Never copy a login from another one.

One Google sign-in can serve several Machines. `google_share.py` prepares the
settings: `switch` shares the account between the first two, `add` gives it to one
more at any time and `remove` takes that one away. An added Machine needs its
place in `approved-provider-machines.json`, the signed package and a network rule
of its own. It then gets the stored sign-in, and nobody signs in again. The limit
of the account is the sum of what its Machines announce. After `remove` keep the
Machine enrolled until the account no longer waits for it, so that its copy is
cleared. The release kit refuses to drop its enrolment before that. Before `back`
remove every added Machine, sign out and wait until no Machine is named any more;
the kit refuses it otherwise. In an emergency `WITH_COPIES=1` in the
environment of the kit lets it go back while signed in. The copies then stay until the shared settings are back and the
person signs out.

A hold for one usage group closes only the models of that group. A prompt sent
during a hold waits in the queue without keeping the worker's place. A prompt
that was queued while the refused turn still ran keeps the place until the
hold is released, the model is changed or the session is stopped.
A stopped session gives its place to one that waits and starts again with the
next prompt of a person.
Removing the entries is possible until the first confirmed checkout. After
that `service --check-call-rollback` refuses.

## Second Machine user unit

The install output includes a separately transferable closure at
`share/matrix-next/machine`. Resolve that link and pin its target on the
Machine. The resident and worker keep their separate approved pins. Never
copy the service credentials or private service configuration to the Machine.

On the service side, generate the private workspace file from the configuration
that will be activated. Use an unused output path in a private directory.

```sh
"$installation/share/matrix-next/machine/bin/matrix-next-workspaces" \
  "$service_config" "$machine_id" "$private/workspaces.json"
```

Review the generated list against the intended Machine. It includes each
distinct legacy placement `cwd` and project `source_path` for that Machine.
Use canonical absolute paths on the Machine. Transfer only this file and
atomically install it as `config/workspaces.json` (0600, owned by the Machine
user). Regenerate it when directories change. Check the announced roots
after reconnect before allowing starts. Keep the prior list for rollback.

Use the second Machine's existing private root. Point
`~/.config/matrix-next-machine` at that directory. Preserve its own `state`,
`worktrees`, `pins/machine` (the resident release), provider installation
and `config/resident.env` (0600). The environment file supplies `NEXT_URL`,
`NEXT_SERVICE_ID`, `NEXT_MACHINE_ID`, `NEXT_WORKER` (absolute executable)
and `NEXT_GENERATION`. The unit reserves its own runtime directory and sockets.
Keep the first resident's state, shared temporary links and their targets
visible. The default is two sessions. Set `NEXT_MAX_SESSIONS` in the private
environment file to raise it, up to ten, after checking
shared worker headroom under load. Match the service's configured places.
`capacity.max_sessions` and `capacity.draining` in
`state/config/matrix-device.toml` take the place of these values once the file
sets them, from the next start of the Machine ([manual](../../docs/configuration.md)).
The limits of an account stay in the service and hold whatever the file says.
Regenerate the workspace list whenever project assignments change.

To reuse the old resident's `--workspace-storage-root` routes, set the optional
`NEXT_WORKSPACE_STORAGE_ROOTS` in the Machine's private `config/resident.env`.
For example, with two projects on separate volumes use

```sh
NEXT_WORKSPACE_STORAGE_ROOTS="/vol/a/checkout=/vol/a /vol/b/checkout=/vol/b"
```

Each pair maps a registered Git source to its own pre-mounted storage directory.
Use canonical absolute paths, quoting whole pairs inside the value for spaces.
The Machine user must own the storage root and its regular `.cowboy-storage`
file containing exactly `cowboy-workspace-storage-v1` with a trailing newline.
Provision the marker once on the mounted volume. Never create it at startup.
The resident derives `worktrees/sessions/<session>`, per-project `cache/go`,
`cache/bun` and `tmp` there. Cargo intermediates stay in the checkout's
`target`. Shared caches survive checkout removal. The existing deletion writer
and matching reader floor remain prerequisites for automatic removal.

Use one assignment per line in `resident.env`. Unknown names fail startup.
A Git root named `development/checkout` or directly beneath a storage marker
requires an explicit mapping to its parent. This reserves that layout even
before a mount arrives. The launcher ignores a retained route for an unlisted
source and logs the omission. The separate resident checks the route again
when a refreshed list names the source. The CLI pins roots at startup.
A listed but missing volume or marker delays the Machine's startup. The
launcher waits 60 seconds before exiting with 75 so the unit can retry in
15 seconds without reaching its start limit. A running resident rechecks
the mounted identity and marker on use.

Enable in this order, with a separate decision to activate.

1. Check for existing sessions on the default disk. A conflicting directory
   requires inspection. Install the guarded resident and launcher first,
   without routes or the new sources. Restart while idle.
2. Stage matching `config/workspaces.json` and `config/resident.env` together.
   Check the real mounts, marker contents and ownership as the Machine user.
3. Restart while idle. Read the running process's arguments and verify every
   source and destination pair, including all three for a three-project rollout.
4. Only then offer the projects in the service. Create one session per project.
   Check its directory and the effective `CARGO_BUILD_BUILD_DIR`, `GOCACHE`,
   `BUN_INSTALL_CACHE_DIR` and `TMPDIR`. Run one real short project build
   in **each** session and verify the checkout, build output and project
   caches on the intended ZFS dataset. Global sccache and Go module caches
   retain their host paths.
5. To withdraw a project, close new admission first. Preserve the routes
   and source entries needed by existing sessions. A withdrawn source must
   go through steps 2–4 before use again. An older launcher ignores routes.
   Keep the guarded pair while any project depends on them.

The old Matrix verifies permanent deletion, terminal state and exact worktree
ownership before clearing Cargo output. It only empties a `target` with both
`.rustc_info.json` and a valid Cargo `CACHEDIR.TAG`, leaving the directory
and source files intact. Its sweep skips unknown sessions. The new Machine
skips this sweep for `n-` sessions. Its separate retirement step keeps trees
with changed, untracked or ignored files, including build output. Allow disk
space for retained targets.

Copy the old Machine's tool settings into that file with a `NEXT_` prefix.
The launcher passes only the following tool variables without the prefix.
Use existing absolute directories for TMPDIR, XDG_CACHE_HOME, SCCACHE_DIR,
BUN_INSTALL_CACHE_DIR, NPM_CONFIG_CACHE, PIP_CACHE_DIR, GOCACHE and GOMODCACHE.
Use positive integers for CARGO_BUILD_JOBS, RAYON_NUM_THREADS,
CMAKE_BUILD_PARALLEL_LEVEL, GOMAXPROCS and NIX_BUILD_CORES. Check the
effective environment in a disposable worker before increasing capacity.

`NEXT_FILES` names the file search program, an absolute path to
`matrix-next-files` in the pinned Machine unit closure. The resident starts it
with a private socket at its next start. It finds file names in a session's
checkout. The same program lists directories, reads files and shows changes of a
checkout for the `file_view` and `change_view` lists. The unit supplies filtered Git alongside the reader. Name this Machine in `file_search`, `file_view` and
`change_view` of the service only after that. An earlier program refuses what
it does not know. Pin a Machine built with the file socket first: an older one refuses to start with it. Without the variable the resident
runs as before and the page shows the function disabled.

The same program runs the read programs of agents (`matrix_read` with `code`) in
a sandbox: bubblewrap, a seccomp filter and a control group of its own under
`blitz.slice`, without network or files. The unit supplies its tools as
`matrix-program-*` beside it. Name this Machine in `agent_programs` of the
service only after the Machine runs this unit; without it `matrix_read` gives
help only.

`image_generations` of the service names the Codex generations that may draw
(`image.generate` and `image.edit` of agents). Without it agents are told that
images are unavailable. A picture uses the quota of the Codex subscription
signed in on the Machine; there is no API key. An Antigravity session draws on
the one Codex account with the same project on its Machine. A Codex session is
refused unless `image_own_account` is true. Nobody draws when that
account is signed out or a second Codex account has the same project there.
Remove both settings before returning to a release without `image_own_account`:
it refuses that one, and with the other alone Codex sessions draw on their own
account there.

`NEXT_EXECUTION` names the execution configuration in the store. Set it only on
the Machine that serves files and commands for a worker on another Machine. The
service names the digest of its executor in `execution.executor_digest`. Such a
Machine serves no account when `execution` names it, and the service refuses a
configuration that places one there. On a host that already has a Machine use `matrix-next-code.service`
with a private root of its own at `~/.config/matrix-next-code`. Generate its
workspace file as above. `execution.workspace` is the name people choose as the
project. A worker Machine that was enrolled by an earlier service keeps that
service ID, and `execution.worker_service` names it.

`heads` of the service is for a worker Machine without projects, whose
sessions have their files on Machines that also run workers of their own. It
excludes `execution`. Nobody is offered such a Machine as a place for a project:

```json
"heads": {
  "ovh-next-01": {
    "providers": ["antigravity"],
    "hands": {"hawk-next-01": "sha256:<executor>", "falcon-next-01": "sha256:<executor>"}
  }
}
```

Place the accounts for these providers on the head, without a project. Every
project of the named Machines can then be used with them. An account that is
ready on the project's own Machine always comes first. The head needs its
worker, its floor and its sign-in as any other, but no `NEXT_EXECUTION`. Each
Machine under `hands` sets `NEXT_EXECUTION` beside its `NEXT_WORKER`, with the
executor whose digest is named here. It gets no credential of the account.

Before the service starts with it, `next/tests/heads/run.sh` must pass with the
Machine and worker to be used, once per provider. To withdraw a head, close its
accounts first, let its sessions finish, then remove `heads` together with
those accounts. The sessions stay readable and take no prompt until the
configuration is back. A service without this setting refuses to start with
it, so remove it before going back to one. Deleting such a session for good
first closes its workspace on the Machine with the files. While that Machine
is away the session stays in the trash and the page says why.

`NEXT_FLOOR` names the network rule of this Machine, a file directly in the
Nix store. A Google provider cannot start without it. Build it for the public
key of this Machine and the local IPv4 address its outgoing route uses.

```sh
key=$(cut -d' ' -f2 state/identity_ed25519.pub | base64 -d | sha256sum | cut -d' ' -f1)
nix-build -E 'with import <nixpkgs> {};
  callPackage ./next/install/floor.nix { key = "'"$key"'"; address = "'"$address"'"; }'
```

On a host whose Google traffic leaves through an exit of its own, pass it too, as
`exit = { launcher = ...; proxy_socket = ...; health_file = ...; max_health_age_secs = 180; }`.
The Machine then closes Google while that exit is not healthy, and it runs only
sessions whose files are on another Machine. The user of the Machine must be
able to open the socket and read the health file.

The service needs the same file in a store of its own. Add it there with
`nix-store --add` under the same name and compare both. Name its path and
SHA-256 for this Machine under `floors` in the private configuration. Both
sides start with the rule only after a restart. A missing file, another key or
a changed address closes the Google accounts of this Machine and nothing else.
Without the variable the resident runs as before.

The Machine browser of the old service is off. `machine_browsers` of the private
configuration names the Machine for each account scope, as in
`{"google-one": "ovh-browser-01"}`. That Machine needs no sign-in, worker or
project of the account. `NEXT_BROWSER=1` in its `resident.env` starts it beside
agents. `NEXT_BROWSER=only` starts a Machine that has nothing else: it refuses
worker settings and project directories and takes no session. Its
`config/workspaces.json` is
`{"version":1,"revision":"browser","workspaces":[]}`.

The host must meet `docs/machine-browser.md`. The signed `machine-browser`
plugin must be installed: pin its release in `extension_catalog` and install it
under Manage extensions. Set `ipv4_per_unit = true` under `[browser]` in
`config/matrix-device.toml` of the state directory. Without both switches no
browser is offered or opened. Before removing an
account from `machine_browsers`, reset its browser in the page. If that was
forgotten, the saved sign-in stays on the Machine: the service remembers it in
the witness path plus `.browsers`, and Accounts in the page offers to delete it
while the Machine is still configured and connected. A service without this
list cannot, so before going back to one reset every browser, then remove the
whole setting. Remove the Machine from `machines` last.

On ovh-us the old Machine keeps its browser. The new one runs as a system user
of its own, so neither sees the units, sockets or profiles of the other, and
agents of the old user cannot read them. `browser-policy.py` derives its
AppArmor profiles from the old ones, which stay as they are:

```sh
python3 next/install/browser-policy.py "$columbus/infra/machines/ovh/apparmor" "$profiles" matrix-browser "$uid"
```

They name `.local/state/cowboy-machine/services/svc-*` in the home of `matrix-browser`, so
set `NEXT_STATE` to that directory of this service. Load both sealed profiles
before the bootstrap profile, always in enforce mode.

For first enrollment only, provision `config/enroll.once` (0600). The launcher
moves it to `config/enroll.pending` before passing its path once. The resident
writes `state/machine-id` and removes the file. Subsequent starts require the
matching ID and omit the argument. If an attempt is interrupted without
a receipt, inspect both sides before provisioning a fresh token. Treat the old
token as spent. Preserve the identity and never reset the state directory.

Ensure the Machine user's systemd manager starts at boot with lingering
enabled. At the approved change window follow the Machine update runbook
before stopping the second resident. As that user, with `machine` set to the
pinned Machine unit closure, run the following commands.

```sh
unit=matrix-next-machine.service
install -Dm644 "$machine/lib/systemd/user/$unit" "$HOME/.config/systemd/user/$unit"
systemctl --user daemon-reload
systemctl --user enable --now "$unit"
systemctl --user is-enabled "$unit"
systemctl --user show "$unit" -p ActiveState -p MainPID -p NRestarts
loginctl show-user "$USER" -p Linger
```

Verify authenticated reconnection and the unchanged first resident. Failures
retry after 15 seconds with six starts per five minutes. Exit 78 requires
review. After fixing the cause, reset the failed unit and start it. For
rollback disable and stop only this user unit and restore the previous unit
and workspace list together. Preserve state and the enrollment receipt.

Run `python3 next/install/machine-test.py` for export checks. The isolated
`import ./next/install/machine-guest.nix { inherit pkgs; }` test exercises
the packaged unit with a fake resident across a kill and guest reboot.

### Review project checks

The empty-by-default `project_checks` list names Machines with the packaged
checkout reader and sandbox. As on the old page, the inherited Project language
servers directory default controls project code. An explicit off denies it.
A folder revision change ends outstanding authorizations. The launcher supplies the local broker path to identify the
session worker's cgroup. The reader accepts check messages only from its parent
resident. The service admits only the signed-in owner of an active session.

A check receives a disposable copy-on-write checkout at `/work`, read-only system tools and
store, private temporary files, a clean environment and no external network.
Each check runs under `matrixchecks.slice`, with 128 tasks, 1 GiB of memory,
two CPUs, up to 30 minutes and 8 MiB of output per stream. At most four checks
run per Machine and one per session. A worker exit closes the authorization
pipe. Lost service renewals expire within four seconds of the last renewal.
The checkout is the lower layer of a private tmpfs overlay. Existing Git
directories and pointer files, including those in submodules, are mounted
read-only by default. A declaration with `"gitWrite": true` may write Git
metadata within the disposable overlay. Paths outside the checkout remain
inaccessible, including external Git directories named by linked worktrees.
All writes, including new repositories and build output, disappear on exit. Receipts and diagnostics live in the reader
process. A restart invalidates old requests and never replays them.

## Independent subscriptions

For a new Claude Code subscription the owner must first verify that the old
service does not use it. Independent services cannot compare their accounts.
Use the handover procedure for an existing account. Never copy a browser
profile, home, service identity or credential from the old service.

Use the reviewed open package above. Enroll the new service's own Machine
with its own user, state directory and enforced browser profiles. The signed
browser and provider run there together. Use the same worker for the
Anthropic floor and the execution route. Leave `execution.worker_service`
unset. A worker enrolled by a different service cannot serve this mode.

Enable `settings_providers`, `settings_login` and `session_login`. Give each
subscription a distinct scope under `accounts`, a new named
`provider_account_id`. Add a `machine_browsers` entry for its own worker if
the owner shall sign in through the browser of that Machine. Without it the
page opens the official sign-in on the owner's device and takes the code.
For an account on a head the entry may name the browser Machine of the same
host instead. Only the sites of that account's vendor open there, and only while
the network check of the head holds.
Use the signed Claude package, `share/matrix-next/claude/account.json` as
`plugin` and `share/matrix-next/claude/policy.json` with one place. Set
`fresh_subscription` and `admitted` to true.
Omit `one_sign_in`, `service_signer` and `claude_handover`.

The owner starts the sign-in from that account in Accounts. It opens the
account, no command of an operator and no restart follows. Signing out and in
again works the same way. Another person, an agent or the local socket cannot
begin it, and an account with any history of an import is refused. A second
scope cannot claim the same verified identity in this service. Check an uncertain operation by its
original request ID. Do not retry automatically. Sign out only after all
work has ended. Resetting a browser alone does not sign out the CLI.

To withdraw access, end the work and confirm sign-out, then set `admitted` to
false before
removing the browser as described above. Keep the ledger. Do not convert
a scope between independent and imported ownership or reuse it for another
subscription. An older release cannot parse the new field.

For a combined Machine use `NEXT_BROWSER=1` with the worker's floor, a new
private home (mode 0700), and the service state path from the browser section.
Generate the CLI file policy with the same user as the browser profiles.

```sh
python3 next/install/subscription-policy.py matrix-browser > "$profiles/matrix-next-claude-cli"
apparmor_parser --skip-kernel-load --skip-cache "$profiles/matrix-next-claude-cli"
```

Verify attachment to the actual packaged CLI in an isolated host test before
deployment. Require enforce mode and test denied reads of a dummy old home
and a dummy browser snapshot. This file policy separates the CLI from the old
home and browser files. Both native subscriptions still run under one OS
user. The account checks do not sandbox arbitrary code running as that user.
