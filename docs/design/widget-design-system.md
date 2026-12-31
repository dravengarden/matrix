# Widget design system (Desktop and Mobile)

Status: decided 2026-12-10 (T15). Owner request: "This widget doesn't follow
our design spec. Clean up the whole widget system and make sure everything is
designed per our spec." Normative for every widget-like surface listed in §1.
Implementation is delegated; this document is the brief's source of truth.

It applies, and never replaces, the [design-system spec](../design-system-spec.md),
the [Desktop keyboard contract](../../web/src/desktop/FOCUS.md), the
[colour system](color-system.md), the [attention banner](attention-banner.md),
[Matrix Widgets](../widgets.md) and Desktop Cockpit v4 requirements L64, L66,
L71 and L80 ([requirements log](../desktop-cockpit-v4-requirements.md), row
L88 records this document). Where an older text disagrees, §11 names the
amendment.

## 1. Scope

| Id | Surface | Files |
|---|---|---|
| W1 | Question: ACP elicitation form or URL (Claude `AskUserQuestion`, Codex `request_user_input` with notes and countdown) | `web/src/ElicitationFields.tsx` (body shared by W2 and W3), `web/src/elicitation.ts` (model, unchanged) |
| W2 | Desktop request card: tool permission (card and read-only row), question, call approval, unavailable; framings dock, Peek and Run Configuration Context | `web/src/desktop/DesktopApprovalDockView.tsx`, `web/src/desktop/attention/{ApprovalCardParts,ApprovalRiskGlyph,DesktopAttentionRequestCard,DesktopAttentionBanner,DesktopDelegatedQuestions,useApprovalCardController,approvalKeys}.ts(x)`, `web/src/desktop/DesktopApprovalDock.tsx` |
| W3 | Mobile request overlays and the delegated question sheet | `web/src/PermissionOverlay.tsx`, `web/src/CallApprovalOverlay.tsx`, `web/src/ApprovalChoiceButtons.tsx`, `web/src/approvalCardStyle.ts`, `web/src/delegation/DelegatedQuestionSheet.tsx` |
| W4 | Delegated child inputs: composer strip and transcript rows | `web/src/delegation/DelegatedInputsStrip.tsx`, `web/src/transcript/DelegatedInputRows.tsx` |
| W5 | Published widget (`widgets.publish`): row card, display nodes, inputs, confirm, inspector, inline read-only fence | `web/src/widgets/*`, `web/src/NoticeRow.tsx` |
| W6 | Presented document card (`docs.present`) | `web/src/pinnedDocs/PinnedDocCard.tsx` |

Out of scope, because they have their own contracts: product confirmations on
`ConfirmSheet` (`PriorSendDecisionSheet`, delete, stop, reload); Layer N
toasts; `PlanDock` (progress, not a decision); `ui/workbench/Decision.tsx`
(a story specimen with no product mount); Mobile sheet footers
(`MobileDecisionActions`).

## 2. Audit at base `5b309c69e`

| # | Surface | Violation | Rule | Fix |
|---|---|---|---|---|
| A1 | W1, W3 | The question text uses `approvalProseSx` = `--cowboy-reading-font` (falls back to Source Serif 4): a serif paragraph inside UI chrome | L66, L80 (widgets and buttons use the UI face), spec §1 (reading role is for reading surfaces) | §4.3 |
| A2 | W1, W5 | Option tiles: MUI `FormControlLabel`, 15 px radius (`1.5` × 10 px theme shape), divider border, 60 % panel tint, 20 px radio, bold on select (reflows wrapped text), ~55 px per option | spec §3 radii and density, §3.9 paint-only state changes, §3.4 option rows | §4.4 |
| A3 | W1, W5 | Options have no keycap and no keyboard path besides `Tab` | FOCUS core law "Keyboard first", "Choice menus" stable `1`–`9` keys | §6 |
| A4 | W1 | The Codex `user_note` field ("Other") is a separate heading plus an outlined multi-line `TextField` detached from its question | spec density, "no redundancy" | §4.5 |
| A5 | W1 | Text fields are MUI outlined `TextField size="small"` (40 px, MUI radius, MUI label font) | spec §3 field geometry, §3.4 | §4.5 |
| A6 | W1 | Preview toggle is an MUI text button at `0.75rem`; the preview uses `fontFamily: monospace`, 10 px radius and MUI spacing | spec §1 (one sizing unit), §3 radii | §4.4 |
| A7 | W1 | Countdown uses MUI palette `warning.main` / `text.secondary` | colour system (semantic tokens) | §4.7 |
| A8 | W2 | Questions carry `risk: "write"` (`attentionRequests.ts`), so every question shows an amber shield tile and the word `Writes` | L71 risk tiers describe commands; tone must mean something | §5 |
| A9 | W2 | Header uses a 30 px tinted risk tile, heavier than every other v4 card header | spec §2 glyph scale, FOCUS "Leading glyphs align to the first line" | §4.2 |
| A10 | W2 | The card spans the whole pane: ~1,500 px line length; Submit and Decline ~1,400 px apart | spec readability, L71 footer intent | §4.1 |
| A11 | W2 | Card border `border.strong`; answer buttons 28 px at `UI_TYPE.base`; disabled answers fade to 55 % opacity | FOCUS "one chrome control family" (24 px chips), spec §3.3 (crisp disabled) | §4.6 |
| A12 | W2 | Change course: 48 px textarea with `border.strong`; custom 28 px buttons | spec field and chip geometry | §4.5, §4.6 |
| A13 | W2 | Read-only row is 38 px tall; glyphs use ad hoc `uiSize(14)` / `uiSize(18)` | spec §2 named icon steps, `UI_HIT_TARGET.row` | §4.2 |
| A14 | W2 | Call batch list uses ad hoc `weight={650}` and an unbordered canvas block | spec type roles, evidence well | §4.3 |
| A15 | W2 Context | `DesktopDelegatedQuestions` repaints question cards with `status.warning.bg` and a warning border | attention banner §6 (tone only in the glyph), colour system | §5 |
| A16 | W2 Context | Local answer keycaps are digits `1`…`n`, which would collide with option digits | FOCUS "One truthful shortcut state machine" | §6.4 |
| A17 | Status line | `conversation.approval` advertises `␣1…` Answer, retired by L64 | FOCUS single-home hint contract | §6.5 |
| A18 | W3 | Same serif prose (A1) and option tiles (A2); detached note (A4) | as above | §7 |
| A19 | W4 Desktop | Strip header uses raw `fontWeight 600` and a `1.1rem` icon; expanded rows use Mobile `approvalButtonSx` (44 px, `0.9375rem`) and are pointer-only on Desktop | spec density, FOCUS core law | §4.6, §8.4 |
| A20 | W5 | Row card is MUI `Paper` with `DESKTOP_SURFACE_RADIUS` 10 px, MUI spacing, `subtitle2`, a `closed` status pill, an Open `IconButton` without a keycap and `mt: -6px` alignment hacks | spec §3, FOCUS "Status is a glyph", "Anything that runs is a chip" | §4.1, §4.2 |
| A21 | W5 | Nodes use MUI `Paper`, `Alert`, `LinearProgress` (6 px, radius 3), `CircularProgress size={28}`, MUI colour props, `toneColor()` from the MUI palette, literal `fontWeight 600` | spec §4 (canonical loading and progress), colour system | §4.8, §5 |
| A22 | W5 | Inputs: MUI `Button` (`minHeight {xs:44, sm:32}`) on Desktop; choice Send has no keycap; file chip 10 px radius at `0.85em` | FOCUS chips, spec §3 | §4.6, §4.8 |
| A23 | W5 | Confirm body uses MUI `Alert` and a 10 px-radius well | spec `Notice`, evidence well | §4.8 |
| A24 | W5 | Inspector padding in MUI spacing units (`px 2.25`, `py 2`) | spec §1 | §4.8 |
| A25 | W6 | MUI `Button`s on Desktop, a `Controller:` caption beside pill chips | FOCUS chips, data badges | §4.8 |
| A26 | Desktop legacy | `PermissionOverlay` / `CallApprovalOverlay` with `desktop` slots in `DesktopComposer` keep the Mobile frosted look | — | Production v4 never shows them (`useStageApprovalClaims` claims every session with a request); they render only without the attention provider. They inherit W1's fixes; no separate restyle (§11 D14). |

