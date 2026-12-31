# Plugin publication (S4)

> Old Matrix only. Use protected `release/old-matrix` at `444e09200a`.
> Activation, publication and convergence are frozen through retirement.
> For new Matrix on main use `next/install/README.md`.
>
> The old checkout lacks the publication guard. Never run its publisher.
> The prepared guard in `tools/publish-plugin-release.ts` checks the old
> source and the complete identities in `tools/old-matrix-releases.json`
> before writing. Each SHA-256 covers the compact packer JSON in field
> order except the package transport URL and signature. Binding a runtime
> changes this identity. Keep unknown bindings closed. Existing verification
> of signatures and artifact bytes remains required.


Release each Plugin as an independent artifact. Keep Agent Provider transports,
adapters, gateways, model clients, and other implementation dependencies private
to the payload; Matrix users install only a named Plugin version on a named
Machine. Paths and commands are relative to the Matrix repository root.

## Plugin kinds

The first-party Plugins live under `plugins/<id>/`. Agent Plugins use
`plugins/<id>/provider.json` payloads:
`claude-code`, `codex`, `grok`, `claude-deepseek`, `codex-deepseek`, and
`deepseek-harness`; `zed` uses `contract.json` plus its isolated adapter. Each
source builds independently even though this repository owns their common SDK
and release tooling.

Workspace extensions are data-only `workspace_extension` Plugins (payload 1,
Plugin SDK 1.9+, outer release schema 3). GitHub is `plugins/github`; build with
`just plugin-build github` and use the same immutable sign/verify/publish path.
Require signed temporary lifecycle/dependency tests, bounded CLI projection and
the generic Extensions browser gate. Verify old Catalog readers skip the exact
new envelope before publication. New-kind installation also requires capable
installation-journal readers; Catalog compatibility alone is not that floor.
The user-managed CLI connection port is separate from Agent authentication and
private executable dependencies. See `docs/workspace-extensions.md`.

Telemetry backends are data-only `telemetry_backend` Plugins; use the same generic artifact
URL, sign, verify and publish commands. Never add Provider auth or runtime
artifacts. OTLP schema 2 requires Plugin SDK 1.8+/Machine protocol 9+; retained
schema 1 uses SDK 1.7+/protocol 8+. Require closed route validation,
signed temporary install/upgrade/rollback/uninstall and HTTP failure tests.
OTLP tests must decode official client SDK protobuf fixtures, check cumulative
metric aggregation/dedup, and verify partial success is not retried. Never
claim Machine/Worker/agent-internal spans from a Controller dispatch span.
Installing is distinct from enabling export: exact Controller selection and
Machine-private `telemetry.json` policy are both required. Do not read or
publish the private endpoint/token policy as release evidence; check bounded
delivery receipts instead. See `docs/telemetry-plugins.md`.

For Service installation journal changes, run
`just plugin-install-reader-conformance <matrix.json> <new-receipt.json>`
against immutable Controller active, next-transaction recovery and cold roles.
Require all 174 schema-one/schema-two/populated/absent/corrupt/foreign-identity
checks, including two real process opens, exact Machine receipt preservation and
saved-ID observation without replay, including a workspace-extension record. Bind those roles
to the actual host profiles and bootstrap closure separately; candidate-only
fixtures do not establish the production reader floor. Keep new installation
admission (including the old generic installer) paused until both actual Service
and Machine floors are accepted. This test does not prove Machine installation
effects, production Operator authority or restoration,
and does not authorize installing a Plugin. See `docs/plugin-install-journal.md`.

For Machine installation attempt changes, also run
`just plugin-machine-install-reader-conformance <matrix.json> <new-receipt.json>`.
Require all 84 checks across immutable Machine active, next-transaction recovery
and cold roles, including two opens, exact historical/changed-identity queries,
pending-slot fences, retryable staging failures, uncertain activation fences,
workspace-extension receipts and missing/corrupt authority rejection. This is a reader
codec gate, not installation-effect or restored-generation acceptance. Keep
Machine attempt admission disabled until the actual host reader floor and the
corresponding Service coordinator are accepted. See
`docs/plugin-machine-install-attempts.md`; no production Plugin installation is
authorized by running these disposable fixtures.

Before enabling a fresh durable installation writer, also run
`just plugin-install-connected-conformance <matrix.json> <new-receipt.json>`.
Its supplied active Controller/Machine pair must execute five real isolated
HTTP flows: install and same-bytes reinstall, lost Applied receipt (the real
90-second deadline), disconnect after Applied, disconnect before step delivery,
and Controller crash after Applied. Each of the nine supplied reader pairs
independently reopens the same stopped result twice (45 checks, 90 cold reads).
Require exact intent/receipt checksums, new installation incarnation, retained
unknown fences and no mutation/query on duplicate requests or restart. Recovery
readers remain allowed to pause fresh installs; never require them to write in
order to prove readability. This gate uses genuine disposable password login
and enrolled Machine authentication, not production Operator authority, Agent
authentication projection, compensation, physical power-loss or native worker
generation acceptance. No production Plugin installation is authorized.

