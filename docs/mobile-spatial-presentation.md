# Mobile spatial presentation

Status: **core product requirement**
Scope: Matrix Mobile PWA — Sessions/Review drawers, product pager, Transcript
paint budget, Code Review, composer chrome, and iOS hit-testing
Non-goal: Desktop workspace layout, CM6 IME/caret (see
[`web/src/mdlive/PITFALLS.md`](../web/src/mdlive/PITFALLS.md)), or Provider
package UI

**A horizontal swipe that tracks the finger without dropped frames is a
core Mobile requirement, not polish.** It applies equally to Agent
transcript, Review README, Review source/diff (CodeMirror), both
drawers, and the Agent↔Review pager. A surface that is correct at rest
but hitchy while sliding is unfinished. The iOS app is the same JS
drawer; if it feels less 1:1 than Safari/PWA, the document
`WKWebView.scrollView` is the first host to check (`delaysContentTouches`
and `canCancelContentTouches`), not a missing JIT switch.

This document is the strategy that later Mobile motion, Transcript, and
Code Review work must follow. It records what survived device review,
not every attempt.

## 1. Product model

Mobile is a single-task product. The workspace peeks as an opaque page. A
horizontal swipe reveals Sessions on the left or Review on the right. Agent
and Review are adjacent product pages, not two layouts of one page.

Obsidian Mobile is the existence proof for **finger-tracking** and **settle
feel**. It is not a license to copy every visual choice. Matrix's Sessions
rail travels with the peek (`offset - width`) because a pinned rail felt
frozen under the page. Do not re-pin the rail to "match Obsidian" without
an explicit product request.

```text
gesture root (shell)
├── rail (Sessions or Review)     complementary translate
├── mask                          same peek translate
└── peek
    ├── transcript surface        peek translate
    ├── frost slab                peek translate
    ├── composer + navbar         peek translate (own layers)
    └── dim (paint only)          peek translate
```

## 2. Invariants

0. **Swipe must not jank, and the code pane must not flash.** Wrap-on
   Review source (no horizontal bar) is a workspace swipe, like README.
   Wrap-off source keeps the native horizontal pan. Do not hide the
   editor or snapshot it to a canvas.
1. Drag is 1:1 `translate3d`. Do not interpolate finger tracking with CSS
   `transition` on `transform`.
2. Release is compositor settle: `cubic-bezier(0.32, 0.72, 0, 1)`, about
   260–360 ms. Do not run a JS spring on every frame of the settle.
3. The peek is full size and unscaled. Dim the workspace; do not `scale()`
   it.
4. iOS pins bottom chrome of a transformed viewport-sized box. Composer and
   navbar are siblings of the transcript surface and receive the same peek
   matrix. Do not put them inside a full-screen transformed ancestor.
5. Transcript scroll is `column-reverse` and must never be JS-virtualized.
   Recycle by replacing older **mounted** rows with a measured spacer while
   the reader follows the live edge.
6. The peek is already one compositor layer at rest. Collapse per-row
   `contain` on `[data-mobile-drawer-surface] [data-key]` standing, and
   arm hold + peek `will-change` on finger-down. The horizontal claim only
   writes `translate3d` and freezes overflow. Do not add or remove
   `backdrop-filter` on the dedicated frost follower during a drawer
   swipe — toggling it rebuilds that layer on the first tracking frames.
7. Chrome hit-testing and chrome paint are different layers. Never resize a
   painted veil after settle to fix taps.
8. Chrome Blink on the Mac debug profile cannot prove iOS pin, IME, or
   visual-viewport bugs. Ship after a PWA Update and physical-device check
   for those classes.
9. **A chrome or toggle change in a swipe surface is a swipe-path change.**
   Intermittent hitch is assemble-at-prepare: iOS relocates nested
   compositor tiles inside the peek's `translate3d`. Moving a button,
   adding a switch, or restyling the Review header is in this class even
   when the gesture math is untouched.
10. **A claimed horizontal swipe dismisses the software keyboard.** The
    keyboard is a viewport overlay and does not travel with `translate3d`.
    After the first tracking transform, blur inside that same `touchmove`
    when the Agent→Code pager locks or a spatial drawer is claimed. Do not
    wait for settle/`inert`, and do not defer the blur to rAF — iOS only
    treats it as the originating gesture in that event.
