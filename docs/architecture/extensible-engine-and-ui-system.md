# Extensible Engine, Workspace Model & Shared UI System

Status: normative target architecture (Phase 0 active, 2026-12-02). Synthesized
from two codebase-grounded Codex Astra Max architecture reviews against Matrix
`2def8bb3c` and aligned with [`../requirements.md`](../requirements.md),
[`../design-primitives.md`](../design-primitives.md),
[`../../web/AGENTS.md`](../../web/AGENTS.md), and
[`../../web/src/desktop/FOCUS.md`](../../web/src/desktop/FOCUS.md).

## 1. Positioning & Core Ownership Law

Matrix is a **Vim-like, infinitely extensible personal-computing engine** for
high-throughput operators working across machines, AI agents, codebases,
documents, databases, and remote displays.

> **Core ownership law:** Matrix Kernel MUST own the interaction contract,
> authority boundary, recovery path, and shell escape route wherever the user
> can **send, approve, delete, spend, or surrender input**.

Packaging and authority split into three distinct tiers:

- **Kernel (Core):** Authority and shell invariants that must survive a missing
  extension, stale client, Controller restart, or Machine reconnect (identity,
  device/tailnet transport seam, Machine leases, execution recovery, permission
  resolution, deletion journals, window/focus/input-capture engine, overlay
  stack, and trusted UI host).
- **Bundled extension:** First-party Matrix feature with a typed contribution
  and lazy-loaded compiled renderer built over Core ports (`Conversation`,
  `Code Review`, `Doc/Plan Review`, `Draft/Canvas`, `Tasks/Swarm`, `Automations`
  UI, `DB Explorer`). Hiding its UI never loses user data or pending effects.
- **Installable Plugin (`PluginRelease`):** Signed Catalog package with exact
  dependencies, compatibility matrix, and Machine lifecycle (`agent_provider`,
  `zed`, `machine_browser`, future `remote_desktop`, `workspace_extension`,
  `telemetry_backend`, `authentication_provider`, `memory_backend`,
  `call_profile`).

### 1.1 Seven-Term Extension Vocabulary

| Term | Role |
|---|---|
| **Kernel** | Trusted ownership boundary across Controller, Machine, Web shell, and native host. |
| **PluginRelease** | Immutable, signed installation unit with exact version/digest/dependency closure. |
| **RuntimeProvider** | Typed execution role supplied by a Plugin (`agent_provider`, `machine_browser`, `remote_desktop`). |
| **ItemKind** | Independently addressable product resource (`ItemRef = (service, dataset, kind, id)`): `Session`, `Document`, `AutomationRule`, `RemoteDisplay`, `SavedConnection`. |
| **SidebarView** | Declarative query/tree view inside Matrix's Navigator (`Sessions`, `Automations`, `Trash`, filtered kinds). |
| **SurfaceKind** | Typed view/interaction contract rendered inside a `WorkspaceView` tab or split (`Buffer` holds subject/params; `Pane` holds local scroll/selection/focus). |
| **CapabilityPort** | Versioned, scope-checked observation or effect port enforced at the domain authority boundary. |

### 1.2 Feature Ownership Boundaries

