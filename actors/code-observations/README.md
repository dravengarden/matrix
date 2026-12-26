# Observed code summaries and hover excerpts

Run `nix develop -c just check-actors actors/code-observations`. This
disconnected Pack receives already visible observations. No path lookup,
buffer, acquisition, hash check, language server call or permission decision
runs here. Keep those checks in Rust, including the final identity and
visibility check and serialized reply budget.

For `summary`, supply ordered file facts without diagnostic text. Omit counts
when unknown. The result covers tracked observations only. For `hover`,
supply a confirmed matching snapshot and the blocks in server order. A
reply over 12 KiB returns only path and unavailable state. Retain Rust
for unsupported counts, more than 4096 input rows, or any turn or reply
over 1 MiB. Do not split a summary or discard blocks before measuring.

The Rust fixture test `agent_read_oracle_code` exports and checks summary
and hover bytes. Worker tests cover missing counts, stale and partial
state, block and language bounds, Unicode text and the encoded byte edge.
