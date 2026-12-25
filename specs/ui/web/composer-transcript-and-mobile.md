---
description: Read before changing editor presentation, transcript scroll ownership, mobile drawers, keyboard geometry or shared sheet primitives.
---

# Composer, transcript and mobile spatial presentation

### req-wb8c01: Source mode is one device-wide presentation preference

The underlying composer document stays literal Markdown. Source mode disables live preview but retains other editor extensions. Compact, fullscreen, queue and draft editors share one persisted device preference; rendered message previews do not use it.

Source: `web/src/composerSourceMode.ts`, `web/src/composerExtensions.ts`.

- Verified-by: `test:web/src/composerSourceMode.test.ts::source mode is one persisted preference the whole app toggles`
- Verified-by: `test:web/src/composerSourceMode.test.ts::source mode omits the live-preview engine, keeping every other extension`
- Verified-by: `test:web/src/composerSourceMode.test.ts::every composer surface reads the same mode, and the preview never does`

### req-wb8c02: Only queue head may be presented as outgoing

An eligible confirmed queue head is shown as outgoing; followers remain Queue rows. An ineligible head must not be skipped. Reordering followers preserves the outgoing head on the wire; a departed row lingers only until echo, draft or grace expiry.

If the Machine refused a start for an earlier worker, the row keeps the reason and offers Reload session runtime. Only a person starts it, through the usual question.

Source: `web/src/outgoingDelivery.ts`.

- Verified-by: `test:web/src/outgoingDelivery.test.ts::only the confirmed queue head can be outgoing; every follower stays in Queue`
- Verified-by: `test:web/src/outgoingDelivery.test.ts::an ineligible head leaves the whole queue in the panel; never skip to a follower`
- Verified-by: `test:web/src/outgoingDelivery.test.ts::a refused start stays on its row with the reason and offers a reload`
- Verified-by: `test:web/src/outgoingDelivery.test.ts::reordering the visible followers preserves the outgoing head on the wire`
- Verified-by: `test:web/src/outgoingDelivery.test.ts::a row that left the queue lingers until its echo, a draft, or the grace ends`

### req-wb8c03: Transcript presentation yields to input

Canonical ACP state stays current; presentation interval is 50 ms idle, 100 ms while scrolling (240 ms activity window), 180 ms while typing (280 ms window) and 200 ms during composition. Longest active interval wins; composition is tracked by owner.

Source: `web/src/transcriptRenderPacing.ts`.

- Verified-by: `test:web/src/transcriptRenderPacing.test.ts::transcript presentation yields more main-thread time during scrolling`
- Verified-by: `test:web/src/transcriptRenderPacing.test.ts::later scroll activity extends the pacing window`
- Verified-by: `test:web/src/transcriptRenderPacing.test.ts::typing and composition take precedence over scroll pacing and settle independently`

### req-wb8c04: Live edge recycling is measured and bounded

Recycle only when following an overflowing transcript with more than 20 rows. Keep newest rows sufficient to cover measured viewport plus eight rows, at least 20. Unmeasured rows cannot prove viewport coverage; spacer uses measured heights with a median fallback.

Source: `web/src/transcriptLiveWindow.ts`.

- Verified-by: `test:web/src/transcriptLiveWindow.test.ts::live window stays off until the reader follows an overflowing tail`
- Verified-by: `test:web/src/transcriptLiveWindow.test.ts::live window grows with a tall viewport of compact rows`
- Verified-by: `test:web/src/transcriptLiveWindow.test.ts::unmounted or insufficiently measured rows cannot justify recycling`
- Verified-by: `test:web/src/transcriptLiveWindow.test.ts::typical recycled height is the median of measured rows`
- Verified-by: `manual:Run just cdp-browser-conformance <loopback endpoint> transcript-expansion-handoff; a queued automatic row batch cannot commit after native scroll ownership, while fresh idle and explicit expansion remain available.`
- Verified-by: `test:web/src/transcript/transcriptDetachedExpansion.test.ts::native scroll ownership publishes only actual transitions`

### req-wb8c05: Restoration must not mask useful content or local sends

Block only when loading with no items and no optimistic rows. New local delivery interrupts restore even at stable row count; older history prompts must not yank a detached reader to latest. Compare confirmed prompt sequence against all previously presented rows. A Desktop restore mask ends once the saved row holds its position for three frames; rows still mounting beyond that row must not extend it.

Source: `web/src/transcriptRestorePolicy.ts`.

