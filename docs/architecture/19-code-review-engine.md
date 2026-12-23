# Code Review Engine: capabilities first, implementations hidden

**Status: design proposal r3 (2026-11-05), partially implemented.** r3 folds in
two static design reviews (Fable 5.1, then Codex Astra Max). It reframes the
current "Zed provider" as one internal part of Matrix's **Code Review** product.
Users, agents and public APIs see Code Review capabilities only. Each capability
is implemented by whatever internal component serves it best; Zed is one such
component today and has no privileged position.

Related: [mobile Code Review](13-code-review.md),
[isolated Zed component](14-zed-code-provider.md),
[agent code intelligence](20-agent-code-intelligence.md).

## Requirements

1. **Code Review is the only product concept.** Zed is never the default answer;
   every capability is evaluated on its merits.
2. **Deep integration with the agents Matrix runs**, both directions (see
   [20](20-agent-code-intelligence.md)).
3. **No regression:** Code-pane latency and availability, GPL process isolation,
   trust gating, owner/authority scopes for code reads, native buffer ownership,
   agent turn availability (Code Review failure never blocks or fails a turn)
   and runtime-only Machines (Studio: static artifacts only).

## Why

The boundary is drawn around an implementation today: product strings name Zed,
the Controller routes every language request to the literal adapter `"zed"`
(`code_reads/session.rs`, `code_buffers/remote.rs`, `zed_session.rs`), response
types are named after it (`ZedAdapterResponse`), the Code manifest carries
`provider`, and `cowboy.code-intelligence` assumes one implementation of every
operation per Machine. That makes "should this use Zed?" an architectural
default instead of an engineering decision.

## Target model

```text
Users / Web / Desktop / iOS          Agents (cowboy MCP, Mods, hooks)
           │  Code Review product API      │  cowboy.code.*
           └──────────────┬────────────────┘
      Controller: Code Review Engine (policy, trust, authority, projection)
                          │  standing observation continuation
      Execution Machine: Code Observer + capability implementations
  ┌──────────────┬────────────────┬──────────────┬──────────────────┐
  core worktree   language engine   structure      review analysis
  (fs, Git,       (LSP lifecycle;   (tree-sitter   (Calls: AI review,
  search; Rust)   Zed today, GPL    tags; Rust,    annotations)
                  process)          in core)
```

The **Controller** owns the policy table, the trust record, read/acquisition
authority and every product projection. The **execution Machine** owns
observation (watcher, executor receipts, cached analysis) and the
implementations, beside the files. Diagnostic text stays on the Machine until an
authorized read or delivery.

### Vocabulary

| Visible name   | Meaning                                                                                                     |
| -------------- | ----------------------------------------------------------------------------------------------------------- |
| Code Review    | The product: worktree, changes, files, language intelligence, review findings                               |
| capability     | A versioned function with a stable product schema, e.g. `changes@1`, `diagnostics@1`                        |
| implementation | Internal component that serves capabilities; never shown to users or agents                                 |
| state          | `ready`, `warming`, `settling`, `stale`, `restricted`, `saturated`, `unavailable`, `failed`                 |
| precision      | `exact` or `heuristic` (a fallback answer is always `heuristic`)                                            |
| coverage       | What was observed: participating servers and their readiness, analysis frontier, observed scope, truncation |

Product and agent responses never name an implementation. An internal
`implementation` field exists only on operator telemetry.

## Trust (prerequisite for routing)

Today the Controller sends `"trusted": true` for every Session worktree
(`components/server/src/server/code_reads/session.rs`,
`components/server/src/server/zed_session.rs`), although
[14](14-zed-code-provider.md) requires an explicit grant. r3 defines the grant:

- A **core-owned, revocable trust record** keyed by (Machine, canonical root
  identity, implementation generation). Trust is **granted by a person**, never
  derived from execution or from an agent request.
- The grant is a **"Project language servers"** directory default
  (`language_servers`: `on`/`off`, inherited live like `review_directory`).
  _Implemented:_ the Controller derives `trusted` from it for every
  `ensureWorktree`, reports `restricted`, and refuses language reads and new
  buffers when it is off. _Planned:_ a per-session override, a per-root record
  with generation, and a one-tap grant in Review.
