# Session core

The only native entry is `pub fn decide(input: &[u8]) -> Option<Vec<u8>>`.
One UTF-8 JSON `Session.CoreCall` gives one `CoreReply` with at most one
action. On rejection keep the input and commit nothing. The types come from
`packs/session/contract.tsp`. Run `bash crates/session-core/generate.sh`
from the new workspace to regenerate them using the shared Rust generator.

The Wasm module has no imports. Within one actor input the Pack can make
several synchronous calls. For each, call `alloc(len)` (1–131072 bytes),
write the request to the returned offset in exported `memory`, call
`decide(offset, len)`, then copy `result_len()` bytes from the returned
offset before allocating again. A negative allocation result or empty
reply refuses the call. All three functions take and return i32 values.

The Pack binds the session, checks the Stop target and who may resume,
references native text and deduplicates submissions. The cursor references only the
current attempts. A gap prevents dispatch until contiguous evidence arrives.
An unknown write or start waits for evidence. A negative result never
requeues the item. Stop holds subsequent work through completion. During a
gap it only sets the hold, with no remote action. A fresh candidate ID comes
from the caller. Native commit must check it against durable history, enforce
limits and authorize each effect. The cursor alone cannot prove delivery.

## Event and Stop contract

The native transcript assigns one dense sequence per session, starting at
one and continuing through worker replacement. The join supplies only that
sequence in `Source.sequence`. The link replays missing Machine positions
before admitting later frames. Machine positions remain source metadata.
Only accepted echo, question, finished and exit events advance `through`.
Ready, status, conversation IDs and ordinary updates consume no session
number. The Pack verifies the session. Exit requires the current worker
epoch even when idle or starting, and needs no `Source.attempt_id`. The
other three events require the exact active attempt as well.

A queue hold and a pending Stop are independent. A person's new Stop may
target the same open turn with a fresh ID after proof of non-write or
once the gap closes. Neither outcome releases the queue. While a Stop
is unresolved its ID blocks another Stop.

Run `bash crates/session-core/check.sh` from the new workspace with the
workspace tools available. Set `WASM_TOOLCHAIN` to a Rust prefix containing
the wasm32-unknown-unknown standard library and Clippy if the default toolchain
lacks them. The check builds a digest-named module, compares both implementations
to the same exact response bytes, and runs the Pack stories in a temporary copy.
Each blank-line-separated recording gives the case name, request, and
expected bytes (`-` marks rejection).