For managed telemetry binding/recovery reader floors, use the repository-owned
`just telemetry-reader-conformance <matrix.json> <new-receipt.json>` from clean
committed source in the pinned Linux shell. It executes immutable Controller
and Machine readers against populated temporary journals, including interrupted
attempts, schema-two audits, subsequent head changes and corruption. Require
all supplied active/rollback/cold roles and both cold reads; for writer-host
Machine roles use `just telemetry-reader-conformance-privileged <matrix.json> <new-receipt.json>`
and require `accepted: true` and `full_coverage: true`. Health alone and
an empty production ledger do not establish compatibility. The closed receipt
must not contain private policy, credentials or raw logs. Independently bind the
matrix to the actual host profiles, next-transaction recovery target and active
closure's bootstrap outputs; a historical `previousRelease` is not necessarily
the next transaction's target. Keep writes closed until those floors are
accepted. See `docs/telemetry-reader-conformance.md`; this does not replace the
signed Victoria runtime gates or authorize a host refresh.

Managed background policy additionally uses
`just telemetry-background-startup-conformance <matrix.json> <new-receipt.json>`
for all supplied immutable Controller roles. Require core/local recording to
survive stale or unresolved binding evidence with optional export stopped, while
corruption and invalid explicit configuration still fail. This synthetic policy
gate does not accept actual host-role provenance, full production configuration,
writer admission, Machine startup or cross-end delivery. Accept those separately
before cutover; see `docs/telemetry-background-startup-conformance.md`.

For writer-policy startup and finite-purpose acceptance, additionally run
`just telemetry-writer-conformance <matrix.json> <new-receipt.json>` against
every immutable Controller/Machine role. Require independent binding, recovery
and Service resolution admission, exact malformed/foreign-policy rejection,
loss of unsubmitted previews on restart, durable receipts and duplicate reads
without replay. This uses synthetic local Operator/peer authority only; it does
not accept production credentials, connected cross-end transport, signed Plugin
delivery or the full owned configuration. Keep that cutover separate; see
`docs/telemetry-writer-conformance.md`. Test-only harness changes do not require
activating new runtime artifacts merely to update their source-manifest revision.

For authenticated cross-process telemetry acceptance, run
`just telemetry-connected-conformance <matrix.json> <new-receipt.json>` across
all nine Controller/Machine role pairs. Require actual fixture password login,
enrolled protocol-18/19 connections, one-use previews, select/revoke/restore,
lost-ACK observation without resend, independent recovery/Service resolution,
and durable reads after both processes restart. Require all five flows (45 role
results), including managed OTLP intake/queue/RPC/HTTP delivery through the real
signed fixture exporter to an isolated protocol receiver. Verify partial success,
503/429/redirect refusal, lost export ACK/disconnection without resend, dedup,
independent local recording, revoke/restore fencing, stale and active restarts,
and explicit per-signal activation. The byte-preserving fault proxy must never
fabricate a reply; correlate bounded request/payload hashes with actual receipt
and receiver counts without publishing raw telemetry or destination policy.
This uses temporary signed Victoria installation and identities, not production
credentials, a real Victoria database, external delivery or complete owned
configuration. See `docs/telemetry-connected-conformance.md`; it does not by
itself authorize production policy cutover or complete P2.

For real database ingestion/query acceptance, additionally run
`just telemetry-victoria-conformance <matrix.json> <databases.json> <new-receipt.json>`.
Require every role pair against explicit immutable VictoriaLogs/Metrics/Traces
executables, actual correlated log/trace identities and cumulative metric
values, same-store graceful database reopen and no replay after Matrix restart.
This gate permits only disposable storage and isolated loopback; never add a
production URL, credential or existing data-directory input. Keep the 45-flow
protocol/fault gate separate. Bind database versions to the intended target
independently; a supplied triple, synthetic Operator and graceful reopen do not
accept actual host policy, production authentication, crash durability or P2
cutover. See `docs/telemetry-victoria-conformance.md`.

Before accepting intended Controller telemetry configuration, run its actual
`serve --check-plugin-hosts` as the Service owner with the intended arguments and
environment. Require `telemetry.schema` to equal
`dravengarden.cowboy.telemetry-policy-preflight/v1` and the expected closed
writer/background policy results; an older host-only success does not check
these settings. This reuses startup validation without creating an identity,
opening storage or granting authority. Legacy selection/fence, Machine policy,
Operator, current binding and delivery remain explicitly unchecked. Do not print
private policy/environment or mistake this preflight for full production
startup or cutover acceptance. See `docs/telemetry-policy-preflight.md`.

The corresponding Machine configuration-only check is
`matrix-machine --state-dir <absolute-state-dir> --check-telemetry-writer-policy`,
using the exact immutable candidate as the actual Machine owner. Require schema
`dravengarden.cowboy.machine-telemetry-writer-preflight/v1` and the expected
closed writer state/purpose declarations. It neither opens the resident journal
nor reads Provider/enrollment/destination state or contacts the Controller.
Effective enrolled ownership, installation, binding, Operator and delivery remain
explicitly unchecked; declarations are not writer grants. Do not print private
policy/environment, treat an older binary's missing diagnostic as acceptance,
or activate/restart Machine merely to run this read-only check. See
`docs/machine-telemetry-writer-preflight.md`; production maintenance and cutover
remain separate boundaries.

Before changing a Provider, read the Living Specs for
[Agent Provider contracts](../../specs/domains/provider-contracts.md),
[Plugin releases](../../specs/domains/plugin-releases.md),
and [Provider account isolation](../../specs/domains/accounts/provider-accounts-and-isolation.md),
then the implementation reference
[`docs/plugin-packages.md`](../plugin-packages.md) completely.
Then read the selected source manifest and the repository-owned build and
release entrypoints. An external Provider may own a separate checkout; in that
case resolve it and read its nearest `AGENTS.md`, manifest, lock, and commands.
Never invent a command that its repository does not own.

