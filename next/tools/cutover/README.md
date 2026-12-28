# Offline handover rehearsal

This tool cannot enable a provider. The protected provider remains refused.
Use synthetic data and a disposable, disconnected guest. This is a rehearsal
procedure, with decision gates for a future cutover. It grants no permission
to use a real account, change a host or contact a provider.

## Build and rehearse

Run in this directory in the pinned development shell. The tool is a separate
workspace so ordinary service builds do not ship an old database reader.

```sh
cargo test --locked --offline
cargo clippy --locked --offline --all-targets -- -D warnings
cargo build --locked --offline
```

The tests create synthetic databases, close them, copy them, export only
from the copies and import into a disposable new journal. They use the
SQLite column projection at 08983a66b5. Use a private directory on
protected storage. Never give the exporter a running database. Use two
complete, quiescent SQLite backups from the same freeze, including committed
WAL contents folded into each backup. A plain file copy with a missing WAL
cannot be detected. Never remove sidecars to satisfy this check.

```sh
umask 077
target/debug/cutover export MAIN_COPY ACTORS_COPY OWNER ACCOUNT MACHINE SCOPE NUMBER FILE
target/debug/cutover check FILE SHA256
target/debug/cutover import FILE SHA256 SCOPE NUMBER JOURNAL WITNESS POLICY
```

1. Export once per named account. OWNER is the old registry owner, ACCOUNT
   its exact key, MACHINE the worker Machine, SCOPE the destination authority
   key and NUMBER a fresh higher handover number. Cross-check these against
   the approved private mapping. Use a fresh output path. Record the first
   stdout word (SHA-256 of the exact bytes) independently in the decision
   record. Keep the file private. It contains full prompt text, which may
   itself be sensitive. No vault, token or profile is needed.
   The identity of the login appears only as a digest.
2. Check against that independent digest. A checksum alone proves no origin
   or freshness. Read the reviewed JSON privately. Match IDs, counts, order,
   text, reasons, absolute limit ends and last known generations to the
   inventory. Compare the current completed native receipt to the named
   account, request, method, generation and Machine independently. A reserved
   generation or a historical completion grants no rights. Do not paste
   evidence into logs. Any unexplained difference stops the rehearsal.
3. A separate owner-controlled operation in the guest must put the
   destination in Moving through the account authority. Use the exact number,
   Disabled with proof `cutover:SHA256` (substitute the hex digest), TurnsEnded
   with the verified exit evidence reference and Uncertain with precisely
   the reviewed `uncertain` array in order. These are blocking references,
   never queue entries. Stop the guest service cleanly. Keep the exact
   effective account policy as POLICY, the existing journal directory as
   JOURNAL and its independent witness path as WITNESS.
4. Import while isolated. Journal checks the exclusive lock, generation
   witness and pending restore review. The authority computes person holds
   at frozen time. One conditional snapshot save appends only missing
   account-wide person holds, advances their ID counter and leaves one mark
   of what was taken over: the digest of this review, the number, provider,
   account and Machine, and of the one completed current login there its
   generation, request, package and the digest of its identity. Without
   exactly one such login, or with a POLICY for another Machine, nothing is
   imported. Any other state difference aborts. The service accepts the last
   steps, a start and the adoption only for the same values. Review the same scope again after restart.
   Repeat only with identical evidence after an uncertain result. A failed
   import leaves the handover closed. Never reset a witness or lower a number.
5. Missing required sections, damaged inputs and unsupported moves stop
   the procedure. Absent account controls acquire a person hold. A limit
   never expires by import. Unknown budgets, last start, wake counts,
   side questions, usage journal and restarts are exhausted or unresolved.
   The next handover stage must keep those worst defaults, spacing and all
   holds. P6 never sends Recorded or Enabled. No reset, usage call, login,
   wake, automatic restart or automatic prompt is authorized by the file.

## Evidence boundaries

