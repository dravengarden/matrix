# Updating the Machine program

Keep the current Machine and its worker generation available until the
new pair has been verified. A generation change can replace an idle
worker without a service request. A Machine restart alone can leave
workers running.

1. **Close start admission.** Record the installed package, the registered
   worker generation and the matching private service configuration.
   Refuse new starts for this Machine, including queued starts, Resume
   and automatic replacements. Keep the block in force across restarts.
   Verify it before proceeding. Leave the authenticated link and worker
   controls available. If the installation cannot enforce this block,
   postpone the update.
2. **Hibernate every live worker.** Reconcile service sessions with the
   Machine inventory, including outstanding starts. Record each session
   and worker epoch. Let turns finish or use Stop and wait for
   `turn_ended`. Resolve outstanding permissions and wait for pending
   prompts and background work to settle. Preserve queued text. Request
   `HibernateSession` through the supported control for each exact epoch.
   Never use `StopSession` (including a reset), drain or quiesce for this.
3. **Prove the Machine is idle.** Require a snapshot for each requested
   epoch showing `Exited` with detail `hibernated`. Check again for new
   workers and outstanding launches. An acknowledgement, a missing
   worker in inventory or a disconnected line cannot prove exit.
   On refusal, missing evidence or an unavailable control, keep starts
   blocked and stop for reconciliation. If an epoch changed without a
   service command, hold that session for review. Keep other sessions
   and the Machine line available.
4. **Change the pair together.** With starts still blocked, update the
   Machine package and set `account.generation` in the service's private
   `service.json` to the newly registered worker generation. This is
   distinct from the provider digest and login generation. Restart the
   service with `service --config FILE` to load the change. Verify the
   authenticated reconnect, current inventory, registered generation
   and service health before lifting the maintenance block.
5. **Reopen starts.** Preserve independent account and session holds.
   Let a person resume an existing session. Check conversation continuity
   before sending anything. Never replay an uncertain prompt.

If verification fails, keep starts blocked. Restore the previous Machine
package and its matching configuration together, then repeat the checks
in step 4. If any worker has started, repeat steps 1–3 before rolling back.

Before any change and again after reconnect, check the
[worker registrations](install/machine-switch.md#worker-registrations).
Introduce a new generation alongside the previous one before selecting it
in service settings. Keep both available until rollback and existing workers
no longer need the previous generation.