## Preserve the boundary

- Treat `(plugin_id, plugin_version, artifact_digest)` as the release unit and
  `(machine_id, plugin_id)` as the installation slot. Provider identity exists
  only inside an Agent Plugin payload.
- Keep ACP and equivalent transport or adapter details inside the Provider.
  Do not add them to ordinary Matrix labels, settings, cards, install dialogs,
  or version selectors.
- Pin every executable and protocol implementation used by the Provider to an
  exact immutable version and digest. Reject ranges, moving tags, `latest`, and
  unversioned runtime downloads.
- Disable dependency-owned auto-updaters. A dependency change always produces
  a new Provider artifact and Provider version.
- Do not upgrade a Provider dependency through Matrix core, host NixOS, or a
  Machine-wide package. A required core contract change is a separate task.
- Keep release and installation separate. Publishing makes a version available
  in the Catalog; it never installs or upgrades that version on a Machine.
- With an authorized Machine upgrade, an agent may use the Controller's
  explicitly enabled `matrix operator` host delegation. Follow
  [`docs/agent-driven-plugin-release.md`](../agent-driven-plugin-release.md)
  for exact release selection, operation identity, durable receipts and
  postflight. This uses the normal installer and requires no browser cookie.
- Keep Provider authentication owned by Matrix Service. Plugin release work
  must not perform login or mutate active credentials. Named subscriptions use
  the [Provider account lifecycle](../../specs/domains/accounts/provider-accounts-and-isolation.md):
  a selected Machine may execute native login for a Service-owned,
  recipient-bound grant. This does not make the Machine the account owner or pin
  the subscription to that Machine.
- Keep lifecycle effects on their typed surfaces: Service login/logout on
  `setup`, Machine install on `empty`, and Machine upgrade/uninstall on
  `settings`. The exact installed package owns a Machine card's layout; a newer
  release is only an upgrade target until activation succeeds.
- Treat Machine credentials as versioned projections of the selected
  Service-owned account and grant. Legacy `default` credentials retain their
  existing contract. Named rotating credentials require independently verified
  native grants per recipient; never clone one refresh lineage across Machines.
  Provider dependencies cannot silently switch accounts or create unmanaged
  credential stores or updaters. The named-account admission gate must remain
  closed until that lifecycle passes its acceptance tests.

## Verify the candidate

Run the Provider's complete deterministic gate inside its documented toolchain.
In addition, require all applicable Provider gates below:

- Validate generic Plugin package schema 1 and release schemas 1-3 plus the
  payload-specific schema (Provider payload 2 and Agent runtime binding 2
  today); recompute
  requirements from the actual UI IR, runtime contract, authentication
  contract, component release, and artifact matrix.
- For host behavior, require release schema 2 to bind the exact
  `.hostbundle.json` into the outer composite digest and signature. Validate
  `PluginHostSpec`, closed renderer/slot ownership and every signed runtime
  reference through the shared Plugin SDK. Browser-executable `ui/**` and
  unbound or independently signed host sidecars are not release inputs.
- For Authentication payloads, validate schema-1 OIDC or schema-2
  `local_password`/`webauthn` and their host ownership together. Local protocols
  require a bound host and exactly empty public configuration; all
  Authentication bundles contain only `host.json`. Build examples with
  `just example-auth-bundle <id>`; do not put credentials or Controller policy
  into the package. `just example-auth-build-all` covers these sources.
