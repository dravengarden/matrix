# Resident-only handover on a Linux worker Machine

This is a release gate library. Keep the ordinary procedure in machine-update.md
unless the gate can supply **all** the evidence below. No enrollment, browser,
settings, unit, worker, protocol, writer or provider change belongs here.

1. Under the existing release lock, stage both approved closures as independent
   GC roots. Keep the existing machine pin registered as a root. Check the
   manifest against the actual machine ID, settings, unit, launcher, worker
   paths and registered generations, policy, reader and writer floors. Use
   the intersection of worker generations accepted at the **same executable**
   on both sides. Reject a change that would drain a resident worker.
2. Close new starts on this Machine durably, including automatic replacements,
   queue starts and Resume. Leave active workers and their controls alone.
   Reconcile outstanding starts. Save the pair, start barrier and baseline
   with the gate receipt before allowing the first change.
3. Call machine_switch.switch(root, previous, candidate, accepted, observe).
   The store paths are the resident outputs. observe(invocation) must obtain
   fresh, complete Evidence for that exact invocation. Wait for authenticated
   reconnect, inventory and contiguous, deduplicated replay to the service
   watermark, then verify health and stability as for a regular Machine release.
   Reconcile user units against the service, including PID, invocation, epoch,
   generation, outstanding permissions, background jobs and pending commands.
   Use stable ordered tuples. Never substitute a socket, empty list or health
   probe for a missing observation. Reject gaps, unknown effects or a changed
   fence. A confirmed rejection raises ValueError. Transport uncertainty
   raises TimeoutError and keeps admission closed for reconciliation.
4. The pin determines cold start. On a confirmed rejection the previous
   selection is restored once and checked again. For an explicit return use
   the same operation with the pair reversed. After a cut inspect the pin,
   running executable, invocation and fresh inventory against the saved
   baseline. If they do not agree keep the fence and both roots. Never
   synthesize a start, replay a prompt or repeat a restart on a lost receipt.
   Only after successful reconciliation release this barrier, preserving holds.

The resident reconnects. The worker stays in its own unit. The release
coordinator supplies the durable start barrier and observations. The ordinary
quiet rule remains necessary wherever those are unavailable.

## Interrupted release

Before switching, require a completed, durable enrollment. A resident still
using the enrollment argument needs an ordinary quiet restart first. Check
that its invocation changed, the argument is gone and the same identity
reconnected. Do not display its arguments or repeat enrollment.

The gate must save the baseline under its operation ID before the first pin
write. The resident.pending record binds its digest, barrier, invocation,
original command digest and exact pair. Under the same lock call
`machine_switch.reconcile(root, previous, candidate, accepted, observe, before)`
with that saved baseline after boot or loss of the response. A pending return
always continues toward the predecessor. Compare the resulting pin with the
requested program before recording the outcome. If the marker has gone, read
the pin and prove the invocation against the gate receipt without starting
another switch. Keep both roots and the fence on any uncertainty.

The observer must refuse an open command. Give it a bounded health window
and raise TimeoutError on missing reconnect. A dead or replaced unit then
counts as a rejection. Return clears the start limit on just this user unit.
An unchanged live unit with no answer stays pending. Supply completed entries
only from committed service events for that exact session and worker epoch
between the two sequence numbers. Never infer completion from absence.
After a host power loss the original worker PIDs cannot survive. Report that
loss and keep starts held for normal session reconciliation.

Before any real use, connect every actual worker generation to the candidate
in a guest. A worker rejected during handshake can exit permanently.
