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
