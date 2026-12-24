# cowboy/web — agent notes

The cowboy PWA frontend (React + MUI + CodeMirror 6, Bun + Vite). Read this
before editing, then the topic docs it routes to. Tokens, layouts, notices and
the visual test are in [`specs/ui/design.md`](../specs/ui/design.md).

## ⚠️ The markdown composer editor — read PITFALLS.md FIRST

The compose surfaces (`src/Composer.tsx`, `src/ComposerEditor.tsx`,
`src/FullscreenComposer.tsx`, `src/composerExtensions.ts`, the vendored
`src/mdlive/*`) run a CM6 + Obsidian-style live-preview editor. On **iOS
WebKit** its behaviours are **coupled** — IME composition, the caret, the
native long-press paste/select menu, widget rendering, and cowboy's historical
compositing workarounds all interact. A change that "fixes" one
routinely breaks another.

**Hard rules (the user's standing instruction — do not deviate):**

1. **Read [`src/mdlive/PITFALLS.md`](src/mdlive/PITFALLS.md) before any composer
   change.** It is the authoritative map: the extension inventory (what's in and
   WHY), every known iOS pitfall (symptom → cause → fix), and the verification
   matrix.
2. **Align with Obsidian — mandatory.** Obsidian mobile is the existence proof
   that this CM6 stack works on iOS WebKit. When unsure, do what Obsidian does
   (it's why we vendored `atomic-editor`). Diverging needs a written reason in
   PITFALLS.md.
3. **Do NOT whack-a-mole.** Never toggle one CM6 extension on/off to chase a
   single symptom. Change one thing, then re-verify the WHOLE iOS matrix (caret +
   IME + paste + render + expand/collapse) on the **iOS Simulator or device** —
   the Chrome bridge cannot reproduce iOS IME / caret / paste-menu.
4. **Record every decision in PITFALLS.md** so the next agent doesn't re-discover
   it.
5. **OPEN TODO:** physical iPhone Return after a pasted image still fails
   (painted UIKit caret vs CM6). 2026-08-15 user: same shape in Obsidian;
   likely WeType (first Return on native Pinyin, first few on WeChat IME).
   Full ledger, failed attempts, and what not to retry:
   [`src/mdlive/PITFALLS.md`](src/mdlive/PITFALLS.md) pitfall **#69**. Do
   not claim this fixed. Do not re-ship Obsidian token reveal.

## Editing discipline (project-specific)

- **NEVER `biome format --write` `src/App.tsx`** — it is a pre-existing 4-space outlier
  (rest of `src/` is 2-space); a format would wholesale-reflow ~3700 lines.
  Match 4-space when editing it.
- App-shell primitives are Cowboy-owned under `src/components/app-shell`.
  Keep product-specific behavior in consumers and reusable interaction,
  accessibility, motion, and shell geometry inside that component boundary.
- Treat rich Markdown renderers as progressive enhancements. Preserve their
  source and route parse, render, or preview failures through the ordinary
  Markdown/code renderer; never replace readable source with broken media.
- Quality gate before commit: `bun run typecheck` + `bun run lint` +
  `bun run test` in `web/` (the cowboy web gate). Do not run a repo-wide
  `biome format --write`. Tests use `bun:test`; `test-preload.ts` supplies the browser
  globals Bun lacks.
- Browser UI conformance must use the real Matrix theme through
  `src/browserProductTheme.tsx` (or `useThemeMode` when testing theme changes).
  Do not replace product overrides with a bare MUI `createTheme()` or copied
  component styles. The isolated `tools/idb-browser-conformance.ts` runner
  accepts a third argument, `light` or `dark`; exercise both for visual and
  interaction changes. Firefox checks do not establish physical iOS acceptance.
  The same runner accepts a pinned `/bin/chromium`. For real Chrome on macOS
  (or the Controller host), `just cdp-browser-conformance <endpoint> <suite>` runs a suite in
  a disposable context over the loopback DevTools bridge, and
  `just desktop-keyboard-acceptance <endpoint> <dir>` drives Desktop keys as
  trusted input with screenshots. CDP IME composition is not OS IME acceptance.
- Never test, profile or reproduce against production in a signed-in browser
  profile: its login needs a human Cardea/Passkey approval. Use `just dev`
  (product login off) with `just dev-web`, or a fixture suite, in an
  anonymous or disposable Chrome context. Real-user behaviour comes from the
  `cowboy-web` client events in VictoriaLogs (for example per-surface
  `transcript_sync_completed` rates). For Desktop performance, run
  `just desktop-perf-profile` before and after a change that touches the
  Sessions list, store fan-out, Transcript or Markdown rendering, and compare
  the long-task totals per scenario. A `sessions` frame must not re-render
  unchanged rows (`sessionIdentity.ts`, `SessionRowMemo`; time-relative row
  content keeps its own clock), and highlighted code keeps the cached
  renderer (`syntaxRenderer.ts`), never the library's per-token default.
- For monitored interaction entry points, follow the [frontend performance
  monitor contract](../docs/client-opentelemetry.md#frontend-performance-monitor)
  and the ratified [frontend performance budgets](../specs/ui/web/performance-budgets.md)
  (and Columbus `conventions/performance.md`), and verify the affected Mobile and
  Desktop flows.
- In a PR or commit review checklist, name the operation and browser fixture
  for a changed monitored entry point. If measurement adds no signal for the
  change, record the reason. A new operation must pass the contract check for
  the registry, docs table, Controller admission, report and browser fixture.
- Desktop keyboard, leader, label, modal or Draft-page changes must pass
  `just desktop-browser-gate` (pinned Firefox and Chromium in both themes, then
  trusted-input acceptance with screenshots on the Controller host's Chrome). Exit code 3 means
  the trusted-input step was skipped for lack of a DevTools endpoint; report
  it as not run, never as passed. Look at the screenshots it writes.

## Mobile drawers, Code Review, and long transcripts

**Hard rule: a swipe that drops frames is a product bug.** Left/right
drawer and Agent↔Review pager must stay 1:1 on iPhone whether the peek
shows Transcript, README, or a wrap-off CodeMirror justfile. This is a
core Mobile requirement, not a later polish pass.

Before changing Sessions/Review swipe, peek chrome (Review header or
bottom nav, Agent composer/navbar), composer frost, Transcript paint
cost, or Code Review's editor/tree on Mobile, read
[`docs/mobile-spatial-presentation.md`](../docs/mobile-spatial-presentation.md)
§2.1. Those regions inherit the peek compositor: a header toggle or
MUI `Switch` is a swipe-path change. Nested `transform` / drop shadow
inside `translate3d` reassembles tiles every frame. Keep selected chrome
paint-only. The rest of the contract: jank-free swipe, 1:1
`translate3d`, complementary rail, follower layers for iOS pin, live-row
recycle without a JS virtualizer, a standing peek compositor layer (arm
on finger-down; first tracking frame only writes transform), wrap-on
Review source as a workspace swipe (live CodeMirror, no sticky gutters,
no touch-scroll tile; wrap-off keeps the native X bar), and paint/hit
split for the dim. Intermittent frame drops are assemble-at-prepare, not
tracking math — do not retune the cubic or `setState` on `touchstart` to
chase them. Do not hide or snapshot the editor, re-pin the rail, scale
the peek, or freeze the session list to make a swipe cheaper.

## Desktop and mobile are separate products

Follow [Matrix's core UX principles](../docs/ux-principles.md). Efficiency is
the deciding criterion: Mobile puts frequent control near the bottom without
covering reading content; Desktop keeps useful commands visible and uses its
keyboard grammar. The Code Review bottom workbench follows this contract.
Every surface also follows the
[uninterrupted UI contract](../docs/ui-continuity.md): always responsive,
progressive and never blank, stable layout, no flicker, natural pace.

Mobile cover readers and inspectors use the shared `Sheet.islandContext` (or
`MobileSheetContextDock` for direct DetentSheet owners) to place identity and
status in the reusable `SheetContextSummary` beside the independent round
navigation island. Place navigation on the left for left-handed access; match
the summary’s floating surface treatment to the controls, using small corners
and compact padding for information rather than capsule geometry. Use available
footer width with safe-area-aware side insets; retain the system bottom safe area.
Facts wrap across the available width; excess content scrolls
within the bounded summary. The summary title opens Details; avoid stacking a
full-width information card over a centered navigation island. Use an action rail when multiple
commands are useful. Do not hide common information just to shrink the dock.
Empty rails consume no space. Avoid a duplicate
top title/status bar. Preserve specialized multi-action navigators such as Tool
details; use `hideMobileTitle` to remove redundant generic titles. Forms,
editors, confirmation cards and connectivity notices retain their own surfaces.
Reader scroll clearance must consume `--cowboy-sheet-dock-clearance` with a
legacy fallback so large text cannot cover the last item. Details navigation
must preserve the mounted transcript and its reading position.
All transcripts and the Mobile Sessions rail share `readerTopEdge.ts` for their top gradient.
Use the active theme background, never fixed white or a new blur layer. Cover
readers without a top header opt into `readerTopBleed`; their scroller owns the
safe-area padding so content can pass behind the status area while scrolling.
Keep the gradient noninteractive and the first item clear at the scroll boundary.
A cover reader that owns its scroller outside the swipe path (a Call's Details in
the background-tasks inspector) uses `readerTopFrost` instead: a bounded blurred
status-area layer on the non-scrolling parent, never on the scroller or a peek
surface, with the first row resting below it (`readerTopInset()` plus
`READER_TOP_FROST_FADE`) and `ScrollEdges top={false}` so only one top treatment
paints. Pills that floor at 24px (`StatusChip`) need a row at least that tall
where the scroller has no top padding.
Floating sheet footers use the shared `readerBottomEdge` masked frost and theme
gradient behind controls. Keep this single layer bounded to the footer, never
on the scrolling body; title-only dock contexts have no empty information card.
Other native vertical readers use app-shell `ScrollEdges` as their last child:
settings, tool details, task panels, pickers, logs, approvals and preview panes.
Only overflowing edges fade; the first/last item is unobscured at its boundary.
Keep sticky command headers outside the masked reader (or disable its top edge).
Sticky `top` is measured from the scroller's content box: a reader whose padding
clears the status area uses `top: 0`, or the inset is applied twice.
Editing focus suspends the fade; do not decorate textarea/CodeMirror internals or
image-pan canvases. Those retain their cursor and image-safe-area contracts.
Full-screen headerless sheets put safe-area clearance inside their scrolling
body. Never stack a second mask on a Transcript or the Sessions rail.
Mobile Settings details start with their useful content. The bottom navigation
groups Back and Close in the shared `FloatingActionIsland` used by Sessions on the left, with a
separate section name centered across the entire footer over a theme-aware gradient.
Use `MobileSheetActionGroup` for standard navigation, including Settings and Sessions.
Floating islands share a 56px minimum shell height, theme material and 1.5rem glyphs;
standard action targets are 46px. Do not override individual navigation colors or sizes.
Title-only reader footers center the title across the entire footer, with at least
16px side clearance. The Background tasks list omits its redundant footer title.
Do not enclose the
title and controls in a large capsule. Descriptions belong in the Settings index.

- Mobile is touch-first: single-task focus, large targets, progressive
  disclosure, safe system-keyboard behaviour, and native gestures.
- Desktop is efficiency-first: keyboard-first operation, high information
  density, full use of available space, visible controls, composable commands,
  and parallel context. Minimalism must never hide useful capability or add
  interaction layers merely to make the surface look clean.
- A user who knows basic Vim must be productive without memorising Cowboy-only
  shortcuts. Desktop keys come from one primitive set (FOCUS.md "The primitive
  set"): modes, Vim motions, item verbs, the LazyVim-style leader, letter
  labels and a few semantic chords. The leader is `Space` (`␣`) wherever
  Matrix owns the key and `Cmd+K` (macOS) / `Alt+K` from Insert and native
  fields; it shows a which-key panel and lights every live `␣X` slot drawn on
  the controls. (The 2026-10-05 user decision replaced the earlier "no Space
  leader" rule.) Never during IME composition or through an exclusive
  modal/menu. Global bare product letters are forbidden. Chrome non-conflict is
  a core requirement; every new binding follows the executable policy in
  [`src/desktop/FOCUS.md`](src/desktop/FOCUS.md) and is declared as a command,
  never as a component-local key handler.
- Prefer MUI's native component semantics and composition for Desktop UI:
  AppBar/Toolbar, Tabs, Menu, List, Select, Dialog, Tooltip, theme tokens, and
  `sx`. Build custom primitives only where MUI has no suitable interaction
  model, such as pane splitters and the Vim status line.
- Desktop must never render a page-wide Vimium-style target-hint overlay or
  reserve bare `f` for one. It duplicates Matrix's own navigation model and
  obscures the working surface. Scoped labels are the exception: `'` in the
  focused list and the leader inside one modal (FOCUS.md "Labels"). Keep
  actions reachable through native focus, direct Vim motions, visible
  contextual shortcuts, and the Command Palette.
- Share protocol, stores, API clients, domain logic, attachments, and markdown
  machinery. Desktop and mobile may intentionally duplicate layout, component,
  and interaction code so either product can evolve without responsive-UI
  compromises.
- Never decide whether Desktop controls are visible from a mobile breakpoint or
  from the fact that a pane is in split mode. Use the pane's actual available
  space and the Desktop workflow's efficiency needs.
- Confirmation modals (Clear, Compact, Stop, Reload, discard, delete, update,
  Provider auth/uninstall) use `ConfirmSheet`. Mobile and tablet always get
  the compact Obsidian-style inset card (`ObsidianSheet`); Desktop keeps a
  centered dialog. Do not add a raw MUI `Dialog` for a phone-facing confirm.
  Cover/workbench sheets (Settings, New Session) stay on DetentSheet.

## Product login gate

`ProductAuthGate` wraps `DesktopApp` / `MobileApp` in `src/main.tsx`. Keep it
out of `src/App.tsx`. `src/auth/*` must not import `src/store.ts` —
`subscribe()` opens `/ws` on the first listener, and the logged-out branch must
never construct a WebSocket.

After login, the shared workspace mounts without a Machine gate: independent
Draft documents need no computer. Create checks Machine/AI readiness only for
the Session variant. Machines can be enrolled through Settings. Draft and
Session use the same sidebar, directories and actual editor component; see
`docs/workspace-documents.md`.

`GET /api/auth/status` decides the surface: HTTP 200 + `me` mounts the apps;
HTTP 200 + missing `me` is login. If `setup_required` and not
`setup_pending`, the login page asks for the host setup code. After a
valid code, `setup_pending` is true and the page creates the only user.
This instance is single-user: there is no invite, open registration, or
second product account;
HTTP 404/501, 200 HTML, or a body without the registration shape is
“controller too old / activating”, never login-forever;
network / 5xx retries with banner backoff and must not clear the cookie.
Once the apps are mounted, a later 5xx/404/501 does not unmount them.
Sign-out (and 200 without/`me` change) emits `cowboy:product-sign-out` so
`store.ts` closes `/ws` without reconnecting, then reloads. `sw.js` must not
cache `/api/auth/*`. Logout and a `me` account change delete `HISTORY_CACHE`.
API-token management lives in Desktop/Mobile (Settings account menu) and
uses `authApi`; `src/auth/*` still must not import `src/store.ts`.

## Background transfers yield to the user's bandwidth

`src/network/bandwidth.ts` classifies the link as offline, constrained or
unconstrained from the Network Information API where it exists and a
passive throughput estimate of completed same-origin downloads (iOS WebKit
has no connection API; nothing is sent to measure). Interactive traffic
never consults it: sending, the transcript stream, pushes, and whatever the
user just opened. Work that is only a fallback, a status refresh or a
prefetch does:

- a periodic fallback or status poll uses `lowPriorityInterval`: it skips
  hidden and offline turns and stretches its period four times on a
  constrained link (Draft library and document polls, usage, app update
  checks). The events that make it urgent (focus, reconnect) still run it
  at once.
- a prefetch awaits `whenBackgroundTransferAllowed` before each request
  (the newest History versions of an open Draft).

Telemetry upload is deliberately not deferred: losing a crash report costs
more than its bytes.

## 4-Layer UI & Business Logic Separation (mechanically enforced)

Keep Matrix's frontend cleanly separated across four layers so views can be
redesigned, unit-tested, and rendered directly in Storybook 11 without live
backend sockets or global store singletons:

1. **Layer 0 — Pure TypeScript Engine, HTTP API & Store (`src/api/*`, `src/store/*`, domain models)**
   - All HTTP transport belongs in `src/api/*` (via `src/api/httpClient.ts`) or
     dedicated auth/service API modules — **zero `fetch()` calls** in production
     UI `.tsx` files.
   - `src/api/*` must remain React-free and MUI-free (zero `react`, `react-dom`,
     `@mui/*`, or runtime `store` imports).
   - `src/store.ts` is a thin barrel over acyclic modules under `src/store/*`;
     pure state/model derivations live in plain `.ts` files, not inside React
     effects.
2. **Layer 1 — Services DI Ports (`src/services/`)**
   - Inject cross-cutting browser/shell capabilities (`Clock`, `ClipboardService`,
     `HapticsService`, `NotificationService`) as **plain object ports** through
     `ServicesProvider` / `useServices()`.
   - **Never put React hooks inside Context** and never import runtime `store`
     or `api/*` inside `src/services/`. Use `createNoopServices()` in tests and
     Storybook scenes.
3. **Layer 2 — Thin Controller Hooks (`use*Controller.ts`) & Headless Primitives**
   - Controller hooks bridge `store`, `api/*`, and `useServices()` into plain
     props and callbacks for Layer 3 views (see `src/pending/usePendingPanelController.ts`
     and `src/auth/useProductPasskeysController.ts`).
   - Avoid "Fat Hooks": push pure business rules, formatting, validation, and
     state transitions down to Layer 0 `.ts` functions instead of stacking
     `useEffect` chains.
4. **Layer 3 — Pure Views (`*View.tsx` & `src/components/index.ts`)**
   - Pure views take typed props and callbacks only. Every module re-exported by
     `src/components/index.ts` must have **zero** runtime `store`/`store/*`
     imports (type-only `import type` from `src/store/types` is allowed),
     **zero** `api/*` imports, and **zero** `fetch()` calls.

**Mechanical enforcement (`just structure-check` / `just check-compact`):**
- `bun tools/check-ui-boundaries.ts` enforces all **six** hard 0-tolerance
  invariants (`no-ui-fetch`, `no-tsx-api`, `no-tsx-store`,
  `pure-components-barrel`, `pure-api-layer`, `pure-services-layer`) with zero
  legacy baseline (`tsxStoreImports`: **133 → 0**, `tsxApiImports`: **23 → 0**,
  `uiFetchCalls`: **0**, `impureComponentExports`: **0/99**). No production
  `.tsx` file may call `fetch()`, import runtime `src/api/*`, or import runtime
  `src/store` / `src/store/*` directly; route orchestration through Layer 2
  `.ts` controller hooks and pure Layer 3 views.
- `bun tools/check-structure.ts` enforces the 800-line file limit, 150-line
  function limit, and 40-hook component limit (`web/` currently sits at **0**
  file-size offenders and **0** hook-count offenders).
- `bun tools/check-module-layers.ts` prevents new circular dependencies.
- **Lazy module-boundary seams & Storybook 11 Live Full App (`storybook/`)**:
  - Never capture late-bound tables or replaceable globals eagerly at module
    load (e.g. use `() => rt.ops.commitSessions()` in `store/replica.ts` and
    dynamic `globalThis.CowboyDeviceProof` lookup in `browserDevice.ts`).
  - Keep pure TypeScript hooks without JSX in `.ts` files (never `.tsx`).
  - `storybook/src/stories/App/MatrixLiveApp.stories.tsx` mounts the **real**
    `<DesktopApp />` and `<MobileApp />` against the stateful in-browser
    `MockMatrixServer` (`storybook/src/runtime/mockMatrixServer.ts`) with
    per-boot isolated IndexedDB datasets so reviewers can exercise CM6
    composer, streaming turns, approvals, Code Review, Trash, and Settings
    freely without a live daemon.

## Boot is cache-first (do not reintroduce a network wait)

The installed PWA must open from this device on a weak connection, which is
slow rather than failed. `public/sw.js` answers navigations from the cached
shell and refreshes it behind; `ProductAuthGate` mounts from the cached
principal, and past that principal's deadline it still mounts while Matrix is
unreachable or the device is offline (the login answer, another account or
the lock wins on contact); the product database adopts its remembered
dataset; the lazy surface keeps the splash. Any new `await fetch(...)` before first paint brings
the white screen back. `src/serviceWorkerShell.test.ts` is the worker's
contract, and `vite.config.ts` emits the boot asset list the worker precaches
before it promotes a deployed shell. Background and measurements:
[`docs/offline-first-sync.md`](../docs/offline-first-sync.md).

What that boot PAINTS is three layers, in `index.html`, `BootSkeleton.tsx` and
`bootSnapshot.ts`: a static skeleton of Matrix's layout, then the user's real
last screen restored from Cache Storage as an inert closed-shadow-root overlay,
then the live app cross-fading in over it. Rules worth keeping:

- The skeleton markup exists twice on purpose (document + React) so no gate
  can flash a different shape. `bootSnapshot.test.ts` asserts they match —
  change both, or the test fails.
- The overlay is a picture: never give it focus, ids in the light DOM,
  pointer events, or a path back into app state.
- Only capture a resting screen, and only restore one whose user, viewport,
  scheme, session and age all match. When in doubt, show the skeleton.
- `signalBootReady()` must fire when the content the user came for is on
  screen, not when React mounts, or the app is revealed mid-load.

## Deploy (web changes reach the installed PWA through the SW version)

1. Do not edit `const VERSION` in `web/public/sw.js`. The Nix web build sets it
   to the source commit time, so every deployed commit gets a new, larger cache
   generation and the foreground update-check (which fires when the string
   changes) reloads clients onto the fresh bundle.
2. `bun run typecheck` + `bun run lint` (which also runs the repository
   structure ratchet, see the root AGENTS.md), commit on the branch.
3. Build picks up new npm deps via a deps-FOD; if you ADDED deps, capture the new
   `depsHash` with `nix build .#cowboy-web --option sandbox false` (DNS fails
   under the nix sandbox on the Controller host — see the columbus memory on the Vite FOD DNS sandbox,
   recorded for the previous builder).
4. A web-only host switch atomically retargets `/run/cowboy-web`; it does not
   restart Matrix, Machine, or session workers. Verify the new `/version` and
   `sw.js`; the PWA foreground update check performs the reload.
5. Desktop also has a pre-module recovery guard in `index.html`. Keep it before
   `/src/main.tsx`: it is the only layer that can recover an installed Desktop
   window when an old hashed entry or lazy chunk fails before React mounts.
   This guard must stay Desktop-only; Mobile owns its established PWA path.