| Domain | Kernel (Core) | Bundled / Plugin |
|---|---|---|
| **Auth & Tailnet** | Product login, Passkey, device proof, `DeviceTransport` carrier seam (future custom tailnet sits below product auth). | External `authentication_provider` plugins. |
| **Remote Mode (80/20)** | Placement policy, Target Execution Keeper, turn-scoped process ledger & anti-replay fencing, timezone/anti-geo-leak isolation, fail-closed routing, loopback execution endpoint. | Per-Provider thin native tool bridge (`codex`, `claude-code`, `antigravity`, `deepseek-harness`). |
| **Accounts & Usage** | Multi-account isolation, vault generations, rate-limit coordination, spend/reset admission. | Account UI (bundled); Provider usage collectors (plugin). |
| **Sessions & Side Sessions** | Durable IDs, folder membership, lineage/fork provenance, `observe` vs `wake` separation, send admission. | Navigator, Conversation, Side-Session roster (bundled); `agent_provider` runtimes (plugin). |
| **Trash & Retention** | Cross-kind retention, atomic `trashed_at` claims, `session_deletion_admission` & Machine deletion journals (recoverable even when a plugin is absent). | `Trash` `SidebarView` (bundled); domain `Trashable` writers. |
| **Draft, Canvas & Plan/Lasso Review** | Durable document revisions, `ReviewAnnotation` anchor/thread model, `ReviewTray`, `AgentBridge`, generic MCP `open_review_doc`. | `Draft` ItemKind & `DocReviewSurface` (bundled); optional Lasso `workspace_extension` (plugin — zero Lasso hardcoding in Core). |
| **Composer, Queue & Schedule** | Attachment scope access, pre-`await` send capture, durable queue/deadlines, receipt recovery. | CM6 `mdlive` editor, Pending list, Delivery Picker, Schedule UI (bundled). |
| **Approvals & Overlays** | Single z-order Overlay Stack (5 adaptive intents: `Confirm`, `Picker`, `Inspector`, `Form`, `FloatingBar`), 400ms arming `Decision` bar, CJK/IME-safe escape & focus restoration. | Surface-specific content mounted inside Core overlay slots. |
| **Vim, Windows & Fullscreen** | 7-layer IME-safe input router, instance-addressed focus tree, scoped command registry & user keymaps, 4-state fullscreen + input capture + host-reserved release chords. | Declarative per-surface command & default key registrations. |
| **Code Review, IDE & DB** | `SessionCodeScope`, buffer leases, separately admitted DB write ports. | Review/IDE/DB surfaces (bundled); `zed`, `github`, DB connectors (plugin). |
| **Remote Browser / Desktop** | Per-account confinement, attachment lease, stream auth, capture escape. | Trusted viewer frame (bundled); `machine-browser` / `remote-desktop` runtimes (plugin). |

## 2. Unified Product Models

### 2.1 `Workspace` (Replacing Nested `Dir`), T1/T2 Tabs & Explicit Prompt Target Binding

Matrix replaces legacy arbitrary-depth `Dir` (`session_folders`) nesting with
first-class **`Workspace`** containers (`Matrix`, `Garden`, `Gateway`,
`Inbox`, backwards-compatible with existing top-level folders), keeping UI
`WorkspaceView` distinct from a Machine execution directory:

- **Workspace (first-class container):** Optionally binds a `project` path,
  default Machine, and default Run Config, and houses heterogeneous `ItemKind`
  resources side-by-side in one unified list (`Session`, `Draft / Doc`,
  `Remote Browser / Remote Desktop / Terminal`, `DB / Extensions`) with at most
  one optional lightweight section fold (no infinite folder nesting).
- **Sidebar layout (Workspace-first + Bottom Utility Bar):**
  - Removes the fragmented top 5-tab strip (`Sessions / Canvas / Remote / Auto /
    Trash`) that previously split a single project's resources across separate
    tabs.
  - **Main area (90% height):** `WORKSPACES` collapsible tree (collapsed
    workspaces still surface live running / attention badges) + zero-height
    inline `/` filter.
  - **Bottom fixed global utility bar:** `Automations` (cross-workspace
    scheduler; runs associate back to their workspace), `Trash` (collapsed by
    default; restores items back to their original Workspace), and `Settings
    [⌘,]`.
- **Window** owns the toggleable **T1** top workspace strip, toggleable left
  **Navigator** sidebar, toggleable bottom **StatusLine**, active
  `WorkspaceView`, native fullscreen state, and sole input-capture owner.
- **T1 tab (`␣1–␣9`)** roots one `WorkspaceView` / layout snapshot (analogous to
  a Tmux Window: e.g., `[1] Cardea 1+2 Orchestration`, `[2] Matrix UI`, `[3] Studio
  Browser`).
