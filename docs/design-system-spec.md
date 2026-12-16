# Matrix Desktop design system specification

This is the visual-system guide for Desktop Cockpit v4 and its shared UI
primitives. Current normative ownership is in [Desktop layout and controls](../specs/ui/web/desktop-layout-and-controls.md)
and [Desktop keyboard ownership](../specs/ui/web/desktop-cockpit-and-shortcuts.md). It complements
[the design primitive inventory](design-primitives.md),
[the keyboard and focus contract](../web/src/desktop/FOCUS.md) and
[the colour system](design/color-system.md). Efficiency is the goal: keep
useful controls visible, keep their keycaps attached, and make state legible
without crowding out the work.

The source of truth for geometry and typography is
[`web/src/ui/tokens/designTokens.ts`](../web/src/ui/tokens/designTokens.ts).
Use the tokens and existing primitives, not another scale of local constants.
These rules govern new work and the migration of existing surfaces; Mobile
retains its own touch ergonomics and
[swipe compositor contract](mobile-spatial-presentation.md).

## 1. Typography and one sizing unit

Every Desktop chrome length (height, glyph, padding, gap, keycap, status dot)
is authored in design px **at the default font scale**. `UI_DEFAULT_ROOT_PX`
is 10.4 (16 × 65%); `uiSize(designPx)` converts it to a `rem` length.
The global font setting changes the document root font size, so text, glyphs
and their controls grow or shrink together. Do not apply the font-scale
multiplier again to a `rem` length.

`UI_TYPE_STEPS` is the complete text size scale:
9.5 / 10.5 / 11.5 / 12.5 / 13.5 / 15 / 18 / 22 / 28 design px
(`UI_TYPE.xs` through `UI_TYPE.display`). Pick the nearest semantic step rather
than inventing an intermediate size. `uiTypeEm` is for shared reading renderers
that must scale proportionally with their own text context. MUI Desktop
typography and control slots use the same `UI_TYPE` scale.

`UI_TYPOGRAPHY_VARIANTS` exposes the full semantic roles consumed by the
`Text` primitive. Use a role rather than assembling typography on each row.

| Role | Family | Size | Weight (`UI_WEIGHT`) | Line height |
|---|---|---:|---|---|
| `title` | UI | `xl` (15) | heading (680) | 1.3 |
| `section` | UI | `lg` (13.5) | heading (680) | 1.35 |
| `body` | UI | `base` (12.5) | regular (450) | 1.48 |
| `reading` | reading | `xl` (15) | regular | `--cowboy-reading-line-height` (1.6) |
| `caption` | UI | `md` (11.5) | regular | 1.38 |
| `micro` | UI | `sm` (10.5) | medium (540) | 1.25 |
| `mono` | monospace | `md` (11.5) | medium | 1.4 |
| `overline` | UI | `xs` (9.5) | overline (700) | 1.2 |
| `chip` | UI | `sm` (10.5) | strong (620) | 1 |

The UI family is the platform's system sans stack; reading uses
`--cowboy-reading-font`; mono uses the system monospace stack. The heading roles
use their tokenized tight tracking; overline is uppercase with 0.08em tracking.
Native buttons inherit the application font. Keycaps use the shared compact scale;
counts can use tabular numbers. Use `Text truncate` for a constrained
single-line label: it establishes a block box (including the default `span`),
`maxWidth: "100%"`, `minWidth: 0`, hidden overflow and ellipsis. A shrinking
flex parent must also allow its text slot to shrink; do not hide an unrelated
control just to keep a long title on one line.

Borders, hairlines, radii, shadows, viewport margins and user-dragged/measured
layout dimensions remain in CSS px, except compact Desktop control radii
(see §3.3). Keep Mobile's physical hit targets
independent of font scaling (`UI_TOUCH_TARGET`: 44px frequent / 48px primary).

### 1.1 Global High-Density Model Presentation

Desktop model labels are scan-first: strip redundant vendor or generation
prefixes (for example `Gemini 4`, `Claude`, `Codex`, `Antigravity`,
`OpenAI`, `DeepSeek`) wherever Provider identity is already established.
Keep the distinguishing model/variant and effort visible; never collapse
two different choices into an ambiguous label. Always retain the full raw
model ID in the tooltip, and keep the exact ID in the configuration and
selection model.

The Background line is the final item inside the scrollable transcript,
left-aligned with its reading content, without a card or border. Its intrinsic height
is committed once inside the transcript, with a paint-only entrance; following
the bottom never moves the Prompt or interpolates layout height.
It disappears when there is no attention, running work or finish in the last ten minutes. Each content-sized chip is
ordered by priority: oldest Needs-you first (warning tint, bold title and
reason), then running agents/delegates before calls, longest running first,
then the most recent finish, then muted completed/failed/acknowledged totals.
Only attention is tinted; ordinary failure uses a red glyph and is never
promoted. Titles truncate at 30ch; elapsed and age use compact d/h/m.
Model, reasoning, Machine and activity belong to tooltips and Agents.

Wrap to the measured container width, with a three-line Desktop and two-line
Mobile cap. Reserve space for the pinned Desktop ␣G keycap. Overflow folds
the remaining priority suffix into +N, including the hidden running count.
On Mobile, use frequent touch targets and open the Tasks sheet.

Attention follows the existing actor classification and account acknowledgement
store: approval/questions cannot be acknowledged; human-only blockers and
undelivered results can. Acknowledged unresolved blockers enter ⚠ tally,
and return on changed state or after 30 minutes. Opening an eligible item
acknowledges it. Desktop ␣G focuses the first item; again (or while hidden)
opens Agents. h/l moves by count, j/k moves visually between lines or to
Prompt/transcript, Enter opens/answers, a/A acknowledge, x confirms Stop,
L locates, Esc returns to Prompt. Only applicable Enter/a keycaps appear
on the focused chip; residual verbs use the Status Bar (§3.2).


## 2. Functional icons and status glyphs

`UI_ICON_STEPS` and `UI_ICON` define the functional glyph scale:

| Name | Design px |
|---|---:|
| `xs` | 11.5 |
| `sm` | 13.5 |
| `md` | 15 |
| `lg` | 18 |
| `xl` | 22 |

Prefer a named token (e.g. `sx={{ fontSize: UI_ICON.md }}`). The helper
`uiIconSize(size)` resolves either a named step or a numeric design-px size to
rem. Parametric glyphs (SVG rings, small status dots) may use a different
design-px number, but the visible CSS dimensions and strokes of a ring
must follow the root scale. SVG coordinates inside a scaled `viewBox` are
geometry, not fixed CSS px.

