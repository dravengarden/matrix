# Reader-first Machine Session terminal-deletion journal

The resident Machine opens `state_dir/session-deletions` before accepting any
runtime peer. A closed schema-1 record binds terminal Session IDs to the
configured Machine ID and optional Service ID. Owner mismatch, malformed data,
unknown schema/fields, duplicate IDs and oversized records refuse startup;
only an absent committed file means an empty namespace. Serialized identity
is storage identity, not authorization or a Machine security-domain incarnation.

A loaded terminal ID enters the broker cancellation set before Welcome.
Its surviving worker cannot reconnect, an old `EnsureSession` cannot adopt it,
and reset cannot clear it. This is a permanent slot fence; it does not yet
supply a fresh same-ID Session incarnation or worktree ownership.

## Source writer candidate

The private writer is tested through the real core IPC path. It commits a
sorted snapshot using a new staging file, file sync, atomic rename and directory
sync before deletion side effects or positive acknowledgement. Namespace
creation also syncs its parent. Storage failure leaves the existing worker and
registry untouched, returns a negative acknowledgement and fences further
journal writes/admission in that owner. A rename followed by failed sync is an
unconfirmed partial outcome, not a rollback or a confirmed deletion.

The namespace holds one exclusive file lock and retained directory/lock handles.
Replacement ends admission. Cancelled broker serving drops its monitor task so
an orphaned monitor cannot retain the namespace lock. Uncommitted staging files
are retained and never replayed. The namespace accepts at most 4,096 terminal
IDs, 4 MiB of committed JSON and 512 bytes per ID; exhaustion refuses new writes
rather than evicting prior deletion decisions.

## Production admission

