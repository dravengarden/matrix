---
description: Read before changing boot, update coordination, layout continuity, shared design tokens or frontend performance gates.
---

# Shell continuity and deterministic performance

### req-wb8a01: Cached shell starts without network readiness

Navigation serves the cached shell while refreshing in the background. Promote deployed HTML only after its boot assets are cached; a new worker generation can open the previous generation shell.

Source: `web/public/sw.js`.

- Verified-by: `test:web/src/serviceWorkerShell.test.ts::a cached shell answers a navigation while the network is still hanging`
- Verified-by: `test:web/src/serviceWorkerShell.test.ts::the deployed shell is promoted only once its boot assets are cached`
- Verified-by: `test:web/src/serviceWorkerShell.test.ts::a new worker generation opens from the previous generation's shell`

### req-wb8a02: Failed client upgrade can return to known shell

If the deployed build fails to start, the previous cached build can be restored; subsequent refreshes must not silently reinstate the rejected build. Explicit retry lifts rejection; no fallback cache means rollback refuses.

Source: `web/public/sw.js`.

- Verified-by: `test:web/src/serviceWorkerShell.test.ts::a build that did not start is put back to the one that did`
- Verified-by: `test:web/src/serviceWorkerShell.test.ts::a rolled-back device stops being handed the build it rejected`
- Verified-by: `test:web/src/serviceWorkerShell.test.ts::asking again is what lifts a rejection`
- Verified-by: `test:web/src/serviceWorkerShell.test.ts::with nothing cached to fall back to, the rollback refuses`

### req-wb8a03: Boot snapshots are static and cancellable

A static snapshot carries no script surface; capture yields cooperatively and abandons newly focused editors. Old snapshots must not display stale editor text. Inline loader and live boot skeleton agree on static shell markup.

Source: `web/src/bootSnapshot.ts`, `web/index.html`.

- Verified-by: `test:web/src/bootSnapshot.test.ts::a static copy carries no script surface`
- Verified-by: `test:web/src/bootSnapshot.test.ts::cooperative capture yields before styles and abandons a newly focused editor`
- Verified-by: `test:web/src/bootSnapshot.test.ts::the document declines old snapshots before showing stale editor text`
- Verified-by: `test:web/src/bootSnapshot.test.ts::the static boot shell and BootSkeleton render the same markup`

### req-wb8a04: Bootstrap publishes complete layout at once

Per-socket bootstrap buffers sessions, machines and sync patches until bootstrap_complete. Admission controls bypass this buffer; a replacement socket cannot inherit a failed socket baseline.

Source: `web/src/bootstrapPresentation.ts`.

- Verified-by: `test:web/src/bootstrapPresentation.test.ts::initial and reconnect layouts publish one complete baseline`
- Verified-by: `test:web/src/bootstrapPresentation.test.ts::admission controls bypass the baseline and a failed socket drops its buffer`

### req-wb8a05: Updates defer during actual editor engagement

Focused open composition holds updates indefinitely. A focused window holds for recent input (<20 s), or focused editable input within 60 s. Resting caret alone is not ongoing engagement.

Source: `web/src/updateIdleGate.ts`.

- Verified-by: `test:web/src/updateIdleGate.test.ts::clicking another session right after typing does not open the gate`
- Verified-by: `test:web/src/updateIdleGate.test.ts::a caret resting in the Desktop composer does not hold an update forever`
- Verified-by: `test:web/src/updateIdleGate.test.ts::an open IME composition holds an update however long it has been idle`

### req-wb8a06: Logical navigation avoids hot-path layout scans

PERF-CI-07/08: ordinary vertical sidebar navigation uses DOM order;
require 0 rect reads, for visual sort <= N total (one per item). Paging
samples <=3 nearby rows, never scans the entire sidebar.

Source: `web/src/desktop/commands/desktopCommandHelpers.ts`, `web/src/desktop/commands/desktopSurfaceKeydown.ts`.

