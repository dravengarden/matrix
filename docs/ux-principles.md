# Matrix core UX principles

Status: core product contract. Applies to every Matrix surface. Read this
before proposing or changing product interaction. The goal is efficient work:
reduce reach, repeated taps, context switching, waiting, and mistakes while
keeping the work itself visible.

## Efficiency is the deciding criterion

Evaluate a design with concrete tasks: open the next change, mark it reviewed,
find a file, switch a worktree, return to the Agent. Prefer fewer deliberate
actions and a stable location for each recurring action. Visual minimalism
does not justify hiding a frequent operation, and a crowded toolbar does not
justify reducing touch targets. Disclose secondary tools with meaningful
labels, without adding a second navigation hierarchy.

## Mobile: read above, operate below

- Keep frequent navigation, search, filters, context selection and reading
  actions in a persistent bottom workbench, within comfortable thumb reach.
  Do not require a top-of-screen reach or a scroll to recover those controls.
- Let the upper area present the work. A compact, passive file/branch label
  can orient the reader; stacked headings, tabs and toolbar rows cannot consume
  the start of every reading surface. Put expanded metadata in a bottom sheet.
- Group related bottom controls into compact rows. Let short view labels use
  their natural width, with comparison or filter controls beside them. Avoid
  stacked full-width segmented bars, oversized capsules and repeated dividers.
  Reduce decoration and wasted space while preserving comfortable touch targets.
- Use MUI controls for tabs, mode selection and buttons. Review view tabs,
  comparison and bottom navigation keep at least 48 CSS px in both dimensions
  at every font scale.
  Text and glyphs scale with the global font setting; control bounds do not
  shrink with them. Selected fills and button outlines cover the control, so
  its clickable extent remains clear. Verify taps in the padding as well as
  on the icon or label; a bounding-box measurement alone is insufficient.
  Mobile navigation keeps Matrix's rounded, quiet surfaces; MUI semantics do
  not require default rectangular borders or hard separators. Preserve the
  full touch target inside the rounded control, independently of glyph size.
- A composed search field has one focus boundary. Do not layer a container
  outline over an outlined input's focused border. In scrolling pickers,
  settings and action sections retain their content height; long lists must
  scroll instead of shrinking a section until its controls overlap other rows.
  Offer navigation back to a default only when the current context differs.
- Empty readers should use the available height for a balanced
  overview: explain the current scope, show known status and recent activity,
  and offer useful next actions when the workbench does not already provide
  them. Avoid duplicate file/history buttons beside persistent navigation.
  Do not use fixed top padding or invent facts
  merely to fill space. Move identity into the bottom context summary on Mobile.
- All text follows the global font-size setting, including empty states,
  metadata and navigation labels. Use relative font sizes without fixed-pixel
  minimums. Keep touch-target size independent from text size. Mobile information
  panels use the available width with modest side insets; shrinking text must
  not shrink the panel into a narrow column or waste room needed by long paths.
- Put next/previous, review marks, view selection and search directly in their
  active view. Secondary actions may contain refresh, integrations and settings.
  Useful facts remain visible in the reader's context dock or information rail;
  follow the shared reader-dock contract in `web/AGENTS.md` for cover sheets.
- Put bottom chrome in the layout so the final content row remains reachable.
  Respect all safe-area edges, retain at least 44 CSS px for frequent touch
  targets, and wrap controls rather than clipping them or relying on a
  horizontal swipe at a system-gesture edge. File tabs above the action row may
  scroll; the action row itself must not.
- Preserve reading space in short landscape viewports by sharing horizontal
  space between action groups. Keep next/previous and review marks direct;
  measure the open document as well as the overview. Agent and Review share
  the pager's established bottom navigation baseline rather than independently
  changing its home-indicator spacing.
- Search stays above the software keyboard. Do not automatically focus an
  input merely to open navigation. Preserve the existing viewport/keyboard
  owner instead of adding another viewport tracker for a feature.
- Use paint-only selected states and the existing sheet/drawer primitives.
  Reading, taps and swipes must stay responsive with real code on screen.
  Follow the [mobile compositor contract](mobile-spatial-presentation.md).
- Use the shared theme-aware reader edges for vertical reading surfaces.
  Full-screen content can pass beneath a soft safe-area gradient; local scroll
  regions fade only where more content remains. Short content and boundary
  items remain clear. Keep focused input, sticky actions and nested dialogs
  unobscured, and preserve native editor and image-pan behaviour.

## Desktop: keyboard and available space

Desktop keeps useful actions visible and uses the available pane space. A
phone's overflow menu is not a reason to hide Desktop controls. Reuse native
focus, Vim motions, the command system and visible contextual hints; do not
add a second shortcut grammar. See the
[Desktop efficiency contract](desktop-efficiency-redesign.md) and
[focus/keyboard policy](../web/src/desktop/FOCUS.md). Touch tablets still need
reachable, adequately sized controls even when their screens are wide.

## Dynamic space adaptation and overflow (mandatory)

Every Matrix surface — Desktop panes, split views, resizable sidebars, tab
strips, modals, iPad multitasking columns and narrow phones — MUST adapt
dynamically in **both** directions: making full, legible use of available space
when sparse, and compressing smoothly before overflowing when crowded.
Dynamic space adaptation is a permanent product invariant, never an
afterthought.

