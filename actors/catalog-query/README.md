# Catalog find and diff

This unsigned, offline view consumes one admitted query over scoped Card
indexes. It complements the existing catalog Card builder. No live reader,
signer or authority is installed. Run `bash actors/dev.sh actors/catalog-query`
in the pinned [Linux or Mac shell](../README.md).

Rust supplies only visible, safe references, links and fields, enforces the
profile and query plan, verifies the cursor, and owns the final byte budget.
Pass the six index fields and ordered links for each Card. Normalize exact
equality to a one-element values list. One related-kind predicate is allowed.
Use the verified offset as start. Both snapshots of a diff must be complete
for the plan, including tombstones and the evidence for the live side.

The result tags distinguish find, diff and query_too_expensive. Refinements
carry named state and count fields for the Rust pairs. The optional next
offset is input to the host's cursor writer. It conveys no right to resume.
The host retains source metadata, direct reference lookups, facets, expansion
and route resolution. On missing facts or either body exceeding 1 MiB, keep
the Rust path. Never split an index or return a partial diff.

The Rust recorder at `8edf8adaf11139b78f34696292041023b14bc6a1` used
`components/server-agent-api/src/server/agent_api/query/eval.rs` with
synthetic admitted inputs. It ran Snapshot insertion, matching, refinement,
project, item, difference and the page loop from execute. It replaced only
the cursor with its offset and adapted the page to the tagged contract.
Replay compares serialized bytes with serde_json preserve_order, including
non-BMP ordering, duplicate replacement, link matching, the five-state cut,
both live directions, absent tombstones, revision-only changes, the 320-byte
row limit and the 7168-byte page cut.