- Verified-by: `test:web/src/desktop/commands/desktopCommandHelpers.test.ts::[PERF-CI-07] sidebar navigation keeps DOM order without forcing row layout; other regions measure once`
- Verified-by: `test:web/src/desktop/commands/desktopSurfaceKeydown.test.ts::[PERF-CI-08] paging samples nearby rows rather than measuring the entire sidebar`

### req-wb8a07: Layer observation does not react to its own paint

PERF-CI-09: exclusive-layer and layer focus observers consume their own paint records without rescanning unrelated root style or class mutations. Disconnected or explicitly hidden layers must not reach layout reads.

Source: `web/src/desktop/desktopLayerFocusStore.ts`,
`web/src/desktop/commands/desktopKeyOwnership.ts`.

- Verified-by: `test:web/src/desktop/desktopLayerFocusStore.test.ts::[PERF-CI-09] paint projection consumes only its own style records, not queued layer changes`
- Verified-by: `test:web/src/desktop/desktopLayerFocusStore.test.ts::[PERF-CI-09] root scroll-lock and theme mutations do not invalidate an open layer`
- Verified-by: `test:web/src/desktop/desktopLayerFocusStore.test.ts::disconnected and explicitly hidden layers never reach browser layout reads`
- Verified-by: `test:web/src/desktop/commands/desktopKeyOwnership.test.ts::[PERF-CI-09] layer observer ignores ordinary content mutations but tracks candidate ancestors and marker removal`

### req-wb8a08: Use shared tokens for surface-specific hit geometry

Frequent mobile controls use 44 CSS px targets (48 primary bottom navigation/workbench); Desktop icon and row targets use 28 and 32 design px respectively. Dense drawn controls may extend their hit area rather than change layout; avoid sideways slop where it would steal neighbouring clicks.

Source: `web/src/ui/tokens/designTokens.ts`.


### req-wb8a09: Storybook preview mirrors real app geometry

Safe-area custom properties, standalone mode and hover media rules have review equivalents; emulated keyboard geometry uses the app unreliable-viewport threshold. Use actual app theme and surface providers rather than separate mock styling.

Source: `storybook/.storybook/preview.tsx`, `web/index.html`.

- Verified-by: `test:web/src/storybookReview.test.ts::every safe-area custom property in index.html has a review counterpart`
- Verified-by: `test:web/src/storybookReview.test.ts::every standalone rule in index.html has a review counterpart`
- Verified-by: `test:web/src/storybookReview.test.ts::preview standalone and hover media rules are mirrored for review`
- Verified-by: `test:web/src/storybookReview.test.ts::the review keyboard detect ratio is the app's unreliable-viewport ratio`

### req-wb8a10: Public site catalog derives from manifest inventory

Every first-party Plugin is represented with its manifest identity, version and component release. Published output is a self-contained Pages artifact; deployment-specific content is rejected.

Source: `site/build.ts`.

- Verified-by: `test:site/build_test.ts::website catalog follows every first-party Plugin manifest`
- Verified-by: `test:site/build_test.ts::website privacy guard rejects deployment-specific content`
- Verified-by: `test:site/build_test.ts::website build produces a complete self-contained Pages artifact`

### req-wb8a11: Sidebar selection and row memoization isolate updates

PERF-CI-01/02/03: ordinary session switching preserves the tree memo key;
folded child selection can change it. In the 524-row test only the previous
and next active row dependencies change (0 ordinary tree rebuilds, <=2
changed rows of 524). Order mode, Move pick, drag, unrelated session
updates and callback identity produce 0 unrelated row changes; isolate
folder chrome and unchanged session rows. PERF-CI-19: a reconnect renders
only the rows whose glyph or badges show the connection, once when the Hub
stops being live and once when it returns, whatever phases lie between.

Source: `web/src/sessionTree.ts`, `web/src/sessions/sessionListRowFacts.ts`,
`web/src/sessions/sessionListRowStyles.ts`.

