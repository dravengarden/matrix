---
description: Mobile swipe and composer performance diagnosis, isolated Chrome measurements and regression checks.
---

# Swipe and composer performance evidence for Web 98ba8b5fa

Hawk served `cowboy-v1797083896` from `/run/cowboy-web/sw.js`. The
`web/` tree at investigation revision `68a2e947e` was identical. This
report records diagnosis only. All source locations below are under
`web/src/` at that revision.

## Field evidence

The Service pilot was enabled for all surfaces. Both daily and observe
timers were active. The 30-day, 16 MiB performance store reported 18
capacity evictions. UI logs had a 14-day, 64 MiB limit. The seven-day
Matrix diagnostics overview hit query and retention limits. The previous
closed daily report predates this build. I used the installed
`cowboy-frontend-performance-report --directory /var/lib/matrix/frontend-performance --all --from-ms 1797083896000 --to-ms 1797085993000`
and kept only the exact build above (December 12, 2026, 13:58:16–14:33:13 UTC).

- macOS WebKit recorded 105 long composer keydowns. Six input delays
  exceeded 500 ms, including one above 750 ms. Delivery was 74.5%.
  The long-input observer selects events lasting at least 50 ms
  (`frontendPerformanceSignals.ts:76–88`). These are counts from a
  selected tail. They cannot establish INP or the fraction of slow keys.
  The separate sampled input monitor recorded 29 IME frames and two
  ordinary frames, all within 33 ms. It samples at most every twentieth
  input with a one-second interval (`frontendPerformanceSignals.ts:25–42`).
- Of 351 macOS WebKit active stalls, 56 exceeded 500 ms (76.5% delivery).
  Three context observations over 500 ms were marked typing or IME,
  stream inactive and zero React commits. These histograms cannot be
  joined to individual keydowns. Streaming cannot explain every stall.
  Only three stream peak frame gaps were available. iOS WebKit had four
  boot stalls and four UI responses, with no swipe or input cohort.
- The 24-hour UI anomaly query found five transcript anchor records,
  four unexpected jumps and one detach snapback across builds. Network
  errors and dropped diagnostics also occurred. No incident or log
  established a swipe-linked asset failure. No field signal here measures
  blank pixels, per-swipe dropped frames or a usable INP or long animation
  frame distribution. No field percentile passes all coverage checks.

## Isolated Lab

Chrome 151.0.7922.71, disposable headless profile, fictitious intercepted
origin, synthetic data only. Use the repository CDP fixture and
`desktopPerfBrowserFixture.tsx` with 500 sessions, 32 busy and the 600-item
JANK timeline. For Mobile, use a 390 × 844 CSS pixel viewport at DPR 1,
touch emulation, a touch SurfaceScope, MobileApp and a session pick for
perf-000. Use Desktop at 1366 × 768. Set CDP CPU throttling to 4× after
mount. Separate timing, geometry probes, React hook counts and 250 µs V8
sampling. The disposable harness was removed.

Hawk one-minute load ranged from about 22 to 65 and CPU pressure
some avg10 reached 47%. **All timing runs are invalid for acceptance.**
Times below identify expensive paths under stress. They cannot predict
device latency. The stock `PERF_JANK=1 PERF_SCENARIOS=type-idle,type just desktop-perf-profile <endpoint> <output> --trials 2`
also returned invalid. Its unthrottled 1920 × 1080 long-prompt trials
recorded 4 and 0 idle long tasks versus 22 and 21 during mixed traffic.
Scenario durations differ.

## A. Swipe stalls reproduced, white frame unconfirmed

Drag at y=390 from x=338 leftward or x=52 rightward in fourteen 20 px
steps. Release and wait 650 ms. Repeat left, left, right, right to visit
Review, open and close its drawer, and return to Agent. Then repeat
the pager and open and close Sessions. Inspect moving layer bounds,
screen captures and the cost of native geometry getters.

