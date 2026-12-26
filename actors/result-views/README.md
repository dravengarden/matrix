# Managed call result windows

Run `nix develop -c just check-actors actors/result-views`. This dark Pack
only formats an already authorized result. Rust retains the stored result,
scope checks, outer response budget and all call handling.

Send one fact to `/view`. In original serializer order, supply a string
`text` field as text, a `structured` object as ordered key/value pairs
and all remaining fields as individual compact serde_json values. Keep a
non-string text or non-object structured field as an ordinary field.
Use `invalidCompact` for a supplied non-null compact argument of the wrong
type. Rust retains argument validation and rejects unsupported sizes.
If either envelope exceeds 1 MiB or the fields exceed the contract, keep
the existing Rust read. Never truncate the input to make it fit.

The answer contains ordered field fragments. Validate them before assembly
and keep the final outer size check even for a one-scalar result. The
existing rule always advances at least one scalar if text remains.
`agent_read_oracle_result` applies Rust's result window to the same synthetic
cases that the HTTP worker test compares byte for byte. Its fixture adapter
rejects input that would change during JS round-trip. Real adapters must
pass original value bytes, including numeric spelling and key order.