- **Native Tiling Work Stage (`1 / 1×2 / 2×1 / 1+2 / 2×2`) & per-pane T2 tabs:**
  - Retires the narrow bolted-on right `Split` column; every pane `[1]–[4]` in
    the stage is an equal first-class `SurfaceHost` with its own slot badge,
    optional local T2 tabs, `FocusFrame`, and `␣WZ` temporary 100% zoom.
  - Presets: `1` (single), `1×2` (left/right), `2×1` (top/bottom), **`1+2`
    (master left + two stacked workers right — tailored for 1 orchestrator + 2
    spawned worker sessions)**, and `2×2` (quad grid; auto-folds Sidebar on
    narrow windows to preserve `≥340px` pane readability).
  - Spatial keyboard grammar: 2D geometric `h/j/k/l` (Normal) & `Ctrl+h/j/k/l`
    (global, including inside Prompt), `g1–g4` direct slot focus, `i` inside any
    writable pane to immediately target it & focus Prompt, `␣W=` layout cycle,
    `␣WV` / `␣WS` split, `␣WZ` zoom, `␣WX` close slot (never kills background
    session), `␣WR` swap with Pane 1.
- **Single Left Prompt & Target Binding (anti-misdelivery law):**
  - Never duplicates full composer boxes inside each tiling pane. One Left
    Prompt Workbench serves the entire stage using **Follow-Last-Writable** +
    explicit **Pin Lock (`␣L`)**:
    - Focusing a writable session pane (`Main`, `Fork`, `Spawned Worker`)
      rebinds Prompt and swaps cleanly to that session's independent draft,
      Queue, Drafts, and Run Config (never losing unsent text).
    - Focusing a read-only or non-chat surface (`Plan`, `Code Review`, `DB`,
      `Browser`, `Call`) NEVER steals Prompt target; citations/annotations route
      to the bound session.
    - Three-point anti-misdelivery anchor: (a) target pane renders a crisp
      `← TARGET` top indicator even while focus is in Prompt; (b) Prompt header
      displays `[slot] Target Name` + relation badge + `␣L` pin; (c) Send button
      explicitly states `Send → <Target> [⌘↵]`. Inside Prompt, `⌥1–⌥4` switches
      target pane directly without leaving the editor.
  - Four hard guards: (1) atomic draft/attachment/IME/caret swap on target
    change; (2) capture destination, draft revision, delivery mode, and `cmid`
    before the first `await`; (3) bind sibling actions (`Queue`, `Schedule`,
    `Stop`, `Clear`, `Compact`, `Approval`) explicitly; (4) separate observation
    from `openSession()` worker wake and remove `sessions[0]` / ambient
    `activeSessionId` fallbacks.

### 2.2 Three-Axis Orthogonal Session Model (`Session` · `Ephemeral` · `Surface`)

To eliminate concept overlap between Main Sessions, Spawned Worker Sessions,
Forks, Ephemeral BTW, Calls, Subagents, and Tools, the product collapses all
work items into **three orthogonal axes**:

1. **Object Kind:**
   - **Persistent `Session`** — Main session, **Spawned Worker Session**
     (clean isolated context with parent watcher), **Fork** (branched copy of
     conversation history; original stays alive), and **Continue/Replace**. All
     are equal first-class persistent sessions differing only by provenance tag
     (`Root` / `Spawned` / `Forked`).
   - **Ephemeral Side Activity** — never pollutes the Sidebar and never steals
     the main Prompt:
     - **`BTW` (`␣?`)**: lightweight floating quick-ask overlay borrowing a
       read-only context snapshot (1-turn / scratchpad with its own single-line
       input; `Esc` discards cleanly; one-click `Promote → Fork` upgrades into
       an Attached Fork when worth keeping).
     - **`Call / Subagent`**: read-only execution ledger / log observer tab
       with immutable receipts and completion notices back to parent.
   - **Tool `Surface`** — `Plan / Doc`, `Code Review`, `DB Explorer`, `Remote
     Browser`; non-chat tools that feed structured citations into the bound
     Prompt.
2. **Attachment (`attachedParentId: SessionId | null`):**
   - **`Attached` (default for Fork & Spawned Workers):** lives inside the
     parent session's Work Stage (T2 tab or multi-pane tile), keeping the
     Sidebar uncluttered (parent row displays a compact expandable child counter
     like `2w · 1f`, collapsed by default). Closing/archiving the parent offers
     clean lifecycle cleanup.
   - **`Standalone` (promoted via `Detach`):** one action (`Detach` button or
     dragging the tab onto a Sidebar Workspace) clears `attachedParentId` and
     graduates the Fork or Worker into a top-level Workspace Session while
     keeping immutable provenance (`Forked from …` / `Spawned by …`).