## 3. Principles

1. **One kit.** Every widget is composed of the same parts — frame, header,
   body (prose, evidence, fields), option list, action bar — from the shared
   workbench kit (§8). No surface-local geometry, colour or type scale.
2. **One face.** All widget text uses `UI_FONT_FAMILY.ui` through `Text` roles
   (L66, L80). The reading font is never used inside a widget. Mono is only
   for commands, previews, paths, handles and keycaps.
3. **Dense rows.** Desktop option rows and fields are 28 design px, chips 24,
   headers 28, card padding 8; spacing comes from `UI_SPACE`.
4. **Readable measure.** A request card is at most `uiSize(760)` wide; a
   published widget card at most `uiSize(960)`, with prose and option lists
   inside it at most `uiSize(760)`.
5. **Keyboard first (Desktop).** Every option, field and action has a
   keyboard path drawn on it, with the dialog grammar (§6).
6. **Tone means something.** The kind or risk glyph carries the only tone;
   cards are never tinted and never get an edge stripe; selection and focus
   follow the visual law (spec §3.6).
7. **Two families stay distinguishable** (widgets.md §8.7). Request cards live
   in the dock, banner Peek or Run Configuration Context on `surface.elevated`
   with a kind glyph and an identity line, and answer under `␣A`. Published
   widgets live in the transcript on `surface.subtle` with the widget glyph,
   handle and age, and never use `␣A`.
8. **Mobile keeps its ergonomics.** 44 px targets, the frosted overlays,
   their collapse-to-pill and the MUI buttons with `approvalButtonSx` stay.
   Mobile shares the typography, the option rows (touch density) and the note
   placement.

## 4. Anatomy

Values are design px through `uiSize()` (Desktop, compact density) unless a
row says CSS px. Mobile values are given where they differ.

### 4.1 Frame

| Property | Request card (W2) | Published widget card (W5) | Nested `card` node (W5, W6) |
|---|---|---|---|
| Surface | `surface.elevated` | `surface.subtle` | `surface.panel` |
| Border | `UI_BORDER.default` | `UI_BORDER.subtle` | `UI_BORDER.subtle` |
| Radius | `UI_RADIUS.panel` | `uiSize(UI_RADIUS.control)` (L69 transcript block corner) | `UI_RADIUS.control` |
| Padding | 8 | 7 block × 10 inline (L69 transcript block) | 8 |
| Gap between sections | 8 | 8 | 6 |
| Width | `100%`, max `uiSize(760)` | `100%`, max `uiSize(960)` | parent |
| Shadow | none | none | none |

- Cards align to the start of their pane or transcript column.
- The request card keeps its scroll bound (`maxHeight: min(58vh, 520px)`), its
  region focus tier on `:focus-within`, and the framing paddings of
  `DesktopApprovalDockView`. Context framing uses `maxWidth: 100%` and no
  surface override.
- The published widget card keeps its `Collapsible` height fold and
  `contain: layout paint`; its transcript margin is `uiSize(4)` block.
- Mobile uses the same tokens; overlays (W3) keep their frosted panel.

### 4.2 Header and identity line

A grid `[glyph] [title + second line] [trailing]`, min-height 28, column gap 8.

