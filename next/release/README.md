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
