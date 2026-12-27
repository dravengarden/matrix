# Split execution guest

Use a disposable copy of the real-program harness at `a6c2fce6bd`. Keep
the harness's `host/build.sh`, signed package, synthetic login receipt,
session Pack, Machine copy, release ACP worker and offline network settings.
Build the service test binaries from the revision under test. Mark the
disposable real-program directory with an empty `.guest-copy` file, then
run `python3 overlay.py /path/to/disposable/real-program` from this directory.

Use the installed-provider VM recipe with `suite = "split"`. Pass
`executor` as the immutable execution configuration file, with its store
closure and the exact digest accepted by the installed plugin. The overlay
is single-use. It starts two separately enrolled Machine processes in one
guest. Only the runtime Machine holds the synthetic provider installation.
The ACP double calls the release worker's execution endpoint. The test
checks both the command's file and its returned bytes, kills the code
Machine, then checks the person's session listing for the hold.

The optional service configuration field `execution` has six required
strings. `service` matches the enrollment `service_id`. The `worker`
Machine hosts the Codex accounts using the relay. The `code` Machine
is dedicated to execution and cannot have a provider account.
`workspace`, `source_path` and `executor_digest` pin the code Machine's
workspace ID, canonical source and accepted SHA-256 digest. Antigravity on the worker Machine and
accounts on other Machines keep their own placement. A session reserved
for the relay cannot switch to local execution. After an interruption the
relay checks both Machines again. An unknown command needs human review.
The service never moves execution back to the worker.

The guest bridge also delays the first snapshot and sends synthetic
`Describe` requests with the real session binding. Before a worker event
the reply must be retryable. A synthetic event from that worker must
enable its epoch alone, before readiness. The bridge consumes the probe
replies and releases the snapshot for normal transcript replay.

For the recovery trial pass `--resume` as the second argument to
`overlay.py`. The guest has only loopback. It disconnects the code and
worker links in turn, kills and restarts the service with the original
worker running, then exercises Stop and queued delivery. It hibernates
that worker, restarts the service again and checks that Resume loads the
native thread in a new epoch on the original workspace. The file written
by the first turn must still contain exactly one write.

For a lost workspace process, run the same trial with `--recover`.
After hibernation it stops just the code Machine's keeper unit inside
the guest. This simulates the process loss on reboot while retaining
the Machine contract and worktree. Resume must wait for a person.
The guest submits `reevaluate` with the exact `recover:` issue ID and
checks the new lifetime, original worktree, file contents and native
thread. A real reboot of a separate guest is outside this trial.

If the worker is live, End it first and wait for confirmed exit.
Check any unknown command in the worktree and use Dismiss on its exact
issue before proceeding. Recovery replaces the keeper and loses its
in-memory state. It cannot clear an unknown result or repeat a command.
After a lost recovery reply, use Reevaluate on the same issue with a new
review operation. The Machine receives the original recovery ID. A retry
of the same review operation only returns its existing receipt.

For the two-VM trial pass `--reboot-break` first and require the bridge
to report `changed recovery intent`. Then use a fresh harness copy and
`--reboot`. Both VMs share only the isolated test network. The worker
and service remain up while the test driver cuts power to the code VM,
boots it from its original disk and checks its boot ID. Enrollment runs
only on the first boot. The bridge drops the first successful Recover
reply and cuts the line. The session must remain held until a second
person request sends the same recovery intent with a new transport ID.
Both replies must name exactly the same replacement binding. The driver
checks the file on the code VM before and after the reboot and Resume.
