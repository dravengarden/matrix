# Client session list

Offline read-only projection of the ordered client rows in
`src/core/session_broadcast.rs`. No route, storage, send or worker start.
Run `bash actors/dev.sh actors/session-list` in the pinned Linux or
[Mac shell](../README.md). Replay needs no Rust build.

Rust takes one snapshot, filters by visibility, excludes orchestrated
children and strips internal fields. It keeps the sequence, permissions,
provider policy and every column outside `Row`. Supply a single fact with
the display order, unique visible live sessions, and already projected
left-out rows in their original order. Empty facts give an empty list.
Only the last lifecycle event matters. Rust supplies pinned, failed and
paused observations, all relevant schedule times, and the whole milliseconds
remaining after saturating subtraction of elapsed idle time. The computed
offer is display data only. Retain the Rust answer if the snapshot or answer
cannot fit 1 MiB, or a timestamp exceeds the safe integer range.

The successful events in `tests/replay.json` were recorded at
`8edf8adaf11139b78f34696292041023b14bc6a1` by running Rust
`build_session_list`, `derive_session_meta`, `visible_provider_offer` and
`refused_start` against a synthetic in-memory Hub. The recorder selects
the fields in `Row` with the serde attributes and declaration order of
`components/store/src/model.rs`. It uses a fixed elapsed clock of zero and
the supplied remaining duration. The tests compare the serialized answer
bytes, including omitted fields, duplicates, missing IDs, left-out rows,
history precedence, wait precedence and automatic update timing.