1. **Three-regime space utilization (expand with bounds → compress smoothly → overflow)**:
   - **Ample space (bounded natural expansion)**: Never truncate a label while
     unused horizontal space sits empty beside it. Size items (tabs, inline
     chips, document headers) to their natural content width up to an explicit
     aesthetic visual ceiling (for example `320–340` design px for unpinned
     Desktop tabs, `240` for pinned tabs, `220` for inline agent tabs) so full
     titles read cleanly without sprawling awkwardly across wide screens or
     inflating short labels (`Main`, `Code`, `Evals`) with dead padding.
   - **Crowded space (elastic proportional compression)**: As item count grows
     or the container narrows, dynamically shrink items proportionally — taking
     slack from longer items first while protecting the active item's legible
     floor — down to explicit readable minimums (`108` design px inactive /
     `148` active for workspace tabs; `88` / `128` for work tabs) before
     folding anything into overflow.
   - **Tight space (zero overlap, zero crush, explicit overflow)**: Once items
     reach their readable floor, never crush them further, paint them over
     siblings, or leave half-clipped edge items. Any composite flex item
     containing fixed-size children (icons, badges, keycaps, close buttons)
     must enforce a readable `min-width` + `overflow: hidden` with a single
     explicit truncation target — never `min-width: 0` with unclipped overflow.
2. **Explicit overflow mechanism per component class**:
   - **Tab strips & activity rails** (`TabStrip`, `DesktopTabStrip`,
     `DesktopWorkTabStrip`, `Navigator` views): apply the three-regime adaptive
     allocator (`tabStripLayout.ts`) — natural label width up to the visual
     ceiling when sparse, proportional compression down to readable floors as
     tabs multiply, and clean overflow into an automatic `+N` menu (backed by a
     hidden-scrollbar horizontal rail with soft edge fades and active-tab
     scroll-into-view) once the floor is reached.
   - **Operational telemetry strips** (`QuotaStrip`, `RunConfigStrip`): shed
     density smoothly from container width (`full` → `compact` → `minimal` or
     single right-edge ellipsis) so critical signals (tightest/active quota,
     access/model/effort) remain legible and full details stay one click or
     chord away.
   - **Headers & chrome bars** (`ChromeBar`, `PaneHeader`): protect trailing
     primary actions (`flex-shrink: 0`) and isolate the flexible leading region
     (`flex: 1; min-width: 0; overflow: hidden`) so leading content never
     collides with trailing actions.
   - **Multi-pane layouts** (`PaneGroup`): size secondary panes with clamped
     proportional tracks (`clamp(min, %, max)`) so sidebars, prompts and splits
     never starve the primary work surface on 1024–1280 CSS px viewports.
3. **Priority shedding order**: When space shrinks, shed in strict reverse
   order of importance: (1) inactive-item chrome (such as close buttons on
   inactive tabs) and secondary summary tails, (2) secondary accounts or
   optional prose labels (falling back to icon + keycap/tooltip), (3) collapse
   overflowing siblings into an explicit `+N` / picker trigger. Never drop
   active identity, risk/status warnings, primary actions or touch-target
   floors (`≥44px` / `≥48px`).
4. **Container-driven, not viewport-only**: Pane-scoped primitives live inside
   resizable splits, embedded frames and iPad Slide Over / Split View; measure
   and adapt to the component's own container width (`ResizeObserver` /
   container queries) rather than assuming full window width.
5. **Fallback slots when chrome is hidden or zoomed**: When a pane or chrome
   bar hides (`Zoom`, `TopBar off`, `Clean Top`), critical session or account
   state (`RunConfigStrip`, `QuotaStrip`) degrades cleanly into its documented
   fallback slot (StatusLine or Mobile bottom `+` sheet).
6. **Unified scrollbars and pure design surfaces**: Every scrollable pane,
   sidebar, editor, code block, and modal shares one token-derived thin pill
   scrollbar (`buildUnifiedScrollbarStyles` in `web/src/ui/tokens/`). Interactive
   Storybook prototypes must never embed non-production demo switchers, fake
   trigger buttons, or stacked multi-provider showcase strips inside real app
   surfaces; route prototype-only inspection controls exclusively through a
   draggable, translucent, edge-snapping Lab overlay (`PrototypeDevWidget`).
   Instant-apply preferences (such as accent themes) take effect immediately on
   selection without an Apply button.

## State and feedback are part of efficiency

Keep context identity visible. Every action operates on the content the user
is actually reading. Preserve query, comparison, scroll, expanded directories
and review progress through ordinary navigation. Moving controls must not
duplicate their owners, trigger an operation during layout changes, or change
Agent context merely because another worktree is being inspected. Show pending,
failed and confirmed results accurately; never turn an uncertain write into
an apparent success to save a tap.

## Uninterrupted use

The interface never interrupts the work: it always answers input, never shows
a blank screen, never moves content the user is reading, never flickers, and
changes content at a natural pace: short token-timed transitions, neither
abrupt flashes nor sluggish animation.
Network and storage waits are shown progressively, in place, with the shared
loading primitives. See the [uninterrupted UI contract](ui-continuity.md).

## Acceptance

Exercise complete tasks on the rendered product, with its real theme, in
light and dark modes. Check phone widths down to 320 CSS px, short/landscape
viewports, keyboard-open search, long paths, empty/loading/error states and
tight Desktop panes (1024–1280 CSS px windows and multi-pane splits with work
panes narrowed to 320–450 CSS px). Verify zero sibling bounding-box overlaps,
zero unintended horizontal page scroll, automatic overflow controls when tabs
or bars exceed container width, reachable controls, unobscured final rows,
stable context and direct repeat actions. Include screenshots and geometry when
requesting a visual review. Browser emulation verifies layout; physical iOS
keyboard and swipe behaviour requires device evidence and must be reported
separately.