- Verified-by: `test:web/src/sessionTree.test.ts::[PERF-CI-01] ordinary session switches have the same tree memo key, folded children do not`
- Verified-by: `test:web/src/sessions/SessionListRows.test.ts::[PERF-CI-01] [PERF-CI-02] ordinary switches and Order mode only invalidate the two selected rows in a 524-row list`
- Verified-by: `test:web/src/sessions/SessionListRows.test.ts::[PERF-CI-02] [PERF-CI-03] unrelated sessions, callbacks and Order mode do not invalidate folder chrome`
- Verified-by: `test:web/src/sessionRowReconnect.test.ts::[PERF-CI-19] a reconnect renders only the sidebar rows that show it`

### req-wb8a12: Large destination pickers bound mounted rows

PERF-CI-06: Desktop SessionDestinationTree and MobileSessionChoices
bound mounted rows to ceil(viewportHeight/minRowHeight) + overscan;
at 350 or more choices mount fewer than 60 rows in the default viewport
fallback, while preserving one tab stop.
Logical navigation traverses unmounted rows and skips disabled targets;
a focused row can remain mounted outside the visible window.

Source: `web/src/SessionDestinationTree.tsx`.

- Verified-by: `test:web/src/SessionDestinationTree.test.ts::[PERF-CI-06] 350 session rows mount a bounded initial window and preserve a distant tab stop`
- Verified-by: `test:web/src/SessionDestinationTree.test.ts::[PERF-CI-06] logical cursor traverses unmounted rows and skips disabled targets`
- Verified-by: `test:web/src/SessionDestinationTree.test.ts::scrolling a long list changes the window, retaining a focused row as a disjoint range`
- Verified-by: `test:web/src/SessionContextPicker.test.ts::[PERF-CI-06] mobile shows total selection count and pins an offscreen selected option without mounting all choices`

### req-wb8a13: Static performance findings require exact expiring waivers

PERF-ST-01 forbids layout reads in sort comparators (including named
helpers and toSorted) across all web/src; no waivers. PERF-ST-02 flags
height/max-height transitions and MUI Collapse with the same full-tree
AST ratchet; findings require one-for-one
waivers with rule, scope, owner, reason and future expiry. Invalid, expired
or unused waivers fail the gate; remove unused entries rather than retaining
a historical budget.

Source: `tools/check-perf-antipatterns.ts`, `web/perf-waivers.json`.

- Verified-by: `test:tools/check-perf-antipatterns_test.ts::height transitions and aliased Collapse; not comments or unrelated properties`
- Verified-by: `test:tools/check-perf-antipatterns_test.ts::waivers are consumed one-for-one, expire, and cannot waive layout reads`
- Verified-by: `test:tools/check-perf-antipatterns_test.ts::named arrow comparator and global layout call`

### req-tdvf1a: Idle row and context work is lazy and referentially stable

PERF-CI-04: resting sidebar/card/dock tooltip factories perform zero work
until hovered/focused. PERF-CI-05: DesktopStage, DesktopAttention,
ShellAction and Agents group context values preserve reference identity
when their effective inputs are unchanged. Unrelated fleet/session updates
may not trigger context-wide changed-reference churn; real changed
capabilities/status propagate.

- Verified-by: `test:web/src/ui/primitives/ContextDock.test.ts::[PERF-CI-04] resting dock never calls lazy tooltip content`
- Verified-by: `test:web/src/ui/tooltip/LayerTTooltip.test.ts::[PERF-CI-04] resting lazy hint does not allocate the tooltip widget or alter anchor name`
- Verified-by: `test:web/src/desktop/tiling/DesktopCockpitShell.test.ts::[PERF-CI-05] cockpit controllers retain their context values across unrelated renders`
- Verified-by: `test:web/src/desktop/attention/useDesktopAttentionController.test.ts::[PERF-CI-05] attention context is stable on unrelated renders but changes with navigation capability`

