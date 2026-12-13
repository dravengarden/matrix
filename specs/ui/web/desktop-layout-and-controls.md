---
description: Read before changing Desktop geometry, design scale, chrome, modal/toolbar presentation or attention.
---

# Desktop layout and control presentation

### req-dngjnt: One explicit Desktop sizing and type system (L45, L49, L50, L66, L80)

Author chrome lengths, gaps, radii, icons and keycaps in the default
design pixels using shared `uiSize` / `desktopSize` / `glyphSize`
helpers. Publish a concrete `--cowboy-ui-unit` from the selected global
font scale before paint, independent of the browser's minimum root font
size; do not double apply it. The UI/mono/reading roles use their canonical
families, weights and sizes (including portal/menu content). Text uses
`UI_TYPE_STEPS`: 9.5, 10.5, 11.5, 12.5, 13.5, 15, 18, 22, 28 design px;
functional icons use 11.5, 13.5, 15, 18, 22. Compact 24px chrome slots
contain bare MUI icons at 13.5, not their ambient 18px. Use the canonical
loading, skeleton and progress primitives rather than fixed-pixel clones.

User display scale is 70–125% in 5% steps, default 100% (physical
0.65 x 16px = 10.4px). Invalid stored values fall back to default; migrate
older physical values once to the nearest supported preset. Reading line
height is fixed at 1.6. Streaming, settled and optimistic transcript prose
use the same reading role and concrete scale; code/paths use mono, controls
use UI. The unscaled Markdown unit is applied once so a stream settling
does not resize its text. Touch layout and viewport margins remain fixed
where intended, not shrunk with Desktop chrome.

At every supported scale and viewport, keep shell exactly the window, no
unintended clipping, unreadable truncation, overlap, or overflow. Strips
respect a readable title/control minimum; fold whole items or scroll
deliberately. Modal content scrolls inside fixed viewport limits. Use actual
production-like Storybook fixtures and inspect screenshots/geometry and
keyboard slots (`v4-scale-audit`, `v4-key-audit`); historical audit uses
three physical-root points. Reconcile its fixture input to the current
display-scale contract at verification if needed; source-only assertions
are not all-scale acceptance.

An inline rename in the Desktop Navigator uses the width remaining after
the leading glyphs, not the current title's intrinsic width. It retains the
row's typography and bounds, gives the native input padding and inset focus
paint, and uses the existing Session meta line for its in-frame Save/Cancel
controls. Compact rows relinquish secondary detail/actions to the same frame.
Peek's inline host releases its width, or retains only the hidden reservation
of a wrapped child meta line; the joined card is dismissed for the edit
without resetting sticky Peek.
Under further width pressure, the frame yields captions before keycaps.
Short names fit; long names scroll within the input. No detached rename dock,
duplicate title or requested browser name suggestions obscure neighboring rows.

Source: `web/src/readingSettings.ts`,
`web/src/ui/tokens/designTokens.ts`, `web/src/Transcript.tsx`,
`web/src/rename/SidebarRenameFrame.tsx`.

- Verified-by: `test:web/src/readingSettings.test.ts::default font scale is 100 percent (0.65 physical) and presets span 70%–125%`
- Verified-by: `test:web/src/readingSettings.test.ts::the UI scale reader follows the selected font scale even when the root is clamped`
- Verified-by: `test:web/src/ui/designSystem.test.ts::compact chrome slots constrain bare MUI icons to the 13.5px step`
- Verified-by: `test:web/src/ui/designSystem.test.ts::typography defines every text role from the canonical family, size and weight tokens`
- Verified-by: `test:web/src/transcriptFontScale.test.ts::streaming, settled and optimistic chunks use concrete scaling without CSS-var transform math`
- Verified-by: `manual:Run just v4-scale-audit over supported scale/viewport combinations and inspect rendered screenshots; use current display-scale mapping.`
- Verified-by: `test:web/src/rename/sidebarRenameLayout.test.ts::only Desktop Navigator title slots opt into the row-width editor`
- Verified-by: `manual:Run just desktop-browser-gate (rename suite in Firefox and Chromium, both themes) and inspect the trusted rename acceptance screenshots.`

### req-8dgx91: Every visible keyed control retains its honest keyboard slot (L6, L51, L63, L70, L74)

