# Agent API read views

Dark, unsigned and disconnected. Run `just check-actors actors/agent-api-views` in
the pinned shell. The worker implements query operations for the operations host.
It receives no selection set, changes no application state and emits no effects.

## Inputs and results

- `plan` receives the visible kind catalog and a typed query. Normalize a scalar
  reference to a one-element `refs` list and preserve array form with `bulk`.
  In filters, scalar equality and membership both use `values`. A one-hop link
  uses `relation` and `related`. Expand entries carry a name, take and select.
  Only the presence of a cursor crosses this boundary as `page`.
  The proposal describes the root, sources, cost before admission, and any
  direct keys. Description queries return display text, including pointer
  results. Give the actor only allowed links, sections and facts.
- With a complete bounded snapshot of index rows and a verified offset, a
  find query can also return a projected page. Map `rows` to items and
  `states` to refinement pairs. The next offset needs Rust verification and
  signing. Full cards, expansion hydration, facet reads, source differences,
  entity tags and snapshot bindings still use Rust.
- `events` takes a bounded, already scoped raw window in sequence order.
  Rust strips thought and attachment data, preserves sequence boundaries
  and supplies only safe text, block types, plan entries and tool summaries.
  Supply the raw update kind for tool updates. Page boundaries are selected
  before tool folding. The presence of `after` selects forward traversal.
- `help` counts an already filtered operation list by topic. `problem` renders
  read guidance from an authoritative code, optional operation and safe
  argument echo. Rust owns the code, revision, static SDK, topic visibility,
  and every action and receipt.

Rust must validate every proposal against the original request, principal,
current rights, source and cost limits. Never use proposed names or offsets
directly to read a file or access another scope. Keep the existing deadlines
and output caps. A missing worker yields `operation unavailable`. A stalled
query fails at the host deadline (10 seconds). Neither failure commits a
reply. Resolve the operations journal retention and deletion requirements
before routing any user data here.

## Large inputs and fallback

The operations host caps each serialized turn and reply at 1 MiB, including
the envelope. Measure UTF-8 bytes after serialization. For a transcript,
Rust can trim each message chunk to 4,001 Unicode scalars before packing.
The visible maximum is 4,000, so the extra scalar preserves the truncation
flag even when chunks coalesce. Keep tool titles whole. If an event field
still exceeds its contract bound (65,536 scalars for a title or lifecycle
detail), or the complete window or index exceeds the byte cap, keep the
Rust answer. The same applies to an oversized reply. Never drop events,
split the index or change page boundaries to make a turn fit. Even 2,000
events or 4,096 rows within their count limits can exceed the byte cap.

## Parity

The Bun tests share 26 discovery, filter, refusal and paging expectations
with the Rust query fixture. Both readers also check the complete answers
in `tests/edges.json`. Run the Rust test `agent_api_view_edges` with
`--nocapture` to export the Rust answers. Only repeated input is abbreviated.
Worker replay covers synthetic successes and a
malformed request. No live endpoint or complete replacement of the Rust
reader is exercised.