- For Code Intelligence schema 2 (Plugin SDK 1.6+), require its complete exact
  adapter/server graph, typed command/socket/state bindings and bounded
  readiness command. Reject extra or missing targets/components and ambient
  executable lookup. Code payload schema-1 packages are retained legacy inputs,
  not complete owned-runtime candidates. Do not confuse the Code payload with
  the outer release schema: hostless Code payload 2 still uses release schema 1.
  For Zed, build with
  `just zed-plugin-runtime-build <artifact-base>` and run
  `just zed-plugin-conformance <absolute-adapter> <absolute-server>`. The latter
  exercises real binaries through temporary signing, Machine installation,
  worktree/buffer leases, uninstall drain and retained-generation reactivation;
  it does not install on a registered Machine. The private Nix recipe requires
  a static Linux adapter and the exact server; a copied Nix ELF with a store
  interpreter is not a portable artifact.
  The private conditional-sync server additionally requires its source-owned
  native GPUI/filesystem gate and `just zed-native-sync-conformance
  <immutable-server>`. Require deterministic edits/undo/owner changes at each
  asynchronous boundary, retained original-ID outcomes, bounded source reads,
  actual native event propagation and restart refusal. Barriers are test-only.
  A native single-peer check does not establish exclusive adapter ownership or
  core write authority; keep the public effect closed until both are accepted.
  See `docs/plugin-native-buffer-sync.md`.
  Adapter synchronization changes also require the same-ID multi-owner/alias
  admission, one-use Apply, Pending/Unknown retention, disconnected observer,
  exact-content outcome, capacity and original-ID cleanup gates described in
  `docs/plugin-buffer-sync-owners.md`. Keep private socket purpose declarations
  distinct from core grants; generic Machine Code forwarding must not enable
  these effects before an accepted authority/routing continuation exists.
  Owned navigation changes additionally require the bounded acquisition,
  original-target/content/epoch, disconnected observer, cancellation/Unknown,
  alias release and generic-forwarding refusal tests in
  `docs/plugin-owned-navigation.md`. Run `just zed-native-navigation-conformance
  <immutable-adapter> <immutable-server>` for the final pair: all five nonempty
  query kinds, exact UTF-16/content, target registration, one-use execution,
  original-ID handoff after a lost reply, and independent target reads/releases
  after parent/path removal. Also require registration-failure/Unknown retention
  and handoff cancellation, ABA, capacity and parent-release refusal unit gates.
  The deterministic test-only stdio LSP is not production language semantics,
  a native allocation budget, general close acknowledgement or a public consumer;
  the historical plaintext-only result accepts no nonempty LSP destinations.
  Keep generic forwarding and Service/Web navigation closed until separate
  acquisition authority, exact-runtime core handoff and connected consumer
  acceptance exist. Machine continuation changes additionally require protocol-21
  Site and connection checks, queued expiry/revocation, one-use execution,
  Unknown/ReleaseUnknown retention, original-runtime loss, bounded capacity and
  ordinary destination-route ownership tests in
  `docs/plugin-machine-buffer-navigation.md`. The signed temporary lifecycle
  gate now runs a test-only nonempty LSP in isolated network/PID namespaces:
  prepare destinations before uninstall, open them on the original runtime
  afterward, and read/release after parent/path removal. Synthetic core authority
  does not accept an enrolled Service/browser consumer, native acquisition
  budgets or independent recovery.
  Before a core owned-buffer/Review cutover, additionally run
  `just code-buffer-connected-conformance <input.json> <new-receipt.json>`.
  It connects supplied immutable Controller/Machine releases and the exact
  native pair using disposable enrollment, password login and a temporary
  signed Code installation in isolated network/PID namespaces. Require all
  thirty-three checks, including live authenticated Code installation into an empty
  slot, original-ID release and no replay across held actual replies,
  uninstall/path removal, connection replacement and Controller restart. The
  protocol-20 Service synchronization extension also requires actual shared-owner
  refusal, explicit preparation/confirmation across uninstall, loss of one real
  Apply reply through the normal timeout, original-ID observation without replay
  and separately completed retirement. Require receipt schema v13; historical
  v2/v3 results do not accept Service navigation. The protocol-21 extension
  also requires all five nonempty navigation kinds under actual product auth
  and enrollment, lost real Execute/Release replies without replay, ordinary
  destination handoff after uninstall, reads after parent release/path removal,
  and replacement/restart refusal. The explicit hashed test-only stdio LSP is
  never an ambient or packaged dependency. Its synthetic answers do not replace
  intended-consumer/native budget/device acceptance. Keep private Service
  navigation admission default closed; protocol 21 alone cannot enable it.
  Complete native-text changes additionally require the original-owner/revision
  pagination, UTF-8 boundaries, edit/undo ABA, content mismatch, bounded complete
  hashing and cancellation-without-next-page gates in
  `docs/plugin-native-text-reads.md`. The connected v5 extension must read a
  multi-page destination after parent/path removal; v4 does not accept it.
  Budget-outcome changes additionally require the actual native oversized-diff
  refusal, lost real Apply reply through the normal timeout, original-ID Budget
  observation, unchanged text/source and explicit retirement in v6 check 19.
  Historical v5 does not accept that extension. Foreign/partial refusals and
  local timeouts cannot clear Unknown; all four typed readers and the browser
  confirmation surface must preserve one-use Apply and independent retirement.
  See `docs/plugin-sync-budget-outcomes.md`; native rejection is not restoration.
  Session read-route changes additionally require v7 check 20: exact complete
  core file paging with a non-BMP page boundary, then original-cursor refusal
  after authenticated Machine reconnection and Controller restart, with no
  additional Machine dispatch and `410/no-store/no-ETag`. The older v6 chain
  does not accept this read-route extension or Machine-owned filesystem identity.
  Buffered read-authority changes additionally require v8 check 21: hold the
  real core file reply, revoke its disposable original login through the product
  logout API, and require `401/no-store/no-ETag` without retry or further
  dispatch. An independent original login must remain usable. Historical v7
  does not accept this extension or continuous principal epochs; never use a
  production cookie or edit a live database to exercise it.
  Legacy language-query authority additionally requires v9 checks 22–25 for
  diagnostics, hover, navigation and outline: already-open source, held real
  reply, original product-API logout, `401/no-store/no-ETag`, subsequent refusal
  without dispatch and independent-login success. Require exact query counts
  and no implicit acquisition, release, reload or retry. Historical v8 does
  not accept this extension. A refused navigation reply is not native
  destination cleanup or independently authorized post-effect recovery.
  Ordinary owned-buffer outcome authority additionally requires v10 checks
  26–28: hold real Open, Query and Release replies, revoke only the admitting
  disposable login, and require `401/no-store/no-ETag` with no extra dispatch.
  The core must still retain the actual outcome under its original ID. An
  independently authenticated original user observes Open without reopening,
  explicitly queries/releases the original native owner, and observes terminal
  Release without resending it. Historical v9 does not accept this extension;
  response refusal cannot discard effect evidence or claim compensation.
  Continuation failure/deadline changes additionally require v11 checks 29–31:
  actual owned-read, synchronization Query and navigation Query replies lost
  after original-login logout, normal transport timeout, `401/no-store/no-ETag`,
  no revoked-login dispatch and independent original-ID observation without
  replay. Keep all earlier cancellation/lost Apply/Execute cases intact. Require
  source no-dispatch/no-consumption tests at an already-expired deadline and
  owned-read drain after observer cancellation across both native waits under
  the original total budget. Historical v10 does not accept this extension;
  timer expiry is not proof of remote cancellation or native cleanup. See
  `docs/plugin-continuation-finalization.md`.
  Machine-owned Workspace root identity additionally requires protocol 22 and
  v12 check 32: read a separate advertised root, replace that directory with a
  different object holding the same path and the same bytes, and require the
  Machine to refuse the next read before touching it, with `410/no-store/no-ETag`
  and exactly one dispatch. The Controller must then answer from no cache,
  ETag or continuation for that root, and an explicit inventory refresh must
  mint a new identity and restore reads. The Session fixture root must be
  untouched throughout. Historical v11 does not accept this extension; the
  Controller may never mint, derive or default an incarnation, and a refusal is
  an ended observation, not a rollback, an undo or proof that an already
  dispatched read stopped. See `docs/plugin-machine-workspace-identity.md`.
  Controller-executed reads additionally require v13 check 33: restart both
  processes with the Machine declaring local mode and the Controller naming it,
  then read a separate advertised root with **no Machine command at all**,
  refuse a replaced root with `410/no-store/no-ETag` and still no command, and
  restore reads by explicit inventory refresh. Anchor every assertion on the
  relay's command count; identical bytes prove nothing about which party read
  them. Historical v12 does not accept it. A permission is never an assertion:
  naming a Machine must not convert a remote connection into a local one.
  See `docs/plugin-local-root-identity.md`.
  Run `just code-buffer-browser-conformance <absolute-firefox>` for all twenty-four
  cases. No partial text, stale snapshot, timeout or old host may trigger a path
  read, reload, automatic retry or implicit new owner. This reader does not
  accept an intended navigation view, native acquisition budget or device.
  Browser navigation continuation changes additionally require the shared actual
  Service/Web wire fixture and all seven navigation cases in that owner suite.
  Check original Open intent, pre-dispatch group capacity, one-use Execute,
  observer cancellation, source cleanup fencing, query-only lost Execute/Release,
  exact 202 no-admission handling and identity-loss redaction. Refuse unsolicited
  destination IDs. Destination handoff changes also require the shared actual
  Service/Web destination fixture and all six destination browser cases: opaque
  original targets, capacity before POST, lost/cancelled reply adoption into the
  same ordinary slot, explicit separate Open, independent child release, inert
  expiry, immutable receipt IDs and identity-loss redaction. Historical Prepared
  receipts must never reset or revive children. Pending slots cannot be evicted,
  re-POSTed or repaired by path. This is not intended Review consumer acceptance
  or native pre-allocation budgets. See `docs/plugin-browser-buffer-destinations.md` and
  `docs/plugin-browser-buffer-navigation.md`. Keep production acquisition closed.
  See `docs/plugin-service-buffer-navigation.md` and
  `docs/plugin-service-buffer-sync.md`.
  Restart refusal is not restoration; fixture teardown is not native recovery.
  See `docs/plugin-code-connected-conformance.md`. This changes no production
  account, installation, runtime generation or component and does not authorize
  a Machine upgrade, Review activation or physical-device acceptance.
  Browser synchronization changes additionally require the shared Rust/Web
  wire fixture and `just code-buffer-sync-browser-conformance <absolute-firefox>`
  alongside the owner/content, product-context and cleanup browser regressions.
  Check one-use confirmation, stale previews, unknown-result retention,
  cancellation-safe retirement and ordinary-buffer exclusion using the actual
  core owner and React surface. Read `docs/plugin-browser-buffer-sync.md`;
  synthetic HTTP/browser evidence never replaces the connected native gate,
  actual Review integration or supported-device acceptance.
  Review source-consumer changes additionally run `just
  review-code-browser-conformance <absolute-firefox>` and the connected gate
  against the candidate Controller (including its actual manifest selection).
  Check displayed LF equality, incomplete-file refusal, cancelled queued/active
  reads, retained original cleanup and content-change fencing of old Apply
  confirmations. `bufferMode` is selection, not authority; never downgrade an
  already-owned view. This gate is not owned navigation/diff integration or
  supported-device acceptance. See `docs/plugin-review-owned-consumer.md`.
  Working-diff consumer changes also run `just review-diff-browser-conformance
  <absolute-firefox>`. Require complete-file hashing, all-new-side-line/EOF
  validation, actual CodeMirror old/new-line clicks, projection replacement even
  for equal source, bounded original-context pagination and no legacy/native
  refresh fallback. Staged/history views cannot borrow working-file positions.
  See `docs/plugin-review-owned-diff.md`; this is not old-side snapshot or
  navigation destination ownership.