Desktop MUI defaults in [`theme.ts`](../web/src/theme.ts) are:

- `MuiSvgIcon`: root and `medium` = `UI_ICON.lg`, `small` =
  `UI_ICON.md`, `large` = `UI_ICON.xl`, `inherit` = inherited font size.
- `MuiListItemIcon`: a `uiSize(28)` minimum slot; its SVG glyph uses
  `UI_ICON.md`.
- `MuiIconButton`: child SVG glyphs use `UI_ICON.lg`, retaining the shared
  button hit box, focus and touch behavior. Coarse-pointer theme defaults
  retain their established glyph and target geometry.

Do not set a numeric MUI `fontSize`, a fixed-pixel SVG width/height, or a raw
px icon override. A glyph and its hit target are different things: retain the
Desktop `UI_HIT_TARGET` floor (icon 28, row 32 design px; `uiHitSlop` when the
drawn control is smaller) and the Mobile physical targets.
Use `FirstLineGlyph` for the leading glyph in multiline rows. Lifecycle state
is a `StatusGlyph` with an accessible name and tooltip (animated while
running); use `StatusBadge` for data, not lifecycle words as pills. Sizes on
`LoadingMark`, `StatusDot`, `StatusBadge`, `StatusGlyph` and ring `Progress`
accept the named icon steps or numeric design px.

## 3. Borders, surfaces, corners and motion

Colour comes from Matrix's resolved semantic theme CSS variables. Use
`Surface` and `useUiTokens()` for canvas, subtle, panel, elevated and inset
surfaces, text, semantic tones and shadows. Selected/current state uses the
appropriate whole-shape tint; focus/cursor uses the Unified Luminous Halo
Focus treatment (§3.6) and the quiet focus fill. `UI_BORDER` provides the
base hairline geometry; `UI_FOCUS` and `focusStyles.ts` compose it:

| Token | CSS use |
|---|---|
| `subtle` | `1px solid var(--cb-border-subtle)` (quiet separators and cards) |
| `default` | `1px solid var(--cb-border-default)` (ordinary boundary) |
| `strong` | `1px solid var(--cb-border-strong)` (raised/defined surface) |
| `focus` | `1px solid var(--cb-border-focus)` (whole focused boundary) |
| `focusItem` | `inset 0 0 0 1px var(--cb-border-focusItem)` (raw hairline; use the full item tier for a focus cursor) |
| `dashed` | `1.5px dashed var(--cb-border-focus)` (dashed focus/target boundary) |

Use the tone's own semantic border colour for a status-tinted notice. Never
draw a single-edge accent stripe to indicate selected, focused, warning,
running, failed or queued state, including a top stripe on a rounded card.
Use a whole-shape tint and hairline or a glyph instead. Timeline connectors
that represent structure are not state stripes.

### 3.1 Zero-Reflow Transient Surface contract

Transient and conditional UI elements — reconnecting/offline notices, update
banners, account recovery strips, cross-session attention banners (both line and
expanded Peek forms), and the conversation reader's Follow/Paused pill — must
cause **zero layout shift (0 px vertical or horizontal reflow)** across the
Sidebar, Prompt composer, and Work Stage when they mount, update, or unmount:

- **Mild transient state** (brief reconnects, pending updates) occupies an
  **existing fixed-size slot** in place (for example, the bottom status bar's
  `● LIVE` sync segment morphing in place to `○ Reconnecting… · Retry [•.]`, or
  a semantic dot indicator on the top-bar Settings button).
- **Rich or persistent transient state** (persistent offline/fenced state,
  cross-session `DesktopAttentionBanner` / Peek card, `DesktopUpdateBanner`,
  `DesktopAccountRecoveryStrip`, reader `FollowBar`) renders in an **out-of-flow
  floating overlay** (`position: absolute` over the stage or reader viewport)
  using semantic tokens (`surface.elevated`, `border.subtle`/`border.strong`,
  `shadow.overlay`, `UI_RADIUS.control` or `UI_RADIUS.panel`) and `ChromeAction`
  / `Action` controls — never raw unstyled MUI `outlined` buttons or normal-flow
  banners injected above the Prompt editor or transcript.

### 3.2 Single-Home Shortcut Hint contract (Control-First, Status-Bar-Residual)

Desktop shortcut discoverability follows a single-home ownership rule so the
bottom Status Bar stays calm and never repeats chrome that is already labeled
on screen:

- **Control-First**: Whenever an action has a visible interactive control where
  a keycap fits cleanly (`ChromeAction`, `PromptChip`, work-stage tabs,
  floating `PaneControlDock` actions), render the keycap directly on that
  control.
- **Zero Status-Bar Duplication**: Any shortcut already shown as a keycap on a
  visible control (`V` History/Explore, `F` Stay/Follow, `G` Latest, `⌘⏎` Send,
  `⌘S` Draft, `⌥⏎` Delivery, `␣UE` Rich/Raw Source, `⌘.` Stop, `⌘⇧L` Clear,
  `␣TU` Usage, `␣A` Answer, Prompt companion toggles, top-bar action buttons)
  must **not** be repeated in `DesktopStatusLine`.
- **Status-Bar-Residual (Lowest Width Priority)**: Show a shortcut in the
  Status Bar's center slot **only** when the action has no host component or
  when placing a button/keycap on the surface is unsuitable (pure keyboard
  motions, Vim/modal verbs, resize-mode bindings, list-row verbs without inline
  buttons). The center residual hint slot yields width first (`flex: 1 1 0`,
  `min-width: 0`) so it never squeezes or folds `QuotaStrip`, `Answer`,
  `● LIVE`, or `[⌨ ␣]`.

`UI_RADIUS` is restrained physical geometry: flush 0, tail 3, inset 4,
control 6, panel 8, bubble/island 10, sheet/actionSheet 12 CSS px. Use inset for
small nested elements, control for fields/buttons/cards, panel for popovers
and raised panels, and bubble for messages. Preserve the shared
Desktop surface/inset distinction for selectable rows. `pill` (999px) is only
for tiny circular marks and thin progress tracks, not arbitrary cards,
buttons, text placeholders or large rounded panels. Avoid oversized radii,
double outlines and redundant elevation.