- **Glyph:** `FirstLineGlyph` on the title's first line, `UI_ICON.sm`, no tile
  and no background. Kinds and tones in §5. A single `RequestKindGlyph`
  component (kind + risk) serves the card header, the read-only row and the
  collapsed attention banner line.
- **Title:** `Text role="body" weight={UI_WEIGHT.strong}`, wraps with
  `overflowWrap: anywhere`. Request cards: permission `summary || title`,
  question `Answer needed`, call `callApprovalTitle()`, unavailable
  `Input needed`. Published widget: the document title (still the row's
  Desktop toggle, `data-desktop-widget-toggle="widget"`).
- **Identity line (request cards):** `Text role="micro" tone="muted"`,
  wrapping, items joined by ` · `: Provider mark (`UI_ICON.xs`), who, where,
  the risk word (`Read-only` / `Writes` / `Production`, permission and call
  only), `n of N waiting` (`data-desktop-approval-waiting`). No tone colour.
- **Summary line (published widget):** `Text role="caption" tone="secondary"`.
- **Trailing slot:** vertically centred on the first line, gap 4.
  - Request card: the `␣AF` form chip (§6.2) on cards with form fields, then
    the `␣AE` unfold chip on read-only permissions.
  - Published widget: `#handle` (`Text role="micro"`, mono, muted), age
    (`Text role="micro" tone="muted"`, absolute time in its hint), the closed
    glyph (`LockOutlined`, `UI_ICON.xs`, muted, `aria-label="Closed"`, hint
    "Closed — the agent closed this widget; its inputs are inert",
    `data-widget-closed`), and Open: Desktop `ChromeAction appearance="ghost"`
    with `OpenInFullRounded`, keycap `↵`, `opens`, `inScope` = the row toggle
    owns focus, `data-widget-open`; Mobile keeps its 44 px `IconButton`.
- **Read-only permission row:** min-height 32 (`UI_HIT_TARGET.row`),
  padding-inline 8, `RequestKindGlyph` + Provider mark + mono subject
  (`UI_TYPE.md`, one line) + waiting count + unfold chip + answer chips.

### 4.3 Body

- **Prose** (question message, call reason, widget text): `Text role="body"`,
  `whiteSpace: pre-wrap`, `overflowWrap: anywhere`, max `uiSize(760)`.
- **Evidence well** (shell command, call batch, option preview, confirm
  message): `surface.canvas`, `UI_BORDER.subtle`, `UI_RADIUS.inset`, padding
  6 × 8, `maxHeight: min(30vh, uiSize(260))` with `ScrollEdges`. Commands and
  previews are mono `UI_TYPE.md` with lines kept (the `$` prompt stays for
  shell commands); a confirm message is `Text role="body"`.
- **Call batch:** one row per call: agent `Text role="caption"
  weight={UI_WEIGHT.strong}`, detail `Text role="caption" tone="secondary"`
  (pre-wrap); "n further calls in the presented batch" caption muted; the
  "Calls use tokens." reason caption stays.
- **Field heading:** title `Text role="caption" weight={UI_WEIGHT.strong}`,
  required mark `*` in `tones.error.fg` (`aria-hidden`); description
  `Text role="caption" tone="muted"`. Heading to control 4, field to field 8.

### 4.4 Option list

Used by W1 `single` / `multi` fields and the W5 `choice` node.

Container: `role="radiogroup"` (single) or `role="group"` (multi) with
`aria-label` = the field title or choice label, `data-widget-options`, row gap
2, max `uiSize(760)`.

Each row is an MUI `FormControlLabel` around a native `Radio` / `Checkbox`
input (the inputs and their classes are contracts, §9):

| Property | Desktop (compact) | Mobile (touch) |
|---|---|---|
| Min height | 28 | 44 CSS px (`UI_TOUCH_TARGET.frequent`) |
| Padding | 4 × 6 | 8 × 12 CSS px |
| Layout | `[mark] [text 1fr] [keycap]`, gap 8 | `[mark] [text]`, gap 10 CSS px |
| Radius | `uiSize(UI_RADIUS.control - 1)` (the Input-with-Options row radius) | `UI_RADIUS.control` px |
| Rest | transparent fill, `1px solid transparent` (reserved) | `surface.panel` fill, `UI_BORDER.subtle` |
| Hover | `uiHoverRow(tokens, selected)` | none |
| Selected | `surface.selected` fill, checked mark in `accent.fg` | `accent.softBg` fill, `accent.softBorder` border, checked mark in `accent.fg` |
| Cursor (its input has `:focus-visible`) | `uiFocusItemSx(true)` + `accent.softBg` (the cursor wins over selected) | — |
| Disabled | `text.muted` title and mark, no hover, keycap `inactive` | `text.muted` |

- **Mark:** `Radio` / `Checkbox` with `disableRipple`, `p: 0`, icons
  `RadioButtonUncheckedRounded` / `RadioButtonCheckedRounded` and
  `CheckBoxOutlineBlankRounded` / `CheckBoxRounded`. Desktop `UI_ICON.sm`;
  Mobile 18 CSS px (`glyphSize(18)`); the mark sits on the title's first line.
  The row, not the mark, draws focus (no MUI focus ripple).
- **Title:** Desktop `UI_TYPE.base` at `UI_WEIGHT.medium`; Mobile MUI `body2`
  at weight 500. The weight never changes with selection (zero reflow).
- **Description:** Desktop `Text role="caption" tone="secondary"`; Mobile MUI
  `caption` in `text.secondary`. Wraps.
- **Keycap (Desktop only):** `Keycap size="xs"` with the digit `1`–`9` for the
  first nine options, vertically centred, its state from the list's
  `KeyScope` (§6.3). Options 10 and later have no digit.