### req-fmj463: Scroll and streaming avoid speculative work

PERF-CI-11: detached onScroll performs zero per-frame storage writes or
anchor DOM probes; persist the exact settled anchor. PERF-CI-13:
incomplete Mermaid fences do not repeatedly mount loading/rendering
surfaces; keep stable identity and cooperative/cancellable bootSnapshot
work. Quiet-minute ticks stay outside row trees; single-session mutations
do not trigger speculative bootstraps, full table IndexedDB writes or
fleet-wide delivery-options refresh. No speculative cold prefetch evicts
the opened transcript; coalesce delivery reads and replica writes.
PERF-CI-16: creating an editor with an appearance already in use adds no
CodeMirror style module. CodeMirror never removes a mounted module and
rewrites its document `<style>` for a new one, which makes WebKit
recalculate the style of the whole document. PERF-CI-17: for the same
reason, on WebKit each new Emotion rule arrives in its own `<style>`
element, and opening or closing an ordinary Desktop layer does not write
an inherited property on the document root. While the Mobile
Sessions list is closed, no progress ring in it runs, and no row except its
drag grip has its own `touch-action`. iOS WebKit rebuilds the touch region of
the whole list whenever something in it repaints. The closed list mounts only
the session rows that opening it shows, whatever the number of sessions; the
open list never shows a gap for a row that is not mounted yet.

- Verified-by: `test:web/src/transcriptScrollPerf.test.ts::[PERF-CI-11] detached viewport does not observe backfill rows`
- Verified-by: `test:web/src/ui/workbench/forcedLayoutReads.test.ts::[PERF-CI-13] holding the dock's left edge never forces a layout`
- Verified-by: `test:web/src/ui/workbench/forcedLayoutReads.test.ts::[PERF-CI-13] measuring the dock's density never forces a layout`
- Verified-by: `test:web/src/ui/workbench/forcedLayoutReads.test.ts::[PERF-CI-13] publishing a reader cover never forces a layout`
- Verified-by: `test:web/src/MermaidDiagram.test.ts::[PERF-CI-13] a streaming Mermaid fence is not laid out until it closes`
- Verified-by: `test:web/src/transcriptSessionCache.test.ts::[PERF-CI-13] prefetch rounds never evict the opened transcript`
- Verified-by: `test:web/src/replica.test.ts::[PERF-CI-13] replica coalesces bursts into one write and lands immediate checkpoints`
- Verified-by: `test:web/src/deliveryPolicy.test.ts::[PERF-CI-13] concurrent unsignaled delivery reads share one request, then refresh`
- Verified-by: `test:web/src/sharedEditorThemes.test.ts::[PERF-CI-16] a second editor adds no module to the document stylesheet`
- Verified-by: `test:web/src/sharedEditorThemes.test.ts::[PERF-CI-16] a different appearance still gets its own theme`
- Verified-by: `test:web/src/sharedEditorThemes.test.ts::[PERF-CI-16] every module that mounts an editor shares its themes`
- Verified-by: `test:web/src/appendOnlyStyles.test.tsx::[PERF-CI-17] only WebKit gets one style element per Emotion rule`
- Verified-by: `test:web/src/appendOnlyStyles.test.tsx::[PERF-CI-17] the installed Emotion then appends one element per rule, in order`
- Verified-by: `test:web/src/appendOnlyStyles.test.tsx::[PERF-CI-17] the product root applies it before any styled element`
- Verified-by: `test:web/src/desktop/desktopLayerFocusStore.test.ts::[PERF-CI-17] opening ordinary layers leaves the root z-index property alone`
- Verified-by: `test:tests/visual/closed-sessions.spec.ts::a closed Sessions list costs the page nothing`
- Verified-by: `test:tests/visual/closed-list-rows.spec.ts::the closed Sessions list mounts only the rows that opening it shows`