- Verified-by: `test:web/src/transcript/useTranscriptAnchorEffects.test.ts::[PERF-CI-12] a held anchor reveals the transcript while off-screen rows are still mounting`
- Verified-by: `test:web/src/transcript/useTranscriptAnchorEffects.test.ts::[PERF-CI-12] rows that still move the anchor keep the transcript masked until it holds`
- Verified-by: `test:web/src/transcriptRestorePolicy.test.ts::history restore blocks only when there is nothing useful to show`
- Verified-by: `test:web/src/transcriptRestorePolicy.test.ts::a newly submitted prompt interrupts a saved viewport restore`
- Verified-by: `test:web/src/transcriptRestorePolicy.test.ts::a fresh local delivery is detected even when an echo keeps the count stable`
- Verified-by: `test:web/src/transcriptRestorePolicy.test.ts::an older prompt paged into a prompt-free tail does not pin`

### req-wb8c06: Restore has bounded seeking and a separate watchdog

PERF-CI-10/12: live desktop append defers geometry, while detached history
prepend recovers synchronously. Live-follow append performs zero synchronous
scrollHeight/clientHeight reads in the layout effect. Seek at most two
older pages, once per cursor; at <=800ms soft budget reveal non-destructive
settled/clamped offset. A separate <=1500ms watchdog works even with
stalled animation frames and no user scroll.

Source: `web/src/transcript/useTranscriptAnchorEffects.ts`.

- Verified-by: `test:web/src/transcript/useTranscriptAnchorEffects.test.ts::[PERF-CI-10] desktop live append defers geometry, but detached history prepend recovers synchronously once`
- Verified-by: `test:web/src/transcript/useTranscriptAnchorEffects.test.ts::[PERF-CI-12] older anchor seeks at most one page per cursor and two pages total`
- Verified-by: `test:web/src/transcript/useTranscriptAnchorEffects.test.ts::[PERF-CI-12] a late geometry change at the soft deadline keeps a reachable detached position`
- Verified-by: `test:web/src/transcript/useTranscriptAnchorEffects.test.ts::[PERF-CI-12] watchdog reveals transcript with no animation frames and reports once`

### req-wb8c07: Tool breath stays in ordinary paint flow

Running tool cards animate paint properties rather than compositor transforms, opacity or filters that may leave stale WebKit layers in the scroller. Completed cards stay neutral and pending/in-progress indicators show a spinner.

Collapsed tool rows preserve bounded ordinary argument text without a short width-independent cut. Adjacent calls of the same identity may share a heading, but every child keeps its own canonical row key, status, actions and inspector access; prose or another tool ends the group.

On both Desktop and Mobile, transcript records with a leading glyph (tool
kind and grouped status dots, thought steps, compact task/activity and
lifecycle/status rows, and the live waiting indicator) reserve one scaled
square at the same inset from the reader's content edge. Centre the glyph
on the first text line, not the whole card; compensate for a physical
card border in its padding. Brand marks and semantic dots may be optically
smaller within that square. Preserve trailing status/disclosure alignment,
touch targets, glyph-free prose bubbles, and intentional centred context
boundaries. The lane and its glyphs follow the global font scale.

Source: `web/src/toolBreath.ts`, `web/src/tools/rowSummary.ts`, `web/src/transcript/transcriptToolRun.ts`, `web/src/transcript/transcriptRowChrome.ts`.

- Verified-by: `test:web/src/toolBreath.test.ts::a running tool card animates only non-compositor paint properties`
- Verified-by: `test:web/src/toolBreath.test.ts::only a running card animates, completed cards stay neutral, and statuses stay visually distinct`
- Verified-by: `test:web/src/toolBreath.test.ts::ToolStatusSlot and ToolStatusChip render a loading spinner for both in_progress and pending tools`
- Verified-by: `test:web/src/tools/rowSummary.test.ts::collapsed arguments preserve all ordinary text; only pathological fields hit the safety cap`
- Verified-by: `test:web/src/tools/shellPreview.test.ts::collapsed shell previews do not retain an oversized source as a cache key`
- Verified-by: `test:web/src/tools/shellPreview.test.ts::collapsed shell preview memo releases cold text under a byte budget before the entry cap`
- Verified-by: `test:web/src/shellFormatter.test.ts::shell display memo releases cold commands while preserving the hot promise`
- Verified-by: `test:web/src/shellFormatter.test.ts::shell display memo releases raw text by byte weight before its entry cap`
- Verified-by: `test:web/src/tools/rowSummary.test.ts::grouping preserves keys, interruptions by prose, and individual statuses`
- Verified-by: `manual:Run the transcript-glyphs and background-line browser conformance suites with pinned Firefox and Chromium in light and dark; measure the actual first-line glyph lane across row kinds and font scales.`