11. **A render inside the peek must not replace the node a finger is on.**
    Touch events stay targeted at the start node; once React detaches it,
    iOS delivers the rest of the stream to a node with no ancestors, so
    the drawer/pager root never sees touchend and the peek freezes
    part-way open with `data-mobile-drawer-moving` leaked. Keep renderer
    identities stable (Markdown `components`, host callbacks behind a
    ref), and keep `followDetachedTouchStream` wired in both recognizers
    as the backstop.
12. **A claimed swipe survives a second contact, and a stranded offset
    heals itself.** iOS opens a fresh `touchstart` for every extra
    contact, a palm included. Rebuilding the recognizer there loses
    `locked`, so the touchend that follows takes the never-claimed path,
    no settle runs, and the page keeps its inline tracking transform —
    a peek wedged between two products until reload, because nothing
    else owns that transform. Ignore additional contacts while a swipe
    is claimed, settle an orphaned claim when a new single contact
    arrives, and reconcile an offset that is neither rest state on the
    next `touchstart` (`restoreWedgedPage` in the pager,
    `restoreWedgedPeek` in the drawer). The recognizer is the only owner
    of that transform: no React render reconciles it, so recovery must
    be part of the gesture path itself.

### 2.1 Surfaces that inherit the swipe compositor

Edits in these trees must keep the peek a **single standing layer**. Read
this section before changing any of them:

| Surface | Typical files |
|---|---|
| Sessions / Review drawers | `mobileSpatialDrawer.ts`, `ReviewDrawerShell.tsx`, Sessions AppBar |
| Agent↔Review pager | `mobile/appPagerMotion.ts`, `MobileProductShell.tsx` |
| Peek chrome | Review header, Review bottom nav, Agent composer + navbar, frost slab, dim |
| Peek content | Transcript, README, wrap-on Review CodeMirror (`mobileCodeSurface.ts`) |

Do **not** add, inside those trees, a descendant that self-promotes:

- inner `transform` (`translateX` thumbs, sliding pills, MUI `Switch`)
- `box-shadow` or filter on that moving child
- `will-change: transform` at rest on a descendant
- `backdrop-filter` toggled on swipe claim
- `-webkit-overflow-scrolling: touch` on wrap-on code
- an `overflow-x: auto` box that really overflows (Markdown table
  wrappers, wide `pre`) in wrap-on Review Markdown — see §4.2
- `setState` on `touchstart` or swipe claim

Selected chrome is paint-only: background and color. If a control needs a
sliding thumb, it does not belong in the peek. The Review Git/files header
control is a two-icon fill for this reason — a Switch thumb nested in the
peek paid an extra tile assemble on every wrap-on source swipe.

### 2.2 Review loading

The Review page owns a local Suspense boundary inside its existing pager tile.
Its repository/file modules load independently from the Agent shell and warm
while the offscreen page is mounted. During a cold load, keep a full-height
Review surface with a visible opening status and a bottom Agent action. A
Review import must never suspend the product pager or replace the Agent editor.
The fallback adds no extra transformed, shadowed, or filtered layer. Browser
`review-context` conformance holds the module promise open and checks visible
loading, bottom navigation, and preservation of the sibling Agent editor.

## 3. Drawer motion

### Finger tracking

`web/src/obsidianDrawerGesture.ts` is the recognizer. Non-scrolling chrome
claims a one-finger swipe when `|dx| > |dy|` past two CSS pixels. A touch that
starts inside a real `[data-mobile-overflow-layer]` waits for 10 px of
horizontal evidence before calling `preventDefault()`: iOS permanently cancels
native vertical scrolling if a 2 px horizontal tremor wins the first sample.
After the claim, the recognizer writes `translate3d` every `touchmove`.
Velocity is the last 100 ms of samples.
Release: a flick (≥ 0.3 px/ms) wins, otherwise the nearer rest state
(50%). Overscroll uses the UIScrollView rubber-band, not a linear 0.18
scale.

The Sessions rail keeps an 11 px slop so a row tap is not a close. That
slop is Matrix-specific.

Do not restore the old global 4–12 px lock plus 1.15 axis ratio plus 34/66
magnetic thresholds. The 10 px scroll-layer exception protects native pan;
non-scrolling chrome must retain the two-pixel claim.

`web/src/mobileSpatialDrawer.ts` owns arm, prepare, lock, 1:1 write, settle, and
follower transforms. Finger-down arms the peek layer (store hold + peek
`will-change`). Prepare at the direction lock only claims the swipe:
`transition: none`,
follower promotion, overflow flatten. AppBar/nav CSS must not include
`transform` in a standing transition; that interpolates the follower and
the bottom trails the peek by a half-beat.