- **Preview disclosure** (Claude option preview): a ghost chip under the text
  column — `Show preview` / `Hide preview` with the `⌄` / `⌃` glyph pair at
  `UI_ICON.xs`, height 24 (Mobile min-height 44 CSS px), `UI_CHIP_LABEL`,
  `uiHoverGhost`. It keeps `aria-expanded`, `aria-controls` and the
  `data-elicitation-preview="open|closed"` wrapper. The preview is an evidence
  well (mono, `maxHeight: uiSize(220)`) indented to the text column.
- Decided or inert widget options keep `data-selected` and disable their
  inputs.

### 4.5 Fields

- **Compact field** (`text`, `number`, `integer`, secret): an `InputBase`
  (multi-line for `text`, `minRows` 1, `maxRows` 6; single-line otherwise),
  `UI_TYPE.base` UI face, min-height 28, padding 4 × 8, `surface.subtle`,
  `UI_BORDER.subtle`, radius `uiSize(UI_RADIUS.control - 1)`. Focus:
  `border.focus` plus `uiFocusControlSx()`; disabled: `text.muted`. The native
  input keeps `aria-label` = the field title. Mobile: min-height 44 CSS px and
  a 16 CSS px font (no iOS focus zoom).
- **Note row** (a field whose `noteFor` names a rendered question): drawn
  inside that question's block directly after its option list, on the option
  row grid: the mark column holds `EditNoteOutlined` (`UI_ICON.sm`, muted,
  `aria-hidden`), the text column a compact field growing to 4 rows with
  placeholder = field title, plus ` — ` and the description when there is one.
  No separate heading and no keycap. A note whose question is not rendered is
  a normal field with a heading. Its value stays its own field (`elicitation.ts`
  semantics are unchanged).
- **Boolean:** one checkbox option row whose title is the field title (with
  the required mark) and whose description is the field description; no
  separate heading and no `Yes` label.
- **Change course:** caption "Decline this request and tell the agent what to
  do instead.", a compact field (`minRows` 2, `maxRows` 8), and an action bar
  `[Back Esc] … [Decline and send ⌘↵]` (§4.6). Keys and behaviour unchanged.
- **URL elicitation:** a link chip (§4.6 secondary chip rendered as an anchor:
  the host text plus `OpenInNew` at `UI_ICON.xs`), then the caption "Open the
  link, finish there, then choose Done." in muted caption.

### 4.6 Action bar and chips

- Separator: a `UI_BORDER.subtle` top hairline, `pt` 8, chip gap 4, wraps.
- Order (L71): the primary allow or Submit first, other allows beside it, a
  flexible spacer, the declines last — all inside the card measure.
- **`WidgetChip`** is the one widget action control on Desktop: a text-first
  chip because the label is the decision itself (an icon-first `ChromeAction`
  cannot carry Provider wording). Min-height 24 with `uiHitSlop(24)`;
  padding-left 8, padding-right 3 with a keycap or 8 without; gap 4;
  `UI_RADIUS.control`; label `UI_CHIP_LABEL`; text wraps
  (`whiteSpace: normal`, `textAlign: left`, height auto, block padding 3 when
  wrapped); `maxWidth: 100%`; focus `uiFocusControlChromeSx`.

| Variant | Rest | Hover | Keycap surface |
|---|---|---|---|
| primary | `accent.solid` fill, `accent.onSolid` text, `accent.solid` border | `uiHoverControl(tokens, "primary")` | `onSolid` |
| secondary | `surface.panel`, `text.primary`, `UI_BORDER.default` | `uiHoverControl(tokens, "neutral")` | default |
| danger (declines, destructive) | `surface.panel`, `tones.error.fg`, `UI_BORDER.default` | `uiHoverControl(tokens, "danger")` | default |
| ghost (widget `text`, preview toggle) | transparent, `text.secondary` | `uiHoverGhost(tokens)` | default |

- **Disabled (spec §3.3), every variant:** unchanged geometry, `surface.subtle`
  fill, `UI_BORDER.subtle`, `text.muted` label, opacity 1, keycap `inactive`.
- **Busy:** a decorative `LoadingMark` (`UI_ICON.xs`) before the label and
  `aria-busy`; every other chip of the card is disabled (FOCUS "Approvals").
- **Keycaps:** request answers `␣A` + letter (L64, unchanged); Context local
  letters (§6.4); a widget choice's Send `⌘↵` / `Ctrl+↵`; widget prompt, copy
  and open buttons carry no keycap (Enter and Space activate the focused chip
  inside the widget grammar, §6).
- Mobile does not use `WidgetChip`: request overlays keep
  `ApprovalChoiceButtons` (MUI `Button` + `approvalButtonSx`), widget buttons
  keep MUI `Button` with `minHeight` 44.

### 4.7 Status, notices and timers

- Response notice on a request card: `Notice compact tone={noticeTone}`; its
  `role="alert"` element's text starts with the notice text.
- Countdown: `Text role="caption"` with `TimerOutlined` (`UI_ICON.xs`), tone
  `muted`, `warning` at ≤ 10 s, directly under the question text; keeps
  `role="timer"` and `data-elicitation-countdown`.
- Widget sent note: `StatusGlyph status="done" size="xs"` + `Text
  role="caption" tone="success"` `Sent: …` (`data-widget-sent`).
- Widget error: `Text role="caption" tone="error"` with `role="alert"`.
- Invalid or unsupported widget content: `Text role="caption" tone="muted"`.

### 4.8 Published widget nodes and the document card

