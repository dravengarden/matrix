# Owned native navigation candidate

Zed `1.10.0` introduced a private adapter resource primitive, not a public Code
navigation API. A native LSP definition/reference query may open target buffers;
it is resource acquisition, not one more `content_read` variant. Production owned
Review navigation remains closed pending independent acceptance of the deployed
core authority, original-runtime routing, destination consumer and native pair.

The `1.11.0` candidate adds exact destination handoff and fixes native target
registration, discovered by running a nonempty stdio LSP against the actual
server. It remains private; no Service/Web navigation API is enabled.

The `1.12.0` source candidate adds an exact-pair support probe for the separate
[Machine core continuation](plugin-machine-buffer-navigation.md). That protocol-21
path owns original connection/runtime routing and destination reservations;
generic forwarding and the Service/Web consumer remain closed.

The `1.13.0` [native text reader](plugin-native-text-reads.md) supplies bounded
complete-text observations through an explicitly opened ordinary destination
owner. It does not enable the navigation consumer or renew old target positions.

The `1.13.3` source candidate selects private server `1.0.1` with
[individual native input budgets](plugin-native-input-bounds.md): bounded LSP
framing before allocation and bounded actual file reads before native buffer
construction. That milestone does not accept aggregate acquisition or whole-query
refusal and is not permission to open production navigation admission.

The `1.14.0` source adds a separate [whole-query native route](plugin-native-navigation-budgets.md)
with aggregate pre-acquisition location/target budgets, original-worktree-only
opens and typed refusal. Its candidate acceptance
is separate from the `1.13.3` evidence; Unknown/recovery and production admission
remain unchanged.

The `1.14.1` [single-use Open candidate](plugin-native-open-once.md) removes the
ordinary Open path's implicit close/reopen fallback and fences new acquisition
after an unobserved Open, including both destination handoff stages. Existing
known reads/releases remain available. Private server `1.1.0` is unchanged;
native close acknowledgement and independent recovery are still separate.

The `1.15.0` [native close candidate](plugin-native-close-confirmation.md)
selects private server `1.2.0` and confirms exact original-peer removal before
reporting last-owner release. Lost native close replies remain uncertain with no
replay; this does not add independent recovery or background-task quiescence.

## Finite ownership contract

The `1.28.0` release uses private server `1.13.0` navigation protocol
two. Its original-operation receipts recover a lost completed reply through
Query; source changes, malformed results and actual native Unknown outcomes
remain fenced. This source change alone establishes neither publication nor
production installation, public navigation authority or native conformance.

`prepareBufferNavigation` accepts an existing open buffer lease, complete
content identity, an exact UTF-16 point and one of the five existing navigation
kinds. It validates the original native mirror and allocates a non-recycled
`nav:` ID before any native query. Preparation is effect-free and expires after
30 seconds, including time waiting for admission. Its random instance and
disjoint ID space cannot be substituted for an ordinary buffer lease. Serialized
IDs are not grants.

`bufferNavigation` accepts only Execute, Query or Release. Execute rechecks the
original owner, native ID and captured epoch, retains a source pin, and records
Unknown before dispatching the one native query. Repeated Execute returns saved
state. Query may observe the original native receipt, bound to its server
instance, transport peer, operation ID and exact query bytes; neither reopens a
path nor dispatches another LSP request. A recovered complete response passes
the same source-epoch, target-share and ownership checks as the initial reply.
Lost socket observers do not cancel an admitted handler. Actual task
cancellation, timeout, malformed or oversized results keep Unknown and the
original pin.

Successful results capture original target native IDs, exact content identities,
mirror epochs and UTF-16 ranges while retaining the active-map lock through
query/capture and the mirror lock through commit. Paths are bounded relative
display metadata, never subsequent lookup authority. This first primitive admits
only the source's original native worktree; external/dependency worktrees are
explicitly refused. The complete result is validated before local target pins
are installed. It never reports truncated or partially valid success.

The result may precede Zed's asynchronous target State/last Chunk. Before
capture, a bounded five-second wait observes only those original native IDs,
rechecking the source epoch. Missing shares, stream loss or timeout retain
Unknown; no fallback open or LSP retry fills the gap. Target-count limits are
checked before waiting, and incomplete/invalid mirrors cannot become success.

Protocol two shares and registers the complete target set in the same native
state update that stores its completed receipt. Existing language-server
registrations retain their native reference counting. Recovery needs no extra
registration RPC; Query does not register or pull diagnostics. Retained requires
a final epoch check under the mirror lock. Registration is never hidden in a
read, and completion does not promise that every language server has finished
initialization. The earlier protocol-one route used separate registration ACKs.

There are at most 32 live navigation groups, 256 result locations and 32
distinct target native IDs per group. Duplicate locations share a resource pin.
Only effect-free preparations expire; retained and uncertain groups cannot be
evicted to free capacity. The `1.14.0` native route checks aggregate raw results
before opening targets. These bounds are not a global native memory/liveness
guarantee: later loads, range validation or observation failure can still leave
an uncertain acquisition, and background work may outlive the query handler.

Unknown acquisition retains a process-wide admission fence because an unobserved
target ID could alias another buffer. New opens, navigation and synchronization
are refused. Existing safe reads and releases that retain another native owner
remain possible. Last-owner native removal waits for navigation recovery, so
it cannot invalidate an unknown target. No timeout or Release silently clears
uncertainty. Native receipts are bounded to 64, with no eviction and monotonic
per-peer operation histories. Receipt retirement happens only after local
retention, before group release; a full retirement queue preserves the local
ticket. Retired operations can never execute again. Refused or truly unknown
acquisitions still need independent cleanup; absence is not proof of no effect.