Do not keep `overflow: hidden` / `pointer-events: none` on the transcript
for the whole time a drawer is open or `presented`. Freeze overflow only
while `data-mobile-drawer-moving` is set. If a close settle is cancelled
by a later touch that never locks (a vertical pan), restore the rest
state from the current offset so `data-mobile-drawer-open` cannot leak
and freeze scrolling until reload.

Do not `setState` on transcript `touchstart` or swipe-claim. A following
reader unfollows when scroll actually leaves the live edge, not on
finger-down. `holdStorePresentation` plus a pause ref freeze the tree;
React catch-up runs after release.

### Rail and peek

On phones the Sessions rail uses the available width minus a 44 px dismissal
strip, capped at 480 px in a wide/landscape viewport. The tablet and Review
drawer widths retain their own contracts. `mobileSpatialDrawerWidth` publishes
the measured width to `--mobile-drawer-width`; rail layout, peek travel and the
close hit layer must agree, including after a resize. The Sessions rail owns
the left safe-area inset once; its rows use compact 8 px total edge gutters,
16 px nesting and unchanged 44 px touch controls.

`mobileDrawerRailOffset(offset, width)` is `offset - width`. Closed rail
sits off-screen; open rail meets the peek at 0. The peek uses `offset`.
Sharing one matrix made the list ride with the page.

### Followers

iOS keeps `position:absolute; bottom` chrome of a transformed full-screen
box glued to the visual viewport. Give composer, navbar, dim, and frost
their own `translate3d` with the peek matrix. Wrappers that span the
viewport stay `pointer-events: none` so taps reach the rail.

Promote `will-change: transform` on the peek and mask at finger-down, and
on composer/nav/frost only after the swipe is claimed. Leave follower
`will-change` on at rest and iOS treats the bottom chrome as a
viewport-attached layer.

### Dim

Obsidian recedes the workspace with a join-to-edge gradient, not a flat
22% black veil. The painted dim stays full-size and follows the peek. Its
opacity is progress 0–1; the gradient carries the shade.

After settle, do **not** rewrite the dim to `left: drawer-width` and
`transform: none`. That restretches the gradient and the black band jumps
once. Close-taps live on a separate `[data-mobile-drawer-close]` layer
that covers only the peek in layout.

### Status strip

The Agent top safe-area strip uses the theme-aware `frostedStatusChrome`
material: it is intentionally more opaque and less blurred than the composer
glass, so scrolling content is only faintly visible behind the system icons.
It is a dedicated Sessions-drawer follower and keeps its material during that
swipe. Moving it with the Agent page is essential: a fixed translucent strip
would sample the revealed Sessions rail and recreate the old blurry band.
The rail underneath remains solid `background.default`.

iPadOS 26/27 standalone WebKit can keep painting system status/window chrome
while reporting `safe-area-inset-top: 0`. The system-owned band is outside the
DOM and cannot be covered by a page overlay. Matrix therefore defines
`--cowboy-system-top-clearance`: it follows the real inset normally and has a
24 px minimum only for coarse-pointer standalone displays at least 700 px
wide and tall, which excludes a landscape iPhone. Review,
drawers, fullscreen, failure, and connection surfaces use that contract. The
bottom-mode Transcript and the status-strip material share the same iPad
floor. Only the iPad PWA receives it: an iPhone PWA (`status-bar-style`
`default`) starts below the opaque system bar and reports a zero inset, so it
paints no strip. A synthetic floor there (the former 32 px
`cowboy-phone-standalone` shelf, removed 2026-09-19) only added a blurred band
under the system bar. Keep iPad fallback surfaces
solid and move other transient glass below them; do not switch to
`black-translucent`, spoof a user agent, or add a synthetic blurred band over
the iPad system material.

### Composer frost

Resting composer + navbar sit on one `frostedChrome` slab
(`web/src/frostedGlass.ts`). The slab is a dedicated follower with its
own `translate3d`. Keep its `backdrop-filter` during a drawer swipe —
stripping it at prepare was the intermittent first-frame hitch. The
product pager and detent sheet still strip frost because those surfaces
*contain* the blur. Keyboard focus hides the slab and uses opaque paper
so CM6 cannot sample the transcript.

## 4. Transcript budget

A long transcript is janky because every settled row has `contain: layout
paint`, so a swipe relocates N compositor tiles. Freezing the store is not
enough: the DOM is still there.

Two budgets, two jobs:

| Budget | Module | Job |
|---|---|---|
| Event tail | `store.releaseFollowedHistory` | Drop deep ACP envelopes while following; `loadOlder` pages them back |
| Mounted rows | `transcriptLiveWindow.ts` | Keep enough newest **rendered** rows to cover the viewport, with a 20-row floor; older mounted rows become one spacer |

Following an overflowing tail replaces its older rows with a spacer based
on their last measured heights. When the reader scrolls away, preserve the
mounted rows and the scroll extent through native motion. After the gesture
settles, restore the retained rows above the reading viewport in batches.
If the viewport approaches the spacer or a command jumps to older content,
restore the rows immediately. All rows remain mounted while detached.
`column-reverse` keeps the rows already on screen anchored from the bottom.

Do not bring back a JavaScript virtualizer. Unmounting variable-height
rows breaks the iOS column-reverse anchor and drops local tool-card
state. Do not use `content-visibility` on rows inside that scroller:
WebKit can keep the intrinsic height and skip paint, leaving a hole.

Nor may a row inside that scroller run an opacity, transform or filter
animation: iOS WebKit gives it a compositor layer that can stay at its old
offset when a row below it changes height. The running tool card did exactly
that (the activity row mounted beneath it and the card painted one row low,
over "Analyzing…", leaving a hole where it belongs). It now breathes by fill
colour (`toolBreath.ts`), which repaints in the ordinary scroll flow. The
`composer-surfaces` suite asserts the animated properties; physical iOS
acceptance is still requested from the user.

`contain: none` on `[data-mobile-drawer-surface] [data-key]` is standing
(`mobilePeekRestLayerSx`), not a prepare-time toggle. Swiping a long
transcript must not restyle N paint boundaries on the first frame.

## 4.1 Code Review

Review has two horizontal modes. They are different gestures:

| Mode | Bar | Horizontal gesture | Peek content |
|---|---|---|---|
| Wrap on | none | Workspace swipe (drawer / pager) | Viewport-wide live CodeMirror, like README |
| Wrap off | present | Native pan of the file | `hasHorizontalScroller` owns the stream |

Workspace swipe therefore only has to be cheap for **wrap-on** source.
Sticky gutters are unused in that mode and are what iOS re-sticks under
the peek transform — keep them `position: relative`. Do not set
`-webkit-overflow-scrolling: touch` when wrap is on.

The hitch is the nested ScrollView. README scrolls
`[data-mobile-overflow-layer]`; swipe flatten can kill that tile.
Wrap-on code used `.cm-scroller { overflow: auto }` inside the
translated page — iOS promotes that descendant and relocates it every
frame. Wrap-on therefore grows with the document and lets the same
page layer scroll, like README. Wrap-off keeps the inner XY scroller
and the native bar. Do not flatten `.cm-scroller` overflow on claim
(remasure) and do not hide paint.

Visible-line persistence is post-scroll work. A CodeMirror
`viewportChanged` listener runs inside its scroll measurement cycle, so it
must not synchronously read `getBoundingClientRect()` / `documentTop` or start
the persistence mutation there. Coalesce updates to the newest viewport and
sample its exact line once native momentum has been idle; tab scroll offsets
remain ref-only and do not render during the gesture.

Retries that failed and must not return:

- Flatten `.cm-scroller` overflow on claim — remasures CM.
- Hide the code layer — pane flashes.
- Canvas snapshot of the viewport — looks wrong; user rejected it.

Do not change wrap-off into a workspace swipe. Horizontal reading of a
wide file owns that bar.

## 4.2 Review Markdown

Markdown preview has the same two modes as source, under its own
preference (`markdownSoftWrap`, Review Settings and the bottom-bar wrap
button while previewing):

| Mode | Default | Code blocks and tables | Horizontal gesture on a block |
|---|---|---|---|
| Wrap off | yes | Native horizontal scroll | Pans the block |
| Wrap on | no | Fit to the column | Workspace swipe |

Wrap off is the reader's choice of sideways reading over swipe cost, like
wrap-off source: a swipe from prose still drives the drawer/pager, but a
document with many really-overflowing blocks makes it heavier. It is a
separate preference from source `softWrap` so either can change without
the other.

Vertical scroll must stay native in both modes. The preview scroller
declares `touch-action: pan-y pinch-zoom` like Transcript; without it iOS
waits for the drawer/pager non-passive `touchmove` recognizers before
starting the pan, and a flick lags the finger. WebKit restarts
touch-action at each scroll container, so wrap-off `pre`, table wrappers,
and display math declare `pan-x pan-y pinch-zoom`; a vertical flick that
starts on them is native too. Toggling captures the top reading block from the synchronous
store notification and restores it after the reflow.