3. **Progressive Graduation Path:**
   `BTW (ephemeral overlay)` → `Promote` → `Attached Fork (in-session)` →
   `Detach / Drag to Sidebar` → `Standalone Session (top-level Workspace)`.

Non-conversational background work (shell commands, builds, transfers) remains
**`BackgroundJob`**, aggregated in the same activity counter but opening a
terminal/log output surface rather than a conversation.

### 2.3 Unified `DocReviewSurface` (Plan Review, Pop-Out Reply, Canvas, Lasso Artifacts)

One shared **`DocReviewSurface`** serves four `DocumentSource` types:

1. `workspace_file` — Lasso work-item artifacts (`brief.md`, `decision.md`,
   `migration.md`), Antigravity artifacts, or repository design docs;
2. `session_plan` — native agent plan revisions;
3. `message_ref` — any long assistant reply popped out of a streaming transcript
   into a calm, non-scrolling reading tab (with one-tap `Save to Drafts`);
4. `cowboy_draft` — persistent editable/annotatable Draft/Canvas documents.

Both `DocReviewSurface` and `CodeReviewSurface` share Core's
**`ReviewAnnotation`** (revision + fuzzy text/line re-anchoring + `Detached`
graceful fallback), **`ReviewTray`** (local draft batch — zero accidental send
on save), and **`AgentBridge`** (structured multi-comment prompt or
revision-pinned `Approve` back to the bound session).

### 2.4 Safe Four-Track Drag & Drop & Keyboard-Mirror Contract

Drag-and-drop follows four explicit tracks with **mutually exclusive drop
indicators** (either a 2px insertion line OR a whole-row semantic action badge,
never ambiguous), **never auto-sends a prompt**, provides **Undo** on every
cross-entity drop, and mirrors every drag action with faster keyboard verbs:

1. **Track 1 — Sidebar Workspace Reorder & Cross-Workspace Move:** Dragging any
   `Session`, `Draft`, `Remote`, or `DB` item between rows reorders in place;
   dropping onto a Workspace header moves it into that Workspace (400ms hover
   auto-expands a collapsed Workspace). Keyboard mirror: `Alt+↑/↓`, `m`.
2. **Track 2 — Cross-Kind `Draft` ↔ `Session` Collaboration:** Dropping an
   independent Workspace `Draft` onto the middle of a `Session` row shows
   `Copy to Session Drafts` (retains source; `⌥/Alt` or Undo-bar toggle moves
   source to Trash; NEVER sends). Dragging a Session Draft out onto a Workspace
   promotes it to an independent Workspace Doc (`Promote to Doc`).
3. **Track 3 — Prompt Workbench (`Queue` ↔ `Drafts` ↔ Editor):** Reorder `Queue`
   execution order vertically, drag `Draft` → `Queue` to enqueue, drag
   `Queue` → `Drafts` to safely demote and cancel auto-drain, or drop either
   onto the frameless editor canvas to open in-place Buffer Edit Mode.
4. **Track 4 — `T2 Tab` → Split Right:** Dragging any T2 surface tab (`Plan`,
   `Code Review`, `Fork #1`, `DB`, `Remote`) onto the right drop zone of the
   Work Stage opens a Side-by-Side Split (`␣WV` keyboard mirror).
5. **Mobile Touch Guard:** Mobile never starts drag from a bare swipe on row
   content (which conflicts with 1:1 drawer/pager swipes); drag activates only
   after a brief hold (~160ms) on an explicit grip handle, backed by a Move
   Picker sheet.

## 3. Four-State Fullscreen, Input Capture & Dynamic Vim Engine

Fullscreen decomposes into **four independent states**:

1. **Pane Zoom (`␣WZ`)** — maximize one pane inside the stage (preserving `␣ZZ`
   as a composed zoom + temporary sidebar fold).
2. **Stage Zen (`␣UZ`)** — hide Sidebar, T1 strip, and StatusLine, restoring
   each chrome component's prior visibility on exit.
3. **Window Display** — OS native fullscreen (`windowed | entering | fullscreen | exiting | unavailable`).
4. **Input Capture** — `local | arming | captured(view, attachment, epoch)`.
   Only explicit entry into a remote display acquires capture; `Space`, `j/k`,
   `Ctrl+H/L`, and bare `Esc` pass through (keydown + keyup) while host-reserved
   release (`Cmd+Shift+Esc` on macOS, `Alt+Shift+Q` elsewhere) plus a trusted
   pointer/touch **Release input** control remain reachable outside remote
   pixels. Blur, modal takeover, disconnect, or revocation releases capture and
   balances held keys.