Use `UI_SPACE` (2, 4, 8, 12, 16, 24, 32 design px) with `uiSize`, or
`Stack` gaps. Use the shared `UI_MOTION` timings for controls and sheets;
which duration applies to content updates (streaming, arrivals, reorders,
counters) is set by the natural-pace rule of the
[uninterrupted UI contract](ui-continuity.md).
Motion must not change measured chrome geometry; respect reduced motion,
keep Mobile swipe surfaces cheap to composite and never add a second
decorative animation to the same signal.

### 3.3 Scaled Control Radius & Crisp Disabled Primary Action

Scale compact Desktop chips, search fields and other small control corner
radii with `uiSize` so they stay proportional to their text, icons and hit
boxes as font scale changes. Panel, sheet and viewport geometry retain their
physical radius tokens. Disabled primary actions keep the same geometry as
enabled actions, using crisp neutral surface/border and muted text/icon
tokens at full opacity, not a faded solid-accent button. The disabled state
must remain recognizably unavailable without looking blurred or moving the
workbench.

### 3.4 Unified Input-with-Options Chrome

Desktop filterable option surfaces use the workbench's
`InputPickerSearchBar`, `inputPickerRowSx` and `InputPickerFooter`:

- A compact search bar (32 design-px minimum height), subtle surface and
  1px hairline, scaled 5 design-px corner radius, a leading search glyph at
  `UI_ICON.xs`, and the control focus halo/panel surface when the field owns focus.
- Compact rows use the same scaled radius. The keyboard cursor uses
  `accent.softBg` and the luminous item tier; hover stays
  crisp and neither state shifts neighboring rows. A selected-only option
  uses a soft selected fill without the cursor perimeter. Keep actual
  selection/checked state distinct from the cursor in multi-select trees.
- A compact hairline footer uses `Keycap size="xs"` and muted `UI_TYPE.xs`
  labels for the local Control motions and select/close verbs. Hints wrap
  rather than clip and describe only wired actions; a key already on a
  visible control is not repeated.