- Migration keeps today's behaviour without silent trust: unset resolves to
  **on** for session worktrees, shown as such in directory defaults and
  switchable off. Browse-only contexts (`workspace::`, `worktree::`, linked
  sessions read without executing) default to **restricted**.
- **Revocation** (planned native operation; today the Controller only stops
  using the backend). At the pinned Zed revision `RestrictWorktrees` only
  records the restriction: `TrustedWorktrees::restrict` emits `Restricted`, and
  `LspStore` reacts to `Trusted` alone, so running servers keep running. The
  adapter must therefore remove the worktree (which shuts down servers rooted
  only there) once its last lease ends, refusing reads meanwhile. It fences new
  work, restricts the original backend, and observes quiescence of its
  project-code processes. The adapter today only promotes Restricted → trusted
  (`plugins/zed/adapter/src/main.rs`, `ensure_worktree`); revocation needs a new
  private operation.
- "Restricted" must be enforced, not just routed: the core Git reader starts no
  repository-configured program (fsmonitor, hooks, signature verification,
  external diff/textconv, clean/smudge/process filters, the transport of a
  partial clone's lazy fetch, and a nested repository's own filters and
  drivers; `src/code_review/git.rs`, implemented). A nested repository is
  therefore reported only when its checked-out commit moved, never for
  uncommitted changes inside it, and also when `submodule.<name>.ignore`
  would hide it: only the command line outranks that agent-writable setting.
  Two residues remain: a writer racing the filter listing can name a new
  driver for the following command, and `remote.<name>.vcs` can select a
  helper named after an allowed protocol, which Git ships for HTTPS alone.

## Capability router

A versioned, deterministic policy table: per capability an ordered
implementation list with fallback conditions, keyed by (Machine **platform**,
worktree, language, trust state, saturation). Rules:

1. A fallback answer is labeled `heuristic` and never masquerades as exact.
2. Restricted worktrees route only to implementations declaring
   `executes_project_code: false`.
3. **Routing selects only new observations.** Handles, buffer owners, baselines,
   pending observations and navigation groups are bound to the immutable
   implementation, process and policy revision that created them; lifecycle
   operations (read, release, query) always return to that owner and are never
   re-routed or retried through a fallback.
4. A platform without an implementation reports `unavailable`, never `warming`
   (the language engine is Linux x86_64 only,
   `components/code-intelligence/contract.json`).

The router is generalized only after a second concrete implementation exists
(structure tags); until then it is a table with one row per capability.

### Implementation declarations

`cowboy.code-intelligence` becomes a declaration of capabilities (per language),
capability versions and `executes_project_code`. Several implementations may be
installed per Machine. The Zed private socket protocol and GPL isolation are
unchanged; new evidence (analysis frontier, revocation) is a **versioned
extension** of that protocol, probed on the exact retained generation before it
is advertised.

Schema changes are staged reader-before-writer: `WorktreeManifest.provider` is
required today (`src/code_review.rs`) and `CodeIntelligenceContract` rejects
unknown fields (`components/plugin-sdk/src/lib.rs`). New fields arrive first as
optional fields every retained reader accepts; removal happens only after no
retained Controller, Machine, Plugin generation or cached client needs them.

## Capability inventory and implementation choice

Rubric: first-paint latency, precision, warm-up cost and memory, executes
project code, language coverage, runtime-only Machine fit, license boundary,
maintenance/pin churn.