- Run the trusted Matrix UI IR type checker; reject invalid component props,
  message payloads, reducers, state transitions, effects, capability use, or
  resource bounds. Require Rust package validation and TypeScript Catalog
  validation to agree on lifecycle-effect surface ownership.
- For UI schema 2, validate responsive wrapping, bounded vector gradients, and
  the closed activity indicator/label unions in both implementations. Reject
  unknown strategy fields and any Provider-ID branch in the host renderer.
- For SDK 2.3+ host integration schema 2, validate the required Transcript
  presentation contract in both implementations. Accept only `timeline`,
  `workcell`, `signal`, or `terminal` with bounded density, active-label, and
  current-surface tokens. Reject host-schema downgrade smuggling, unknown
  fields, arbitrary style values, and any Provider-ID branch in the Transcript
  renderer.
- For SDK 2.4, validate the closed Service authentication presentation derived
  from the typed auth methods. An all-`secret_input` Provider must render API-key
  status/actions/modal copy; other current method graphs render account copy.
  Reject disabled-action clutter, arbitrary Provider labels/styles, and any
  Provider-ID branch in the authentication renderer.
- Validate signed `configuration.options` policy. Provider-specific option
  ordering, layout, and lifecycle availability belong in the package; reject
  a Matrix Web branch on a Provider-specific configuration option ID.