The focus tree evolves to `window → modal|workspace → paneInstanceId → region → item`,
with commands registered once and resolved by `(scope, commandId, mountedOwner)`
so multiple instances of the same surface (e.g., two Reviews) never overwrite
each other's handlers.

## 4. Mobile 3-Column Spatial Projection

Mobile keeps its 1:1 `translate3d` gesture shell (`Left Navigator Drawer` ↔
`Center Primary Stage` ↔ `Right Extensible By-Tab Workbench`) generalized over
`ItemKind` + `SurfaceKind`:

- **Agent Session:** Center = active writable conversation + single compact
  non-stacking bottom dock (zero permanent stacked bars above the composer;
  single Trigger + Shell-level 400ms arming `Decision` approval bar); Right =
  96px **Slot Rail + Tactical Row + HOTAS Trigger** hosting heterogeneous tabs
  (`Plan/Doc Review`, `Code Diff`, `Side Sessions`, `DB`, `Extensions`).
- **Draft / Canvas:** Center = document editor; Right = outline, comments,
  history, linked sessions.
- **Remote Browser / Desktop:** Center = edge-to-edge viewer + floating release
  control; Right = lifecycle controls, connection telemetry, related buffers.
- **Automation:** Center = rule/run overview; Right = schedule config, run
  history, receipts, opened run sessions.

## 5. Shared Design Primitives Library (`web/src/ui/`)

To eliminate legacy fragmentation (8 Row variants, 12+ Badge/Chip variants, 8
Card shells, 7 Overlay wrappers) while keeping **zero Nix `depsHash` churn** and
preserving **`@cowboy/ui` exclusively for the sandboxed Widget VM**
(`web/src/widgets/apps/runtime/vmEntry.js`), the host design system lives inside
`web/src/ui/` across four visual layers (orthogonal to the 4 application layers
enforced by `tools/check-ui-boundaries.ts`):

| Visual Layer | Path | Responsibility |
|---|---|---|
| **L0 · Tokens** | `web/src/ui/tokens/` | Pure typed resolver over Curlseal palettes, appearance, reading preferences, radii ladder, spacing, elevation, and density (React-free, storage-free). |
| **L1 · Primitives (14)** | `web/src/ui/primitives/` | `Stack`, `Text`, `Surface`, `Divider`, `Row`, `Collection`, `Action`, `Field`, `StatusBadge`, `Tag`, `Progress`, `Keycap`, `FocusFrame`, `Notice`. |
| **L2 · Workbench (10)** | `web/src/ui/workbench/` | `ChromeBar`, `Navigator`, `TabStrip`, `PaneGroup`, `SurfaceHost`, `WorkbenchDock`, `CommandMenu`, `Overlay`, `Decision`, `ReaderViewport` (composing `@cowboy/app-shell`). |
| **L3 · Surfaces** | Feature directories & `pluginHost/` | Compiled first-party surfaces, declarative `@cowboy/provider-ui` IR host renderers, and sandboxed Widget/DOM/MCP App frames. |

### 5.1 Unified Visual Grammar

- **4px spacing rhythm** with restrained precision radius roles (`0` flush rows,
  `3` bubble tail, `4` inset controls/keycaps/tabs, `6` controls/chips/cards,
  `8` panels/modals, `10` bubbles/floating islands, `12` raised Mobile sheets;
  `999` strictly for tiny status dots and 4px progress tracks). Never place a
  top horizontal accent stripe on a rounded component.
- **Single 1px semantic divider** per shared edge; flat reading canvases; tonal
  grouped surfaces; paint-only opaque **`FocusFrame`** enclosing single-region
  pane headers & top borders with zero layout shift.
- **Touch/type decoupling:** OS base sizes (`13px` macOS, `14px` Linux/Win,
  `16px` touch) + `--cowboy-font-scale` (default `65%`, `Source Serif 4`, `8px`
  gutter, `1.6` leading); frequent touch targets **`≥44×44px`**, primary Review
  and bottom navigation **`≥48×48px`** at every font scale.
