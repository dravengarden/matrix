# Uninterrupted UI contract

Status: core product contract. Applies to every Matrix surface (Desktop,
Mobile, PWA, native shells). It specializes
[the core UX principles](ux-principles.md) for time and motion: a Matrix
user's work is never interrupted by the interface itself. Quantitative
budgets live in [the frontend performance budgets](../specs/ui/web/performance-budgets.md);
the visual primitives live in [the design system specification](design-system-spec.md)
§3.1 and §4.

## The principle

The interface always answers, never blanks, never jumps, never flickers and
changes at a natural pace.
Waiting on the network or the disk is shown, not felt: the user keeps reading,
typing and navigating while data arrives, and arriving data settles into
place without moving what they are looking at.

The five rules below make that testable. Each rule names the field signal that
proves it in production; a rule without a signal is a coverage gap to close,
not an exemption.

## Rule 1 — Always responsive (no dropped interaction)

- Input is acknowledged in the next frame. A keystroke, click, tap or shortcut
  must paint its first visible response (caret, pressed state, opened surface,
  selection, or a loading state in the target) within one frame where
  possible and within 100 ms at p95. Opening a modal, popup, menu, sheet,
  palette or pane is an input like any other.
- No main-thread task longer than 50 ms while the user is interacting
  (typing, IME composition, scrolling, swiping, an open `ui.response`).
  Recurring stalls of 500 ms or more outside cold boot are P0.
- Work that cannot fit a frame is split, deferred to idle time, moved off the
  main thread, or bounded to what is visible. Background activity (other
  sessions streaming, fleet broadcasts, telemetry, persistence) must never
  re-render or lay out UI the user is not looking at; see the render
  amplification invariants in the performance budgets §2.1.
- I/O never blocks an interaction: an action that needs the network or
  storage responds immediately with a pending state in place and completes
  asynchronously, preserving the accurate pending / failed / confirmed
  feedback required by the UX principles.

Signals: `ui.response`, `prompt.input`, `prompt.long_input`,
`main_thread_stall` (Blink and WebKit cohorts kept separate).

## Rule 2 — Progressive, never blank

- No white or empty screen, ever. Every navigation renders a shell
  immediately: from memory, the local replica, or the cache-first PWA boot
  shell. A daemon restart, a deploy, an offline device, or a failed chunk
  shows the cached shell with connection status in its fixed slot, never a
  blank document. Render errors land in an error surface with a recovery
  action, not an empty root.
- Content before placeholders: usable cached or stale data wins and is shown
  at once, then revalidated in place (stale-while-revalidate). A placeholder
  appears only when nothing usable exists.
- Placeholders are shaped like the content they stand for and use the
  canonical loading primitives (`LoadingLine`, `SkeletonConversation`,
  `SkeletonLine`/`SkeletonBlock`, `LoadingSweepBar`, `LoadingMark`). No custom
  spinners, no full-screen spinner over content that could have been drawn.
- Loading timeline, so fast loads stay quiet and slow loads stay legible:

  | Elapsed without usable content | Show |
  | --- | --- |
  | < 180 ms (`UI_MOTION.asyncSpinnerDelayMs`) | Nothing new; keep the previous content or the reserved empty region |
  | ≥ 180 ms | Content-shaped skeleton in the reserved region |
  | ≥ 1 s | Add a caption that says what is loading (`LoadingLine`) |
  | ≥ 8 s or failure | Keep what loaded; offer a retry action in place |

- Arrive progressively: render the first screen first (the visible rows, the
  newest messages), then fill outward. Each arriving part replaces its own
  placeholder in place; the rest stays interactive. Never hold the whole
  surface back until the slowest part arrives.

- A Replace or Fork send keeps one conversation on screen. The successor starts
  from the source history this device was already showing
  (`web/src/successorHandoff.ts`) with the sent message in place; its lineage,
  history page and bootstrap then confirm those rows without remounting them.
  The source keeps its Composer until the reader moves. `successor-switch` and
  `mobile-successor-switch` in `tools/idb-browser-conformance.ts` sample every
  frame: history never leaves, is never covered, and moves up at most once.