Keyboard-first chrome uses one visible icon/data + inline keycap and named
tooltip; solid buttons retain legible on-solid caps. A multi-choice switcher
presents the current choice, not all options in permanent chrome.
Under width pressure first yield text/detail, then fold secondary whole
controls into a menu with its own slot; never hide the surviving control's
keycap, stack caps or add corner badges. A row's ghost actions expose the
item verbs when its cursor owns the row. Sessions uses a reserved inline `gh`
toggle on the cursor and one rested-hover row, not an exterior slim dock.
Bare row verbs remain available collapsed; the residual Status Bar advertises them until
the expanded card's footer owns those keys. Do not duplicate footer keys
or the focused linked-parent `za` slot in the Status Bar. Rich-text
formatting/insert buttons are the explicit icon-only exception, with tooltips and command paths.
The true dropdown caret denotes an in-place dropdown, not an opener;
modal/inspector opens use the common OpensChevron.

Key availability is truthful: inactive/disabled/pending and out-of-region
scoped caps are inactive; only declared global/leader chords ignore region.
An innermost active KeyClaim wins, with top exclusive layer above depth;
covered caps (including global) dim. Leader spotlight lights only the
reachable control, not unrelated content; IME and native text/editor
ownership win over application keys. Use shared primitives, not
per-component key routers. No hidden shortcut for an unmounted action.

Source: `web/src/ui/workbench/`, `web/src/ui/primitives/KeyClaim.tsx`,
`web/src/desktop/commands/desktopKeyOwnership.ts`.

- Verified-by: `test:web/src/ui/primitives/KeyClaim.test.ts::the innermost claim wins over its enclosing modal claim`
- Verified-by: `test:web/src/ui/primitives/KeyClaim.test.ts::an active cap still dims outside its focused region (L70)`
- Verified-by: `test:web/src/ui/primitives/KeyClaim.test.ts::every cap dims, global and self-focused ones too`
- Verified-by: `test:web/src/ui/primitives/LeaderSpotlight.test.ts::every leader slot is reachable right after ␣`
- Verified-by: `test:web/src/desktop/prompt/promptToolbarPolish.test.ts::PaneControlDock wraps at narrower widths while keeping every shortcut keycap visible`
- Verified-by: `check:v4-key-audit`
- Verified-by: `test:web/src/desktop/desktopStatusLineHints.test.ts::Sessions status strip hands only the expanded row's verbs to the card footer`
- Verified-by: `test:web/src/sessions/sidebarPeek.test.ts::gh is a real row-local toggle, with an honest pressed state and expand/collapse chevron`

### req-jhp2e8: One compact shell and no transient reflow

The Desktop cockpit has one full-width 32-design-px top bar above the
Sidebar/Work stage, not a second session-control bar. Keep command and
dialog owners mounted without duplicated chrome. Navigator, Prompt and work
tab headers share one 32px design vocabulary, dense row and title geometry.
Do not merge mobile/touch chrome into Desktop. Core transient connection,
update, recovery and attention state changes an existing fixed slot or a
bounded out-of-flow overlay; never displace editor/caret, resize a steady
strip or overlap a message. A notification's loading/error representation
is not a new source of session state.

Use shared focus paint, glyphs, surfaces and dividers. No edge-stripe
selection or status highlight; cursor and open/selected state remain
distinct without layout shift. Sidebar view switching uses the title
dropdown and the Sessions group, not a permanent competing activity/search
bar. Global modals center both axes and own internal scrolling. The empty All
command palette promotes up to twelve recent and active review picks once,
with remaining results in their category groups.

Sessions details Peek extends the real header's width with one continuous
token-based surface and perimeter: rich details then its row action footer.
A fixed out-of-flow extension opens below or flips above, remains inside
all four scrollport edges, and never occludes its own title or shifts a
sibling. If neither edge fits details, retain a joined footer only if it
fits. The original header remains the native focus target; only the action
strip and explicit copy controls accept pointer events. No per-idle-row
observers or rich mounts. Hover uses shared 80ms rested admission for
the collapsed toggle only; no dwell expands details or the footer. Only
an explicit `gh` or toggle click enables Peek, which follows the keyboard
cursor and never transfers or closes on pointer hover.

Source: `web/src/desktop/tiling/DesktopCockpitShell.tsx`,
`web/src/desktop/DesktopTopBarControls.tsx`, `web/src/desktop/FOCUS.md`.

