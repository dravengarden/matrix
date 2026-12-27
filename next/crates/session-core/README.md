# Session core

The only native entry is `pub fn decide(input: &[u8]) -> Option<Vec<u8>>`.
One UTF-8 JSON `Session.CoreCall` gives one `CoreReply` with at most one
action. On rejection keep the input and commit nothing. The types come from
`packs/session/contract.tsp`. Run `bash crates/session-core/generate.sh`
from the new workspace to regenerate them. The script supplies local Bool
support until the shared generator has it.

The Wasm module has no imports. Within one actor input the Pack can make
several synchronous calls. For each, call `alloc(len)` (1–131072 bytes),
write the request to the returned offset in exported `memory`, call
`decide(offset, len)`, then copy `result_len()` bytes from the returned
offset before allocating again. A negative allocation result or empty
reply refuses the call. All three functions take and return i32 values.

The Pack binds the session, checks the Stop target and who may resume,
keeps text and deduplicates submissions. The cursor references only the
current attempts. A gap prevents dispatch until contiguous evidence arrives.
An unknown write or start waits for evidence. A negative result never
requeues the item. Stop holds subsequent work through completion. During a
gap it only sets the hold, with no remote action. A fresh candidate ID comes
from the caller. Native commit must check it against durable history, enforce
limits and authorize each effect. The cursor alone cannot prove delivery.

Run `bash crates/session-core/check.sh` from the new workspace with the
workspace tools available. Set `WASM_TOOLCHAIN` to a Rust prefix containing
the wasm32-unknown-unknown standard library and Clippy if the default toolchain
lacks them. The check builds a digest-named module, compares both implementations
to the same exact response bytes, and runs the Pack stories in a temporary copy.
Each blank-line-separated recording gives the case name, request, and
expected bytes (`-` marks rejection).