- Validate signed `host.tool_presentations` links and their closed renderer
  IDs. Reject Provider-ID/tool-name dispatch tables in Matrix Web.
- Validate every package-selected behavior profile and runtime command against
  the closed SDK contract. Exercise the real initialize and session lifecycle
  when the Provider owns a hermetic conformance harness.
- For SDK 2.1+ runtime graphs, validate every `component_command` and
  `sidecar_url` link on every platform. Gateway behavior, capability, private
  component, session sidecar, auth-environment forwarding, and readiness must
  agree exactly. Reject fixed Machine-global ports, host profile/resource
  paths, shell templates, or ambient CLI/adapter/gateway fallbacks in an exact
  package.
- Exercise each declared sidecar with its released component: allocate a fresh
  loopback port, start it with the declared listen argument, require the exact
  health path within the timeout, launch the ACP entrypoint with resolved
  bindings, and prove worker teardown reaps the sidecar. Run old/new generation
  sessions concurrently when a Provider has sidecars so upgrade drain cannot
  be satisfied by sharing replacement runtime bytes.
- For Agent Plugins, `just plugin-runtime-probe <release> <artifact-root>` hashes and probes the
  actual target's artifacts in private temporary homes. Despite its generic
  command name, this harness currently accepts only Agent payloads. Code uses
  its package-owned runtime builder and `zed-plugin-conformance` gate above;
  an Agent-kind rejection is not Code runtime evidence. On Linux,
  `just agent-worker-conformance <release> <artifact-root> <absolute-worker>`
  drives the real detached worker in a loopback-only network namespace with
  fake auth. Add `--previous <release> --previous-artifacts <root>` for distinct
  generation coexistence and `--receipt <path>` for durable local evidence.
  This checks ACP initialize/session-new, declared sidecar paths and ports,
  worker stop and descendant drain; it never prompts a model. Upstream startup
  that needs an unimplemented network/auth fixture is an unresolved gate, not
  permission to use Service credentials or downgrade the expected result.
  Receipt paths must be new: successful evidence is private, atomically
  create-only and never overwritten. Add `--failure-receipt <different-new-path>`
  to record a failed attempt's exact observed identities, completed checks,
  worker digest and failure phase without copying logs, exception messages,
  environment or credentials. This separate diagnostic is not acceptance and
  never changes the failing exit status. Failure before the older worker is
  ready does not prove a new-version regression or successful coexistence.
  For an explicitly authorized broken-generation migration investigation,
  `just agent-generation-failure-isolation <release> <artifacts> <worker>
  --previous <release> --previous-artifacts <root> --receipt <new-path>` is a
  separate diagnostic: the candidate must remain ready through an old worker's
  explicit pre-native-session rejection and verified fixture cleanup. Timeout,
  handshake, artifact, post-native-session and cleanup errors fail the diagnostic.
  Its distinct receipt says `release_accepted: false` and coexistence
  `not_proven`; it is not a substitute for the normal gate, existing-session
  resume/history acceptance, authorized retirement, or production publication.
- Native ABI changes run `just native-plugin-conformance` on an arm64 Mac
  from committed Git source. This compiles the production bridge into a fresh
  Simulator WKWebView fixture. It does not replace full product-shell builds,
  Associated Domains or physical-device/login acceptance.
- Run unit, integration, failure-path, authentication-state, and upgrade tests.
  Never put real credentials in fixtures or logs.
- Core product permission continuation changes require the actual Hub mutation
  gates in `docs/plugin-product-permission-lifetimes.md`: no-poll role ABA,
  queued-request refusal, no mid-request privilege promotion, unchanged-role
  and unrelated-user continuity, foreign-core rejection, mutation unwind and
  bounded retention of ended generations until their last holder drops.
  Exercise buffered response redaction and preservation of owned native
  outcomes independently. Retain the actual connected Code regression gate;
  its existing logout cases do not claim HTTP role-mutation acceptance. Never
  open the closed single-user permission API or modify production policy to
  manufacture that evidence.
- Run applicable typed Service-authentication tests with hermetic bundles.
  Cover generation compare-and-swap, per-Machine sealing/materialization,
  exact-release temporary-executor and candidate binding, logout wipe, and the
  invariant that uninstall does not log out the Service.
- Prove every declared OS and architecture has a matching artifact. Test each
  supported target or use the repository's accepted cross-platform evidence.
- Build from a clean committed source and verify the package contains the
  expected exact dependency pins, runtime command links, contract fingerprints,
  and no undeclared fields.
- Run the compatibility check against the minimum supported and current Matrix
  Web, Controller, and Machine contract inventories. A live ACP handshake is
  behavior evidence, not a substitute for artifact interface validation.