- Verified-by: `test:web/src/ui/designSystem.test.ts::Desktop sidebar and prompt chrome keep the v4 frame and directional affordances`
- Verified-by: `test:web/src/desktop/desktopTopBarSessionActions.test.ts::desktop top-bar surfaces have one mutually exclusive owner`
- Verified-by: `test:web/src/desktop/desktopFocusPrimitives.test.ts::desktopFocusPrimitives applies one paint-only perimeter frame to every Desktop region with zero exclusions`
- Verified-by: `test:web/src/desktop/commands/cockpitShortcuts.test.ts::one Sessions group and nested layout paths; no action advertises an unmounted surface`
- Verified-by: `test:web/src/desktop/commands/paletteResults.test.ts::empty All promotes twelve ranked recents while keeping every other result searchable`
- Verified-by: `test:web/src/sessions/sidebarPeek.test.ts::joined Peek uses the row's full width, flips without a gap and never escapes any pane edge`
- Verified-by: `test:web/src/sessions/sidebarPeek.test.ts::[PERF-CI-04] collapsed sidebar row hosts never mount buttons or invoke lazy details`
- Verified-by: `test:web/src/ui/primitives/ContextDock.test.ts::sidebar Peek hover admits only its toggle and schedules no fusion`
- Verified-by: `test:web/src/ui/primitives/ContextDock.test.ts::cursor-owned Peek survives hover and transfers on real focus only`
- Verified-by: `manual:Run the sidebar-peek conformance in pinned Firefox and Chromium (light/dark) and the trusted cdp-sidebar-peek-acceptance; verify long hover stays collapsed, sticky Peek ignores hover, and inspect collapsed, joined and flipped screenshots.`

### req-3n64vq: Tiling, target, artifact and Settings scopes stay independent

Provide five layout presets (single, left/right, top/bottom, master plus
stack, grid), with mouse and keyboard splitters, stable hidden slots, Zoom
and independent Zen restore. Reserve 360 design px for Work Stage; normal
Sidebar and Prompt minimums are 240 and 340. In narrow windows proportionally
shrink, auto-fold Sessions when needed, and allow explicit reopening while
preserving the stage minimum. Shell geometry is device-local across
workspaces; pane ratios, tabs and focus are workspace-specific.

Prompt target follows the last eligible writable region unless pinned;
pinning follows the exact session across slot moves and fails closed when
that identity disappears. Read-only focus is not a new target. File/Draft/
Doc views keep their real ownership and focus-scoped file opener.
Do not give standalone read-only artifacts a session Prompt or invent
placeholder capabilities. Desktop transcript actions and the Doc/Spec pill
opening a pinned doc keep the owning session's view and Prompt: the doc opens
as a tab of the focused work pane (or the pane already showing it), including
unfiled docs, without promoting it or changing the session's pane layout. A
sidebar Doc row, or an unavailable owner, selects the standalone workspace
item, whose top tab and jump history keep that doc identity independent of
sidebar placement; explicit Open session beside and work-tab selection retain
side-by-side review. Transcript file and Code Review refs likewise open as a
tab of the session's focused work pane, never a split.
Settings uses the current ten-section keyboard
workbench, including distinct Agents & Skills and Upgrades surfaces; group/
section sticky headers and collapse preserve scroll context. Mobile retains
its real routes.

Source: `web/src/desktop/stage/tilingStore.ts`,
`web/src/desktop/stage/promptTargetStore.ts`,
`web/src/desktop/controlCenterTabs.ts`.

- Verified-by: `test:web/src/desktop/stage/tilingStore.test.ts::all five presets expose the expected stable slots; shrinking does not drop other surfaces`
- Verified-by: `test:web/src/desktop/stage/tilingStore.test.ts::narrow windows reserve 360 design px, auto-fold and allow explicit reopen`
- Verified-by: `test:web/src/desktop/stage/tilingStore.test.ts::pane presets, tabs, ratios, focus and zoom remain independent of shell edits and other workspaces`
- Verified-by: `test:web/src/desktop/stage/promptTargetStore.test.ts::follow last writable, lock pin, reject read-only focus and fail closed when the target disappears`
- Verified-by: `test:web/src/pinnedDocs/pinnedDocs.test.ts::unfiled pins remain workspace and jumplist destinations without sidebar promotion`
- Verified-by: `manual:Run the pinned-docs suite of web/src/desktop/docReview/specReviewBrowserConformance.isolated.ts in pinned Firefox and Chromium (light and dark); verify chip, tab, jumplist and explicit split navigation.`
- Verified-by: `test:web/src/desktop/controlCenterTabs.test.ts::desktop settings center renders the v4 10-section workbench while keeping mobile routes`
- Verified-by: `test:web/src/desktop/controlCenterTabs.test.ts::desktop v4 settings center keeps two-level sticky section and card headers`

### req-dzh24j: Prompt, queue and reader controls have one owner and stable geometry

The Prompt footer has one paper-plane Send control with Mod+Enter and
a delivery dropdown; click and keyboard share admission. Save and the
cache glance have stable slots. Keep visible Stop (disabled and muted
when idle, error tone when running) in the visible bound reader dock,
with a Prompt fallback only when that dock is absent. Compact/Clear and
other session-lifecycle commands follow the focused reader, not whichever
Prompt is visible. One owner registers each command/confirmation; no
duplicate stop, split primary Send or independent overlapping overflow.
Use current queue delivery, not historical interrupt UI.

