# Stateless view protocol

The host makes one POST to `/view` on a fresh worker. The body is the JSON
wire form of `Command`. Rust supplies `nowMs` and the ordered list of
already redacted facts visible to the signed-in user. Ownership tags stay
in Rust. An empty list is valid. Return HTTP 200 and the wire form of
`Answer` directly. No actor snapshot, messages, effects or writes.

Use this directory's contract as an example. In the Pack's own
`contract.tsp`, keep the `Time`, `Facts`, `Command` and `Contract`
declarations. Choose a namespace and define closed `Fact` and `Answer`
models for the Pack. A tagged union of fact models also works. The v1
generator has no view entry, so `Answer` is a named type in the same
descriptor. Generate locally with `bun contract/build.ts DIR`. The worker
calls `decodeCommand` and returns a non-200 status on `Refusal`. Rules take
`T_Command` and return `T_Answer | Refusal`. Declare `alias Ratio = Finite;` only for fields reached from `Answer`. Use
`makeRatio` to reject NaN and infinity before serialization. Facts and
commands keep integer numbers only within
the safe range. An Int64 on the wire is a canonical signed decimal string.
Each body is at most 1 MiB. A call has at most 10 seconds.

This is a test fixture. No view is registered or enabled.

## Host boundary

The trusted caller supplies a verified artifact, the pinned workerd binary,
the exact descriptor covered by the release, and the admitted memory
allowance. No live route or switch is connected. The first planned use is
the upgrade overview, followed by Signals. Stateless views can be released
independently after signature verification and acceptance.

The Rust reader gets the signed-in user ID, bounds its own query and projects
only visible fields. Each row has an owner from storage. The host checks
that owner even for privileged users, validates the closed command before
sending it, and validates the answer against the same descriptor. Neither
the input nor the output is an instruction to the host. Treat text as data.

Two calls can run per prepared version. A call has its own workerd process
with no outbound service or host bindings and at most 64 MiB of isolate
memory. Only the frozen module is reused. A caller that has no active version
passes `None`. Failures return `Unavailable` without worker text.
