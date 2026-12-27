# Session Pack

The service owns the actor identity and supplies trusted sender, provider digest,
start admission and notice destination. The first input is a create message with
empty state (`""`). A submission ID is the caller's operation ID. Configure the
initial list with `providers.json` and resolve an enabled provider from the
plugin directory before creation. Keep its digest pinned for the session.

`turn(input, modules)` is synchronous. Bundle `index.ts` as browser ESM. The
host supplies exactly one digest-checked module per turn. The local generated
CoreCall and CoreReply and the JSON memory adapter are provisional until
session-core publishes its bindings. Only the tests inject a double.
Malformed inputs, bad state, missing modules and invalid replies return
a refusal outside the proposal schema. The host must retain the rejected
input and last committed state for inspection.

One native commit covers the complete proposal, including each effect and
its 30-second timer. Grant lookup for start_worker and never_repeat for
write_prompt, stop, answer_permission and notify. Native attempt results use
the effect ID. A deadline signals uncertainty and never retries a write.
The bridge maps held_as_draft to a proof of that name. The view builds a
relative link assuming the bridge uses the same session ID. The service
must supply the original destination when IDs differ.

Restore mismatch must precede normal inbox delivery. This version keeps
the session closed for review. The native ledger owns attempts and retains
the visible record even on a Pack refusal. The per-session projection is
bounded to 128 prompts, 128 questions, 128 notices and 1 MiB of state.
There is no history eviction.

Run `bash generate.sh --check` here to compare the generated TypeScript
with the local schema. From the new workspace run `just typescript`.