Follow the [Input-with-Options keyboard contract](../web/src/desktop/FOCUS.md#input-with-options-navigation-ctrlhjkl)
without changing Mobile search, keyboard or touch geometry. Every Desktop
option popup, including MUI Select, Menu, MenuList and Autocomplete, uses
the [shared Vim list grammar](../web/src/desktop/FOCUS.md#vim-list-grammar):
non-text lists take `hjkl`, ends and page motions, while focused searches
take Control motions and keep plain input. The popup's cursor is distinct
from selected values and remains in its own focus layer, including inside
an exclusive modal. Use the Desktop popup dispatcher rather than a new
per-field key handler. Native OS selects are touch-only.

### 3.4.1 Inline title edits

A one-field identity edit is not a Desktop modal. Sessions, folders, Draft
rows and named work tabs use the same inline rename transaction: replace the
title text with a native single-line field of identical font, weight, baseline
and reserved dimensions. Paint a clip-safe 1 CSS px focus perimeter from
`border.focus`; no floating label, large inset, redundant helper or row
reflow. Enter Insert with the full title selected. The row's ContextDock
advertises Save (`↵`) and Cancel (`Esc`); the field owns text and IME keys.
Return saves, Escape restores, blur saves valid changed text, and empty or
unchanged input restores without a write. An unavailable trigger reveals the
sidebar item before falling back to a compact anchored field.

Show the optimistic title and a quiet pending cue until its mutation receipt.
On definite refusal, revert the label and retain the authored text in a retry
notice; never conflate uncertain delivery and rejection. Touch uses the same
transaction in a keyboard-safe bottom sheet: cockpit field style, accessible
unfloated name, sentence-case Save/Cancel shared actions at least 44 CSS px
high, and Return/Done to save. Do not duplicate a title editor per entity.

### 3.5 N-layer Focus & Shortcut Stack

Desktop focus is an **ordered, arbitrarily nested** stack of workspace,
modal, popup and leader scopes. The top layer owns commands and live
keycaps; all covered scopes, including their global chords, dim to
`inactive`. An armed leader's reachable slots on the immediately underlying
surface are the leader's own bindings, not a second live scope. A fresh
unconsumed `Esc` dismisses only the top transient layer (or its innermost
editing mode), revealing the previous layer and its retained cursor.
Use the shared focus-layer registry, gate and key claims rather than a
component-local "is modal open" boolean.

The persistent Status Bar always paints above backdrop and popup surfaces,
including in Zen while a layer is active. Its mode, label and hints project
the top entry only, e.g. `POPUP · NEW WORK TAB`. It never advertises a covered
layer's commands.

### 3.6 Unified Luminous Halo Focus — Focus vs Selected Visual Law

Desktop focus has one paint vocabulary, implemented by
`web/src/ui/primitives/focusStyles.ts` and exported from the UI barrel.
Every tier combines a crisp, opaque 1 CSS px accent hairline, a tight
translucent outline cushion and a whisper-soft optical bloom. The theme
resolver calibrates `accent.focusHalo` to 18% of the palette accent in
Light and 28% in Dark across all themes. The opaque `border.focus` and
`border.focusItem` edges carry the ≥3:1 contrast requirement; the bloom
is supplementary and must not substitute for the hairline.

| Tier / helper | Geometry (physical CSS px) |
|---|---|
| Surface — `uiFocusSurfaceBoxShadow` / `uiFocusSurfaceSx` | Reserved 1px `border.focus`; outer 2.5px cushion at 20% of the edge, 12px blur / 1px spread halo. Compose with `shadow.overlay` for menus, popups, Leader and modals. |
| Region — `uiFocusRegionBoxShadow` / `uiFocusRegionSx` | Reserved 1px `border.focus`; **inset** 1.5px cushion at 22%, inset 10px blur. On docked panes, a non-scrolling, pointer-inert `::after` frame encloses the actual focused region (or its single-region pane). The modal mini-cockpit uses the same inward treatment. |
| Item — `uiFocusItemBoxShadow(clipSafe?)` / `uiFocusItemSx` | Inset 1px `border.focusItem` hairline; outer 2px cushion at 18% and 8px blur in padded cards/menus. For flush/overflowed rows, use `clipSafe: true`: inset 2.5px cushion and inset 8px blur. Pad outer-halo scrollers inside the scrollport, not outside it. |
| Control — `uiFocusControlBoxShadow` / `uiFocusControlChromeSx` | 1px `border.focus` ring, 3px cushion at 18%, 8px blur. For packed tabs, rails or strips where the outer shadow would clip, choose the inset variant. Use native `:focus-visible` or MUI's focus-visible class, not selected/open state. |

All four tiers are paint-only. Keep border width, padding, margin and
geometry stable between states. Animate `border-color` and `box-shadow`
with `UI_MOTION.fast`; shared helpers supply a system Highlight outline
or border under `forced-colors: active`, where shadows disappear.

- Keyboard focus (the `j/k` or arrow cursor): the luminous item tier plus
  `accent.softBg`.
- Selected/current only: soft selected tint, `1px solid transparent` (or
  no painted inset ring). A check or current badge names selection, not
  keyboard ownership. Active shortcut keycaps describe live bindings;
  they are not focused controls and do not draw the halo.
- Active Vim Normal block: solid `accent.solid` and `accent.onSolid`
  glyph, only when its editor actually owns focus and no overlay is active.
  An unfocused/covered CM6 block is a neutral ghost, using
  `color-mix(in oklch, text.muted 22%, transparent)` fill and a 1px outline
  at 52% of `text.muted`, opacity 1. Its duplicate glyph is transparent
  so the original character remains crisp. Native field `::selection`
  retains the actual glyph with the same neutral tint (it has no outline
  support). Insert's native caret is not part of this treatment.

### 3.7 Popup vs Modal Separation

**Popup**: no scrim, no backdrop blur. The same visual plane is framed with
`surface.panel`, the luminous surface tier (§3.6), `UI_RADIUS.panel`
(8px) and `shadow.overlay`. Only the live popup paints the focus perimeter. Popup
triggers use framed chrome and a dropdown caret; show a shortcut only if
it opens that popup. Anchored menus dynamically measure available vertical
space, reserve at least 36 CSS px for the Status Bar (or its actual height
if greater) **plus** a viewport margin, cap height at
`min(availablePx, 62dvh)`, and flip above/below the anchor as needed. The
heading stays visible; the rows scroll inside with `ScrollEdges` and the
keyboard cursor is scrolled into view. The which-key Leader is the fixed
bottom-right form of this same popup, with single-line header and compact
XS keycaps. MUI Menu/Popover click-away hosts remain clear.

**Modal**: a centered isolation layer, not a popup with more padding.
Use the theme's semantic `surface.scrim` and physical
`surface.backdropBlur` effect (`--cowboy-surface-backdrop-blur`). Every
built-in light theme has an airy, cool-tinted translucent scrim and every
dark theme a deep atmospheric scrim, both with 4px blur. The effect is
defined separately from the colour contrast vocabulary and supplied through
the active theme's CSS variables. Desktop MUI Dialog and inline modal hosts
consume the same scrim/filter and surface focus tier; popups never use
the scrim/filter. Mobile retains its existing
backdrop, touch and swipe behaviour.

**Confirmed session actions:** Trash, live-session permanent deletion and
Clear retain their decision surface while waiting for a connection or the
Controller's acknowledgement. The primary action shows the pending verb and
the shared inline `LoadingMark` (no separate spinner card), and a polite
status names whether the request has been sent. Before dispatch, the header
CloseAction (Esc) or Mobile Cancel rejects only the unsent request; after
dispatch those controls are disabled, as are all re-confirmation paths.
Direct actions use the same compact Desktop Overlay/ModalLayer and Mobile
ConfirmSheet. Keep the Desktop modal status strip and ordinary focus
restoration on settlement.

### 3.8 Unified Tooltips — Layer T (ephemeral, never a focus plane)

Every hover hint uses the same elevated material as the rest of v4:
`surface.elevated`, `text.primary`, a crisp **1px**
`border.default` perimeter and `shadow.overlay`. It is intentionally not
a focused popup: no halo, backdrop, focus trap or selected-state tint.
The compact default uses `uiSize(6)` corners, `uiSize(4)` × `uiSize(8)`
padding, `UI_TYPE.xs` at 1.35 line height and a `uiSize(280)` maximum
width. A rich card uses `uiSize(8)` corners, `uiSize(340)` maximum width
and zero outer padding — its sections own their padding. Do not inherit
MUI's general shape radius or use a different palette in dark mode.
All shortcut labels use the v4 `Keycap` (semantic keycap background, border,
foreground, scaled 4px radius and mono family).

**Layer T** is a read-only, out-of-flow, non-focusable surface. It never
reserves or pushes a focus layer, claims a key, moves native focus, dims
the workspace keycaps or supplies Status Bar hints. It paints just above
the current plane and below the persistent Status Bar. MUI Popper flips
and prevents overflow against the viewport, with 8px top/side margins and
at least 36 CSS px at the bottom (or the actual scaled Status Bar height
plus 8px, if greater). Width and height are bounded by the same viewport.

- `HintTooltip` preserves the existing `title`, `shortcut`, `detail`
  and `suppressed` interface. Use `widget` and `density="card"` for
  structured information. The default is non-interactive and
  pointer-transparent. Real hover only; never re-enable synthetic touch
  hover, focus or long-press on Mobile.
- An opted-in `interactive` card may be hovered and has a short leave grace
  to cross the gap from its anchor. It remains read-only and ephemeral:
  interactions (including those inside the card) dismiss it. Put commands,
  selectable/scrollable long-form details, fields and decisions in actual
  popups or modals instead.

#### Information-gain gate: no gain, no tooltip

A hint must expose information not already legible at rest: hidden/truncated
identity, an action's meaning or actual key binding, an exact metric
breakdown, a full raw ID, route/workspace, or a diagnostic reason. Four
anti-spam prohibitions:

1. **No name-only echoes.** Do not attach an identity hint to a completely
   visible, unbound quiet folder with no additional facts. A bound
   project/location, real activity or an actually truncated title qualifies.
2. **No isolated value echoes.** A bubble repeating just a printed account
   name (`Husky`), model nickname, machine or count is not a useful hint.
   The Sidebar Line 2 Account / Machine / Model cluster contributes to
   the row's one fused `EntityTooltipWidget` (standalone when actions are
   unavailable): full account and Provider, runtime → execution
   Machine route, workspace path, and the exact raw model ID.
3. **No nested or duplicate hints.** A cluster's owner supplies the sole
   tooltip; sub-badges must set `tooltip={false}`. Suppress a native title
   when Layer T owns an action's hint. Keep individual accessible names.
4. **No decorative hint spam.** Do not repeat a visible label/keycap without
   a new explanation, action-specific binding, availability reason or
   diagnostic. Do not show hints on disabled/empty content just to fill a
   hover slot. Keep expensive detail views in their dedicated inspectors.

#### Anti-tooltip-storm protocol (U22)

Every Layer T hint participates in the same viewport-level coordinator
(`ui/primitives/layerT/tooltipStorm.ts`, re-exported by the tooltip layer), with five mandatory mechanisms:

1. **Aggregate triggers; zero nested tooltips.** Agents, linked-session
   folds, folder activity and the Sidebar Line 2 metadata use exactly one
   aggregate card per control/cluster. Numeric sub-badges are inert.
2. **Scoped delay groups.** Declare `tooltipGroup="toolbar" | "list" |
   "diagnostic"` when the anchor's role is not implicit. The groups own
   timing, not MUI's global hysteresis or legacy per-call delay overrides:

   | Group | Initial enter | Fast handoff |
   |---|---:|---|
   | Toolbar | 450ms | 140ms only from a different, visible toolbar hint exited within 250ms |
   | List (rows, tabs, folders; ordinary card default) | 550ms | None; full delay on every item |
   | Diagnostic | 320ms | None; cannot warm any other group |

   Compact controls outside lists default to Toolbar. An aggregate toolbar
   card explicitly opts into Toolbar. Visiting another group breaks toolbar
   warmth.
3. **Pointer-rest gate.** A pending hover also requires a 60ms quiet window
   with less than 6 CSS px of accumulated pointer displacement. A fast
   sweep through rows or along a long control cannot open a tooltip merely
   because it passed the nominal dwell delay. No movement samples (including
   synthetic enter-only events) do not constitute a sweep.
4. **Global singleton.** Only one pending/visible Layer T intent exists;
   a new admitted anchor cancels its predecessor (including a visible
   card immediately). Leaving cancels pending intent. No focus-plane
   registration, key claim, independent per-row timer or portal stacking.
5. **400ms post-interaction cooldown.** Captured scroll, wheel, keydown,
   pointerdown, drag, typing/composition, blur and any focus-layer stack membership/order transition
   immediately invalidate pending/visible hints and toolbar warmth.
   Suppress new hover entries for 400ms from the most recent interaction.
   A fresh entry after cooldown is required; no delayed resurrection under
   a stationary cursor. A title/hint patch alone is not a plane transition.
   A single shared observer records interaction even between hints; it
   never consumes the event and is released when no eligible anchors remain.

**Widget architecture.** Compose pure, props-only content under
[`ui/tooltip/`](../web/src/ui/tooltip/index.ts), not custom tooltip
bubbles. `TooltipCard`, `TooltipHeader`, `TooltipSection`,
`TooltipMetaRow`, `TooltipKvList`, `TooltipMeter`, `TooltipCodeBlock`
and `TooltipFooter` own the common grid, hairline section dividers,
semantic tones, tabular readouts, code preview and compact hints. Choose
one of the five standard widgets:

| Widget | Use |
|---|---|
| `ActionTooltipWidget` | Action, keycap, optional detail and availability reason |
| `EntityTooltipWidget` | Full folder/session/tab identity, project/route/model/account metadata and relation counts |
| `MetricTooltipWidget` | Primary numeric readout, semantic meters, reset times and exact breakdown |
| `StatusDiagnosticWidget` | Status, reason, node/timing and optional clamped diagnostic snippet |
| `ShortcutGroupWidget` | Aligned action/keycap table and scope hint |

The widget and primitive barrel stays independent of the app stores, HTTP
or provider calls. Domain views project live metadata into props; do not
hydrate a session or fetch a metric on hover. The lower Workbench quota
strip accepts a typed presentation slot, wired to the metric widget by the
Desktop product theme, keeping the dependency direction intact. Rich
cards are lazily mounted inside the tooltip portal; neither card size nor
its presence can change row/strip measurements or Mobile hit targets.

#### Layer T-Action: ContextDock and unified dock–tooltip fusion (U27)

Use `ContextDock` for transient, item-scoped actions on dense Desktop rows.
The item remains the keyboard target; the dock never becomes a new focus
plane, traps focus, changes Status Bar ownership, or registers a second
command. Its real, labelled buttons invoke the same row-owned actions as
the advertised shortcuts. Do not reserve action width in a title, cover
its text or add layout height for a hover/cursor affordance.

- **Geometry:** Portal to the viewport, outside the host's bounding
  rectangle. The compact action band is `uiSize(24)` high, with
  `UI_RADIUS.control` (6 scaled px) corners, opaque `surface.elevated`,
  a physical `border.default` hairline and `shadow.overlay`. Keycaps and
  glyphs use the standard scaled steps. A focused item may echo the
  luminous focus border/halo; it is never independently focused. A
  5 CSS-px invisible safe bridge connects the host and dock.
- **Four edges:** `bottom-end`, `top-end`, `right-start`, `left-start`,
  `bottom-start`, `top-start`. Exterior docks such as sidebar inline rename
  use `right-start` (`boundaryAxis="vertical"`), clipped vertically to their
  scrollport while opening into the right margin. Transcript messages and
  tool rows use `top-end`, inside the reader viewport clear of permanent
  controls. Try the opposite edge, then the perpendicular pair when the
  preferred footprint does not fit. Clamp only parallel to an edge, never
  along the attached axis back over content. Keep the Layer T
  viewport/status clearances. If a rich dock has no exterior fit, retain
  the compact actions; if even those have no fit, do not cover the row:
  its keyboard/persistent pane commands still work.
- **Keyboard-pure:** explicit row focus acquires one immediate action
  dock, even during hover cooldown, with no information card or entrance
  animation. A `j/k` cursor handoff switches the owning item without a
  fade/exit cycle. Item-scoped keys are available/active only on the
  actual focused item in its live region; hover-only and disabled keys
  are visibly inactive.
- **Hover-fused:** a fresh pointer entry opens the slim dock after an
  80ms rested dwell; its 90ms entrance is paint-only. At the full 550ms
  list dwell from entry, with the same 60ms/<6px pointer-rest gate, unfold
  useful rich information inside that **same** surface: action band
  above, information below a single hairline. No second portal, frame
  or shadow. Do not unfold while the pointer is already targeting an
  action; a fresh row dwell can resume the inspection. A no-gain folder
  identity is not echoed. A host's existing title, status and metadata
  hints yield to this one aggregate (retain the read-only fallback at
  times when the dock is unavailable).
- **No nested action tooltip:** a hovered action swaps a short,
  single-line caption (e.g. `Rename · R`) at the bottom of the same dock.
  Use no native titles or child Poppers. A reserved, invisible caption
  footprint keeps a top/side-anchored button from moving under the
  pointer, and the bridge covers the reserved gap. The caption is not
  another action or a second hover timer.
- **Anti-storm:** the staged dock participates in the same
  `tooltipStorm.ts` singleton and 400ms hover cooldown. Wheel/scroll,
  drag, typing/IME, outside pointerdown, blur and opening a modal/popover
  immediately discard the intent and any pending fusion. A focused
  keyboard motion's own reveal scroll may reposition its pure dock;
  a pointer press on a dock button survives until its click (a drag
  still dismisses). Hover does not resurrect during cooldown. The shared
  capture observer and a weak registry keep idle rows marker-only, with
  no per-row timer, listener, geometry read or resize observer.

**Sessions card exception (joined Peek).** The dense sidebar's session and
folder cursor no longer opens an exterior compact dock. Reserve one small
`gh` slot at the right of session Line 2 (trailing slot on single-line rows).
Only the keyboard cursor and at most one rested-hover row reveal the real
button, muted with a down chevron until explicitly expanded. Hover never
expands the card, regardless of dwell or sticky preference. On `gh` or a
toggle click, the cursor's row extends to contain rich details first and
the real action strip as its footer (no duplicated shortcut table). Attached children retain
their stable Detach/More controls and join their details; at narrow widths
reserve a second line for the Peek hint instead of squeezing child identity.
The cursor's sticky toggle lights and the chevron points up. Sticky Peek
follows keyboard cursor motion only. Clicking a different row's hover
toggle transfers the cursor and card to that row without closing Peek.

Use the shared four-edge bounds and a zero attachment gap: a joined card
matches the entire row width, extends below or flips above, and never
side-slides away from its real header. A fixed portal paints one inset
perimeter over the union and an opaque extension matching the header's
token-based material. Suppress the original header perimeter and round only
the outer corners. There is no shadow seam, title occlusion, list reflow or
additional focus plane. Retain the joined footer alone when the full details
cannot fit either vertical edge. Keep all idle row containment; only
expanded content measures and observes geometry. The `gh` hint uses the
same 80ms rested hover admission; the explicit cursor-owned card does not
participate in hover handoff or dwell expansion. Transparent details do not
take pointer events (except full-path copy), and crossing that paint must not
admit another row's hover before reaching a footer command. The footer
caption is reserved and action-specific. Its visible keys replace the
same row's residual Status Bar hints; collapsed row verbs stay available.
Order, Move, drag and exclusive layers suppress the card, inline rename
retains its own Save/Cancel dock, and the sticky preference is not changed
by these temporary owners.

The Sidebar's Line 2 starts flush at the row's own left inset (no
status-column padding). Account, route and compact model remain legible;
`gemini-pro-orchestrator[-variant]` becomes `orch[-variant]` in that
badge only. The session details card has a single status heading, a
Provider + account value and one dense Run value (raw model ID, actual
effort if reported, route), retaining unavailable binding diagnostics.
Source and execution paths are single-line monospace values with a
middle ellipsis and a full accessible name; click-to-copy is the one
interactive exception inside the info zone. Use the shared two-column
grid, tabular numerals and semantic tokens, bounded to the joined row width
(standalone tooltips retain their width cap). One Links value combines non-zero total/running/
worker/fork counts, with non-zero attention in warning tone. The linked
parent's chevron displays its `za` slot in place when it has the cursor:
`l`/`zo` open, `h`/`zc` close, `za` toggles that row's fold.
`za` on rows without linked children still runs the general fold button;
`zM`/`zR` retain the all-folder actions. `Enter` opens the session.

### 3.9 Hover interaction principles — four tiers (U22)

The normative paint hierarchy is **Rest < Hover < Selected < Keyboard Focus
Ring < Active/Pressed**. Selection keeps its semantic tint on hover; focus
and press remain independently distinguishable. Hover is never keyboard
focus: it must not paint `border.focusItem`, introduce an edge stripe or
replace the selected accent with grey. Change paint only, never border width,
padding, measured slots, row height, or the available title width. Allocate
a transparent hairline/close-action slot in the resting geometry when needed.

Use the four pure helpers in
[`hoverStyles.ts`](../web/src/ui/primitives/hoverStyles.ts) (exported by
`ui/index.ts`). All use theme tokens, `UI_MOTION.instant`,
`@media (hover: hover)` and `&:hover:not(:disabled)`. For wrapper elements
whose native button is disabled, also omit the hover rule. Touch targets,
gesture geometry and focus-ring ownership stay unchanged.

| Tier | Where | Hover paint |
|---|---|---|
| `uiHoverControl(tokens, tone)` | Framed `Action` / `ChromeAction`, dropdown triggers | `surface.hover`, `border.strong`, `text.primary`; solid primary uses `accent.solidHover`; danger uses its error tint and border |
| `uiHoverGhost(tokens)` | Inline × / row actions, chevrons, unframed pane actions | Transparent → `surface.hover`, `text.primary`, no new frame |
| `uiHoverRow(tokens, selected)` | Rows, menus, tabs | Unselected → `surface.hover`; selected uses `element.selectedHover`, the subtly stronger selected/accent tint |
| `uiHoverBadge(tokens, { clickable })` | Aggregate numeric/data cluster | Clickable: whole cluster tint and existing hairline highlight, pointer cursor. Inspectable-only: subtle hover fill, default cursor and no implied click |

No per-component MUI `action.selected` or panel-fill substitute for hover.
A selected/open control likewise retains its accent tint.

## 4. Canonical loading patterns

When and how long each loading state appears (delay, caption, retry, minimum
display time, no blank frames) is governed by the
[uninterrupted UI contract](ui-continuity.md).

Use [`web/src/ui/primitives/Loading.tsx`](../web/src/ui/primitives/Loading.tsx)
and `LoadingMark` from the shared primitives rather than custom spinners,
arbitrary MUI skeleton dimensions or animated card edges.

| Primitive | Contract |
|---|---|
| `LoadingMark` | Compact indeterminate glyph. Standalone has an accessible status name; use `decorative` when a surrounding status supplies the name. Root-relative diameter and stroke; still under reduced motion. |
| `LoadingLine` | `label` as secondary caption with the loading mark; optional named/numeric `size`, `tone` and `action` slot. `paused` omits active motion; the label and action still render. |
| `LoadingSweepBar` | 3 design-px indeterminate preparation track with info-solid sweep and pill corners; no misleading percent. Reduced motion or `paused` keeps a static visible indication. Omit its accessible `label` when another visible prep status describes it. |
| `SkeletonLine` | Text placeholder, inset corners, height 11 design px by default (`sm` 9 / `md` 11 / `lg` 14). |
| `SkeletonBlock` | Rectangular placeholder or bubble, root-relative `height` (design px), control radius by default (override with a named `UI_RADIUS` key), neutral or accent `tone`. |
| `SkeletonConversation` | Inert assistant lines aligned left and user bubbles aligned right, flexible width in the caller's reading column. Optional `compact` density, `fadeEdge="top" | "bottom"`, `paused`, and caller-supplied placeholder turn widths. A top fade anchors the shapes at the lower edge. |

Skeleton widths may be numeric design px or relative CSS lengths (typically
percentages). MUI Skeleton defaults use the inset radius except for circular
variants, and a semantic subtle surface tint. Shared shapes use wave animation
only while active, respect `prefers-reduced-motion: reduce` and are hidden from
assistive technology. The caller supplies the single accessible loading
status/busy region. No fake chat messages or interactive placeholders.
Use the determinate `Progress` bar/ring when real progress exists;
don't use a percentage for work with unknown duration.

### 4.1 Unified numeric status & loading badges (U21)

Use `MicroBadge` for compact aggregate numeric status and structural counts.
One geometry: height `uiSize(16)`, radius `uiSize(4)` (not a full pill or
an unscaled radius), horizontal padding `uiSize(4)`, gap `uiSize(3)`,
`UI_FONT_FAMILY.mono`, tabular numerals, `UI_TYPE.xs`, weight 620, line-height
1. Inner functional glyphs are `uiSize(10.5)`. Reuse the shared
`LoadingMark` ring/stroke; within any `MicroBadge` it inherits
`currentColor` from the badge, irrespective of the mark's standalone tone.

| State | Tone | Glyph / number |
|---|---|---|
| Running / loading | `accent` | `LoadingMark` + **active running count only**, e.g. `[◌ 3]` |
| Attention / blocking | `warning` | Attention glyph + actual count, e.g. `[! 5]` |
| Ready / live idle | `success` | Solid foreground dot of `uiSize(6)` + count, e.g. `[● 1]` |
| Structural / historical total | `neutral` | Relation marker `↳` / `⑂`, plain count or `+N`, e.g. `[↳ 72]` / `[+56]` |

Never pair a running spinner with a structural or historical total. Never
tint a structural worker/fork count blue or amber just because some children
are active. A folded Agent trigger counts attention/failed and running
separately and shows remaining completed history as neutral `+N` (plain N
when idle); already-inline/pinned agents are not folded counts. A linked
session fold shows running and attention separately from the worker and fork
totals. Folder activity is working-first (running, attention, ready).
Zero count categories are omitted; the aggregate metric card includes the
exact counts/total, including zeros and the idle/dormant remainder. Individual
healthy session rows still use their one lifecycle glyph rather than a
redundant Ready pill.

`MicroBadge` defaults to `tooltip={true}` for independent facts. Desktop
row composition injects the Layer T presentation slot without introducing
an upward dependency from the badge primitive. An aggregate container sets every inner badge's `tooltip={false}` and owns one
`MetricTooltipWidget` (`toolbar` for Agents, `list` for child folds and
folder activity), with the actual action shortcut when applicable. See
§3.8 for Layer T's information-gain and anti-storm rules.

### Transcript tool rows — compact argument lane

A collapsed tool row is a projection, not a replacement for the inspector.
Preserve ordinary argument text after whitespace normalization: no fixed
100-character (or similar width-independent) display ellipsis. Bound pathological
fields at 2,000 characters and keep parsing bounded; only CSS or the bounded
shell preview decides what fits the current pane. The inspector and copy
surfaces keep their original payloads. Matrix read programs summarize
literal SDK call names, primary literal context and repeated call occurrences
without executing the program; an unrecognized program shows collapsed code.
Execute actions and help topics belong to the arguments, not the tool title.
Search queries precede abbreviated session IDs so distinguishing terms survive
a narrow pane; Mobile may omit the generic `control.apply` wrapper when its
named operation and identifying arguments are present.

The UI title uses `UI_TYPE.sm` / medium weight in primary ink, with a mono
argument at the same optical size (0.92em of that title step) in secondary ink.
Use one baseline-aligned, flexible text lane. Arguments take all the width
remaining before the result, fixed status and disclosure slots. At narrow
Desktop widths the result yields, not the argument lane. Mobile uses a single
argument line beside the icon and a trailing status, at least 44px of touch
height; drop redundant native tool titles, and keep only a short inline label
when the kind glyph cannot identify the tool. Adverse diagnostics retain their
own visible line and semantic tint/perimeter.

Within the existing transcript tool run, two or more adjacent calls of the
same tool identity share one heading with the count and aggregate outcome.
Compatibility MCP aliases share an identity; another tool or a non-tool item
ends the group. Display elapsed execution time only when it is evidenced by
all the calls (unmeasured MCP calls do not invent a duration). Desktop shares
the first child's existing text lane with the heading to retain T9 density;
Mobile gives the heading a quiet caption line (`xs`, secondary ink: name,
`N calls`, and only the adverse/running counts and evidenced time; a clean
"all ok" is omitted because every row shows its status) so the child's
arguments remain visible. A hairline rail threads from the caption's glyph
through each child's status dot and ends at the last child. Other child lines
omit the repetitive name, using the status spine and their own arguments,
result and trailing status. The heading is not
a new transcript item or keyboard target: every child retains its canonical
row key, focus surface, ContextDock, error treatment, and inspector access.
The first row frame owns the heading's height for history recycling.

### Transcript: three loading stages

The same shapes apply to all three stages; these are integration rules, not
three independent animation designs.

1. **Initial hydrate**: when no usable history is present, a `LoadingLine`
   supplies the restore caption and `SkeletonConversation` supplies the
   conversation-shaped outline in the padded reading column. Preserve the
   stalled-load retry action. Usable cached history wins over the placeholder.
2. **Loading fill / earlier history**: after local/recent messages appear,
   the fill is a bounded flex filler occupying **only free viewport space**.
   Compose `LoadingLine` and compact `SkeletonConversation fadeEdge="bottom"`;
   it shrinks as real rows arrive and never adds scroll range. A paused fill is
   still, with an earlier-messages caption and its Continue action. Do not
   show a restore filler merely because the agent is working.
3. **Scrollback fill**: a measured, in-flow region at the visual top,
   using compact `SkeletonConversation fadeEdge="top"`. The viewport controller
   owns outstanding height, pause/failure and retry; replace the outline from
   its lower edge with measured real older rows, preserving the
   column-reverse reader's anchor. Do not turn it into a floating overlay or
   guessed scroll extent.

Session preparation is a different state: a single `LoadingSweepBar` in the
empty conversation, with the appropriate caption, not a duplicate composer
spinner replacing Send. Agent execution has its own real activity and status
glyphs. The initial PWA boot skeleton remains the separate static/cache-first
boot contract. Keep retry, network/persistence, transcript geometry,
and restore captions with the product/controller, not in skeleton primitives.

### 4.2 Layer N — Unified Notifications, Toasts & Status-Line Errors (U30)

Desktop floating connection, update, account recovery, action/API feedback, and
Draft/Trash/Undo notices share **one viewport stack** of `ToastSurface` cards
(`web/src/ui/toast/`). Layer N is non-exclusive: no backdrop, focus stealing, or
new global bindings. Mobile retains its safe-area top banners and
composer-cleared snackbar placement.

- **Frosted tinted glass surface (zero left accent bar)**: `error`, `warning`,
  `success` use their corresponding status tokens; `info`, `action`, and
  `approval` use accent. Render a translucent frosted `surface.elevated` base
  (`backdrop-filter: blur(16px) saturate(140%)`) with a soft `135deg` semantic
  tint gradient (`14%→4%` dark / `8%→2%` light), symmetrical `1px` semantic
  border, subtle top specular rim, tinted overlay shadow, and bare semantic
  glyph. Never use thick left-edge accent stripe bars or literal hex colors.
- **Compact single-row & rich expansion**: simple 1-action notices stay compact
  on one horizontal row (`8px` radius) with an inline tinted pill action and
  optional dismiss glyph; rich `approval`/multi-action carriers expand smoothly
  (`12px` radius) with an inset body slot and bottom-right pill action row.
  Natural width (`260` design-px minimum when space permits, `440` CSS-px
  maximum with `32px` viewport clearance); headlines describe the event in plain
  language (never raw asset filenames or build hashes).
- **Extensible interactive carrier**: structured action rows reuse `Action` /
  `Keycap` primitives (primary, secondary, dismiss), optional rich `body` slot,
  and optional progress bar so `approval` / decision notices share the exact
  same visual grammar. Persistent notices remain until resolved; transient
  notices use the standard 3s lifetime and pause on pointer/focus interaction.
- **Configurable placement (default `bottom-left`)**: device-local
  `cowboy.desktop.toastPlacement.v1` selects `bottom-left` (default — zero
  conflict with bottom-right Leader menu, Top Tab Bar, or Send button),
  `bottom-right`, `top-center`, or `top-right`, stacked `6` design-px apart
  above the status band. Exclusive modals, popups, and the Leader menu remain
  above Layer N.
- **Status-line error parity**: offline/connection errors in the bottom status
  bar render as an `18`-design-px inert `status.error` pill (`UI_RADIUS.tail`,
  `6px` horizontal padding, error background/border/fg + compact error icon),
  matching the red `error` toast variant instead of bare warning text.

### 4.3 Widgets and request cards

Every widget-like surface (request cards, Mobile request overlays, delegated
inputs, published widgets and document cards) composes the widget kit in
`ui/workbench/` and follows [the widget design system](design/widget-design-system.md):
UI face only, 28 design-px option rows and fields, 24 design-px text-first
answer chips with the §3.3 disabled state, a readable measure, tone carried
by the kind or risk glyph alone, and the dialog grammar with stable option
digits on Desktop.

## 5. Four-layer UI and business logic boundary

The product follows the [four-layer frontend contract](../web/AGENTS.md):

1. **L0 — Engine, API and state.** Pure TypeScript derivations, protocol,
   HTTP transport in `src/api/*`/dedicated API modules, state in `src/store/*`.
   API modules do not import React, MUI or the runtime store.
2. **L1 — Services DI.** Plain ports for clock, clipboard, haptics, notifications
   etc. through `ServicesProvider` / `useServices()`; no runtime API/store
   imports, no hooks in Context.
3. **L2 — Controllers.** Thin `.ts` controller hooks adapt the above into
   typed props/callbacks. Push pure rules and formatting down to L0.
4. **L3 — Views.** Pure `*View.tsx` and component-barrel exports, render
   props/callbacks without directly importing runtime API or store or calling
   `fetch()`. Storybook can render them without a live daemon.

Within the design system the corresponding downward dependency order is
`ui/tokens` and pure theme engine (L0, **React/MUI-free**), `ui/primitives`
(L1, generic interaction/geometry), `ui/workbench` (L2, compositions), product
views (L3). Never import a product controller, API, store or a feature
component into a token or generic primitive. New loading components are pure
presentations of state passed in via props, not network or transcript models.
Use lower-layer imports rather than importing the mixed public `ui` barrel
from L0.

## 6. Automated guardrails and acceptance

[`web/src/ui/designSystem.test.ts`](../web/src/ui/designSystem.test.ts)
checks the semantic role, icon and border vocabularies, root-relative
geometry/typography, truncation, MUI glyph defaults and shared loading
presentations. Static checks cover `ui/primitives/*.tsx` and
`ui/workbench/*.tsx` for unscaled text, chrome lengths and fixed pixel glyphs.
Hairlines and measured layout constraints are distinct from icon dimensions.

`tools/check-ui-boundaries.ts` enforces UI dependency direction and all six
zero-tolerance product invariants: no-ui-fetch, no-tsx-api, no-tsx-store,
pure-components-barrel, pure-api-layer, pure-services-layer. Do not weaken
these checks to accommodate a view change. `tools/check-structure.ts` enforces
the 800-line TypeScript/TSX file, 150-line function and 40-hook limits without
growing legacy allowances.

From the repository root in the pinned shell:

```sh
nix develop -c just test-web
nix develop -c bun tools/check-ui-boundaries.ts
nix develop -c bun tools/check-structure.ts
nix develop -c bash tools/check-docs-index.sh
nix develop -c just build-web
```

For rendered acceptance use the real Matrix theme in light and dark, at
root sizes 10.4 / 13 / 15.6px and Desktop viewport widths 1280 / 1512 / 1920.
Check that labels and glyphs scale together; narrow rows ellipsize instead
of overflowing; fixed-height chrome doesn't clip; shortcuts stay visible
and attached to actions; focus and selected state are distinct; progress and
skeletons do not jitter when paused or under reduced motion. Preserve the
Mobile touch and swipe contracts when changing shared components.