### req-wb8c08: Drawer motion retains touch and scroll ownership

Sessions phone drawer leaves a 44 px dismissal target; live progress follows the finger, publishes ownership only by attribute presence, and clamps rubber-band overscroll. Preserve a current row already in the comfort band; otherwise position it above centre, clamped to list bounds.

Source: `web/src/mobileDrawerMotion.ts`.

- Verified-by: `test:web/src/mobileDrawerMotion.test.ts::Sessions leaves a 44px dismissal target while using the phone width`
- Verified-by: `test:web/src/mobileDrawerMotion.test.ts::drawer progress attribute is presence-only ownership`
- Verified-by: `test:web/src/mobileDrawerMotion.test.ts::mobile drawer progress clamps rubber-band overscroll`
- Verified-by: `test:web/src/mobileDrawerMotion.test.ts::session drawer preserves a current row already in the comfort band`
- Verified-by: `test:web/src/mobileDrawerMotion.test.ts::session drawer positions an offscreen current row above centre`

### req-wb8c09: Spatial swipe keeps heavy content unclipped

Keep clipping and shadows off the heavy translated surface; swipe claim dismisses software keyboard and publishes pager ownership synchronously. A rerendered start node or second contact cannot strand the gesture; unclaimed long-press selection releases gesture ownership.

Source: `web/src/mobileSpatialDrawer.ts`, `components/app-shell/spatial-drawer.ts`.

- Verified-by: `test:web/src/mobileSpatialDrawer.test.ts::mobile drawer keeps clipping and shadows off the heavy surface`
- Verified-by: `test:web/src/mobileSpatialDrawer.test.ts::spatial drawer swipe dismisses the software keyboard on claim`
- Verified-by: `test:web/src/mobileSpatialDrawer.test.ts::Agent drawer publishes pager ownership synchronously`
- Verified-by: `test:web/src/mobileSpatialDrawer.test.ts::drawer and pager settle a stream whose start node was re-rendered`
- Verified-by: `test:web/src/mobileSpatialDrawer.test.ts::a second contact cannot restart or strand a claimed drawer swipe`
- Verified-by: `test:web/src/mobileSpatialDrawer.test.ts::an iOS long-press selection releases an unclaimed drawer and pager`

### req-wb8c10: Keyboard baseline is independent of transient viewport collapse

Detect overlap and joint resize only with editable focus. Ignore a one-frame collapsed visual viewport; remount while expanded must not learn the keyboard-sized resting height. PWA inset uses painted geometry rather than stale innerHeight.

Source: `web/src/keyboardGeometry.ts`.

- Verified-by: `test:web/src/keyboardInset.test.ts::keyboard geometry detects third-party IME joint viewport resize`
- Verified-by: `test:web/src/keyboardInset.test.ts::keyboard geometry ignores layout changes without editable focus`
- Verified-by: `test:web/src/keyboardInset.test.ts::keyboard overlap ignores a one-frame collapsed visual viewport`
- Verified-by: `test:web/src/keyboardInset.test.ts::expand-collapse remount must not learn the keyboard-sized rest height`
- Verified-by: `test:web/src/keyboardInset.test.ts::PWA inset follows the painted box, not a stale innerHeight`

### req-wb8c11: Shared sheet primitives preserve touch-through space

Sheet drag paints the pointer sample without frame lag. Cover sheets clear the host-published iPad PWA top inset. Overlay footer blank space passes hits to the scroll body, while islands and ordinary shelves remain interactive.

Source: `components/app-shell/bottom-sheet.tsx`, `components/app-shell/detent-sheet.tsx`.

- Verified-by: `test:components/app-shell/detent-sheet.test.ts::drag paints the pointer sample without a frame of lag`
- Verified-by: `test:components/app-shell/detent-sheet.test.ts::cover sheets clear Matrix's iPad PWA top inset when the host publishes it`
- Verified-by: `test:components/app-shell/detent-sheet.test.ts::overlay footers pass blank space to the scroll body and keep ordinary shelves interactive`
- Verified-by: `test:components/app-shell/bottom-sheet.test.ts::floating footer alignment rows pass hits through while islands retain them`