Read-only pending previews and truncating Text constrain their width;
long queue/draft content cannot widen the companion pane. Rich-format
and insert controls stay icon-only with real handlers. Transient IME
composition fences action dispatch but does not flash disabled opacity,
remeasure an unchanged strip or shift the status line on each keystroke.

Source: `web/src/desktop/DesktopComposerToolbar.tsx`,
`web/src/desktop/prompt/`, `web/src/MessagePreview.tsx`.

- Verified-by: `test:web/src/desktop/prompt/promptToolbarPolish.test.ts::Prompt has one Send dropdown with the paper plane and its Mod+Enter keycap`
- Verified-by: `test:web/src/desktop/prompt/promptToolbarPolish.test.ts::only the Prompt owns command registrations and confirmation requests`
- Verified-by: `test:web/src/desktop/prompt/promptToolbarPolish.test.ts::Prompt footer moves lifecycle chips to the visible bound dock and falls back when it is absent`
- Verified-by: `test:web/src/desktop/desktopTopBarSessionActions.test.ts::desktop Stop stays visible and disabled while idle`
- Verified-by: `test:web/src/desktop/prompt/promptToolbarPolish.test.ts::desktop pending cards and their read-only previews cannot widen the companion list`
- Verified-by: `test:web/src/desktop/prompt/promptToolbarPolish.test.ts::transient composition does not drive toolbar disabled paint but still gates dispatch`

### req-j1g22h: Dense status communicates identity without pill clutter

Use common status glyphs and named hints rather than repeated status words
or duplicated provider badges; data counts/versions remain data.
Keep row titles first, quiet aligned metric/meta slots, first-line
alignment for multiline leading glyphs, and stable hover/focus actions.
Rows retain distinct selected/cursor paint and the hit geometry in
req-wb8a08. Show only the applicable run configuration summary.
Read-only status must not resemble a mutation control.

Quota strips retain actual window labels, balances, reset times and full
canonical vendor/account context in the tooltip. Use distinctive compact
account labels (not repeated vendor prefixes) and the tightest meaningful
windows only when room is short; do not invent percentages or hide the
essential mode segments. The Antigravity compact quota projection follows
the current Gemini pool rule. Typing and composition do not reflow quota
and mode controls. Keep real metrics and richer detail available.

Source: `web/src/ui/workbench/QuotaStrip.tsx`,
`web/src/desktop/useDesktopShellChromeController.ts`,
`web/src/ui/primitives/StatusGlyph.tsx`.

- Verified-by: `test:web/src/ui/primitives/hoverStyles.test.ts::MicroBadge has canonical numeric geometry, optional tooltip, and inheriting LoadingMark ring`
- Verified-by: `test:web/src/desktop/shell/quotaReadings.test.ts::metered balances are not invented percentages and unknown data remains absent`
- Verified-by: `test:web/src/desktop/shell/quotaReadings.test.ts::compact quota names retain only distinctive segments`
- Verified-by: `test:web/src/desktop/shell/quotaReadings.test.ts::Antigravity quota readings show only the Gemini pool without a Gemini label`
- Verified-by: `test:web/src/ui/workbench/QuotaStrip.test.ts::compact quota renders short windows but retains the full identity and reset in its tooltip`
- Verified-by: `test:web/src/ui/workbench/QuotaStrip.test.ts::ordinary IME phases never provide a leading status badge`

### req-m2xt83: Interruption and cache-impact confirmation preserve intent

Interrupting or discarding work (Stop, cancel, clear, reload, compact,
discard, destructive delete or close that stops work) must use one explicit
confirmation of the actual target and effects, with cancel/Esc and the
registered confirmation chord; a keyboard activation is not an exemption.
Undo is supplemental, not a substitute. Never let a stale view or
superseded request inherit a confirmation. One visible CloseAction carries
Esc; do not duplicate the Cancel footer or a hint already on a button;
a field-specific Esc remains a distinct claimed hint.

A confirmed session action that waits for a fresh connection or service
acknowledgement stays in its originating confirmation, with inline loading
and the pending verb in the primary action. If no confirmation owns the
wait, use the same compact decision surface, not a stock progress dialog.
Name the unsent request and permit cancellation only before dispatch. After
dispatch no close, backdrop gesture, or confirmation key may cancel or
repeat it. Keep modal status, focus containment/restoration and live phase
announcements; report the settled result through the established action
feedback.

