---
description: Read before changing any Matrix surface, color, size, motion, notice or visual baseline.
---

# Matrix design

Matrix's part of the Columbus project design standard
(`ux-design/PROJECT-DESIGN.md` and `ux-design/PRINCIPLES.md` in the Columbus
repository). Only what is Matrix's own is stated here; longer contracts are
linked, not repeated.

```json design-check
{
  "app": "tool",
  "mode": "warn",
  "tokenSources": [
    "web/src/ui/themes/matrixTheme.ts",
    "web/src/ui/themes/lilacGarden.ts",
    "web/src/ui/themes/community/ayu.ts",
    "web/src/ui/themes/community/catppuccin.ts",
    "web/src/ui/themes/community/dracula.ts",
    "web/src/ui/themes/community/everforest.ts",
    "web/src/ui/themes/community/github.ts",
    "web/src/ui/themes/community/gruvbox.ts",
    "web/src/ui/themes/community/kanagawa.ts",
    "web/src/ui/themes/community/nord.ts",
    "web/src/ui/themes/community/one.ts",
    "web/src/ui/themes/community/rosePine.ts",
    "web/src/ui/themes/community/solarized.ts",
    "web/src/ui/themes/community/tokyoNight.ts",
    "web/src/ui/themes/community/vitesse.ts"
  ],
  "components": ["web/src", "components/app-shell"],
  "colorLiterals": 57,
  "charts": true
}
```

## Positioning

A `tool` for one person who runs many coding agents on several Machines, all day
([`docs/ux-principles.md`](../../docs/ux-principles.md)). In the order the
layouts favor:

1. Read an agent's reply and send the next prompt.
2. See which session needs an answer, and give it.
3. Review the changes a session made.

Desktop and touch are separate layouts over the same state, not one responsive page.

## Brand

- Accent: emerald, `#0a6f47` light and `#3ccf8a` dark. Success is a leaf green,
  so "selected" and "passed" never look the same.
- Logo: the Mini-Console mark
  ([`docs/branding-and-app-icons.md`](../../docs/branding-and-app-icons.md)). It
  does not change with the theme. Provider marks keep their own colors.
- Character: a graphite console. Dense, quiet, keyboard-labelled; color is a signal.
- Replaced: the lilac default, now the optional theme Lilac Garden, and the
  switchable app icons.

## Tokens

[`docs/design/color-system.md`](../../docs/design/color-system.md) owns the full
set. A theme declares a small palette; `web/src/ui/themes/resolve.ts` derives the
rest. The table is the resolved default theme, `matrix-light` and `matrix-dark`.
Sizes come from `web/src/ui/tokens/designTokens.ts`.

| Token | Source | Light | Dark |
| --- | --- | --- | --- |
| `surface.canvas` | `surface.canvas` | `#f2f4f4` | `#0f1316` |
| `surface.panel` | `surface.panel` | `#fbfcfc` | `#161b1f` |
| `surface.elevated` | `surface.elevated` | `#ffffff` | `#1d2328` |
| `text.primary` | `text.primary` | `#151b1e` | `#dde5e1` |
| `text.secondary` | `text.secondary` | `#424f52` | `#a7b4b0` |
| `text.muted` | `text.muted` | `#5d6a69` | `#7b8985` |
| `border.subtle` | `border.subtle` | `#121a1d @ 8.5%` | `#e3ece8 @ 7.5%` |
| `border.strong` | `border.strong` | `#121a1d @ 16%` | `#e3ece8 @ 15%` |
| `accent.solid` | `accent.solid` | `#0a6f47` | `#3ccf8a` |
| `accent.onSolid` | `accent.onSolid` | `#ffffff` | `#0f1316` |
| `accent.fg` | `accent.fg` | `#0a6f47` | `#3ccf8a` |
| `accent.bg` | `accent.bg` | `#0a6f47 @ 9%` | `#3ccf8a @ 15%` |
| `status.info.fg` | `status.info.fg` | `#1d5f97` | `#68ade0` |
| `status.info.bg` | `status.info.bg` | `#1d5f97 @ 9%` | `#68ade0 @ 15%` |
| `status.success.fg` | `status.success.fg` | `#4c6a0c` | `#a5ca62` |
| `status.success.bg` | `status.success.bg` | `#4c6a0c @ 9%` | `#a5ca62 @ 15%` |
| `status.warning.fg` | `status.warning.fg`, derived | `#8d5500` | `#e0b260` |
| `status.warning.bg` | `status.warning.bg`, derived | `#ffe0c2` | `#362502` |
| `status.error.fg` | `status.error.fg`, derived | `#b42f37` | `#ec7c76` |
| `status.error.bg` | `status.error.bg`, derived | `#ffdddb` | `#401d1b` |
| `focus.ring` | `focus.ring` | `#0a6f47` | `#3ccf8a` |
| `type.base` | `UI_TYPE.base` at the default font scale | `12.5px` | same |
| `type.touchInput` | touch root font size | `16px` | same |
| `radius.control` | `UI_RADIUS.control` | `6px` | same |
| `radius.panel` | `UI_RADIUS.panel` | `8px` | same |
| `touch.default` | `UI_TOUCH_TARGET.frequent` | `44px` | same |
| `touch.primary` | `UI_TOUCH_TARGET.primary` | `48px` | same |
| `motion.instant` | `UI_MOTION.instant` | `90ms` | same |
| `motion.fast` | `UI_MOTION.fast` | `140ms` | same |
| `motion.sheet` | `UI_MOTION.sheet` | `240ms` | same |
| `chart.series1` | `chart.series1` | `#0a6f47` | `#3ccf8a` |
| `chart.series2` | `chart.series2` | `#1d5f97` | `#68ade0` |
| `chart.series3` | `chart.series3` | `#4c6a0c` | `#a5ca62` |
| `chart.series4` | `chart.series4` | `#8f5600` | `#e0b260` |
| `chart.series5` | `chart.series5` | `#b73239` | `#ec7c76` |
| `chart.series6` | `chart.series6` | `#0c6a68` | `#7fd4c6` |
| `chart.series7` | `chart.series7` | `#814283` | `#aebfff` |
| `chart.series8` | `chart.series8` | `#7448a9` | `#e8957f` |
| `chart.grid` | `chart.grid` | `#121a1d @ 8.5%` | `#e3ece8 @ 7.5%` |
| `chart.axis` | `chart.axis` | `#5d6a69` | `#7b8985` |