| Node | Treatment |
|---|---|
| `stack` | gaps `xs/sm/md/lg` → 2 / 4 / 8 / 12; a row keeps `min(120px, 100%)` per child |
| `card` | nested frame (§4.1); header `[title Text body strong] [status StatusBadge]`; subtitle `Text caption secondary`; actions as a `WidgetChip` row |
| `section` | `<details>`; summary min-height 28, `Text role="caption" weight strong`, `⌄`/`⌃` glyph at `UI_ICON.xs`; body gap 6 |
| `divider` | 1 px `border.subtle` hairline |
| `text` | `title` → `Text role="section"`, `subtitle` → `Text role="body" weight strong`, `body` → `Text role="body"`, `caption` → `Text role="caption" tone="muted"`; tone from §5; Markdown inside is set in the UI face (`fontFamily: UI_FONT_FAMILY.ui` on the node root, paragraphs without margin) |
| `kv` | `dl` grid `repeat(auto-fit, minmax(min(uiSize(200), 100%), 1fr))`, gap 8; `dt` caption muted; `dd` body at `UI_WEIGHT.medium` plus tone |
| `list` | `Text role="body"`, inline-start padding 16, item gap 2 |
| `table` | MUI `Table` / `TableSortLabel` / `TablePagination` stay; header cells caption strong `text.secondary`; body `UI_TYPE.base`, tabular numbers; cell padding 4 × 8; `border.subtle` hairlines; the card-per-row fallback uses nested frames with `dt`/`dd` |
| `progress` | determinate: `Progress` (`bar` or `ring`, value × 100, tone); indeterminate: `LoadingSweepBar` (linear) or `LoadingMark` (circular); label caption, value caption muted tabular, detail caption muted |
| `steps` | `StatusGlyph` on the first line: `done` → done, `failed` → failed, `active` → running, `pending` → waiting; `skipped` → muted `RemoveRounded` with `aria-label="Skipped"`; label body (active strong), detail caption muted; `data-step-state` stays |
| `alert` | `Notice tone={severity} title={title}` with the Markdown body |
| `status` | `StatusBadge label tone` (a data badge, not a lifecycle pill) |
| `link` | body text in `text.link` |
| `file` | mono chip `UI_TYPE.md`, `surface.panel`, `UI_BORDER.subtle`, `UI_RADIUS.inset`, padding 2 × 6, `InsertDriveFileOutlined` at `UI_ICON.xs` |
| `image`, `gallery` | radius `UI_RADIUS.control`; behaviour unchanged |
| `button` | Desktop `WidgetChip` (`primary` → primary, default/`secondary` → secondary, `text` → ghost, `destructive` → danger), `data-widget-button`; Mobile MUI `Button` unchanged |
| `choice` | the question as a field heading (§4.3), the option list (§4.4), Send as a primary `WidgetChip` with `⌘↵` (`data-widget-choice-send`); Mobile Send MUI `Button` unchanged |

- **Confirm (`WidgetConfirm`):** the agent note as `Text role="caption"` with a
  strong "Note from the agent:" lead; the message in an evidence well as
  `Text role="body"`; `changed` and refusal notices as `Notice tone="warning"
  compact`. `ConfirmSheet` and its keys are unchanged.
- **Inspector:** the Desktop `DesktopModal` body padding becomes 12 × 16; the
  Mobile sheet is unchanged.
- **Document card (W6):** the nested card; `Open Review` (primary) and
  `Bilingual` (secondary) as `WidgetChip` on Desktop, MUI `Button` on Mobile;
  the `Controller:` caption stays and its facts are `StatusBadge`s; the spec
  digest is a mono micro label with the full digest in its hint.

## 5. Tone and colour

| Kind | Glyph | Tone token |
|---|---|---|
| Question | `HelpOutlineRounded` | `accent.fg` |
| Permission, read-only | `ShieldOutlined` | `tones.success.fg` |
| Permission, writes | `GppMaybeOutlined` | `tones.warning.fg` |
| Permission, production | `WarningAmberRounded` | `tones.error.fg` |
| Call approval | the risk glyph of its batch (rows above) | as above |
| Unavailable | `HourglassEmptyRounded` | `text.muted` |
| Published widget | `WidgetsOutlined` | `text.secondary` |

- A question has no risk tier: no risk glyph and no risk word. The request
  model may keep `risk: "write"` (it only keeps questions out of the compact
  row); the presentation keys off `kind === "question"`.
- No card is tinted, in any framing, including Run Configuration Context
  (A15). The overline "Children waiting on you · n" keeps its warning tone.
- Selected `surface.selected`; cursor `accent.softBg` with the item focus tier;
  primary `accent.solid`; declines `tones.error.fg`.
- Widget `Tone` values map to tokens, replacing `toneColor(theme, …)`:
  `success` → `tones.success.fg`, `warning` → `tones.warning.fg`, `error` →
  `tones.error.fg`, `info` → `tones.info.fg`, `running` → `accent.fg`,
  `neutral` → `text.secondary` (CSS variables via `tokenVar`).
- Everything above is a semantic token, so every built-in light and dark
  theme resolves it; acceptance covers both modes (§10).

## 6. Keyboard (Desktop)

### 6.1 Widget form grammar

A request card (card or read-only row, every framing) and a published widget's body run
the dialog grammar of FOCUS "Modals" on their own controls. The request card's
root carries `data-desktop-keys="own"`; an inline widget body carries
`data-desktop-keys="own"` and `data-widget-form`. Inside the widget inspector,
the dialog's modal grammar already supplies the motions and the option list
adds its digits and `Mod+Enter` (§6.3).

