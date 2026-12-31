# Keep two worker generations during a change

Use only with the start barrier, durable receipt, existing independent roots
and authenticated observation in machine-switch.md. Both workers must have
passed the existing provider, account, protocol and launch checks. Check the
resident build receipt for the exact registeredWorker generation and package.
The two Linux launchers take the other slot from their environment. If the
old generation is not registered, first ship a compatible resident with that
registration via the separate Machine procedure. No generation is inferred
from a filename or from a reconnect.

1. While all accounts on the Machine still select the registered generation,
   save the prior environment bytes, pin and manifest. Call worker_pair.prepare
   with the registered and extra Bundles and the set of service generations
   on this Machine. It changes only the two worker arguments and worker pin,
   then verifies the resident restart and old workers. Evidence.config is the
   SHA-256 hex digest of the exact environment. Independently check the other
   settings and unit as in step 4. Never issue SetDesiredGeneration to a
   running broker here. That command can drain existing workers.
2. Under the same barrier call select with the pair, old and new generation
   names, current evidence and the service owner's compare-and-set operation.
   That operation checks the proof and live base, applies settings to a fresh
   service document, checks compatibility and returns the observed generation
   only after the service confirms the change. Without it stay on the old
   choice. Keep the usual service release rule until hot settings are ready.
3. The existing session launch binding wins. Only a new start or a new epoch
   after confirmed exit can take the selected generation. Never replace a
   merely silent worker. On a failed start keep the attempt for review. Do
   not invoke choose with None to reconstruct an uncertain or bound launch.
4. To return, reverse select. Keep both registrations, even across reboot.
   Retire the extra slot with prepare(retire=True) only when neither the
   inventory nor outstanding starts or leases need it. To roll forward a
   third generation, retain the survivor in the next resident first.

An interrupted preparation leaves starts fenced. The environment determines
the boot command. Reconcile its exact digest, pin, invocation, service choice
and worker identities against the saved pair before lifting the barrier.
Do not restore a single slot while a worker still needs the other one.

When worker.pending exists, hold the original service choice under the
same start fence. Call `worker_pair.recover_preparation(root, resident,
registered, extra, named, observe, before)` with the gate's saved baseline
to return an interrupted addition or retirement to the exact old settings
and pin. The pending record binds the environment hashes and contains no
environment text. If any other change intervened keep the fence and inspect.
An interrupted preparation cannot authorize a new worker choice.
