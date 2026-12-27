# Session Pack

The service owns the actor identity and supplies trusted sender, provider digest,
start admission and notice destination. The first input is a create message with
empty state (`""`). A submission ID is the caller's operation ID. Configure the
initial list with `providers.json` in the service. Provider packages stay
separate. Resolve the enabled provider by catalog ID before creation and
each subsequent start. Version 2 requires this resolved `provider` in both
commands. Bind these fields at the service boundary. The Pack cannot grant
permission to run a provider.

Stage the session plugin from this directory with
`bash stage.sh /path/to/session-core.wasm /path/to/new-directory`.
This produces only the manifest, bundled ESM and a module named by SHA-256.
Use the same host Catalog as for every other plugin. The host checks the
approved directory digest, grants and replay cases. Keep its pin through
the turn and native commit. Release it between turns for replacement.
A running worker keeps its provider digest. A new worker may adopt a new
digest for that same provider only after admission. When the provider is
removed, deny new starts and keep serving the native history.

`turn(input, modules)` is synchronous. The host supplies exactly one
digest-checked session-core module per turn. CoreCall and CoreReply are
generated from the local schema. Only the tests inject a double.
Malformed inputs, bad state, missing modules and invalid replies return
a refusal outside the proposal schema. The host must retain the rejected
input and last committed state for inspection.

One native commit covers the complete proposal, including each effect and
its 30-second timer. Grant lookup for start_worker and write_prompt, and
never_repeat for stop, answer_permission and notify. Look up the original
effect ID after a lost start or write response. Never issue a second create
or write for the same attempt. Timers can pause scheduling. Only native
attempt records settle delivery.

`view(data, history)` accepts optional Pack content (empty string if unavailable)
and the service's trusted History projection. Native storage must bind each
accepted ID and its full text to its attempt, and provide the current start ID,
receipt statuses and original session key. The service must still serve this
history if the Pack itself cannot run. History is a read-only input, never
a message or an actor state field. A missing referenced receipt stays unknown.
Only supply not_written when the Machine proves it holds no copy. For a draft
held by the Machine, project held_as_draft and use a proof of that name or an
unknown effect result. Show a link to the original session without a send action.

Restore mismatch must precede normal inbox delivery. This version keeps
the session closed for review. The native ledger owns attempts and retains
the visible record even on a Pack refusal. The per-session projection is
bounded to 128 prompts, 128 questions, 128 notices and 106,496 Unicode scalars of serialized state.
Text is limited to 8,192 scalars. The actor payload may contain 65,536
scalars, leaving room for JSON escaping and command metadata.
There is no history eviction.

Run `bash generate.sh --check` here to compare the generated TypeScript
with the local schema. From the new workspace run `just typescript`.