A large Markdown document in wrap-on mode is peek content like wrap-on
source and must not contain nested horizontal ScrollViews. iOS WebKit backs
every overflow box that really scrolls with its own UIScrollView, on screen
or not, and re-commits each one on every tracking frame of the drawer or
pager. A 2,450-line handbook with fifty wide tables had fifty of them and
hitched, while prose READMEs of similar length stayed silky. A swipe starting
on such a table was also a native table pan (`hasHorizontalScroller`), not a
workspace swipe.

`<Markdown touchWrap>` on a coarse pointer therefore fits tables to the
column (`web/src/markdownTableFit.ts`): the wrapper is `overflow-x: clip`
(not a scroll container), cells wrap at words, and a table whose longest
words still overflow steps to a compact font and only then breaks anywhere.
Fitting runs on mount, on a text change, and when the column width changes
— never on the swipe path, since a translate does not change layout width.
Fenced code already wraps under the same flag. The transcript and Desktop
keep native table and code scrolling: Transcript prose never passes
`touchWrap`, cells wrap at a readable measure, and a block scrolls
sideways only when it really overflows.

Do not restore a horizontally scrolling table wrapper in touch-wrapped
Markdown, and do not toggle table or code overflow on swipe claim in either
mode: that rebuilds the scrolling tree on the first tracking frames. The
symbol hover sheet always wraps; it is not the document.

## 5. Hit testing and chrome freeze

Flatten exists to make a swipe cheap. It must not disable the rail.

- Scope overflow freeze, animation pause, and paint-contain to
  `[data-mobile-drawer-surface]`. The session list is also marked
  `data-mobile-overflow-layer`; a global selector freezes row taps and
  busy spinners while the drawer is open.
- Progress rings in the closed Sessions list are paused
  (`AppSidebarAndDrawer.tsx`) and run again once it is open. The list stays
  mounted, and iOS WebKit rebuilds the event region of its whole layer after
  each repaint in it. The cost grows with every element that has a
  `touch-action`, also an inherited one, so set none on rows or on the list;
  only the drag grip needs `none`. Playwright's WebKit has no event regions.
- The closed list mounts only the session rows that opening it shows
  (`useMobileSessionRows.tsx`): those at its scroll position and those around
  the current session. Gaps keep the height of the others. The open list mounts
  rows ahead of the reader and drops none until it closes. Code that looks up
  a session row in this list must name it in `targets` first.
- Full-width transparent wrappers (`pointer-events: none`) let row taps
  reach the rail. Sliding pieces set `pointer-events: auto`.
- Menus that can unmount their button use tap coordinates
  (`anchorPosition`), not a live node.
- Session pick closes the drawer by writing the open ref first, then
  calling `settle(false)`. Do not rebind the controller on `activeId`.

## 6. Do not retry

These already failed or were rejected:

- Scale the peek, or a heavy black veil, to fake depth.
- Pin the Sessions rail because Obsidian pins its sidebar.
- `position:absolute; inset:0` on the sliding page (iOS pins the footer).
- `transform: none !important` on session-nav/footer (detaches iOS
  layers).
- Tray-only image paste as a caret workaround. PITFALLS #69 stays OPEN.
- html2canvas or a fake bitmap as the first swipe optimization. Recycle
  and flatten first.
- U+200B / beforeinput / drawSelection retries for the iOS image caret.
- Retune settle easing, flick thresholds, or 1:1 math to fix *intermittent*
  first-frame drops. That hitch is assemble-at-prepare, not tracking.
- Strip `backdrop-filter` on the dedicated frost follower at prepare
  "because translating a blur is expensive". The toggle rebuilds the
  layer on the first tracking frames and is why silk was uneven.
- `setState` on transcript `touchstart` or swipe-claim to freeze the
  tree (`detach`, `setFollowingLive`, `setRenderPausedForScroll`). The
  React commit *is* the hitch. Use a pause ref; unfollow when
  reader-owned scroll leaves the live edge.
- Apply overflow flatten on finger-down. That steals the first vertical
  scroll pixel. Overflow freeze waits for the horizontal claim (2 px on
  chrome, 10 px when the touch starts in a scroll layer).
- Write `transform-origin`, `box-shadow`, or `setAttribute` inside
  `applySlide`. Touchmove writes only `transform` (and `transition: none`).

## 7. Uneven silk