| Key | Action |
|---|---|
| `J` / `K` | Next / previous row: rows are read from logical geometry over the root's controls (options, fields, preview toggles, header and footer chips). Traverse the entire scroll body before the pinned answer footer, including controls currently below its viewport. |
| `H` / `L` | Left / right within a row (the action bar, header chips) |
| `gg` / `G` | First / last control |
| `Tab` / `Shift+Tab` | Next / previous control of the root, wrapping inside it (widgets.md §7.5) |
| `1`–`9` | Pick option n of the option list holding the cursor (single: select; multi: toggle) |
| `Space` | Native: select or toggle the focused option, press the focused chip |
| `Enter` | On an option: select or toggle; on a field's Normal cursor: edit; on a chip: press |
| `I` / `A` | Edit the field under the cursor (`A` at its end) |
| `Esc` / `Ctrl-[` | In a field: back to Normal with the cursor on the field. In Normal: leave with Esc (Ctrl-[ is a local alias on macOS only; Windows/Linux retain browser ownership, per FOCUS.md). |
| `Mod+Enter` | A question card: Submit when the form is complete. A widget choice: Send its selection. It never approves a tool permission or a call. |
| `Ctrl+H/J/K/L` | Window motion (unchanged) |
| `␣` / `Cmd/Alt+K` | Leader (Space only where no native toggle owns it) |

Build it from the helpers `modalStops`, `modalRows`, `focusModalStop`,
`enterModalNormal` and `isModalTextField` exported by
`web/src/desktop/commands/modalNavigation.ts` (reuse only; that module is not
edited). Resolve keys with `shortcutKey`, `physicalCommandKey` and
`desktopImeOwnsKey`; an active IME owns every key; never read `event.key`.
Consume only handled keys; `Mod+Enter` is listed in the root's
`data-desktop-claims` while the root owns focus.

### 6.2 Entering and leaving

- **`␣AF`** (new, Answer group): focus the answer form of the request that
  `␣A` targets (dock or Peek) — the cursor lands on the selected option of the
  first question without a valid answer, else that question's first option,
  else the first field. It is registered only while the target request has
  form fields, and drawn as the header ghost `ChromeAction`
  (`KeyboardRounded`, label "Answer in the form") with keycap `␣AF`.
- `F`, `H`, `I` and `L` join the reserved Answer-group letters, and `E` is
  added to the code's reserved set as L71 already requires ("`E` is never an
  answer letter"; `approvalKeys.ts` reserved only `G J K Z M`). The reserved
  set is `E F G H I J K L M Z`, so a custom option never takes one of them,
  locally or under `␣A`.
- Window motion into the dock (`Ctrl+J` from the transcript) lands on the same
  target through `data-desktop-focus-default`.
- `Esc` in Normal leaves: dock → `conversation.transcript` of the same pane;
  Peek → the banner's existing `Esc` collapses Peek (not consumed by the card);
  Context → Run Configuration's own `Esc` (not consumed); inline widget → its
  row toggle `[data-desktop-widget-toggle]`.
- A pointer click on an option focuses its input: the same cursor as the
  keyboard.

### 6.3 Option digits and keycap truth

- Each option list wraps its rows in `KeyScope focused={cursorInList &&
  !editing}`. Its digit keycaps are `available` only while the cursor is on
  one of its options and `inactive` (drawn, dimmed) otherwise.
- Digits act on the list holding the cursor; elsewhere they are not consumed.
- In the widget inspector the modal grammar lets digits fall through (the
  inspector has no top tabs); the list consumes a digit only when it acts.
  `Mod+Enter` in a list with a Send acts on that Send.

### 6.4 Run Configuration Context

On a question card with form fields, the answer chips show their semantic
letters (`Y`, `N`, …) as local keycaps instead of `1`…`n`, and digits belong
to the option list holding the cursor. Cards without a form keep their digit
aliases. Letter aliases are unchanged.

### 6.5 Status line

`conversation.approval` hints: `J/K Move` · `1–9 Pick` · `I Edit` ·
`Esc Back`. The stale `␣1… Answer` and `Tab Next field` go; answers are on
the chips (single-home rule). `Mod+Enter` is the dialog confirm chord and is
documented in FOCUS "Widget forms", not repeated as a residual hint, because
the status line cannot tell a form card from a permission card.

### 6.6 Unchanged

`␣AY/␣AA/␣AN/␣AC/␣AX`, `␣AE`, `␣AG/␣AJ/␣AK/␣AZ/␣AM`, Peek `␣A`, the
registration guard, every `data-desktop-approval-*` attribute and keycap
accessible name, and the IME rules.

## 7. Mobile

- Question text and every widget label use the UI face (MUI `body2` /
  `caption`); no reading font.
- Option rows use the touch variant (§4.4): 44 CSS px, no keycaps, no motions.
- The note row is attached to its question; Mobile fields are at least
  44 CSS px tall with a 16 CSS px font.
- The frosted overlays, their collapse-to-pill, the `approvalButtonSx` buttons
  and their guard tests stay. The Mobile swipe contract
  ([mobile-spatial-presentation](../mobile-spatial-presentation.md) §2.1)
  holds: no transforms, shadows or filters on moving children, paint-only
  selected states.
- Published widgets: frame, header and nodes as §4.1, §4.2 and §4.8; buttons
  and the inspector sheet unchanged.

## 8. Implementation architecture

### 8.1 Kit (L2, pure)

New files directly in `web/src/ui/workbench/` (so the design-system static
test scans them), exported from `ui/workbench/index.ts`, importing only
tokens, primitives and MUI:

- `WidgetFrame.tsx` — `WidgetFrame` (`variant: "request" | "report" |
  "nested"`), `WidgetHeader` (glyph, title, identity or summary, trailing),
  `WidgetEvidence` (`mono` or UI text).
- `OptionList.tsx` — `OptionList` and `OptionRow` (options with title,
  description, optional preview, disabled; single or multiple; selected
  values; `onToggle`; density; `ariaLabel`; data attributes for list and rows;
  an `after` slot for the note row; `showKeys`; `onKeyDown` from the host).
- `WidgetChip.tsx` — the text-first chip of §4.6 (variants, keycap slot, busy,
  crisp disabled, `href` anchor mode, data attributes, `title`).
- `WidgetField.tsx` — the compact field of §4.5 (single- or multi-line,
  `minRows` / `maxRows`, density, `aria-label`, input props).

### 8.2 Desktop keyboard (product)

`web/src/desktop/commands/widgetFormKeys.ts`: pure
`handleWidgetFormKey(event, root, options)` and
`handleOptionListKey(event, list, options)` plus a `useWidgetFormKeys` hook
(`.ts`). Unit-tested with DOM fixtures like the modal grammar's tests.

### 8.3 Consumers

All §1 files adopt the kit. Public APIs stay: `ElicitationFields` (plus an
optional `desktop` flag and a ref to its form root), `useElicitationForm`,
`permissionFallbackChoices`, `elicitationChoiceOf`,
`DesktopApprovalDockView` props (plus an optional `onLeave`), the widget
`WidgetCard` export, `WidgetView`, `WidgetNode` and `WidgetStatus`. The
structure ratchet applies: no file over 800 lines, no function over 150, no
component over 40 hooks; extract before growing.

### 8.4 Delegated child inputs on Desktop

`DelegatedInputsStrip` / `DelegatedInputRows` keep their routing in T15: the
Desktop header becomes a 32 px v4 row (`Text role="caption" weight strong`, a
warning `MicroBadge` count, chevron at `UI_ICON.xs`) and its Desktop rows use
`WidgetChip`s (24 px) and the UI type roles; Mobile is unchanged. Retiring the
Desktop strip in favour of the banner and Run Configuration Context (L64, the
attention README) is a follow-up (§12).

## 9. Contracts that do not change

- **Request cards:** `data-desktop-approval-dock`, `-risk`, `-layout`,
  `-framing`, `-choice` (1-based), `-letter`, `-kind`, `-subject`, `-waiting`;
  `data-approval-session`, `-target`, `-request`, `-course`;
  `data-desktop-attention-request-key`;
  `data-desktop-region="conversation.approval"`; keycap accessible names
  (`Space A Y`); the `role="alert"` notice text; the group's `aria-label`.
- **Elicitation:** `data-elicitation="form|url"`; `data-elicitation-choice`
  with `data-selected`; `[role=radiogroup] input[type=radio]`;
  `[role=group] input[type=checkbox]`; `input[aria-label=<field title>]`;
  `data-elicitation-preview="open|closed"` containing a `button` and a `pre`;
  `role="timer"` with `data-elicitation-countdown`; `[data-elicitation="url"] a`.
- **Widgets:** `data-cowboy-widget`, `data-widget-row`, `data-widget-state`,
  `data-desktop-widget-toggle="widget"`, `data-widget-open`,
  `data-widget-choice`, `data-widget-choice-option` with `data-selected` and a
  `.MuiRadio-root` / `.MuiCheckbox-root` square `svg` (≥ 16 px on Mobile),
  `data-widget-choice-send`, `data-widget-button`, `data-widget-sent`,
  `data-widget-confirm*`, `data-widget-table`, `.MuiTableSortLabel-root`,
  `.MuiTablePagination-root`, `data-widget-image*`, `data-widget-invalid`,
  `data-widget-unsupported`, `data-widget-stack`, `data-widget-kv`,
  `data-step-state`, `data-widget-inspector`.
- **Behaviour:** the widget interaction API (preview, confirm with
  `message_sha256`, `changed` / `refused`), decided and closed inert states,
  revision CAS, `cmid` retries; permission answers and receipts
  (`permissionResponse.ts`, `attentionAnswers.ts`); the elicitation answer
  encoding (`elicitation.ts`). None of these modules changes.
- **Guard tests** are never weakened. A test that pins a superseded style value
  is updated to pin the rule that replaces it.

## 10. Acceptance

- A `widget-gallery` browser fixture renders every state below with real
  components and the real theme (`browserProductTheme.tsx`), and a screenshot
  tool captures each state in light and dark, Desktop (1280 px viewport) and
  Mobile (390 px, coarse pointer). The gallery is committed first and
  captured against the unchanged components ("before"), then again after the
  change ("after").
- Desktop states: question with three described options, a default, a note
  and a countdown, cursor on option 2; two-question form (single + multi)
  with an open preview; a four-question form taller than the card's bound
  (its body scrolls, the action bar stays in view); URL question; writes
  permission with a multi-line
  command and five answers, `1 of 3 waiting`; production permission;
  read-only row; change course open; call approval; unavailable; Peek
  framing; Context framing; busy answer with a notice; widget report (card,
  status, kv, table, steps, progress, alert, list, section, divider); widget
  inputs (choice, prompt / copy / open buttons, one decided, one closed);
  widget confirm; document card; delegated child inputs (the expanded
  composer strip with a permission, a call approval and a question row, above
  one transcript card).
- Mobile states: question overlay with options and note; permission overlay;
  call approval overlay; delegated question sheet; widget choice; widget
  report.
- Checks: UI face computed on every widget text node; Desktop option rows 28
  design px and chips 24; card widths ≤ the measure; no horizontal overflow;
  root sizes 10.4 / 13 / 15.6 px; focus vs selected distinct; keyboard
  motions, digits, `␣AF`, `Mod+Enter` and `Esc` per §6; existing suites
  `elicitation`, `widgets`, `composer-surfaces`, `desktop-composer`, the
  `approval` keyboard acceptance and `just check-compact` pass.

## 11. Decisions

| # | Decision | Why |
|---|---|---|
| D1 | All widget text uses the UI face; `approvalProseSx` is retired | L66 and L80 already put widgets and buttons on the UI face; agent prose inside a decision card is chrome, not reading |
| D2 | Questions have no risk tier | Risk tiers (L71) classify commands; "Writes" on a question was a fallback artefact |
| D3 | L71's "risk tile" becomes a risk glyph on the first line | The tile was the heaviest header in v4; attention banner §6 already carries tone in the glyph alone |
| D4 | Measure: request cards 760, report widgets 960, prose and options 760 | Readable line length; keeps Submit and Decline in one eye span; precedents `DelegationWaitLine` 720 and empty states 760 |
| D5 | Option rows use the Input-with-Options row geometry; selection is a tint plus the mark; the cursor is the item focus tier; no weight change | One option-row language across pickers and widgets; zero reflow |
| D6 | Options get stable digit keys scoped to the list holding the cursor, never global or leader digits | FOCUS "Choice menus" (ordered set → `1`–`9`); approvals never answer from bare keys; `␣1`…`␣9` stay tabs (L64) |
| D7 | `␣AF` focuses the form; `E F G H I J K L M Z` are reserved Answer letters | One motion from any focus, Insert included; Context local letters must not collide with motions; `E` was already reserved by L71 but missing in code |
| D8 | `Mod+Enter` submits a question form or sends a widget choice, never a permission or call | Dialog grammar for forms; approvals stay on `␣A` letters |
| D9 | Context form cards show letters on answer chips | Digits belong to options; one meaning per visible key |
| D10 | The Codex note is a pseudo-option row under its question | Removes a heading and a tall textarea; the note belongs to its question |
| D11 | A boolean field is one checkbox row titled by the field | Removes the redundant `Yes` label and heading |
| D12 | `WidgetChip` instead of `Action` for widget actions | Decision labels wrap, carry data attributes and need §3.3 crisp disabling; `Action` is fixed-height and fades when disabled |
| D13 | Mobile keeps its overlays and buttons; shares type, option rows and note placement | Mobile touch ergonomics and frosted-glass guard tests; the owner's findings are Desktop |
| D14 | Desktop legacy composer overlays are not restyled beyond the shared body | Production v4 suppresses them (`useStageApprovalClaims`) |
| D15 | The Desktop delegated-input strip is restyled, its routing unchanged | Routing belongs to the attention architecture (follow-up) |
| D16 | Widget tones come from semantic tokens | The MUI palette bypassed the theme's contrast-checked status tokens |
| D17 | L71's footer order stays (primary left, declines right) inside the measure | Decided order; the defect was the width, not the order |
| D18 | A published widget card uses the transcript block geometry (6 px scaled corner, 7 × 10 padding) | L69: every Desktop transcript block shares one padding and corner; request cards are not transcript blocks and keep the panel radius |

## 12. Follow-ups (not part of T15)

- `Action` and `ChromeAction` still fade disabled primaries; adopt §3.3
  globally in the primitives.
- Retire the Desktop delegated-input strip once the banner and Run
  Configuration Context cover every child input kind.
- Keyboard slots for the document card's Open Review and Bilingual actions
  (today reachable through the transcript's `Tab` stops).

## 13. Implementation notes

- Native option inputs carry a structural marker, not the Provider's option
  value. The scoped key handler picks by stable visual ordinal; the host still
  resolves and encodes the original value. The note slot is the next sibling
  of the option group inside the question block (so a textarea is not exposed
  as a member of an ARIA radio group).
- On Desktop, compact text-answer fields opt out of the separate native-input
  Vim editor and use the dialog's field cursor instead. This keeps form J/K
  navigation and the two-stage Escape consistent regardless of the composer
  Vim preference. Change course keeps its existing immediate Back/submit
  grammar.
- Modified Enter with no valid form submission suppresses a focused button's
  native activation default, so it cannot accidentally press Allow or Decline.
  No permission or call is submitted by that chord. Space on the form's
  native controls remains native; the workspace's command leader still owns
  Space outside those controls and the modifier prefix remains available.
- The explicit Provider-supplied Change course option keeps its original
  ordinal. A synthesized course action (for a Provider with only a decline
  option) remains after the Provider's choices, as before.
- Preview wells keep their 220 CSS px touch bound as well as the 220 design px
  Desktop bound. Mobile uses physical 44 px targets and 16 px editable text;
  the remaining shared geometry follows the UI unit.
- The unchanged `ChromeAction` API has no arbitrary data-attribute slot.
  The published widget's Open adapter marks the actual ChromeAction button
  after mount, keeping the existing focusable `data-widget-open` contract
  without adding a wrapper focus stop or modifying the primitive.
- The gallery pins the same production default UI root for both before and
  after, supplies an installed-Provider fixture, and waits for lazy Markdown
  to settle. The before capture was repeated at the unchanged base to correct
  the initial unscaled capture, use a compact read-only example and match the
  Context pane's measure. Trusted question-form acceptance uses an isolated
  second page with the actual attention hub/dock and a captured wire, leaving
  the original permission-acceptance scenario and its assertions intact.
- Run Configuration already treats the generic dialog field-cursor marker
  as a cursor of its outer pane. A Normal widget field inside Context keeps
  the same helper-driven focus target but drops that outer marker; its own
  InputBase paints the control focus. This leaves the card's J/K and I/A
  grammar with the card without changing the Run Configuration router.
- Mobile widget and document buttons retain MUI's small-button component; the
  local coarse-pointer rule keeps the required physical 44 px minimum above
  the theme's generic 40 px small-button floor.
- Desktop's native fullscreen guard (`desktopNativeEscapeGuard.ts`) cancels
  every plain Escape in capture before React sees it. The widget form and the
  Peek handler therefore treat a cancelled Escape as unhandled (the
  transcript reader's rule) and ignore keys from portalled layers by DOM
  containment. Browser fixtures install the guard the way `DesktopApp` does,
  from a parent effect after the command provider's listener.
- A request card keeps its action bar in view: a Desktop form body is the
  card's one shrinkable child (`data-widget-scroll-body`, at most
  `min(50vh, 420px)`, with `ScrollEdges`), and a plain question's prose is
  bounded like the evidence well. Header, evidence and action bar keep their
  size.
- A required note row draws the required mark as its field's end adornment
  and marks the input `aria-required`.
- Published nodes: a data status pill shrinks and ellipsizes inside its card;
  rendered Markdown does not use `pre-wrap` (the renderer keeps newline text
  between blocks); bars set `transition: none`; a section hides only its own
  summary glyph; nested cards follow their stack's `align` (only top-level
  frames align to the start).
