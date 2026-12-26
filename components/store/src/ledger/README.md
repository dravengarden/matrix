# Ledger boundary

This directory exposes a first, unused facade over the existing writer. Its
client holds a transaction for one host-selected domain. It can retain or
release objects in that domain and send checked input in the same commit.
The host owns the writer, recovery evidence, scope, digest and validator.
A replay trusts the original digest. Never let a caller choose the digest.
Keep a backup guard alive until the last referenced object has been copied.

Run `bash components/store/src/ledger/check-api.sh` from the repository root
in the pinned shell. It compares the SQL file set and hashes and the simplified
public API from the workspace toolchain. Use `--print` to inspect a proposed
record. Review additions against the unchanged client in `client.rs`.
The limit is 300 lines, including automatic trait implementations. The record keeps their polarity
and type but omits compiler-generated conditions on private fields.

Existing callers still use the original module. Before measuring stability,
register typed operations for the remaining domain rows, replace cross-domain
casts and raw readers in the host, and supply storage format and limit data
from the host. Move implementation files together after the concurrent edits
land. Preserve the SQL bytes, recovery checks and snapshot pins.

`just structure-check` compares the SQL file set and hashes and checks
`callers.txt` against Rust files naming `actor_ledger` outside the implementation
and facade. Remove a path when its last reference goes away. Use the facade
where possible. If a migration needs an operation it lacks, add the caller
path to `callers.txt` in the same change for review. Make the list shrink-only
in the change that completes the facade. The full gate runs the rustdoc comparison in
`just test-rust-sources`.

Before counting API additions, cover writes without a turn, domain installation,
origins at open, completion with a report and journal replay.
