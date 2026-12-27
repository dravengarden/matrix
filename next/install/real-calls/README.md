# Offline calls and steering guests

Run from the repository root in the queued development shell. Use a new
scratch path for each build. Supply the pinned Wasm toolchain, the immutable
Machine copy as `MACHINE`, the release containing both `matrix` and
`matrix-acp-worker` as `WORKER`, and only the immutable signed content
directories as `CODEX` and `ANTIGRAVITY`. Never supply profile directories.
The service and its setup test are built from the selected revision.
The setup test seeds two synthetic profiles on one guest Machine and a
temporary signed-in person. The service binary is unchanged. The fixture
uses the disposable VM from real-program at 5094b0f29e. External networking
is down. The dummy route only supports the Machine's local floor check.

```sh
p=next/install/real-calls
bash "$p/build.sh" "$stage" ff7ba14dc7
bash "$p/run.sh" "$stage" codex-approval
bash "$p/run.sh" "$stage" codex-calls
bash "$p/run.sh" "$stage" codex-calls-service-machine-line
bash "$p/run.sh" "$stage" antigravity-calls-line
bash "$p/run.sh" "$stage" antigravity-stop
```

Each invocation boots a separate guest. For the rollback comparison use
7ef5f1b0a0 and the approval case. The approval test presses Stop on the
visible question, waits for the end and submits a new prompt, with no Resume.
Add `-immediate` to test submission on the Stop response instead.
Calls and approval cases run scripted ACP peers. The parent runs the
release CLI over stdio and uses its Machine-provided context. A second
identical operation must return the same call. A forbidden approval and
another start over the one-open-call limit must add no work. The child
waits for the specified cuts before answering. Insert `early-` before the
first cut to interrupt immediately after provider receipt. Otherwise the
fixture waits for the parent reply and the running child in the ledger.

For steering, prefix each of `injected`, `not_delivered`, `unknown` and
`unsupported` with `codex-` or `antigravity-`. Also run `codex-compact`
and `antigravity-stop`. The Stop test returns a native refusal after the
service has written Stop. Use `antigravity-stop-timeout` to withhold the
answer until the adapter itself receives cancellation. The actual packaged adapters run over scripted
CLIs. The guest selects direct-native mode for the Antigravity proxy in
its private runtime copy. This tests the proxy's steering behavior only.
The ordinary split launch requires an execution descriptor.

The unsupported probe alone changes a wire field. It requests the
unadvertised next checkpoint. A refusal before the worker produces a
steering result does not prove the unsupported result path. A failed
assertion leaves the case red. No test substitutes an acknowledgement
for a result or resubmits a prompt after a cut.