Signals: client boot and reload intents, `network.load.*` durations and
`network.anomaly.bootstrap_slow`, `client_read_failed`, viewport restore
outcomes, `signals.continuity.blank_page` (a boot or navigation that shows
neither shell nor content after 1 s).

## Rule 3 — Stable layout (no jumps)

- Nothing the user is reading moves unless they moved it. Mounting,
  updating or unmounting any element — a banner, toast, badge, image,
  loaded page, error, or an arriving message above the reading position —
  causes zero shift of the content in view.
- Reserve space before content arrives: fixed slots for transient state
  (design system §3.1, Zero-Reflow Transient Surface), intrinsic or reserved
  dimensions for images and media, skeletons with the final geometry, and
  token sizes instead of content-dependent heights for chrome.
- Insert relative to the user's anchor: older history and late content are
  added on the side away from the reading position, with the scroll anchor
  preserved (transcript: column-reverse reader and measured scrollback fill).
  Follow mode moves to new content only when the user is already following.
- Height animations of content containers are discouraged and ratcheted
  (`ci-static`); prefer opacity/transform within reserved geometry.

Signals: `transcript.scroll.anomaly.unexpected_jump`,
`transcript.scroll.anomaly.prepend_jump_recovered`, viewport restore offset
fallbacks, Blink LayoutShift where available, `signals.continuity.layout_jump`
for the fixed regions around the transcript, in every engine.

## Rule 4 — Calm (no flicker)

- A state shown is a state held. Do not oscillate between loading, content
  and loading again; do not flash a placeholder for a load that finishes
  quickly (Rule 2 timeline). Once a skeleton is shown, keep it for at least
  `UI_MOTION.asyncSpinnerMinMs` (280 ms) or until real content replaces it,
  whichever is later.
- Reconnects, revalidation and background refresh update data in place and
  never remount a surface, reset its scroll, focus or selection, or replay its
  entrance animation.
- Status indicators change only on meaningful transitions; debounce noisy
  sources (presence, sync, connection) so brief blips morph in their fixed
  slot rather than appearing and disappearing.
- Motion uses the design tokens' durations and easings, appears only where it
  explains a change, and respects `prefers-reduced-motion`.

Signals: `main_thread_stall` attribution and render-count invariants
(`ci-count`), connection lifecycle anomalies,
`signals.continuity.placeholder_reentry` (loading shown again for content
already displayed).

## Rule 5 — Natural pace (neither abrupt nor sluggish)

Content that changes while the user watches it — streaming transcript text, a
new message, a tool card finishing, a list re-sorting, a badge or counter
updating, a panel opening — must change at a pace the eye reads as one calm
motion. Too slow is felt as lag; too fast is seen as a flash. Both are defects.

- Below the perception floor, do not show a state at all. A visible state that
  lasts less than about 100 ms reads as a flicker: coalesce it away
  (Rule 2 timeline, Rule 4 minimum display) instead of animating it.
- Arrivals ease in, they do not pop. New rows, cards and surfaces enter with a
  short opacity/transform transition inside geometry that was already
  reserved: `UI_MOTION.instant` (90 ms) for small in-place changes such as
  state glyphs and badges, `UI_MOTION.fast` (140 ms) for rows, cards and
  popups, `UI_MOTION.sheet` (240 ms) for sheets, drawers and panes. Nothing
  that reports content exceeds 240 ms; exits are no longer than entrances.
- Streaming text grows at frame cadence: coalesce incoming deltas per
  animation frame and append in place, so text flows instead of jumping in
  chunks or flashing per token, and lines above never re-layout.
- Moves glide, not teleport: when visible rows reorder or shift, animate the
  displacement with a transform (FLIP) within the same token durations. Do not
  reorder or animate the row under the pointer, the keyboard cursor or an
  active scroll; defer until the interaction ends.
- Fast-changing values update at a readable rate: counters, timers, token
  counts and progress text refresh at most a few times per second and change
  in place with tabular numerals, never re-mounting their container.
- Motion never delays the work. Content is in the DOM and interactive at the
  start of its transition; transitions are interruptible (the latest state
  wins, no queued animations); input is never blocked by an animation; and
  only compositor properties (opacity, transform) are animated on hot paths.
- `prefers-reduced-motion: reduce` replaces movement with an instant change
  or a brief cross-fade; it never removes the information.