Ordinary and bootstrap builds stay read-only. No request, CLI flag or runtime
environment variable can enable their writer. The dedicated
`matrix-machine-writer-host-release` (retained workers) and
`matrix-machine-writer-release` (the commit's own workers) compile the writer
capability and exact clean Git revision into their native executable. On Hawk it also requires the
administrator-owned component profile to select that exact native executable
and matching schema-1 writer source, plus a valid existing root reader floor
for the configured Machine and exact namespace. Refusal occurs before journal
open or broker binding. Authority files are bounded regular files opened with
no-follow/nonblocking flags; root directories, profile link ownership and
non-writable authority permissions are checked. The profile is rechecked before
startup admission completes. This is startup selection, not a revocable lease
against independent administrator or same-user actions.

The [production writer release](releases/plugin-deletion-production-writer-2026-10-04.md)
is active on Hawk with writer true and the accepted worker generation retained.
Positive terminal-deletion acknowledgement follows file and directory sync;
loaded decisions fence cold worker admission. Historical volatile deletes are
not reconstructed or migrated. The exact old/new production writer matrix
covers ACK/dedup, SIGKILL/reopen, exclusive ownership, storage/lock failures,
reader-only fallback and startup authority refusal. Four pre-ACK checkpoint
boundaries remain separately tested in private library fixtures; no production
checkpoint hooks, power-loss or supported-device acceptance is claimed.

Machine reader release metadata declares `sessionDeletionJournal` with
`readerSchema: 1` and `writerSchema: 0`; dedicated writer releases declare `1/1`.
The Columbus component owner accepts
schema-1 writer declarations only behind an already established valid root
reader floor; a writer candidate cannot originate that floor. Unsupported
schemas and foreign lanes refuse. It requires a declared schema-1 reader whenever
a committed deletion entry exists. Its checks cover dispatch, locked candidate
and fallback admission, profile restoration and interrupted recovery, including
already-healthy predecessor and Git-pinned candidate paths. Corrupt or dangling
entries cannot be treated as absent state. Before a root floor is established,
empty reader namespaces remain compatible with a legacy fallback; pending files
are not committed evidence. The
[owner writer-admission release](releases/plugin-deletion-owner-writer-admission-2026-10-04.md)
records source guards and actual host activation while retaining the writer-disabled
Machine. Release metadata does not enable its runtime writer.

The component owner now persists a root-owned reader floor after retaining an
already accepted compatible fallback. It syncs that floor before profile
mutation. The floor binds the Machine, dataset path and exact reader anchor;
an empty or missing user-owned dataset no longer admits a legacy reader.
Malformed or mismatched owner state fails closed. The first reader-only
transition from a legacy artifact remains possible; the next activation
anchors that accepted reader. No historical deletion records are reconstructed.

Explicit Machine recovery is limited to a declared compatible reader in the
candidate's exact worker generation. The independently accepted target must
pass remote/active/candidate ancestry, is retained through interruption, and
is revalidated before restoration. A missing or changed target cannot select
the legacy predecessor. Its actual revision and generation enter the recovery
receipt. Cross-generation recovery remains unadmitted for Machine.

Machine maintenance can now select a new compatible target for one exact failed
transaction through `--recover-transaction`. The journal must still await
rollback and retain maintenance authorization; a completed transaction cannot
reuse that approval. The new target must declare the reader, keep the failed
candidate's exact worker generation, pass the owner floor/dataset checks and
integrate fresh main, active provenance, the failed candidate and any previously
selected recovery revision. Selection retains an independent GC root and
archives the original decision before replacing the journal. It changes no
success receipt before the existing rollback, health and pinning engine runs.
Unavailable or changed selected targets never revive the predecessor. The
[same-generation repair release](releases/plugin-machine-repair-2026-10-03.md)
records owner tests and activation; no production failure was seeded.

The owner now bounds journal, success-receipt and existing recovery-selection
archive reads to 64 KiB each; its floor remains limited to 8 KiB. It opens only
regular files without following final symlinks or blocking on FIFO admission,
and limits bytes read after file metadata inspection. Journal/receipt JSON and
reader declarations/floor require exact field names and reject duplicate or
unknown keys, case aliases and trailing values. Existing canonical schema-1
records remain readable. Refusal leaves owner evidence unchanged. The
[bounded owner-state release](releases/plugin-owner-state-2026-10-03.md)
records the parser/control fixtures and host activation. This does not add
cross-generation or writer admission.

The published owner descendant also validates journal and success-receipt
transaction IDs with the explicit repair command's generated-format rule.
Missing, null, empty and malformed IDs refuse before recovery effects or
history filenames can use them. Compatible recovery keeps the original ID even
when the recovered revision changes. The
[transaction identity candidate](releases/plugin-transaction-identity-2026-10-03.md)
passed its gates and clean Hawk build, but host activation was initially refused
before switching by two unrelated failed OVH observation units. Authorized
successor-revision observations subsequently passed 21/21 samples on each host.
An obsolete JMS probe with removed test inputs was separately archived and
retired with explicit user authorization; no JMS network acceptance is claimed.
Owner source `e516fc8c` then activated successfully on Hawk with passing health
checks. Machine and Controller PIDs stayed unchanged; 16 of 17 worker/keeper
PIDs were retained, with the remaining exited stale worker recycled by the
existing broker on session revive. The host transaction's ordinary failed-unit
refusal policy remains unchanged. Production deletion writing remains disabled.

The owner journal also admits only its eight written phases. Missing, null,
unknown and receipt-only terminal phases refuse before automatic recovery can
rewrite intent or mutate the profile. `recovery-selected` requires the
Controller or Machine lane and a nonempty explicit target/revision, so loss of
a selected target cannot revive the implicit predecessor. Existing valid
commit and rollback replay remain unchanged. The
[journal phase release](releases/plugin-journal-phase-2026-10-03.md) records
three-lane rejection/reopen fixtures and successful Hawk owner activation at
Columbus source `193565d0`; no invalid production phase was seeded.

Journal and success-receipt maintenance authority must agree with the lane:
Machine requires true, while Controller/Web cannot carry Machine authority.
Missing, null or false original Machine authorization refuses before automatic
recovery, active-revision acceptance or explicit repair effects. A later
invocation's flag cannot substitute for the original record, and refusal does
not rewrite authorization. Existing invocation requirements and valid replay
remain unchanged. The
[maintenance authority release](releases/plugin-maintenance-authority-2026-10-04.md)
records ten invalid-record fixtures, compatible production receipt inspection
and successful Hawk owner activation at source `ab151b1e`; no invalid production
authorization was seeded.

Published owner source `f5096b38` also requires clean direct children of
`/nix/store` for journal candidate/predecessor and receipt release/active/
predecessor paths, sharing explicit recovery's path predicate. Prefix-only
subdirectories, traversal and redundant separators refuse without normalization;
empty optional predecessors keep bootstrap semantics. Existing manifest,
lane and reader checks remain necessary. The
[canonical store-root release](releases/plugin-store-root-2026-10-04.md)
passed 32 path fixtures, its full gates and clean Hawk build. After explicit user
instruction to go live, two terminated Stormbird tasks were archived and retired,
preserving the paused wave and making no Stormbird rollout acceptance claim.
Owner source `f5096b38` activated successfully on Hawk with passing health checks.
Machine, Controller and all 17 worker/keeper PIDs were retained in the bounded
samples; the host gate's ordinary failed-unit policy remains unchanged.

Ordinary rollback now opens each nonempty predecessor with `ValidateSource`
and requires the journal's lane before restoring a profile or restarting a
service. Unavailable, incomplete and wrong-lane predecessors refuse at target
selection. Machine bootstrap remains a valid ordinary predecessor; explicit
recovery retains candidate-only admission and never falls back. Interrupted
recovery can persist its rolling-back intent before this refusal, so it does
not preserve every structurally valid journal byte. The
[rollback predecessor release](releases/plugin-rollback-predecessor-2026-10-04.md)
records three-lane fixtures and successful Hawk owner activation at source
`8ad13670`, with the 17 worker/keeper PIDs retained in bounded samples.

Older host activators and older portable installers/launchers remain outside
this finite guard. Updated portable paths refuse committed terminal state
outright; compatible portable recovery readers remain unadmitted. A finite
independently supplied old/new declared-reader release pair
and disposable test-executable process crash/reopen/failure fixtures now pass.
Writer-release acceptance and the remaining recovery authorities are still
open; production writing remains disabled. Release metadata is a build-owned
claim, not authorization.

The [activation authority audit](plugin-activation-authority.md) identifies the
actual unrestricted-root and same-user write bypasses. The user selected keeping
sudo rights: administrators stay trusted, and supported deployment is constrained
to the installed owner. Independent old root-capable tools and same-user portable
installers are outside that guarantee; strong actor isolation is not selected.

The [installed-owner release](releases/plugin-installed-owner-2026-10-04.md)
now pins supported dispatch to the installed immutable owner and retires the
caller-built `candidate` transaction option before fetch/build/dispatch.
Controller failed-rollback repair defaults to `installed`; owner changes use
host releases. Hawk source `e4a2b363` activated successfully with unchanged
sudoers hashes, Machine/Controller PIDs and all 16 observed worker/keeper PIDs.
This selected administrator boundary does not fence independent old root tools,
and it opens no production writer or portable compatible-reader admission.

Portable `DesiredComponent` now carries an optional closed
`session_deletion_journal` claim, restricted to the singleton Machine host,
schema-1 reader and disabled writer. Declared readers sign a distinct
`cowboy-component-v4` transcript including the compact canonical declaration;
absent/null claims preserve exact legacy v3 bytes. Adding, changing or stripping
the claim cannot reuse a signature across those domains. Controller manifest
acceptance and Machine preflight reject invalid declarations. This is signed
metadata, not a portable floor or recovery authorization: even a valid declared
reader still refuses committed portable state, and the production writer stays
off. The publication transcript is specified in
[Machine operations](machine-operations.md#component-publication).

The [signed reader-claim release](releases/plugin-portable-reader-claim-2026-10-04.md)
records complete gates, preserved v3 transcript/signature mutation fixtures and
successful separate Controller/Machine activation at source `406471a2`. All
16 observed worker/keeper PIDs were retained; only each owning daemon restarted
in its own stage. A first stale candidate refused before dispatch and was rebuilt
from fresh main. No new signed production component record or portable admission
was published, and deletion writing remains disabled.

## Portable refusal gate

Portable component declarations now bind a Session deletion reader schema,
but persistent reader/recovery admission is not established. A Machine-host reconcile
refuses any committed deletion entry before fetching a payload, before probing
it and before publishing active/rollback/command links. Other component kinds
retain their existing admission. A probe-created record refuses publication;
verified staging and probe effects are not rolled back.

Reconcile also checks staged Machine host bytes against the downloaded,
digest-checked and publisher-signed artifact before running a probe and again
before publishing pointers. Raw hosts must remain regular files with identical
bytes. Archive hosts must retain the exact regular-file/directory tree, including
companions and empty directories; changed bytes, extra entries, links, special
entries and ambiguous archive paths refuse. Expected archive contents are parsed
before extraction. Existing cache entries are checked, not silently repaired.
An authenticated probe may leave effects behind, but modified host bytes cannot
publish. This does not authenticate a cached host on a later launcher start,
bind bootstrap recovery, create a persistent portable floor or fence a concurrent
administrator writing the cache. Subsequent portable launcher authentication
retains the authenticated original package and rechecks the cached manifest
signature, package digest, exact payload contents and active/command selection
before exec. Missing legacy package proofs refuse; they need a fresh signed
reconciliation. The bootstrap diagnostic advertises `host_cache_guard: 1`, and
install/refresh refuse an older deletion-only bootstrap before changing an
installation. The installer-selected bootstrap and configured publisher key
remain trusted. Subsequent portable floor support retains the first declared
signed reader anchor before selection publication, and prevents downgrade or
bootstrap fallback even over an empty namespace. It binds the canonical state
namespace, fixed deletion dataset, normalized publisher key and exact signed
anchor proof. The private, bounded floor is not replaced or cleared by updated
tools; cache pruning retains its anchor. Floor-bearing installation and recovery
remain closed; the signed enrolled refresh described below preserves a complete
authenticated selected cache and the existing floor.
The current bootstrap diagnostic advertises `host_cache_guard: 2` and is checked
against both committed-state and floor refusal fixtures before installation.
See the [portable floor release](releases/plugin-portable-reader-floor-2026-10-04.md).
See the [cached-startup release](releases/plugin-host-startup-integrity-2026-10-04.md). The [staged-host integrity release](releases/plugin-host-cache-integrity-2026-10-04.md)
records that narrower boundary.

Installation and refresh check the same gate before changing bootstrap payloads,
identity or launcher configuration. Newly generated launchers run the
installer-owned bootstrap's `--check-portable-session-deletion` diagnostic
before selecting active or bootstrap hosts. The diagnostic checks namespace entries and authenticates selected cached host
bytes and any retained floor anchor; it opens no Machine stores or Controller
connection. A
bootstrap without this diagnostic fails closed. A healthy empty or staging-only
namespace retains existing behavior. Committed files, directories and dangling
symlinks all refuse; invalid namespace entries and inspection errors do not
become empty state.

Before replacing a bootstrap, the current installer probes the caller-selected
executable with a cleared environment and temporary HOME/XDG/state. Empty state
must report the exact read-only guard result without creating state; a synthetic
committed entry must return the specific refusal without changing that entry
or opening stores. Each probe has a five-second deadline and bounded parsed
output. A pending probe is killed as its own process group and reaped on exit.
Install/refresh check before copying payloads or changing configuration;
register also checks before binding local origin or creating identity. This
prevents a new guarded launcher from being paired silently with an old bootstrap.
It is a compatibility check of caller-selected installation code, not a sandbox
or signed reader/recovery admission.

The current installer now captures all three bootstrap payloads into an owned
mode-0700 temporary bundle before either probe. Both diagnostics execute that
copy, and install/refresh publish from it without reopening caller paths.
Register retains the same captured bundle across local identity creation and
installation. Replacing original paths during a probe cannot substitute the
installed host or companions. Success and refusal drop the owned temporary
bundle. Capture is sequential, not an atomic upstream bundle-version snapshot;
trusted candidate code and its external dependencies are not sandboxed or made
immutable. The [bundle snapshot release](releases/plugin-bootstrap-snapshot-2026-10-03.md)
records the exact packaged installer acceptance.

Rejected Welcome reconciliation no longer requests a host restart. This keeps
a refused candidate from repeatedly exiting its healthy resident reader.
These are bounded refusal checks, not a portable reader declaration, persistent
floor, signed recovery selection, atomic writer transaction or power-loss
acceptance. Older installers can still replace their own launcher; this slice
does not fence that independent authority. The production writer remains off.

## Evidence boundary

Source fixtures close and reopen the journal, and restart in-process broker
owners over real Unix IPC. They confirm pre-Welcome worker refusal, old launch
refusal, terminal reset refusal, failure without Stop or registry effects,
read-only compatibility, owner mismatch, bounded input and exclusive ownership.
Additional fixtures launch disposable broker OS processes from the freshly
compiled test executable. They SIGKILL at staging, file-sync, rename and
directory-sync boundaries, then reopen from a fresh reader process over real
Unix IPC. Pre-rename staging is never replayed; published terminal records
fence workers before Welcome and reject both ordinary and adoption-only
launches. An acknowledged deletion survives writer and subsequent reader
SIGKILL. Foreign logical owners and invalid committed storage refuse startup;
a storage failure refuses the ACK and further admission in its existing owner.
Every child is killed or exits and is reaped. All checkpoint hooks and child
entry points are test-only.

These fixtures are not an independently supplied old/new release-executable
matrix, power-loss simulation, supported-device acceptance or native resume.
Visibility after rename and SIGKILL is not proof of power-loss durability or
a successful deletion ACK.

A separate opt-in integration fixture starts two independently supplied
immutable Nix Machine releases with different source revisions and native ELF
digests. The declared schema-1 readers preserve a synthetic committed record
through old/new/old SIGKILL and reopen. Both refuse malformed, incompatible,
foreign-owner, oversized-by-record-count, nonregular and symlinked committed
inputs before binding the broker. Empty and staging-only namespaces retain
volatile deletion behavior without writing or replaying records. This is one
exact Linux reader pair, not an undeclared legacy-reader admission, a host
activation transaction or a production writer-release acceptance.

Continuous Session incarnation, worktree ownership and general state leases
remain separate from this finite terminal-deletion dataset.

The [Hawk reader release](releases/plugin-session-deletion-reader-2026-10-03.md)
records exact source/build gates, writer-disabled observation and bounded
production continuity separately from writer admission.

The [component compatibility release](releases/plugin-session-deletion-compatibility-2026-10-03.md)
records the installed Hawk owner guard, declared reader envelope and live
generation/continuity observations separately from the remaining writer gate.

The [reader-floor release](releases/plugin-session-deletion-floor-2026-10-03.md)
records the root-owned persistent floor, actual undeclared-artifact refusal and
bounded same-generation recovery fixtures. Older recovery authorities and
writer acceptance remain separate.

The [process-crash acceptance](experiments/plugin-session-deletion-process-2026-10-03.md)
records the disposable process matrix, source gates and remaining release
boundaries. It changes no production writer or deployment admission.

The [immutable reader-pair acceptance](experiments/plugin-session-deletion-releases-2026-10-03.md)
records the exact release revisions, native and launcher digests, isolated
31-process matrix and remaining writer/host recovery boundaries.

The [portable refusal release](releases/plugin-session-deletion-portable-2026-10-03.md)
records the source guard, executable launcher tests and Machine release receipt.

The [bootstrap compatibility release](releases/plugin-bootstrap-guard-2026-10-03.md)
records pre-copy probe checks and exact old/new installer refresh controls.

### Signed pre-floor bootstrap packages

The installer accepts a closed singleton reader-only v4 manifest and local exact
three-program archive through `--bootstrap-manifest`, `--bootstrap-artifact` and
`--artifact-public-key`. Signature and whole-package digest are checked before
any bundled code runs, and captured payload bytes are checked after the required
guard probe and before publication. Floor and committed namespace absence are
rechecked after that probe. Existing floors still refuse signed installation or
refresh. This does not create a floor or enable the writer. See
the [signed package release](releases/plugin-signed-bootstrap-bundle-2026-10-04.md)
for bounds, native acceptance and remaining selection/recovery authority.

The subsequent [startup authentication release](releases/plugin-bootstrap-startup-authentication-2026-10-04.md)
retains the original manifest, archive and all three payloads in a fresh private
generation. Its launcher first runs a captured installer-owned verifier, outside
the publisher package, to authenticate those bytes and independently check local
namespace/cache/floor admission. Only then does publisher code run. Refresh never
overwrites the selected generation. Existing installations need an explicit
pre-floor signed refresh to adopt this launcher; there is no automatic migration.
Floor-bearing installation, missing-cache recovery, publisher rotation and
committed portable deletion admission remain closed. The verifier, launcher and
configured key remain administrator-owned authority; same-user mutation is not
fenced and signed probes are not sandboxes.

The later [signed refresh release](releases/plugin-floored-signed-refresh-2026-10-04.md)
admits refresh of an enrolled Machine with a valid existing floor, signed retained
anchor and complete authenticated selected cache. It authenticates the candidate
package before contacting the Controller or executing its guard, then rechecks
the floor's exact bytes and both pointer targets after the probe and before
launcher publication. The publisher must match the existing floor. New enrollment,
unsigned refresh, missing-cache recovery, damaged anchor/floor, key rotation and
committed deletion state still refuse. Refresh does not select a different cached
host, replace the floor or enable the writer.

The subsequent [floor selection recovery](releases/plugin-floor-selection-recovery-2026-10-04.md)
adds an explicit offline `cowboy-machine-install --restore-floor-selection`
command with `--state-dir` and `--artifact-public-key`. It authenticates the intact
retained anchor and floor before filling missing selection pointers to that exact
anchor. An existing pointer must already resolve to the anchor; foreign, damaged
or non-symlink selections refuse without overwrite. Partial completion can be
resumed, and complete selection is checked by the normal startup guard. No
publisher code, Controller request, store repair, floor rewrite or bootstrap
fallback occurs. Missing/damaged anchor packages, committed deletion state and
key rotation remain closed; no deletion writer is enabled.

The later [exact anchor package restoration](releases/plugin-anchor-package-recovery-2026-10-04.md)
adds paired `--anchor-manifest`/`--anchor-artifact` inputs to the explicit recovery
command on Linux. The supplied canonical signed proof and original artifact digest
must match the existing floor exactly. Only a completely absent generation can be
published from a validated private snapshot with atomic no-replace rename; intact
generations are authenticated idempotently, and damaged/conflicting generations
are retained without repair. Whole-cache loss and exact dangling anchor pointers
can then recover to that original anchor. This never selects a new version, changes
the floor, fetches an unsigned URL, probes publisher code or enables the writer.
Non-Linux package rebuilding, damaged-generation replacement, key rotation and
committed deletion admission remain closed.

The subsequent [explicit damaged-anchor quarantine](releases/plugin-anchor-quarantine-recovery-2026-10-04.md)
adds `--quarantine-damaged-anchor` to that command only with both original evidence
inputs. Default recovery still refuses damage. The explicit path verifies the
original proof, stages a complete authenticated replacement and atomically
exchanges it with a regular damaged anchor directory on Linux. Retained damage
lives under a private state-level quarantine outside ordinary cache pruning, and
the successful command reports its path. No damaged bytes or links are executed;
missing-floor reconstruction, publisher rotation, committed deletion admission,
non-Linux exchange and writer activation remain closed.

The subsequent [streaming startup verifier](releases/plugin-cache-streaming-authentication-2026-10-04.md)
removes whole-artifact allocation from ordinary cached startup authentication.
It hashes the regular artifact before parsing and binds the archive's observed
compressed stream, including trailing bytes, to a second digest check on the same
descriptor. Fixed byte buffers preserve valid large-package admission; archive
path/hash metadata still scales with entry count. Publisher, floor, directory,
payload and pointer authentication remain unchanged, with no additional recovery
or deletion-writer authority.

The subsequent [bounded startup key input](releases/plugin-cache-key-input-2026-10-04.md)
uses recovery's regular-file, no-follow and 16 KiB publisher-key checks for
ordinary cached startup too. FIFO, key symlink, oversized and invalid UTF-8 inputs
refuse before cached code execution. This changes no floor, publisher or writer
authority; configured keys must use regular files, as already required by recovery.

The subsequent [logical namespace identity fix](releases/plugin-deletion-namespace-path-2026-10-04.md)
retains the caller's absolute namespace path without resolving its final link
before no-follow directory admission. Initial linked namespaces refuse before
lock creation or broker binding; replacing a parent alias invalidates the held
logical directory identity. It changes no production writer admission or schema.

The [immutable private-writer acceptance](experiments/plugin-deletion-immutable-writer-2026-10-04.md)
now supplies two independently built Nix test ELFs for real writer IPC, ACK/dedup,
exclusive ownership, four SIGKILL commit boundaries, storage/lock failures and
old/new/old fixture reader reopen. Actual production readers also reopen original
writer-produced schema-1 evidence. The fixture component/lane is nondeployable
and refused by the installed owner. This closes an immutable test prerequisite,
not production writer release/admission, power-loss or portable writer authority.

The subsequent [production writer acceptance](releases/plugin-deletion-production-writer-2026-10-04.md)
records the exact real release-binary matrix and Hawk writer-enabled activation.
The earlier reader-only/portable milestones above retain their historical scope;
portable writer authority and continuous ownership remain unadmitted.