- **Provider custom component contract:** Compiled surfaces compose L1/L2 by
  default and may bring custom domain renderers (CM6 diff/editor, Canvas
  annotations, SQL grid, remote display pixels) inside `SurfaceHost` consuming
  L0 tokens with keyboard entry/exit, accessible labels, and cleanup on hide or
  revocation. Signed plugins stay pure data IR; sandboxed apps never receive
  host React context, MUI theme objects, or global command registration.

### 5.2 Dynamic Space & Overflow Adaptation Laws (Mandatory)

Every L1/L2/L3 component must treat both ample space and constrained space as
primary design states
(mirroring `docs/ux-principles.md#dynamic-space-adaptation-and-overflow-mandatory`):

1. **Bounded natural expansion & zero-crush invariant:** Never prematurely
   truncate labels while unused track space sits empty beside them; expand
   items to their natural title width up to a visual ceiling without inflating
   short labels. When crowded, compress proportionally down to explicit readable
   floors before overflowing. Composite flex items containing non-shrinking
   icons, badges, keycaps, or close buttons MUST NOT combine `min-width: 0`
   with unclipped default `flex-shrink: 1`.
2. **Container-aware adaptation:** Components inside panes, splits, or bars
   (`TabStrip`, `DesktopTabStrip`, `QuotaStrip`, `RunConfigStrip`, `PaneHeader`,
   `Navigator`) must observe their own container box (`ResizeObserver` /
   container queries) — never rely solely on `window.innerWidth`.
3. **Class-specific overflow contracts:**
   - `TabStrip`, `DesktopTabStrip`, & `Navigator` activity rails: three-regime
     adaptive width allocation (natural fit up to visual ceiling → elastic
     proportional compression down to readable floors with active-tab
     protection → automatic `+N` overflow menu + edge-faded scroll rail and
     active-tab auto-scroll).
   - `QuotaStrip` & `RunConfigStrip`: progressive density shedding (`full` →
     `compact` → `pill` / single right-edge ellipsis) preserving highest-signal
     data first and degrading to StatusLine / Mobile `+` sheet when host chrome
     is hidden.
   - `ChromeBar` & `PaneHeader`: `overflow: hidden` bar perimeter, `flex: 1;
     min-width: 0; overflow: hidden` leading slot, `flex-shrink: 0` trailing
     actions so primary controls are never collided with or clipped.
   - `PaneGroup`: clamped proportional tracks (`clamp(min, %, max)`) instead of
     rigid pixel widths that starve the primary work pane on 1024–1280px
     windows or multi-pane splits.
4. **Mandatory tight-space geometry gate:** Verification must assert zero
   sibling bounding-box overlap (`rect[i].right <= rect[i+1].left + 1`) and
   zero unintended page overflow across Desktop `1024px` / `1280px` / `1440px`
   (including Split open with a `320–450px` Work pane) and Mobile `320px` /
   `402px` / short landscape / iPad portrait & landscape.

## 6. Phased Rollout

- **Phase 0 (active):** Codify spec, build `web/src/ui/` L0/L1/L2 library +
  downward-import boundary check, and deliver interactive Storybook 11
  prototypes (`P-PROTO-001`) for Desktop, iPad, and iPhone review via `workshop route`.
- **Phase 1:** Wire first production slices (`Calls`/`Pending` onto `Row` +
  `StatusBadge` + `FocusFrame`), introduce `WorkspaceView` and compiled Desktop
  surface descriptors in `DesktopWorkspace.tsx`.
- **Phase 2:** Eliminate `sessions[0]` / ambient `activeSessionId` / `openSession()`
  wake conflation and command-ID collisions; ship multi-session T2 tabs, Side
  Sessions, and split panes with explicit Prompt target binding.
- **Phase 3:** Generalize `MobileProductShell.tsx` to primary/workbench slots,
  single bottom dock, 4-state fullscreen + input capture, and `DocReviewSurface`
  (Plan / Reply / Lasso Artifact review).
- **Phase 4:** Route signed `workspace_extension`, `machine-browser`, Provider
  IR, and sandboxed apps through `SurfaceHost`; narrow remaining view coupling
  in `src/core.rs`.