- **Other themes** are not in the table. `web/src/ui/themes/resolve.test.ts`,
  `toolStatusContrast.test.ts` and `communityThemes.test.ts` hold every theme to
  the contrast matrix in color-system section 4, and `colorGuard.test.ts` rejects
  a color literal outside the theme definitions.
- **Before the bundle loads**, `web/index.html` and `web/passkey.html` repeat the
  default canvas and text values. A changed token updates them in the same commit.
- **Literals left over**: about half of the 57 are test pages and issue numbers such
  as `#110`; the rest are the lightbox, sheet and drawer shades in
  `components/app-shell`, Provider marks and black or white in color math.
- **Scale**: desktop chrome is written in pixels at the default font scale and
  follows the user's font size through `uiSize`.

## Layout

| | iPhone | iPad | Desktop |
| --- | --- | --- | --- |
| Sessions | Drawer, swiped from the left | Drawer | Left column, foldable |
| Agent and Review | Two pages, swiped | Two pages | Tabs and split panes |
| Frequent controls | Bottom workbench and composer | Same | Visible, each with its key |
| Session options | Bottom sheet | Bottom sheet | Popover or dialog |

The pointer and the width choose the layout. Contracts:
[mobile spatial presentation](../../docs/mobile-spatial-presentation.md),
[composer and transcript](web/composer-transcript-and-mobile.md),
[desktop layout](web/desktop-layout-and-controls.md),
[desktop keys](web/desktop-cockpit-and-shortcuts.md).

## Components

Shared parts live in `web/src/ui`; who owns what is in
[`docs/design-primitives.md`](../../docs/design-primitives.md). Nothing the person
is reading or about to press moves on its own
([`docs/ui-continuity.md`](../../docs/ui-continuity.md), rule 3). The parts that
keep this:

- `ApprovalOverReader`: on desktop an approval or question appears at once above
  the control row, over the transcript. `StatusOverReader` does it for a stopped agent.
- `useArrivalPressGuard`: a request that appears by itself ignores every pointer or
  touch press that began before it had been on screen for 600ms.
- `useDeferredSidebarOrder`: a new order, or a session made elsewhere, waits while
  someone uses the session list. `useHeldWhile` does it for one value.
- `PaneControlDock`: its controls keep their place when a neighbor's width changes.
- `ServiceGate` and `serviceMark` (`web/src/service`): a function the new Matrix does
  not have yet stays in its place, disabled, with the reason on hover, tap and focus.
- Status marks sit in fixed slots; facts that come and go follow lasting ones.
- A reader at the end of a transcript follows new output. Nobody else is moved.

## Agent operations

Agents use Matrix MCP first and its CLI where MCP does not reach
([`docs/agent-api.md`](../../docs/agent-api.md)). Only a person answers approval
requests, signs in, submits credentials, changes accounts, or widens a session's tools.

## Verification

`nix develop -c just visual-test` runs the production Web app on the mock
server of the stories, with the clock, data, fonts and browsers fixed: iPhone 402x874 and
iPad 834x1194 in WebKit, desktop 1512x982 in Chromium.

- Images, light and dark: session, session list, Review, a sheet, a dialog, and
  every notice that appears by itself. Baselines are in `tests/visual/baselines/`;
  `just visual-test --update-snapshots` accepts an intended change.
- Geometry: no sideways overflow, no overlapping controls, touch targets, and the
  last row clear of the bottom chrome.
- Displacement, 0px: connection, version, machine, provider, approval and question
  notices, toasts, queue and draft rows, changes in the session list, loading, and
  a streaming reply while the reader scrolls or types.
- Focus on the start page: a highlight, a focused field or an open menu stays through
  a save, a dropped connection and session updates. A field that cannot change right
  now is held with `aria-disabled`; `disabled` would drop its focus.

It is a recipe of its own because it takes longer than the gate allows. Run it for
any change under `web/`, and look at the images. `just design-check` runs in the gate.
A real iPhone is still needed for the keyboard, IME, swipe and safe areas
([`web/src/mdlive/PITFALLS.md`](../../web/src/mdlive/PITFALLS.md)).

## Exceptions

None.

## Open questions

- `text.muted` in dark: Matrix requires 3:1 for metadata, the standard 4.5:1.
- Touch controls under 44px: the Machine chip, Shell rows, "Replace or fork", the
  Reload actions, and the approval and question buttons.
- Which directions the owner rejected, beyond the two replaced ones under Brand.
- On first load the transcript shows plain text until the Markdown chunk arrives,
  and earlier turns shift once.
- On touch, a queue row or draft appearing while the reader is at the end lifts the
  transcript, so its last line stays visible. A floating row would cover that line.