### req-7n4c2k: One session switch commits its result once

PERF-CI-20: on a Desktop session switch the arriving transcript, the quota
notice and each keycap render once. The picked session, its tab and its
recent visit reach the shell in one render. An effect that resets state to
the value it has, a store that receives an equal answer, and a key claim that
does not concern a keycap start no further render. React runs the updates of
a click's effects synchronously, so each such render would delay the first
frame. Work that needs the committed tree may still commit once more (the
composer publishes its prompt binding this way). Pressing or releasing a row
adds and removes only passive `pointermove` listeners on the window, because
WebKit restyles the whole document for a blocking one.

Source: `web/src/settledState.ts`, `web/src/app/useAppDesktopTabs.tsx`,
`web/src/ui/primitives/KeyClaim.tsx`, `web/src/ui/primitives/KeyScope.tsx`,
`web/src/useSortable.ts`.

- Verified-by: `test:web/src/sessionSwitchCommits.test.ts::[PERF-CI-20] one session switch renders the transcript, quota notice and keycaps once`
- Verified-by: `test:web/src/sessionSwitchCommits.test.ts::[PERF-CI-20] a picked session, its tab and its visit arrive in one render of the shell`
- Verified-by: `test:web/src/sessionSwitchCommits.test.ts::[PERF-CI-20] settled state renders for a new value and never for the last one set`
- Verified-by: `test:web/src/sessionSwitchCommits.test.ts::[PERF-CI-20] an arriving session's unchanged answers are not published again`
- Verified-by: `test:web/src/sessionSwitchCommits.test.ts::[PERF-CI-20] pressing a sidebar row adds no blocking pointermove listener to the window`

### req-30a54c: Telemetry callbacks are explicitly bounded

PERF-CI-14: WebKit stall capture has one 100 ms visible heartbeat, no idle
or hidden frame loop, deduplicates overlapping signals and holds at most
32 buffered samples within transport cap. PERF-CI-15: unclaimed input
schedules zero response work; a claimed response uses at most two frame
callbacks and one timeout, without DOM reads. Supersession, hidden state
and cancellation release the outstanding observation; synthetic input
cannot establish trusted response latency. PERF-CI-21: continuity signals
read no geometry and cause no React commit while typing, scrolling or
streaming; at most one timer waits, renewed at most once a second while the
reader acts. PERF-CI-22: an idle or hidden page keeps no timer, frame or
poll from them, and a region that keeps moving by itself stops being
followed after 8 checks.

- Verified-by: `test:web/src/webkitStallProbe.test.ts::PERF-CI-14: one heartbeat per 100ms, no idle frames, no hidden work`
- Verified-by: `test:web/src/webkitStallProbe.test.ts::PERF-CI-14: overlapping frame and heartbeat count once with bounded context`
- Verified-by: `test:web/src/webkitStallProbe.test.ts::PERF-CI-14: stall buffer and worst-case attributed batch fit transport cap`
- Verified-by: `test:web/src/uiResponseCapture.test.ts::PERF-CI-15: unclaimed input uses no timer/frame; one response uses two frames and one timeout`
- Verified-by: `test:web/src/uiResponseCapture.test.ts::PERF-CI-15: superseded, synthetic and hidden/cancelled response lifecycle stays bounded`
- Verified-by: `test:web/src/uiContinuity/cost.test.ts::[PERF-CI-21] typing, scrolling and streaming read no geometry and commit nothing`
- Verified-by: `test:web/src/uiContinuity/cost.test.ts::[PERF-CI-21] no continuity module can force a layout or hold React state`
- Verified-by: `test:web/src/uiContinuity/cost.test.ts::[PERF-CI-22] an idle or hidden page keeps no timer, frame or poll`
- Verified-by: `test:web/src/uiContinuity/cost.test.ts::[PERF-CI-22] something that keeps moving by itself stops being followed`