## Reading and releasing a destination

`readBufferNavigation` selects an index in the original retained result,
supplies that exact content identity and uses the closed language/symbol/hover
query union. It validates the original target owner and epoch before and after
the read. An edit followed by undo is not fresh authority, even if the text hash
matches. Saved Query results are historical observations, not live coordinates.
A target remains owned after the source view releases its ordinary lease or
files disappear. This primitive does not read current text from disk or create a
destination view.

Release uses captured keys/native IDs and removes only the group's source/target
pins. It never canonicalizes a pathname, adopts a replacement or writes source
files. Native-ID aliases are counted across active pathname entries: removing
one entry cannot close another owner's native buffer. Since `1.15.0`, all
last-owner IDs are submitted as one bounded native close batch under the active-
map lock. Local pins are removed only after the original native instance echoes
the exact complete set as Closed. Failure or lost observation retains every pin
and ReleaseUnknown without replay. Earlier candidates confirmed enqueue only.
Neither outcome proves background-effect drain, filesystem restoration or
post-effect recovery; see the [close contract](plugin-native-close-confirmation.md).

## Exact destination handoff

`prepareNavigationBuffer` selects an original retained destination index and
exact content identity. It reserves an ordinary buffer lease, without a native
open, registration, file read or ownership change. That reservation shares the
existing 1,024-slot capacity, 30-second inert expiry and non-recycled ID space.

`openBufferLease` on this origin rechecks the original navigation group, target
ID, content, epoch, owner and admission after waiting for locks. Final epoch
validation, pin insertion and Open commit have no intervening await. A cancelled
waiter remains effect-free; a lost socket reply can observe the same prepared ID
as Open, without allocating a replacement. Parent release before Open refuses;
a same-path/same-content later group cannot substitute for it. No pathname is
re-resolved, even if source or target files disappeared.

After Open, the ordinary owner is independent: the parent navigation group can
release source and other targets, while that exact destination continues through
the existing content-bound reads, fresh navigation preparation and explicit
release. Handoff does not renew old navigation positions, supply target display
text or grant synchronization. Source-path and navigation origins form a closed
Rust enum, so a failed handoff cannot fall through to path-based open.

## Core boundary and acceptance

The Machine source explicitly refuses all four private commands before generic
runtime selection. Neither a read lease nor an optional worktree field can
bypass that check. The separate protocol-21 Machine continuation does not relax
this check; the dedicated Service admission and owned client contract remain
separate gates. The private adapter and consuming Zed Plugin are versioned
together.
The `1.10`–`1.13.2` candidates retain server `1.0.0`; `1.13.3` selects the
separate input-bounds server `1.0.1`; `1.14.0` selects the whole-query server
`1.1.0`; `1.15.0` selects the close-confirmation server `1.2.0`.
The upstream Zed revision, all third-party dependency pins and historical
component-registry entries are untouched.

Deterministic private-transport tests cover nonempty targets, duplicate
locations, source release/deletion, same-ID aliases, disconnected observers,
cancellation, source/target edit-undo, capacity/expiry,
malformed/foreign/oversized results and failed close enqueue. The existing
isolated `zed-native-sync-conformance` harness exercises all five actual native
plaintext query kinds and nonempty cross-file queries through a separately
launched deterministic stdio LSP. It checks complete target content, non-BMP
UTF-16 ranges, one-use execution, retained source ownership, shared-owner sync
refusal, independent handoff with no native I/O and path-free read/release.

`just zed-native-navigation-conformance <immutable-adapter> <immutable-server>`
additionally drives the final static pair through its real private Unix socket.
It discards an actual handoff reply, observes that original lease without
resending Open, releases the parent after deleting source/target paths, reads
the retained destination and checks each fixture document's one open/close.
Both gates use disposable homes, closed environment, isolated network/PIDs and
an explicit test-only LSP executable; no ambient language tools or downloads
complete the fixture. Neither establishes production language semantics, a
deployed consumer, universal close acknowledgements, global native allocation
bounds or independent recovery. Plaintext alone still proves no nonempty destinations.

The candidate has connected acceptance through the supplied Controller/Machine
pair, including authenticated Service ownership and independent destination
reads. That does not accept the intended deployed consumer or a native upgrade.
Before production cutover, still required:

- Accept the actual deployed Machine continuation and exact signed native
  generation through an enrolled original-connection consumer.
- Verify implemented Service/principal/Session ownership and client destination
  scopes on supported devices, including complete text/position binding without
  legacy fallback or automatic target synchronization.
- Bound aggregate retained history/background effects and provide independently
  authorized native recovery; local release is not verified native cleanup.

Zed `1.28.0` was published and installed on Workshop on 2026-11-06. The composite
digest is `sha256:dad653c9635f6fb850e22dea62840ccb9b1a55dbc24453cc25215d17b71a36b7`;
the fixed install operation `workshop-zed-1-28-0-converge` completed with Machine
receipt `applied`. Public artifact bytes matched the signed package, adapter
and server digests. The final immutable pair passed native navigation and
actual install/drain conformance before publication. Production diagnostics
returned gopls `document_current`, and the running adapter and server executable
paths selected that exact generation. This verifies installation and ordinary
diagnostics, not the pending production owned-navigation consumer acceptance
listed above. General DAG execution, state
leases and independent recovery remain in the
[completion ledger](history/plugin-refactor-completion.md).

The original candidate acceptance
records the `1.10.0` plaintext and deterministic-fixture milestone. The
handoff acceptance records the
exact `1.11.0` artifacts, four actual nonempty-LSP static-pair runs, full source
gates and eleven connected regressions, including the remaining native allocation
and ambiguous-outcome boundary.