Changes that break a warm Provider cache show the shared cache-impact
confirmation, exact change/reason and observed cache/warm-age facts.
Use signed option metadata and the current Service cache-impact policy;
unknown classification is conservative. Do not invent measured tokens or
prices. A confirmed New Session default is not a live session mutation;
cold-cache cases need no cache-loss confirmation. Offer fork alternative
where the runtime supports it. Outside/backdrop click follows the owned
dismissal path (preserving unsaved data); only the top modal can act.

Source: `web/src/desktop/cacheImpactPolicy.ts`,
`web/src/ui/workbench/CacheImpact.tsx`, `web/src/ui/workbench/Overlay.tsx`.

- Verified-by: `test:web/src/desktop/cacheImpactPolicy.test.ts::only explicit manifest preservation exempts an option; unknown values fail conservatively`
- Verified-by: `test:web/src/desktop/cacheImpactPolicy.test.ts::warm-cache threshold boundaries and uncertain evidence`
- Verified-by: `test:web/src/desktop/cacheImpactPolicy.test.ts::cache facts do not fabricate measured tokens or prices`
- Verified-by: `test:web/src/desktop/cacheImpactPolicy.test.ts::dynamic Service cache-impact policy supports provider, option, model glob, and breaking overrides`
- Verified-by: `test:web/src/desktop/prompt/promptKeys.test.ts::ZQ discard confirmation needs an exact new two-stroke sequence`
- Verified-by: `test:web/src/ui/workbench/Overlay.test.ts::Desktop Overlay always presents a modal status strip and deduplicates header Esc`
- Verified-by: `test:web/src/sessionActionWait.test.ts::only the originating attached confirmation presents the wait; detach hands it to the fallback`
- Verified-by: `test:web/src/sessionActionWait.test.ts::stale unsent cancellation cannot cancel a sent or subsequent request`

### req-e74smp: Work stage Agents grouping is presentation-only

Each work-pane strip reserves Main first; attached forks, background
conversation-bearing tasks, calls and delegations share the Agents roster,
not additional root tabs. Render visible agents inline if there is room;
fold excess into the Agents menu, retaining active/selected work before
old settled history and other tab identities. Individual child pins move
presentation out of the group without duplicating a second active reader
or altering provenance. Keep working/attention/done counts disjoint,
completed history reachable and failed-but-delivered history quiet.
Explicit clear suppresses only the recorded finished projection; renewed
work returns. Session/folder placement changes use the exact sidebar root
and typed commands, not provenance parent guesses.

Source: `web/src/desktop/tiling/agentsModel.ts`,
`web/src/desktop/tiling/DesktopWorkTabStrip.tsx`.

- Verified-by: `test:web/src/desktop/tiling/DesktopCockpitShell.test.ts::Main stays first and outside the fold allocator in every strip width with a child selected`
- Verified-by: `test:web/src/desktop/tiling/inlineAgentTabs.test.ts::inline agent expansion fills free strip width and yields first to other open work tabs`
- Verified-by: `test:web/src/desktop/tiling/inlineAgentTabs.test.ts::Agents badge counts are disjoint, folded-only, and keep failed history separate from human attention`
- Verified-by: `test:web/src/desktop/tiling/stageModel.test.ts::Agents pin is presentation only; the same child is not duplicated as a second active reader`
- Verified-by: `test:web/src/desktop/tiling/agentsModel.test.ts::clear markers suppress observed completed and failed results, never a resumed or revised task`

### req-n5dfb8: Design roles and contrast are semantic, not component-local

All production UI paint uses shared semantic theme tokens. Keep the full
dark/light/system theme contract, independent dark and light selections,
contrast against actual painted surfaces (including tinted accent fill),
and brand assets with their own intended colors. Theme previews are
reversible until selected; switching appearance must not introduce
layout reflow or change semantic state. Text links/accent/keycap
foreground retain the accessible contrast contract (at least 4.5:1
against their intended text surfaces). Use paint-only focus/status
effects and canonical type/spacing/motion rather than a new styling
system; Storybook uses the real providers.

Source: `web/src/ui/themes/`, `web/src/ui/tokens/designTokens.ts`.

- Verified-by: `test:web/src/ui/themes/colorGuard.test.ts::all production UI paint comes from the semantic theme`
- Verified-by: `test:web/src/ui/themes/resolve.test.ts::every registered theme has every token, deterministically, and passes the contrast matrix`
- Verified-by: `test:web/src/ui/themes/resolve.test.ts::accent text is measured on its own composited tint (D-03)`
- Verified-by: `test:web/src/ui/primitives/focusStyles.test.ts::all resting and focused paints keep their geometry and animate only paint`