**High confidence in a forced layout on the gesture path.** The pager
promotes and translates both pages (`mobile/shell/MobileProductShell.tsx:197–207,435–451`).
It sets the moving attribute and synchronously broadcasts start at
lines 227–232. The drawer does the same at `mobileSpatialDrawer.ts:255–267`.
The selectors in `mobilePresentationMotion.ts:39–45,84–119` change overflow,
containment and hit testing. On that same stack, even the offscreen
transcript calls `tracker.onGestureActivity(..., sGeom(), ...)`
(`transcript/transcriptScrollListeners.ts:71`). The first read of
`el.scrollTop` forces pending style/layout work
(`transcript/transcriptScrollCore.ts:203–211`). Removing the attributes
at release precedes another synchronous read through `saveViewport`
(listeners lines 96–100, core lines 290–292).

| Full-shell trace, successive pager crossings | Start scrollTop | End scrollTop |
| --- | ---: | ---: |
| Agent to Review | 124 ms | 142 ms |
| Review to Agent | 111 ms | 110 ms |
| Agent to Review | 106 ms | 124 ms |
| Review to Agent | 115 ms | 111 ms |

The last three crossings each included a 167 ms rAF gap. Drawer
starts varied (8–29 ms when observed). One Review drawer transition
also spent 336 ms in MUI Tabs getTabsMeta reading a bounding rectangle.
A blocking read delays JS-driven transforms. Moving a read alone may
shift work into paint, so measure full frames after any change.

**Low confidence assigning the white flash to that stall.** CDP delivered
1,018 frames in the Agent drawer fixture, 324 in the full pager and 292
with Review replaced by a live wrap-off CodeViewer. Every 195 × 422 JPEG
contained at least 996 pixels at or below 75% gray. Mid-drag screenshots
showed adjacent content. The transcript retained 20 keyed rows at sampled
endpoints. CDP can miss frames and this check cannot detect a partial tile
loss. The full Review fixture displayed its directory prompt. Its warm
bundle does not exercise a production service worker or a cold chunk miss.

Both pages stay mounted with opaque backgrounds, and Review alone has
a visible Suspense fallback (`mobile/shell/MobileProductShell.tsx:596–649`,
`mobile/review/MobileReviewPage.tsx:68–84`). No evidence implicated a
keyed remount or content-visibility. In a separate 1,000-line source
fixture, a 2,799 px CM6 scroller inside a 390 px viewport panned
0 → 332 → 0 → 265 → 0 px while the Agent transform stayed at −390 px,
the same scroller remained connected and 65 lines were mounted.
This matches `touchGestures.ts:128–139` and
`mobile/review/CodeViewer.tsx:236–240`. Desktop horizontal wheel samples
over the transcript and tab strip left the transcript connected. The
strip had no overflow. Native trackpad history navigation remains untested
(`desktop/DesktopTabStrip.tsx:287–301`).

**Candidate fix and verification.** Use the last valid geometry for
gesture telemetry, capture required anchors before style changes, and
checkpoint after layout with session and gesture guards. This should
remove the synchronous flush at claim and release. Preserve follow,
detached scroll position, interruption recovery and native code panning.
On physical iPhone record the same gestures with screen video and
Instruments Core Animation and Web Inspector. Compare opaque page edges,
layer rasterization and frame gaps with a cold and warm Review. Check
whether the moving-only filter in `mobileCodeSurface.ts:85–90` coincides
with missing tiles before changing compositor settings. WebKit tile
loss remains a hypothesis.

## B. Typing stalls reproduced

Focus the editor, warm with one key and send 12 trusted CDP keydown/up
pairs with a 45 ms pause after each pair. Record event timestamp to
capture listener and to a second rAF callback. The latter is a paint
proxy. Use a separate pass for React counts. For IME, repeat n → ni → 你
with imeSetComposition then commit 你 four times.

**Mobile, high confidence.** Two idle runs each produced 12 long tasks
for 12 ordinary keys (63–77 ms across both runs). Double-rAF ranges
were 97–111 and 83–104 ms. Every key triggered a 25–29 ms textarea
scrollHeight read. A separate profile attributed 799 of 5,998 samples
to the getter under measureNativeOverflow. The React pass recorded
12 ComposerWorkspace renders, 276 MobileComposerAccessoryButton renders,
336 IconButtons and 324 Tooltips. No changed context providers or
per-key storage writes were observed. All 12 inputs reached the same
focused textarea.