| Capability                                                                  | Today                                | Choice and why                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| --------------------------------------------------------------------------- | ------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Manifest, tree, file pages, cache, filename search                          | core                                 | Keep: fast, no project code, static binary.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| Content search (`search@1`)                                                 | core (implemented)                   | `src/code_review/content_search.rs`: gitignore-aware walk (`ignore`), `regex` literal or pattern with smart case; bounded files, bytes, time, matches and line length, with the stopping bound reported; no symlinks, no aggregate projection; works restricted. Review **Text** search and `cowboy.code.search`. Remote Machines answer after their next Machine maintenance.                                                                                                                                                                                                                                                                                  |
| Changes, commits, diffs                                                     | core (Git)                           | Keep, with the hardened Git reader. Structural diff later as `diff@2` from structure.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| Syntax highlighting                                                         | browser Lezer + Zed matcher snapshot | Keep client-side; replace the snapshot with a Matrix-owned detection table shared with structure.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| Outline, document symbols                                                   | language engine                      | Structure fallback implemented (`src/code_review/structure.rs`): tree-sitter grammars (Rust, Python, Go, JavaScript, TypeScript, TSX) and their upstream tag queries compiled into core (MIT, static, no project code, macOS too). Review's outline uses it, labelled `precision: "heuristic"`, when language servers are off or the engine cannot answer. Browser parsing stays presentation-only.                                                                                                                                                                                                                                                             |
| Workspace symbols                                                           | structure (implemented)              | Bounded tag scan per request (`cowboy.code.symbols`); an index and language-engine refinement when measured gaps justify them.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| Hover, definition, declaration, type definition, implementation, references | language engine                      | Keep Zed (server lifecycle, project settings, multi-server). Re-evaluate per language against a direct LSP host or content-matched SCIP only on measured gaps.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| Diagnostics                                                                 | language engine, per open buffer     | Extend per [20](20-agent-code-intelligence.md): analysis-frontier evidence, observed-scope summaries.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| Project checks (`check@1`)                                                  | core (implemented)                   | A worktree declares up to eight checks in `.cowboy/checks.json` (`schemaVersion` 1; `id`, `argv`, `format` `cargo-json`/`tsc`/`lines`, `timeoutSeconds`). Agents run one explicitly with the `code.check` action; it needs "Project language servers" on and starts the command through the session's own execution keeper (`process/start`: the session's execution unit and budget, never the Controller), bounded by its timeout (≤30 min) and 16 MiB of output. Results become anchored diagnostics (≤1,000), kept per session in memory and read with `cowboy.code.checks()`; they are evidence for the inputs the command saw. Review annotates source files and verified working-tree diff projections and dates each run (`GET /checks`); staged history and unmatched projections carry no current-file marks. The UI can explicitly start a declared check (`POST /checks`) under current product Operator and session-mutation authority. Requests carry the Controller epoch and an operation ID: retries cannot re-execute after a restart or an unresolved request. Up to 64 compact receipts per session and 4,096 per process are retained without eviction; exhaustion refuses new requests. Definite pre-execution refusals release their reservation. This receipt is not durable run recovery. Failed, timed-out and truncated runs never appear as green empty results. |
| Semantic tokens, inlay hints                                                | language engine                      | Keep; enrichment only.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| AI review findings                                                          | Calls `review.start`                 | Render as annotations anchored to the call's `input_revision`, file identity and diff side; stale or unmapped otherwise.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |

Every future capability adds a row naming the chosen implementation and why
alternatives lost.

## Resource budgets

One headless Zed per Plugin generation per Machine serves every worktree, and
each worktree starts its own language servers. Before any automatic warming:

- per-Machine budgets for warm worktrees and language-server process trees
  (count, RSS, CPU), with interactive Code-pane traffic strictly first;
- automatic warming only for sessions that enabled agent intelligence, with idle
  shutdown of agent-only worktrees;
- `saturated` state when budgets are exhausted: intelligence degrades, execution
  is never affected;
- independent byte/time/concurrency bounds for search and parsing from day one.

Buffer-mirror accounting is not an RSS bound
(`docs/plugin-owned-buffer-reads.md`).

Automatic buffer acquisition uses Machine-side admission before native
`ensureWorktree` or `openBuffer`. Device settings `code.agent_rss_budget`
(default 2 GiB), `code.agent_process_budget` (32), and
`code.agent_cpu_millicores` (2000) apply live. Zero disables automatic warming.
The Machine sums actual process RSS across its original contained Code trees
and reads kernel subtree CPU usage over a fresh 250 ms window. Shared resident
pages can count more than once. Missing ownership, legacy sockets, changing
membership, unsupported hosts, busy interactive routes, or stale observations
refuse warming; none is interpreted as zero consumption. Automatic admissions
serialize with each other, while interactive requests bypass their queue and
resource thresholds. The observation retains the exact runtime instances and
expires after two seconds before any native buffer effect.