Do not release when any deterministic gate, platform target, interface check,
runtime binding, or required authenticated smoke test is unresolved.

For every first-party Plugin, the minimum package gate is:

```bash
nix develop -c just plugin-check
nix develop -c just check
```

Agent Plugin changes additionally run `nix develop -c just provider-check` for
the capability payload and private runtime graph.

`just plugin-build <plugin-id>` is the independent data-only package build.
It writes `dist/plugins/<plugin-id>/<plugin-id>.cowboy-plugin` plus an
unsigned, deliberately unbound release envelope. `provider-check` checks the
typed runtime lock and npm lock payloads and builds all six separately so a
shared SDK change cannot leave one Provider un-linkable. An unbound envelope
may be reviewed in Web but is never installable.

Do not run package-building gates concurrently with runtime binding, signing,
reader acceptance or publication in the same worktree: `plugin-check`,
`provider-check` and `just check` can overwrite `dist/plugins` with unsigned,
unbound envelopes. Finish those gates first, or prepare the release in a
separate clean worktree at the exact accepted commit. If a gate rebuilt the
package, repeat binding, signing and verification before using it as a release.

External publishers can consume the immutable `.#matrix-plugin-pack` Nix output;
`matrix-plugin-pack version` reports the exact SDK tool version. Their own
repository still owns build, sign, verify and publish recipes and release
authority. A shared tool artifact does not require importing Matrix source or
borrowing its working directory.

## Publish and verify

Publish only when the user requested a release and the Provider repository's
release authority permits it.

Before writing any new release into a live Catalog, check its exact bytes with the
currently running Controller and its automatic rollback predecessor as readers,
not just the candidate Controller. An older reader may reject the entire
Catalog on refresh or restart. If either cannot read the new format, keep the
candidate outside that Catalog until an owned reader-compatible bridge or a
transactional Catalog/configuration cutover has been accepted. Restoring only
the Controller executable does not undo Catalog bytes, generated host policy,
or Plugin migrations. Controller restart authorization does not implicitly
authorize the separate NixOS service-policy maintenance boundary.

For a pre-cutover legacy-reader bridge, use the owned
`just catalog-reader-conformance <bridge-release> <baseline-release>
<candidate-release> <immutable-sdk-pack> <public-legacy-package> <new-receipt>`
gate from clean committed source in the pinned Linux shell. It uses the actual
immutable binaries, copied public legacy bytes and a temporary signed future
fixture with no Service credentials or external network. Inspect its exact
identities and `not_checked` fields; it does not accept or alter the actual
active/rollback floor. A bridge that refuses activated host authority is not a
post-migration rollback target. Never delete authority markers to reuse it.

Add `--publication <fully-bound-release.json>` for **every** actual candidate
to that gate, including releases with an unchanged outer schema. A generic
schema-2 Password fixture does not cover an incompatible Code payload/runtime
enum inside release schema 1. The optional checks copy the exact package,
envelope and bound host into isolated Catalogs, sign only those copies with a
temporary key, and preserve all release proof fields. Choose a public legacy
fixture with a different publisher so its original signature/trust remain
intact. The gate records each exact identity, two bridge cold reads, and the
successor's Catalog/Host preflight using a temporary exact pin for bound hosts
(storage never acquires authority from a Catalog default). Reader incompatibility writes a failing
receipt and exits nonzero. A safely skipped future envelope is not Catalog
availability; report it as waiting for a compatible reader. These fixtures do
not replace production signature verification, complete target-Catalog/policy
acceptance or runtime/platform/drain gates. Keep blocked versions unpublished;
do not bump an envelope or add a dummy host merely to make the old reader skip.

1. Commit the complete Provider change according to its repository policy.
2. Build the final data-only package and every declared runtime target from
   that exact clean commit:

   ```bash
   nix develop -c just plugin-build <plugin-id>
   # Agent Plugin payloads use the capability-specific runtime builder:
   nix develop -c just agent-plugin-runtime-build <plugin-id> \
     https://artifacts.example.com/plugin-artifacts
   nix develop -c just plugin-set-published-artifact-url <plugin-id> \
     https://artifacts.example.com/plugin-artifacts
   nix develop -c just plugin-bind-runtime <plugin-id> \
     dist/plugins/<plugin-id>/runtime/runtime-artifacts.json
   ```

   The production artifact base is
   `https://matrix.example.com/plugin-artifacts`. Do not copy the base
   from an older receipt: `plugin-publish` rejects the retired origin.

   This uses `components/provider-runtime/lock.json` and the isolated npm v3 lock payloads
   under `components/provider-runtime/packages/`, probes Linux x86_64 artifacts, assigns
   content-addressed HTTPS URLs, assigns the package its own digest-bound HTTPS
   URL, and binds the runtime-artifact matrix. A
   gateway probe must terminate without credentials; use its owned help/version
   mode, not the long-running listen command. Binding must reject a missing or
   extra target, missing or extra component, wrong
   kind/slot/dependency/version/command, mutable URL, unsafe entrypoint, invalid
   digest, or invalid probe. It computes the composite `artifact_digest` over
   the package and full runtime matrix.
   Cross-built/downloaded macOS bytes are not macOS execution evidence. Keep
   probes credential-free: preserve the configured CA trust and build tools,
   but remove inherited Provider credentials and configuration-home overrides.
3. Sign the complete release with the configured Ed25519 Plugin publisher
   identity, then verify it with the independently selected public key.
