# Release tools

Service 38 and the page immediately following it use their own rehearsed
tools and the manual worker check. Keep those tools in place for both steps.

Starting with the next release after those two steps, use only a main tree
containing the worker guard reviewed at `1b222251b0` and these instructions.
Use the operator tools and host kit from the same revision. Run
`python3 -IB next/release/service.py workers` on the operator host before
a forward change and again after reconnect. Stop if either Machine fails.

**Before every Machine install, add the new program to `embedded`** in that
Machine's entry in the operator's `worker-pins.json`. Use the exact wrapped
executable path and the built-in generation and worker path from the
reviewed build receipt. Use `{}` for a verified build without a built-in
worker. A missing record means unknown. Keep the prior record for return.
Check the candidate against every generation requested by the service
before moving any pin. See [worker registrations](../install/machine-switch.md#worker-registrations).

## After a release went live: the tables it knows

Run `next/tools/live-tables NUMBER COMMIT` with the main commit of its cut, and
land the two changed files. From then on a landing is compared with this
release. A piece that adds a table or column fails the quick tests until
`new.txt` beside them names it with its way back. The guard sees tables and
columns only. A new kind of record in a known table still needs the check with
the release before.

## While a permanent deletion is not finished

The service deletes a long session in many short turns, and only the release
that runs knows what is left. An ordinary switch is not quiet until the last
turn. Every way to an older release first waits up to three minutes for it, and
is refused after that. Nothing was changed then, so repeat it a few minutes
later.

When that release does not answer, nobody is waited for. On the stopped ledger
its program takes the rest with `service --finish-deletions FILE`, and only then
the older release starts. The command reads only where the ledger and its witness
are, so it also works in a release that cannot start. `recover.sh` goes the same
way. If the command fails too, the kit says what a person can do.
