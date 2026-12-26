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

The Bun tests share 26 discovery, filter, refusal and paging expectations
with the Rust query fixture. Worker replay covers synthetic successes and a
malformed request. No live endpoint or complete replacement of the Rust
reader is exercised.
