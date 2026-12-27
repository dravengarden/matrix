# Session Pack

The service owns the actor identity and supplies trusted sender, provider digest,
start admission and notice destination. The first input is a create message with
empty state (`""`). A submission ID is the caller's operation ID. Configure the
initial list with `providers.json` in the service. Provider packages stay
separate. Resolve the enabled provider by catalog ID before creation and
each subsequent start. Version 3 requires this resolved `provider` in both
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

For every valid command inspect Proposal.answer. On not_accepted keep the
previous state unchanged and return the reason. Never add a waiting item.
Use the native operation record to reject reuse of retired submission IDs
before admission. Only open IDs remain in Pack state. Commit accepted text
under its submission ID. Resolve write_prompt.prompt.text_id from that row
in the authenticated session. Do not dispatch from the command body.

The native transcript supplies a dense sequence across worker epochs. Keep
out-of-order events until the gap closes. Exit requires a matching session
and epoch, even when idle. Other events also require the current attempt.
Store the complete response natively before presenting finished. Supply
reply {prompt, reply_id} or omit it when there was no reply. Resolve the
same reference for a completion notice. No reply text enters this plugin.
Only a definitive not_written result permits a fresh approval by a person.
A timer, unknown outcome or held draft never reopens the question.

`view(data, history)` takes optional Pack state (empty string if unavailable)
and the service's trusted History projection. Supply the native start state,
prompt states and text, reasons, receipts and notices for the requested page.
The service must still serve history when the plugin cannot run. Treat a
missing receipt as unknown. Restore mismatch precedes normal delivery and
keeps the session closed for review.

A page holds up to 128 prompts, 128 notices and 512 receipts. The actor
holds at most 128 open prompts and 128 current questions, subject to the
serialized state budget. Prompt and question bodies allow 8,192 Unicode
scalars each. Version 3 changes the fixture state and payload schemas.
Start with fresh fixtures. No migration of older test states is provided.

Run `bash generate.sh --check` here to compare the generated TypeScript
with the local schema. From the new workspace run `just typescript`.