The native textarea forwards changes (`ComposerTextarea.tsx:539–564`).
Mobile mirrors text in React (`Composer.tsx:124`,
`composer/useComposerDraftController.ts:318–319`). This updates toolbar
and format actions (`MobileComposerFormatActions.tsx:260–300`) and
runs the value-dependent layout effect (`ComposerTextarea.tsx:212–233`)
after DOM changes. Draft storage uses a 400 ms debounce
(`draftStore.ts:283–305`). The IME guard skipped the expensive read
during 16 composing inputs, with one long task. This does not establish
physical Chinese IME behavior or resolve PITFALLS #69.

Isolate native text updates from unrelated controls using stable callbacks
and derived button state. Coalesce overflow measurement and avoid repeated
reads on same-height input. Expect fewer control renders and forced
layouts. Regression risks include stale send state, multiline growth,
selection, completion and marked text. Keep native composition ownership.

**Desktop, high confidence for session broadcasts in Lab, moderate for
the reported symptom.** Two idle 12-key runs had zero long tasks and
maximum dispatch delays of 13 and 5 ms. Mixed stream runs (60 ms chunks,
250 ms session broadcasts) had 7 and 8 long tasks and maximum delays
of 331 and 267 ms. Every run delivered all 12 inputs. The mixed CPU
profile included 1,076 of 2,538 samples under performWorkOnRoot, 905
under renderRoot and 167 in GC. Idle typing committed no React updates
in the count window. The profile showed no CM6 reconfiguration hotspot.
Desktop disables the React text mirror
(`desktop/prompt/useDesktopPromptController.ts:56`). Vim was not varied
independently.

In separate 1.6 s traffic trials with 14 keys spaced by 60 ms, active
tokens alone produced 1, 1 and 0 long tasks, background tokens 0 and 0,
and session broadcasts alone 7, 7 and 6. One broadcast committed 281
Emotion Insertion components and 153 Boxes across sidebar, prompt and
transcript. One active token committed 84 and 56 respectively.
The fixture updates 32 sessions and periodically flips status
(`desktopPerfBrowserFixture.tsx:416–460`). The store commits the list
(`store/inbound.ts:273–283`). Status changes pass the shell comparator
(`sessionIdentity.ts:29–65`, `app/useAppLayoutState.ts:61`) and reach
multiple App consumers (`App.tsx:58–86`). Narrow subscriptions to
visible status and active-session fields and memoize stable chrome.
Expect less synchronous rendering ahead of input. Verify ordering,
badges, prompt readiness and transcript follow remain current. Native
macOS WebKit traces are still needed for the inactive-stream field tail.

## Fix results

I repeated the isolated Mobile Lab above on Hawk against `c5ab0fe7b`
and the fix. The pager probe wrapped dispatch of the start/end events
and counted native getters on those stacks. The typing probe counted
component function calls and textarea getters after one warm-up key.

| Work in the measured window | Before | After |
| --- | ---: | ---: |
| Four pager crossings, start / release events | 4 / 4 | 4 / 4 |
| Synchronous scrollTop reads at start / release | 4 / 8 | 0 / 0 |
| Accessory button renders for 12 keys | 276 | 0 |
| Textarea scrollHeight reads for 12 keys | 24 | 0 |
| Keys received with focus retained | 12 | 12 |

The pager retained 20 keyed rows. An added two-line insert grew the
textarea to 89 px in both runs. CDP composition n → ni → 你 committed
once with focus retained and the caret at offset 27. Short printable
ASCII edits use a conservative width budget. Potential wraps, newlines,
clears, resizes and uncertain glyphs still use native sizing outside IME
ownership. The compact editor subscribes to the live draft while the
toolbar follows emptiness, sendability and attachment changes.

A separate unthrottled Agent → Review → drawer → Review → Agent pass
counted eight bounding-rectangle reads under the repository tabs before
and zero after memoizing `ReviewRepositoryControls`. Opening the drawer
alone accounted for two reads, including one of 121 ms. The desktop
strip's wheel handler does not mount these MUI Tabs and was unchanged.

Hawk load exceeded 60. **Timing is invalid for acceptance.** In one
4× pair the eight expensive pager reads took 175–660 ms each before
the fix. Total textarea getter time fell from 546 ms to zero. Both
typing windows still recorded 12 long tasks (104–211 ms before,
69–98 ms after). These probes cannot establish device frame times,
physical iPhone IME behavior, or resolution of the reported white flash.