4. Publish the package, adjacent signed release envelope, trusted public key,
   runtime bytes, and receipt through the Provider-owned release command. The
   command must independently verify the Plugin signature before writing Catalog
   bytes:

   ```bash
   nix develop -c just plugin-publish <plugin-id> <catalog-directory> <publisher-public-key>
   ```

   Always publish into the canonical `<controller-data-dir>/plugins/catalog`
   directory (on Workshop: `/var/lib/matrix/plugins/catalog`). `plugin-publish`
   rejects the legacy read-only `plugin-catalog` compatibility directory and
   refuses same-version releases whose `artifact_digest` conflicts with an
   existing release in either catalog root.

   Publish repository-owned SBOM/provenance alongside them when available, but
   do not put them in the signed Plugin trust claim.
5. Resolve every published package and runtime URL back to immutable bytes and
   require its digest to match the bound manifest.
6. When a shared component release bumped more than one Agent Provider, require
   exact coverage for every embedded Provider before deploying the Controller:

   ```bash
   nix develop -c just provider-release-coverage <catalog-directory>
   ```

7. Call the Catalog refresh endpoint and verify that Matrix advertises that
   exact version and digest, including its supported Machine platforms and
   compatibility report.
8. Stop. Report that the version is available for UI installation; do not call
   a Machine installation or upgrade endpoint unless the user separately asks
   to install it on a specific Machine.

When the user does ask to converge, use `matrix operator converge` — the
repository-owned `tools/upgrades/converge-machine.ts [<machine>...] [--apply]` is a
wrapper around that same shipped planner, so a release agent and an unattended
timer converge a fleet to identical bytes. It resolves each target from the
Catalog it just read, so the digest — the entire trust claim — is never typed
by hand, and it derives one deterministic operation identity per (machine,
plugin, version) so a retry after a lost response reuses the same one instead
of installing twice. A dry run is the default. It refuses rather than guesses:
a release that is not
`ready` or that does not declare that Machine's platform is not a target, an
installed version ahead of the Catalog is never downgraded, a Plugin the
Machine does not already run is never installed, and every skip is reported
with its reason. After applying it re-reads the inventory, because an applied
receipt and an installed generation are different facts, and exits nonzero
while anything remains unconverged. Running sessions do not hold an upgrade
back; see [what happens to them](../agent-driven-plugin-release.md#converging-instead-of-typing-digests).

The `--machine` order is the rollout order and its first entry is the canary: a
Machine that does not converge stops the rest, so a bad release reaches one
host rather than the fleet. With no `--machine` at all, every connected Machine
converges in registry order.

Inspect the actual Machine capability and named refusal; eligibility is not a
property of its hostname. A remote Machine can return HTTP 409
`plugin_sdk_unsupported` or "the Machine did not report an observable
installation target", even when `--plugin-operation-admission` is enabled.
An unsupported SDK requires a compatible Machine release and accepted actual
recovery readers. Enabling admission or changing a host recovery baseline is a
separate host-maintenance boundary, not something a Plugin release can supply.
Treat such a 409 as unfinished convergence, inspect the original operation and
report the specific missing prerequisite. Never retry under a new identity or
copy browser credentials, modify installation pointers or relax a reader floor.

For first-party artifacts, sign and independently re-verify the exact output:

```bash
nix develop -c just plugin-sign <plugin-id> <publisher-private-key>
nix develop -c just plugin-verify <plugin-id> <publisher-public-key>
```

Copy the artifact and adjacent `.release.json` into the configured external
Catalog together with the publisher public key under
`trusted-publishers/<publisher>.pub`, then call the Catalog refresh endpoint.
The refresh must return success and the primary `/api/plugins` response must
advertise the exact Plugin ID, kind, version, component release, package digest,
composite artifact digest, contract fingerprint, `release_state=ready`, and
platform matrix before the release is reported as available. Its `providers`
field is only the Agent capability projection. An embedded
`release_state=unbound` entry is not a release receipt.

Do not perform or refresh a Matrix Service login as release verification. Use
hermetic auth fixtures unless the Provider's repository gate explicitly
requires an authorized smoke test, and never publish the resulting credential
state.

Controller host activation is separate from publication as well. For an
explicitly requested host cutover, follow
[`Controller host activation`](../plugin-packages.md#controller-host-activation):
exact-pin every released storage host and the enabled Authentication hosts,
resolve hostless/legacy OIDC before `catalog_only`, and run the candidate
`matrix serve --check-plugin-hosts` with the intended Service environment and
arguments. Its configuration-only report does not prove migration, runtime or
real-login success. Deploy only through the owning component activator after
release coverage and the required acceptance evidence pass; retain bootstrap
and legacy-generation support until their verified migration and drain.

Return an upgrade and release receipt containing the Provider ID, old and new
Provider versions, old and new dependency pins, source commit, artifact digest,
signature identity, contract fingerprints, platform matrix, gates run, Catalog
observation, authentication-contract fingerprint and conformance result, and any
blocked Machine targets.

## Fail closed

If the selected Provider lacks a package manifest, exact private pins, typed
Service authentication contract, trusted verifier, repository-owned quality
gate, signing identity, or Catalog publication target, report the missing
prerequisite. Do not simulate a Plugin release by editing the legacy
`LaunchSpec` fallback, changing an unpinned runtime launch, adding per-Machine
login, or publishing a Matrix Controller or Machine release.