Signals: `transcript.stream` frame-gap peaks and `main_thread_stall` during
streaming (sluggish), render-count and coalescing invariants in `ci-count`
(flash and per-token churn), `signals.continuity.placeholder_flash` (a
placeholder on screen for less than 100 ms). Gap: status text and glyphs that
change twice within one blink are not counted, only placeholders.

## Field signals

`web/src/uiContinuity/` watches a real page for what the rules forbid. Its four
signals go through the content-free UI pipeline (`recordUiAnomaly`) and are read
with `diagnostics.ui_anomalies` and the code prefix `signals.continuity.`. They
hold closed names and rounded numbers, never a session, a text or a selector.
One place reports at most once in 30 s and a page at most 12 times per signal;
`count` is how often it happened there since its last report.

| Signal | Fires when | Fields |
| --- | --- | --- |
| `blank_page` | 1 s after a boot, or after the last of a run of session or workspace navigations, no shell or reader is mounted and the root (after a navigation: the reading area) holds nothing to see. The page was visible all along. | `phase`, `elapsed_ms` |
| `placeholder_flash` | A named placeholder was painted and gone within 100 ms, and the reader did nothing meanwhile. | `region`, `visible_ms` |
| `placeholder_reentry` | A conversation, the session list or the session pane shows its placeholder again after its content, with no navigation, no other reader mounted and no input in the second before. | `region`, `gap_ms` |
| `layout_jump` | The first sidebar row's place, the Composer, the first Desktop pane header or the Mobile navigation bar moved 12 px or more with no input, scroll of the list, resize, keyboard inset or focus change in the second before. | `region`, `shift_px`, `returned` |

A placeholder names its place with `LoadingSurface` (`ui/primitives/Loading.tsx`)
and passes the delay after which it is revealed, so a load faster than the
180 ms delay is no flash. A new place is a new entry in `loadingMarks.ts`. A
`SkeletonConversation` without a faded edge counts as the conversation.

`layout_jump` never reads geometry. An IntersectionObserver frames the last
known place of each region, and the browser calls back when the region leaves
that frame. References are taken anew once the page has been quiet for a second
after the reader's last action. After a move the region is located again 300 ms
later: `returned` says that it went back. It cannot see:

- a jump that starts and ends between two rendered frames, or a second one
  within those 300 ms;
- a move of less than 12 px, or in the second after any input, which includes
  all of continuous typing;
- a region partly out of view, such as the first row of a scrolled list, and
  a region that shrinks inside its old place;
- everything not on the list. The transcript has its own tracker.

`blank_page` cannot see a page whose script never ran, a hole in a view that
paints something else, a colour that hides its content, or a reader who is not
signed in: the pipeline has no owner to record it for.

Costs are `ci-count` contracts (`web/src/uiContinuity/cost.test.ts`): typing,
scrolling and streaming cause no geometry read and no React commit, and an idle
page keeps no timer, frame request or poll.

A Controller older than these codes takes the batch, stores each unknown code as
`signals.unknown_code` with the submitted name but without its fields, and
answers 204. No other record is lost, so the Web release may go first. The
codes stay in the existing `signals` domain, because the list of domains is a
registry rule of its own.

## Design tokens

Every loading, transient and motion element uses the shared primitives and
`web/src/ui/tokens/designTokens.ts` (`UI_MOTION` durations, easings and async
loading delays); continuity is not a reason for a local
spinner, colour, size or duration. Light and dark themes and reduced motion
are part of acceptance.

## Acceptance

A change that adds or alters a surface, a data path or a loading state must
show:

1. The surface on a slow network (throttled) and with the daemon stopped:
   shell visible, no blank frame, loading timeline as above, retry available.
2. Arrival of data and transient elements with zero shift of the viewed
   content (screenshots or geometry before and after).
3. No new render amplification or long task under the reference workload
   (`ci-count` invariant or Lab receipt).
4. Updates the user watches (streaming, arrivals, reorders, counters) change
   within the `UI_MOTION` durations, with no sub-100 ms flashes, verified in
   light and dark themes and with reduced motion.
5. The field signal that covers it, or the coverage gap recorded here.

Physical WebKit smoothness (macOS and iPhone) still requires device or field
evidence; Chromium Lab runs do not substitute for it.