These are **admission thresholds**, not kernel memory or CPU limits. Language
servers can grow after admission, and interactive use remains available over
the thresholds. No process is killed to make an automatic request fit. A
retained Machine without this operation cannot silently fall back to unbudgeted
automatic warming. Controller buffer/worktree count reservations remain in
addition to these measured thresholds; a definite resource refusal can release
only a reservation with no prior possible native effect.

Worktree runtime and readiness-probe groups reserve a bounded retirement slot before
spawn (at most 4096 live or retiring groups). Dropping the last runtime owner
signals its original group but transfers its opened containment descriptor to
Machine-owned retirement tracking. Pending exits remain in resource samples;
failed observations refuse warming. Only confirmed removal of that original
group releases tracking, closing the late-membership race too. Cold readiness
failure is a definite pre-buffer refusal, while its process cleanup is still
owned independently. No missing group or replacement path is treated as a new
cleanup target.

The settings use the shared typed Device schema. Device writes currently have
no remote configuration writer, so scoped AI control uses the host-owned
`matrix config show/check/diff/apply --scope device --format json` boundary;
Service configuration mutations cannot authorize a Device policy edit. This
exception ends when authenticated Device configuration mutation is available.

## Removing the implementation name from the product

| Surface                          | Change                                                                                                                                                                                                                                                                                                           | Status      |
| -------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------- |
| Web strings                      | "Review directory", "Review defaults", "Code intelligence" chip, outline error text                                                                                                                                                                                                                              | implemented |
| Agent/SDK wording                | "Review directory defaults"; scope id unchanged                                                                                                                                                                                                                                                                  | implemented |
| MCP preference scope             | canonical `code`; `zed` accepted as an undocumented alias. Both spellings hash as the legacy scope, matching retained `zed` fingerprints and the `zed:{operation}` dedupe key (`src/core/review_defaults.rs`). Storage stays in folder/mobile-review state. The manifest's `language.provider` reads `language`. | implemented |
| Code manifest                    | add per-capability `state`/`precision` as optional fields; keep `provider` until no retained reader needs it                                                                                                                                                                                                     | planned     |
| Controller internals             | route by capability; rename `zed_session.rs`, `ZedAdapterResponse`                                                                                                                                                                                                                                               | planned     |
| Plugin identity                  | signed id `zed` retained; product surfaces (`machines.read`, Extensions) show a projection named "Code Review language engine". Migration only with a separate justification; retained releases must stay resolvable. GPL attribution stays on the license surface.                                              | decided     |
| macOS installer component labels | operator surface; follow when that app next ships                                                                                                                                                                                                                                                                | deferred    |

## Phasing

| Phase | Scope                                                                                                                             |
| ----- | --------------------------------------------------------------------------------------------------------------------------------- |
| R0a   | User-visible strings; hardened Git reader (done)                                                                                  |
| R0b   | `code` scope with fingerprint-compatible alias (done); optional manifest state fields (readers first)                             |
| R1    | Trust default (done), per-session override and grant UI, native revocation; non-projecting agent resolver (see 20); platform axis |
| R2    | Content search on core (done); tree-sitter structure in core (done); router generalized with provenance binding                   |
| P0–P3 | Agent code intelligence per [20](20-agent-code-intelligence.md)                                                                   |
| R3    | `check@1` ingestion and explicit runs (parallel with P0–P2)                                                                       |
| R4    | Per-language re-evaluation of the language engine, driven by measured gaps                                                        |

## Decisions taken in r3 (owner may revise)

1. Trust is person-granted; session worktrees migrate to an explicit, visible
   "on" default; browse-only contexts are restricted.
2. The first user-visible slice is content search; agent diagnostics follow
   their safety gates.
3. The Plugin id `zed` stays internal; product projections hide it.
4. The preference scope is `code`.
5. Automatic refresh never counts as a save (no flycheck per agent edit).