Obsidian is already one workspace layer. Matrix's remaining hitch is not the
1:1 tracker. **"Sometimes silky, sometimes a dropped frame"** means the first
tracking frames sometimes rebuild the compositor tree.

Open-from-rest hitching while close-while-open stays cheap is the signature:
`data-mobile-drawer-open` / `presented` already apply flatten, so the close
path is pre-assembled. The expensive open path used to do all of this on the
same frames as the first `translate3d`:

- restyle `contain` on every `[data-key]`
- add/remove `backdrop-filter` on the frost slab
- `setState` in transcript `touchstart` (`detach`, unfollow, pause render)
- `will-change`, overflow freeze, moving attr, store hold, and a custom event

Do not retune easing or claim thresholds to chase that. Split the work:

| When | Do | Do not |
|---|---|---|
| Rest | `contain: none` on peek rows (`mobilePeekRestLayerSx`); identity translate on the page | `overflow: hidden` on the scroller; `will-change` on bottom chrome; strip a dedicated frost follower |
| Finger-down | `holdStorePresentation`; `will-change` on peek + mask / both pager pages | React commit; unfollow; overflow freeze |
| 2 px chrome / 10 px scroll-layer claim | `transition: none`; first `translate3d` | `setAttribute` that restyles overflow; toggle frost |
| Each `touchmove` | `transform` (+ `transition: none`) | `setAttribute`, `setState`, `transform-origin`, `box-shadow` |
| Next frame | Mark moving, flatten overflow, fire the freeze event | Restyle N rows |

`holdStorePresentation` plus `renderPausedRef` freeze the tree. Catch-up
React after release. A following reader unfollows when reader-owned scroll
leaves the live edge — a Sessions swipe starts as a transcript `touchstart`.

Dedicated frost (`frostedChrome` on its own follower) keeps its filter for
the whole drawer gesture. Product pager and detent sheet still strip frost
because those surfaces *contain* the blur.

## 8. Verification

- Unit/source tests lock the contracts in `obsidianDrawerGesture`,
  `transcriptLiveWindow`, `mobilePresentationMotion`,
  `mobileCodeSurface`, and `mobileSpatialDrawer`.
- Chrome CDP on `https://matrix.example.com/` with an iPhone UA
  (`platform: iPhone`, `maxTouchPoints > 1`, `pointer: coarse`, width
  under 600 or Matrix stays Desktop/tablet) can prove 1:1 matrices, a
  shared peek/frost/composer translate, standing `contain: none`, frost
  staying on during a drawer swipe, hit targets, and gradient CSS. It
  cannot prove iOS visual-viewport pin, 60 fps, or keyboard flash.
- After `cowboy-web-activate`, bump `web/public/sw.js` `VERSION` and tap
  PWA **Update**. A WS reconnect keeps stale JS.

## 9. Code map

| Concern | Owner |
|---|---|
| Swipe claim, flick, rubber | `web/src/obsidianDrawerGesture.ts` |
| 1:1 write, followers, settle | `web/src/mobileSpatialDrawer.ts` |
| Rail offset, dim progress, settle curve | `web/src/mobileDrawerMotion.ts` |
| Standing peek layer, prepare flatten, rail hit, close layer | `web/src/mobilePresentationMotion.ts` |
| Wrap-on Review workspace swipe | `web/src/mobileCodeSurface.ts`, `CodeViewer.tsx` |
| Review Markdown tables without nested ScrollViews | `web/src/markdownTableFit.ts`, `MarkdownImpl.tsx` |
| Live-row recycle | `web/src/transcriptLiveWindow.ts` |
| Column-reverse transcript; pause ref (no `setState` on finger-down) | `web/src/Transcript.tsx` |
| Event-tail recycle | `store.releaseFollowedHistory` |
| Resting frost | `web/src/frostedGlass.ts` `frostedChrome` |
| Keyboard inset clamp | `web/src/keyboardGeometry.ts` |
| Shell composition | `web/src/App.tsx`, `ReviewDrawerShell.tsx` |

## Stalled Transcript scrolling

`web/src/transcriptScrollWatch.ts` reports `transcript_scroll_stalled` when a
vertical swipe that started on the Transcript moved nothing although it had
room. It is read-only and passive, and measures only after such a gesture. Read
it with `matrix logs query --event transcript_scroll_stalled`: `hit_inside`,
`pointer_events`, `drawer_open` and `prevented` separate a covered scroller, a
stale drawer state and a claimed gesture from a WebKit scrolling-node fault.