The source is the old Main-owned session and account format. The actor
backup supplies whole-Home, account and session guard balances in original units, holds, pending automatic
prompts and effect references. Dispatch rows are evidence, never proof of
success or permission to resend. Compare any unmatched IDs to the frozen
transcript and keep uncertain work closed. Machine inventory includes
other accounts' session IDs and status only. A stored status alone never
proves a process has exited. Keep both backups for transcript, attachment,
native thread and event references. No sessions, conversations, bindings,
provider files or queued work are recreated. Reconcile non-database
evidence separately. Missing files, stale copies, unsupported ownership,
an unresolved refusal or an ambiguous recipient stop the change.

## Sequence, checks and return

| Step | Action and required evidence | Way back |
| --- | --- | --- |
| 0 | At least 24 hours before the go, require all guest cases T1–T14 with red controls, including the real Machine with fake provider, relay across two Machines, floor, crash cuts, lock exclusion and rollback. Verify package boundary and digest, maintenance update with workers hibernated, region, terms, isolation, retries, usage/reset decisions and owner availability. | Missing proof means defer. Keep the protected route closed. |
| 1 | Owner gives the go from an independent session. Rehearse restoring backups of old state and Machine state excluding login files. | Stop before any handover. |
| 2 | Freeze all new intake and automatic sends on the target. Show open turns, queues, drafts, approvals, notices, timers and uncertain items to the owner. | Owner may lift this freeze while old ownership is certain. |
| 3 | Finish or Stop turns, then hibernate every provider on that Machine. Check units and processes twice. Busy, a pending decision, absence from inventory, a disconnected worker or an unconfirmed stop cannot establish exit. | Stop the change. Only the old owner may wake a proven stopped worker. |
| 4 | Export from frozen copies and check as above. Reconcile every change since step 2, including ended turns. Keep old conversations readable. | Discard the unused export after retaining the review record. |
| 5 | Stop and mask the old Controller. Verify the mask, closed port and disconnected Machine. Recheck that the snapshots still represent the freeze. | Before transfer, unmask only after proving sole ownership. |
| 6 | Prepare Moving, import holds and verify each old and new restriction and every uncertain ID. Require a visible, held account. | A |
| 7 | Stop the Machine and verify its lock is free. Retarget that same installation once with one-use enrollment. Check same identity, protocol 81, empty inventory, same state and one owner. | A |
| 8 | Verify fresh floor and exit evidence. Query the existing native profile. Match the receipt to the reviewed IDs. Never begin another login. | A |
| 9 | Only a separate owner-approved future release may open the route. Compare signed digest, verify still held and no contact. Rehearse with fakes only. | Previous release then A |
| 10 | Owner alone may release after resolving each restriction. Confirm one worker, correct binding and no prompt. A start can already count as account use. | End worker with proof, then A |
| 11 | Owner types the first new prompt. Verify one turn, answer and ledger entry. Never replay on doubt. | B from the first possible byte |
| 12 | Person exercises one file tool, Stop, End and Resume. Wait at least 15 seconds and all stricter admission limits before a second session. Verify no hold or unknown. | B |
| 13 | Observe for a full day. Keep old Controller off. Hibernate before any shutdown and verify no worker units. Without a code Machine there is no work. | B |

**A, before the first prompt.** Hold the new account first. End work and
stop the Machine, prove no process remains, record GivenBack with the
current number, restore the original route, then unmask the old Controller.
Check a single connected owner before considering a person-led continuation.

**B, once a byte may have left.** Hold, Stop, hibernate and prove exit.
Preserve the complete new journal, witness, holds, limits, attempts and
texts for owner review. This exporter reads old data only. Prefer repairing
the new side while closed. Any return requires the owner's decision and
the old side held with an empty queue. A provider refusal bars return.
Keep both sides off until clarified. Never infer exit from a missing
worker, delete a session to stop it, or force an uncertain turn closed.
Old queues remain evidence for manual entry only after individual review.
