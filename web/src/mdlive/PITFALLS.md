# mdlive — iOS / CM6 pitfalls & the Obsidian-alignment contract

> **OPEN TODO — pitfall #69 (end of this file).** Physical iPhone Return
> after a pasted composer image still fails: CM6 / `.cm-activeLine` move,
> the painted UIKit caret does not. 2026-08-15 user: same shape in
> Obsidian; likely WeType (first Return a bit wrong on native Pinyin,
> first few Returns wrong on WeChat Input Method). Do **not** claim this
> fixed. Do **not** re-ship Obsidian token reveal. Do **not** start
> another beforeinput / U+200B / Selection-remap patch. Canonical ledger
> (symptom, diagnosis, v1240–v1269 failed attempts, do-not-retry): **#69**
> below. Debug mode is pitfall #68. Simulator CSS caret is not evidence
> (pitfall #67). WeType cannot be installed on the iOS Simulator.

> **RESOLVED ARCHITECTURE CHANGE — task `cowboy-composer-drop-pwa-hacks`.** The
> whole PWA iOS hack tower documented below is **REMOVED IN CURRENT CODE**: the
> composer now runs one native-shell-oriented code path in normal flow.
> Specifically gone — `.cm-scroller { translateZ(0) }`
> (cmTheme), the `compositionstart/update/end/blur` transform+opacity dance
> (ComposerEditor), `drawSelection()` + `dropCursor()` + the `.cm-composing`
> dance (composerExtensions), the `position: fixed` body (index.html), the
> `FullscreenComposer` fixed overlay, and the two unconditional `translateZ(0)`
> repaint nudges (Composer.tsx). Root cause confirmed against the Capacitor
> keyboard source (Obsidian's mechanism): the entire tower existed ONLY to work
> around the PWA's `position: fixed` keyboard lock; the native Tauri shell
> resizes the WebView instead, so none of it is needed.
>
> The resolved entries remain below as WHY-history and a **do not re-add** rule;
> they are labelled historical rather than described as active inventory. Any
> later editor change still requires the verification matrix at the end.

> **READ THIS BEFORE TOUCHING the composer editor (`ComposerEditor.tsx`,
> `composerExtensions.ts`, `FullscreenComposer.tsx`, `ComposerTextarea.tsx`, the
> vendored `mdlive/*`).** The CM6 markdown editor on **iOS WebKit** has a dense
> field of *interacting* pitfalls — IME composition, the caret, the native
> long-press paste/select menu, widget rendering, and cowboy's own
> compositing-layer hacks all fight each other. A change that "fixes" one of
> these routinely breaks another. This file is the map so we stop re-discovering
> them.

## The cardinal rule — do NOT whack-a-mole

These bugs are **coupled on iOS**. Toggling one CM6 extension on/off to chase a
single symptom is how we shipped a string of regressions (drawSelection fixed
the caret but was blamed for paste; removing it "fixed" paste but the caret
blinks out; …). Instead:

1. **Align with Obsidian, deliberately.** Obsidian mobile is the *existence
   proof*: the same CM6 stack works on the same iOS WebKit. When in doubt, do
   what Obsidian's editor does (it's why we vendored `atomic-editor`, an
   Obsidian-style engine). Diverging from it needs a written reason here.
2. **Change one thing, then verify the WHOLE iOS matrix** (see §"Verification
   matrix") — not just the symptom you were chasing. Caret + IME + paste +
   render + expand/collapse must ALL still pass.
3. **Record the decision here.** Every extension we add/drop, and every iOS
   workaround, gets a line in §"Extension inventory" / §"Known pitfalls" with
   the symptom → cause → fix → *and which other thing it risks*.
4. **Prefer real-device / Simulator verification over emulated Chrome.** The
   Chrome bridge (touch-emulation) catches layout/render bugs but CANNOT
   reproduce iOS WebKit IME, the native caret, or the long-press menu. Those are
   the ones that bite. Use the iOS Simulator (AXe + simctl) or the user's device.

## Semantic theme migration (colour only)

Cowboy publishes complete theme tokens at the document root. The existing
`cmTheme` and vendored `--atomic-editor-*` CSS seam now consume those tokens,
including the native caret, selection and syntax colours. No extension
inventory, focus/IME/paste handler, compositor geometry, widget or reveal
policy changed. In particular, no retired PWA hacks were reintroduced.
Browser colour conformance is not a physical iOS caret/IME verification;
pitfall #69 remains open.

## Prompt delivery pruning (2026-12-07)

Scheduled sending and the separate parked-Draft delivery toolbar are retired.
Ordinary Send/Steer/Queue choices and the native compact/fullscreen/pending
editor focus transfers keep their existing owners. Existing parked messages
can be read, edited, copied into an empty normal Composer, or moved to Trash;
scheduled rows expose their saved time and content without an edit or schedule
action. Recovery never activates a parked message. This is a chrome/action
change, not a CM6 extension, caret, IME or paste-menu change. Browser tests
exercise the retained focus/selection handoffs; pitfall #69 remains open.

The subsequent Desktop-only footer refinement keeps Save to Draft/Save
changes in place, places cache strategy/metrics beside the anchored Send
picker, and moves context usage/Compact and Clear to the Conversation dock.
It retains the same captured-buffer, pending-edit hold, and IME guards;
there is no additional editor focus owner or Mobile composer change.

Clear's session-action confirmation now stays open through reconnect and
acknowledgement. It still ends the Mobile input interaction at confirmation,
closes the fullscreen editor, and releases the responder again after the
confirmation actually closes (rather than only after its initial press).
No CM6 extension, caret, IME, paste-menu, reveal or composition workaround
changed; this is modal lifecycle chrome. Browser confirmation checks are not
physical iOS acceptance, and pitfall #69 remains open.

## Extension inventory (`composerExtensions.ts`) — what's in and WHY

The shared `livePreviewExtensions()` is a deliberate port of atomic-editor's
(Obsidian-style) CM6 composition. Keep it aligned with Obsidian unless a row
here says otherwise.

| Extension | In? | Why / which pitfall |
|---|---|---|
| `markdown({base: markdownLanguage, codeLanguages: []})` | ✅ | the syntax tree the engine reads. `codeLanguages: []` = no embedded-code grammars (keep deps small). |
| `inlinePreview()` + `atomicEditorTheme` + `atomicMarkdownSyntax` | ✅ | the live-preview decorations + theme + highlight (the whole point). |
| `inlinePreview()` **only in live preview** | ✅/❌ by mode | Obsidian's Source mode (pitfall #108). `livePreviewExtensions({sourceMode: true})` leaves the decoration engine OUT entirely; theme, highlight, pairing and the language stay. Never try to half-mount it. |
| `obsidianAutoPair` (composer/obsidianAutoPair.ts) | ✅ | Port of Obsidian's closeBrackets fork: `( [ { ' "` + `* _ `` ` `` + ``` fence, same-char markers pair only between whitespace, `= ~ $ %` wrap a selection. Replaces upstream `closeBrackets()`, `extendEmphasisPair` and `autoCloseCodeFence` (pitfall #109). |
| upstream `closeBrackets()` / `extendEmphasisPair` / `autoCloseCodeFence` | ❌ removed | Together they turned typed `**bold**` into `**bold******` and `中文**bold**` into a stray `*` (pitfall #109). |
| `Prec.high(keymap.of(closeBracketsKeymap))` | ✅ | **Backspace deletes an empty pair as a unit** (`*|*`→empty). MUST be `Prec.high` — else cowboy's `defaultKeymap` `deleteCharBackward` wins and orphans the closer. |
| `markdown({addKeymap: false})` + `obsidianMarkdownKeymap` | ✅ | Obsidian's list/quote Enter, Shift-Enter, quote-aware Tab/Shift-Tab (composer/markdownEditing.ts), identical in live preview and Source mode. lang-markdown's loose-list Enter and markup Backspace are off; the explicit `markdownKeymap` was dead (defaultKeymap won) and is gone (pitfall #109). |
| `indentUnit.of("\t")` | ✅ | Obsidian's default `useTab`; a tab nests `1.` items too. |
| `indentOnInput()` | ✅ | auto-indent. |
| `drawSelection()` | ❌ removed | Native caret/selection is required for the iOS Paste/Select callout. The PWA `translateZ(0)` layer that once required a drawn caret is gone. See historical pitfalls #2–#3. |
| `dropCursor()` | ❌ removed | It was coupled to the drawn-selection workaround and is unnecessary in the native-shell path. |
| `highlightActiveLine()` | ✅ | active-line bg (atomic-theme styles `.cm-activeLine`). |
| `search({top:true})` + `searchKeymap` | ❌ removed | Stock CM6 Find is Chrome-looking chrome (`Find` / `replace all`). Desktop already refuses to bind `Mod+F` as a Cowboy command; the vendored keymap was sneaking the panel back in. Search the workspace through the command palette. |
| `EditorView.theme({".cm-widgetBuffer":{visibility:"hidden"}})` | ✅ | hide the iOS broken-image dot (pitfall #4). |
| `indentWithTab` | ❌ replaced | Tab/Shift-Tab come from `obsidianMarkdownKeymap` (quote-aware, always keeps focus). |
| `rectangularSelection()` / `allowMultipleSelections` | ❌ | multi-cursor; desktop-only nicety, needs drawSelection to render. Re-add desktop-only if ever wanted. |
| `history()` / `historyKeymap` / `defaultKeymap` | ❌ | **cowboy's `ComposerEditor` base already provides these.** A 2nd `history()` SPLITS UNDO. Never add here. |
| `table-widget` / `image-blocks` / `wiki-links` | ❌ | the only **contenteditable** widgets = the IME landmine; and cowboy has no notes vault for `[[wiki-links]]`. Out of v1. See SYNC.md. |
| `highlightSpecialChars()` | ❌ | renders dots for special chars — noise in a chat box. |
| `initialRevealField` | ❌ | React-wrapper-only (reveal-on-open); no cowboy use case. |

## Known pitfalls (symptom → cause → fix → status)

- **Mandatory device proofs and protected image bytes (Option 1).** API image
  resources load through the authenticated fetch owner, then a lifetime-owned
  object URL paints the existing native image element. Local data/blob previews
  still paint immediately. `inlineImages` releases the fetch and URL when its
  widget is destroyed; its existing load/scroll handler, source ranges,
  zero-size Vim probe, pointer handling and IME ownership stay intact. React
  previews and the shared lightbox receive the same host image component.
  This is a resource-authentication change, not a caret repair; #69 remains open.

0. **Desktop Vim block cursor disappears on the text line immediately before a
   block image.** The logical CM6 selection is correct; the failure is in
   `@replit/codemirror-vim`'s cursor measurement. At EOL it walks into the next
   block widget to read font style, then descends through the widget's `<img>`;
   an image has no child node, so that measurement produces no cursor piece.
   **Fix (`inlineImages.ts`):** the image widget owns a zero-size leading text
   node inside a zero-line-height wrapper. It gives the upstream DOM walk a safe
   terminal node without changing document positions, thumbnail geometry,
   atomic ranges, pointer behavior, or Mobile's native caret. Keep block images;
   reverting them to inline makes the caret as tall as the thumbnail.

0b. **Desktop Vim cursor disappears ON an image line, and markers stay hidden
   under it.** Vim does not move by CM6 atomic ranges: its motions set the
   selection directly and its Normal cursor covers a character. `j`/`k`/`l`
   therefore parked it on or inside the replaced token. At the token start
   the block measured zero wide (invisible); inside, it was a thumbnail-tall
   block beside the image, and `h`/`l` walked ~65 hidden characters. Second
   cause, same symptom on any Markdown line: Normal/Visual focus lives on the
   command sink, so the engine's `view.hasFocus` reveal never opened the
   cursor line. Measured in Chrome over CDP with trusted keys.
   **Fix (Obsidian Live Preview's rule):** the token under the Vim cursor, or
   reached by a Visual selection, shows its source and the picture renders
   on its own row below (`inlineImageSourceReveal.ts`; the mode reaches
   editor state through `vimImageModeSync`). In Insert only a caret already
   inside the token keeps it open. The engine treats the sink as focus
   (SYNC.md #10). Without Vim nothing changes: the token stays an atomic
   thumbnail, which the Mobile caret work (#69) depends on. Do not make the
   token atomic for Vim instead: operators (`dd`, `x`, `w`) need real text.

1. **Chinese pinyin IME drops/garbles on a marker line.** The original reason
   the mobile composer used a native `<textarea>`. CM6 contenteditable + IME on
   iOS is the hard constraint. **Mitigations that make it safe:** (a) the engine
   reveals raw markers on the *active line* (`shouldHide = !activeLines.has(lineNum)`)
   so you never compose inside a hidden range; (b) NO contenteditable widgets
   (tables/images excluded); (c) `@codemirror/view ≥ 6.5` (composition fix);
   (d) the current native-shell path has no PWA `translateZ(0)` layer or
   composition transform dance. **Status: verified with Simplified Chinese
   Pinyin in compact + fullscreen Simulator paths, plus the earlier native-shell
   device sign-off. Re-verify on EVERY editor change.**

2. **Historical — caret "经常消失" (blinks out / invisible), esp. when moving
   up/down.** iOS
   WebKit hides the *native* caret when the editor's scroller is a promoted
   compositing layer; vertical caret motion was the worst case. The old fix was
   `drawSelection()`. **Current root fix:** the native shell resizes its WebView,
   so the fixed-body/`translateZ(0)` repaint layer and drawn caret are both gone.
   Do not re-add either half of that retired workaround.

   **2a — historical drawSelection ↔ iOS IME: the drawn caret froze during pinyin
   composition (v166 regression, fixed v167).** drawSelection's `hideNativeSelection`
   facet forces `.cm-content`/`.cm-line { caret-color: transparent !important }` and
   draws its own `.cm-cursor`. CM6 deliberately does NOT re-measure mid-composition
   (so it won't disrupt the IME), so the drawn caret FREEZES at the pre-composition
   position while the marked text ("ni…") renders after it — caret ends up to the
   LEFT of what you're typing ("光标位置很奇怪/UI太丑"). **Fix (composerExtensions.ts):
   composition-aware caret** — a `.cm-composing` class (toggled on
   compositionstart/end + blur self-heal) whose CSS reveals the NATIVE caret
   (`caret-color: accent`, it tracks marked text in the same layer) and hides the
   stale drawn `.cm-cursorLayer` for the duration of the composition; restored on
   commit. That `.cm-composing` workaround was removed together with
   `drawSelection()`; the current path uses the native caret throughout.

3. **iOS long-press "Paste / Select" menu — `drawSelection()` DOES break it (on a
   real device), and the fix is to go native in the shell.** The CSS-blocker
   theory (`-webkit-user-select`/`-webkit-touch-callout` on the editable) was
   audited clean, but a real device (2026-06-11) showed the no-selection menu
   (`Paste | Select | Select All | AutoFill`) flicker up then immediately dismiss
   — because `drawSelection()`'s `hideNativeSelection` forces
   `caret-color: transparent`, so the menu had **no native caret to anchor to**.
   AXe never caught it (synthetic touch isn't a UIKit gesture), so the earlier
   "expected-fine" was wrong. **Root fix:** drop `drawSelection()` +
   `dropCursor()` + the `.cm-composing` dance and use the native caret/selection
   on the single current path. Also: `.cm-content { min-height: 100% }` (cmTheme)
   so the whole editor area is editable — long-pressing the blank space below a
   short note now hits the contenteditable instead of the inert scroller ("长按
   区域小"). Status: **fixed in the native shell (v190); the menu is the OS's, not
   custom — nothing to "migrate". Re-verify the IME matrix since the shell caret
   is now native.**

   **Touch pointer and focus ownership (2026-07-26):** the inline-preview
   `freezeMousePlugin` used to freeze decorations for every primary pointer,
   including iOS touch. Its `setFrozen(true)` on pointerdown and delayed
   `setFrozen(false)` 100ms after pointerup changed CM state while UIKit was
   promoting the long-press magnifier into its edit menu, cancelling the popup.
   The freeze exists only to keep Markdown markers from shifting beneath a
   desktop mouse click; it must accept `pointerType === "mouse"` only. Main,
   queued, and draft fullscreen entry points must also transfer focus exactly
   once from their opening user gesture. Delayed 60/120/200/320/400ms `focusEnd`
   retries replace the already-armed native text interaction and suppress the
   same menu. Never restore touch freeze or post-open focus retries.

   **Full-cover Composer settings and `:focus-within` (2026-08-03):** a toolbar
   button becomes `document.activeElement` before its React `onClick` runs. The
   Tune button is still inside `[data-mobile-focus-composer]`, so blurring only
   textarea/contenteditable focus owners leaves the whole Composer matched by
   `:focus-within`: iOS hides the keyboard for the sheet, but the background
   card remains a tall empty focused canvas after the sheet closes. A full-cover
   transition must blur whichever active descendant owns the Composer focus
   region, including its button. Inline formatting and attachment actions still
   preserve editor focus and must not use this helper.

4. **A tiny "dot" after the caret / near rendered markdown on iOS.** CM6 wraps
   every widget (the placeholder, each hidden-marker widget) in a srcless
   `<img class="cm-widgetBuffer">`; iOS WebKit renders a srcless `<img>` as a
   broken-image dot. **Fix:** `.cm-widgetBuffer { visibility: hidden }` (keeps the
   0-width layout box → caret positioning unaffected). Status: **fixed (v161).**

5. **Deleting one marker of an empty pair orphans the other.** `closeBracketsKeymap`'s
   `deleteBracketPair` sat below cowboy's `deleteCharBackward`. **Fix:** wrap it
   `Prec.high`. Status: **fixed (v165).**

6. **Fullscreen ↔ inline text desync ("展开/收缩 state 不同步").** The inline
   editor only renders while `!composeFs`, so opening/closing fullscreen REMOUNTS
   it and it re-seeds from its uncontrolled mount seed (`initialDraftText`),
   reverting. **Fix:** on collapse, `initialDraftText.current = text` before
   `setComposeFs(false)`. Do NOT feed `text` as the inline `value` (re-applies
   every keystroke → iOS caret bounce). Status: **fixed (v162).**

7. **Toolbar marker inserts leave the caret BEFORE the marker.** `toggleLinePrefix`
   / `cycleHeading` set no `selection`, so CM maps the caret to line start.
   **Fix:** explicitly move the caret by ±marker length. Status: **fixed (v163).**

8. **`buildBunViteApp` deps-FOD DNS fails when adding CM6 deps.** Build with
   `nix build .#cowboy-web --option sandbox false` to capture the new `depsHash`.
   (See the columbus memory on the Vite FOD DNS sandbox.)

9. **Controlled `value={text}` corrupts IME + bounces the caret ("状态错乱") —
   the composer editors MUST be uncontrolled (fixed v168).** `@uiw/react-codemirror`
   reconciles the doc whenever the `value` prop changes. Feeding the LIVE state
   (`value={text}`, where `onChange` also sets `text`) means every keystroke — and
   every IME composition update — re-applies the value into the editor: it dispatches
   a doc change mid-composition (corrupting pinyin) and bounces the iOS caret. The
   inline composer always knew this (`value={initialDraftText.current}`, a frozen
   seed ref); the FullscreenComposer regressed by passing `value={text}` and was the
   recurring "状态错乱". **Rule: BOTH composer surfaces are uncontrolled** — seed the
   editor from a one-shot ref captured at mount (`useRef(value).current` /
   `initialDraftText`), let text flow OUT via `onChange` only, and empty the doc with
   the imperative `clear()` handle (never via `value=""`). They remount on every
   open/collapse, so the frozen seed is always the current text; the parent syncs
   `initialDraftText.current = text` on collapse to carry edits back. NEVER pass live
   state as `value` to either editor.

10. **Historical — IME marked text was "swallowed" during composition because
    two compositing-layer fixes fought each other (fixed v169, later removed at
    the root).** Two coupled iOS hacks
    in `ComposerEditor.tsx` / `cmTheme.ts`: (a) `.cm-scroller { transform: translateZ(0) }`
    is a compositing layer that forces WebKit to repaint the editable on every input
    (the `position: fixed` body otherwise leaves typed text invisible until a later
    edit); (b) `compositionstart` sets `transform: none` to stop iOS mis-placing the
    pinyin marked-text overlay relative to that promoted layer. The conflict: with the
    layer OFF during composition, the repaint bug from (a) returns — the marked text
    paints to nowhere and looks SWALLOWED. It manifests "只有前面有图片时" because an
    attachment chip's reflow leaves the editor's paint rect stale; the tell is that
    typing a few **direct** keys (spaces) "unblocks" it — a direct keystroke forces a
    repaint, IME composition does not. **Fix:** on `compositionupdate`, nudge the
    **scroller's** opacity for one frame to force the repaint (so marked text stays
    visible while `transform: none` keeps it positioned). Nudge the SCROLLER, never the
    contentDOM — contentDOM is the contenteditable host and mutating its style mid-
    composition risks the IME aborting. The current native-shell path removed
    both the transform and opacity dances; this paragraph is history, not an
    instruction to restore them.

11. **Fullscreen toolbar claimed to be selection-aware but never changed mode.**
    `ComposerEditor` emitted `onSelectionChange`, but `FullscreenComposer` did
    not subscribe. Wire it into local state and show only bold/italic/code/link
    for a non-empty range; empty selection keeps the configured toolbar. This
    changes toolbar chrome only and never rebuilds CM6 state or composition.

12. **Soft-keyboard Backspace reaches keymaps through CM6's own key
    replay; never add a `beforeinput` delete channel.** The custom Backspace
    handlers (`deleteImageTokenBackward` — the two-stage image delete — plus
    the empty-pair, code-fence, and @-token deleters) are one
    `backspaceChain` bound as a CM6 **keymap** `{key:"Backspace"}`. That is
    enough on phones, exactly as it is for Obsidian: iOS fires a real
    `keydown` (keyCode 8) which CM6 parks as `pendingIOSKey` and replays
    into the keymap as soon as the native edit mutates the DOM
    (`applyDOMChangeInner` → `flushIOSKey`), discarding the DOM change; a
    250ms timer replays it if no DOM change arrives. Android Chrome routes
    `beforeinput` through `delayAndroidKey` to the same keymap.

    An earlier version (v190–v1703) also ran the chain from a
    `Prec.high EditorView.domEventHandlers({beforeinput})` on
    `deleteContentBackward`, believing phones emit no Backspace keydown.
    Simulator iOS 26.5 telemetry (2026-09-17, pitfall #109) showed the real
    effect: when that handler consumed the event, no DOM change followed, the
    parked key survived, and CM6's 250ms fallback replayed Backspace into the
    keymap. One press deleted an @-token AND the character before it, deleted
    an empty `**|**` pair plus a character, and skipped the image ring: a
    single Backspace on the landing line removed the picture outright. The
    channel is removed; only the keymap remains. Do not reintroduce a
    beforeinput delete/Enter path — it double-fires on iOS by construction.
    Deleting the final token also changes the hybrid editor owner from CM6 back
    to the native textarea. A plain React replacement leaves `BODY` focused and
    collapses the keyboard. `PlatformComposerEditor` must snapshot the post-delete
    logical selection and exact CM6 focus owner before mirroring the new text,
    then give the replacement textarea one commit-time autofocus plus a one-shot
    selection. Clear that claim only after the native child commits; never retain
    token-free CM6 or repair the handoff with a timer/rAF refocus. **Status:
    Simulator-verified through the real software-keyboard deletion path.**

13. **Desktop Vim Normal mode must not toggle `contenteditable` to suppress the
    system IME.** `@replit/codemirror-vim` reacts to composition in Normal mode by
    force-ending it, including temporarily detaching the editable surface. An
    attempted Cowboy guard that dynamically changed `EditorView.editable` made the
    real macOS Chinese IME lose its caret and input context entirely. **Rule:** keep
    the same `.cm-content` DOM node editable for the editor's whole lifetime. The
    Desktop-only `desktop/vim/imeAutoInsertVim.ts` extension listens for a real
    `compositionstart` at higher precedence and moves Vim to a clean Insert state
    before the upstream Vim handler runs. That alone is too late for a physical
    Normal-mode key: macOS can already show a candidate window before JavaScript
    receives a cancellable keydown. **The reliable web boundary is focus, not event
    cancellation.** While Vim is outside Insert, focus lives on a visually hidden,
    non-editable command sink inside the editor. It cannot host native composition;
    physical keys are mapped by `KeyboardEvent.code` and sent directly to Vim. An
    insert command focuses the unchanged `.cm-content`; Escape returns focus to the
    sink. Clicking the editor in Normal also redirects focus to the sink. This makes
    `i`, motions, operators, counts, and punctuation work with a CJK input source
    active without a candidate window. Composition-triggered auto-Insert remains a
    fallback if editable focus is reached by an unusual input path. This module is
    dynamically imported only by the Desktop composer; Mobile must neither load it
    nor acquire Desktop Vim/IME behavior. **Issue #7 (Desktop v4):** a
    visible Normal block cursor with pinyin accumulating below an image was
    a split-owner bug, not a keyboard-layout or widget bug. Composer/workspace
    focus uses the mounted command sink's synchronous mode, never the global
    status line or a delayed content-focus repair. Normal/Visual handoff also
    clears any native Selection still in that editable (macOS may otherwise
    follow the stale Selection into it). Run Vim's Insert/change command
    with the sink still focused; Vim signals Insert before setting its final
    logical selection. After the command returns, focus CM6 once, then verify
    the native caret round-trips to the final CM6 head. If a block/atomic widget
    maps to the content root, prefer a real adjacent line at the exact same
    document position. Structural commands can retry after layout at most
    twice, only before the first native-input epoch changes.
    The sink is keyboard focus within the editor, so it adds
    `.cm-vim-command-focused`: Normal uses the solid theme-accent block. The block
    cursor is paint, never layout: the empty-document placeholder and the first
    real document character must use CodeMirror's same zero-offset inline origin.
    Do not add a placeholder-only character-cell margin; it makes
    `Message the agent…` jump left as soon as the first character is entered. Do
    not show the upstream pink/hollow "unfocused" cursor while the command sink is
    active.

    **IME focus/Selection ownership (2026-07-13):** `compositionstart` may switch
    Vim into Insert, but it must not call `focus()`, dispatch a selection, or
    collapse `window.getSelection()` until the native composition ends. Doing so
    leaves macOS marked text visibly underlined while its input channel is dead.
    Every deferred caret-stabilization callback must re-check both the local
    composition guard and `EditorView.composing`. Likewise, the Normal command
    sink may only replace focus while its own EditorView still owns focus; a
    mount-time or stale microtask must never acquire focus from another region.
    Desktop surfaces may expose this lifecycle through the Desktop-only IME
    status store: composition is visible only while active, an auto-protected
    Normal→Insert transition is labelled explicitly, and commit confirmation
    expires after 600ms. Do not infer the user's language or input-source name;
    browsers expose composition lifecycle, not the selected OS keyboard layout.
    Direct Insert commands must not all share deferred Selection stabilization:
    a fast `i` followed immediately by pinyin can start native marked text after
    the command's RAF was queued but before `compositionstart` reaches JS. That
    stale RAF then rewrites Selection and leaves underlined romanization frozen.
    Plain `i/I/a/A/R` synchronize the caret in the handoff; reserve deferred
    repair for a missing exact DOM anchor and structural commands
    (`o/O/s/S/C` and change operators), with composition guards at every phase. A
    composition guard by itself is still racy: on macOS the first physical IME
    key can reach the contenteditable before `compositionstart`. Structural
    repair therefore captures a native-input epoch; any later content keydown,
    beforeinput, or compositionstart invalidates every pending RAF/measure/write.
    Never let a Vim-command callback call focus/dispatch/Selection.collapse after
    native input has begun, even when `EditorView.composing` is not true yet.
    The same command-sink focus means browsers do not paint native selection in
    Visual mode. Desktop therefore owns a small `cm-vim-visual-selection`
    decoration driven by Vim mode plus CM selection. Do not replace it with
    `drawSelection()`: that facet hides the native Insert caret and revives the
    frozen IME marked-text failure described above.

    Insert mode must likewise have exactly one cursor owner. The native caret is
    authoritative while `.cm-content` owns focus; `@replit/codemirror-vim` may
    keep its previous `.cm-vimCursorLayer` alive for one update after the mode
    transition, which paints a second adjacent caret on an empty line. Browser
    focus is not a sufficient mode signal: native WebView can paint the caret
    before `.cm-editor.cm-focused` settles, especially on an auto-continued
    Markdown list where the logical and decorated DOM positions differ. The
    Desktop Vim runtime must synchronously toggle `.cm-vim-native-caret` from
    its actual `insertMode` (or native composition); the theme hides only the
    stale Vim cursor layer under that class. CM6 rewrites root attributes on
    focus/layout updates, so the runtime also supplies the cursor classes
    through `EditorView.editorAttributes`. Do not use `.cm-focused` as a
    fallback or as a mode signal.
    Command-sink Normal/Visual states remove the class and retain their block
    cursor and custom Visual decorations. Never solve this by hiding the native
    caret or adding `drawSelection()`—both break IME ownership. Status: fixed in
    cowboy-v1401 with a cursor-owner contract test; the browser-focus fallback
    regression was removed in cowboy-v1544.

    Focus calls are also ownership changes. Every Normal/Visual focus request
    goes directly to the non-editable sink. Raw `.cm-content` focus (CM6
    autofocusing/toolbar/pointer/command-line return) is reconciled in the
    native focus event, never a microtask or CM6's 10ms focusChanged timer.
    The mouse selection path completes the same synchronous handoff after
    CM6's mousedown handler, which can blur the newly focused sink. Vim's
    command-line input remains a separate owner until it closes. Once Insert
    owns the native caret, avoid repeated focus/Selection writes, including
    from delayed layout callbacks. A real `compositionstart` or marked
    `beforeinput` delivered to contentDOM must reconcile to Insert regardless
    of the region's possibly stale `data-desktop-focused` marker; do not
    refocus or repair Selection after native input starts. A genuinely active
    IME (including the post-commit hold) still wins every Desktop key; an idle
    `Process`/229/`isComposing` label on the non-editable Vim sink does not.
    Keep Normal's actual physical command handling and Visual selection paint.

    An empty editor must have a paintable native caret on its real
    `.cm-line`, not a stale content-root Selection. The insert handoff checks
    the exact logical position for both empty and non-empty documents; never
    collapse Selection into a non-editable widget or unrelated text.

    macOS can emit a transient `blur`/`focusout` while its candidate window still
    owns marked text, before `compositionend`. Never clear the Desktop runtime's
    composing flag or normalize Vim on that blur: sending Escape in this window
    leaves an underlined pinyin fragment visible with a dead input channel. Record
    the true focus exit, wait for `compositionend`, then normalize only if focus is
    still outside the editor. Main compose, queued-message edit, draft edit, and
    their expanded editor must all enter through `PlatformComposerEditor`; that
    gateway enables this behavior only for Desktop and forces Vim off on Mobile.

    **Initial extension ownership (2026-07-17):** native composition must never
    span a CodeMirror extension reconfiguration. `@uiw/react-codemirror` applies
    a changed `extensions` prop with `StateEffect.reconfigure`; lazily adding the
    Desktop Vim runtime after the editor is already interactive can therefore
    strand macOS marked text even when every Vim callback has a composition
    guard. `PlatformComposerEditor` must preload the Desktop-only Vim chunk and
    keep its temporary editor disabled, then mount a separate interactive editor
    whose initial `EditorState` already contains Vim. Mobile/touch must not load
    that chunk. If loading fails, prefer an interactive non-Vim composer over a
    permanently disabled input.

    The preload effect must also remain attached to its promise. Do not set an
    intermediate `loading` state from an effect that depends on that same state:
    the resulting render cleans up the effect, invalidates its completion
    callback, and leaves the temporary editor permanently `contenteditable=false`.
    A single `pending` state owns both the in-flight promise and the disabled
    mount; only promise completion may transition it to `ready` or `failed`.
    The Desktop workspace may designate `prompt.composer` before its lazy subtree
    exists. `DesktopWorkspaceProvider` owns reconciling that state: observe only
    until the selected region mounts, apply its focus markers, and focus it only
    while `BODY` still owns focus. Disconnect immediately afterward; never make
    an editor-local callback guess workspace state or steal a newer user focus.

14. **A narrow Desktop window is not the Mobile product.** Do not derive
    composer mode from a viewport breakpoint. `surface === "touch"` alone owns
    Mobile's overlay composer, bottom navigation, detent sheets, and progressive
    disclosure. Desktop defaults to the split Prompt + Conversation workspace;
    below 1100px only its Sessions rail may move into a drawer, while the Desktop
    composer stays in column mode with its queue/drafts in a bounded internal
    scroller. This layout rule changes no CM6 extension or editor DOM and keeps
    the Desktop-only Vim/IME chunk isolated from Mobile. Regressing to
    `mobile = touch || narrow` makes queued/draft panels consume the viewport and
    strands the production editor at the bottom—the exact failure the separate
    product shells are intended to prevent.

15. **Deleting an inline image token must also delete its attachment block.**
    The literal CM6 document and React's `attachments[]` are separate sources:
    Backspace/Delete can remove `![name](cowboy-att:id)` while leaving the image
    bytes in the array. Saving a queued message or draft then sends that stale
    block and the server restores the image, so it appears to survive deletion.
    Every editor text-change path (main compose plus queued/draft edit, inline or
    fullscreen) must run `reconcileDeletedInlineImages(previous, next, attachments)`.
    It removes only image attachments whose token existed in `previous` and no
    longer exists in `next`; non-image files and legacy gallery-only images must
    remain. Keep a synchronous previous-text ref because CM6 changes can arrive
    faster than React renders.

16. **Desktop Vim state needs an explicit workspace focus policy.** A
    Composer, queued-message editor, or draft editor can remain mounted after
    focus moves to Sessions, Conversation, Top Bar, or another Prompt region.
    Upstream Vim therefore kept Insert/Visual/operator-pending state alive and
    rendered macro recording as an unthemed inline `recording @x` dialog.
    **Fix (`desktop/vim/imeAutoInsertVim.ts`):** distinguish an in-workspace
    focus transfer from a true editor exit. The workspace prefix preserves
    Insert/Visual mode, selection, and caret, while clearing partial operators
    and stopping any active macro so commands cannot leak into another region.
    A true exit still sends Vim Escape and normalizes every mode. Intercept only
    upstream's macro-recording dialog and publish it to the Desktop status line
    as `REC @x · Q Stop`; all other Vim search/command dialogs retain their
    upstream behavior. This runtime remains dynamically imported by Desktop
    only; Mobile receives neither the focus policy nor the macro UI. Workspace
    navigation uses `Cmd+K` on macOS and `Alt+K` elsewhere, captured before the
    editor in every Vim mode but after IME and exclusive-overlay ownership.
    `Esc` only unwinds the current editor/layer and never arms navigation. This
    keeps bare Vim paste, macro, delete, and motion commands editor-owned without
    reusing Chrome shortcuts.
    The same CJK input source can mark any physical Normal-mode keydown on the
    non-editable sink as `isComposing`/229 even though no marked-text transaction
    exists there. Do not discard those events: route the complete letter,
    punctuation, motion, operator, count, and special-key map through
    `event.code` and `vimCommandKey`. Only the runtime's actual
    `compositionstart`/`compositionend` lifecycle (and `EditorView.composing`)
    may suspend sink commands. This exception ends at the Normal sink. Everywhere
    else, `isComposing`, keyCode 229, and native text-service keys such as
    `Process` remain exclusively IME-owned even when focus has moved onto a
    button, list, or modal shell; workspace/list/config shortcuts must ignore
    them before resolving any physical key.

17. **Queue/Draft disclosure and edit ownership are separate state machines.**
    These panels use the same MUI `Collapse` motion as Plan, and non-editing rows
    stay mounted so attachment previews and sortable registration are not
    recreated by every fold. An active edit is different: it owns Mobile's only
    writing surface and therefore always forces the panel visually open. Never
    let a persisted disclosure preference hide an unresolved editor while the
    parent still suppresses the ordinary composer. Desktop keeps an explicit
    edit transaction: a clean edit may be abandoned and folded immediately; a
    dirty edit must resolve through Keep editing, Discard, or Save and collapse.
    Mobile is touch-first: its row buffer auto-commits when the software keyboard
    is dismissed, then exits editing and restores the ordinary Queue/Draft card.
    Its primary accessory action is therefore Hide keyboard, never a redundant
    Save checkmark. Bulk send, clear, and reorder actions stay disabled until the
    active edit resolves. Composer height is observed by the
    single persistent ResizeObserver in `App.tsx`; do not add a panel-local
    observer or per-frame React state. The Collapse height layer uses
    `will-change: height`, and its wrapper inner uses `contain: layout paint` so a
    large attachment preview is laid out once instead of producing a long paint
    stall during every reveal frame. Re-verify touch scrolling and inline-editor
    focus after changing this animation. Mobile row edits begin in this compact
    card instead of navigating directly to fullscreen. The card uses the shared
    two-track accessory primitive and exposes one explicit expand action; opening
    fullscreen transfers the same draft and attachment state without changing
    transaction semantics.

18. **Queued/Draft edit completion follows the input model.** Desktop local text
    and attachments remain an explicit transaction until Done/Save or Discard.
    On Mobile, dismissing the software keyboard (system gesture or the accessory
    button) auto-commits a non-empty buffer, exits inline/fullscreen editing, and
    restores the default pending card; an emptied buffer reverts rather than
    creating an invalid empty message. The main new-message composer remains
    independent: keyboard dismissal only changes its focus/layout and never
    submits or discards its draft. Keep these semantics explicit instead of
    inferring them from labels.

19. **Slash commands require explicit completion provenance.** ACP transports
    commands and ordinary prompt text through the same string field, so text
    alone cannot distinguish a selected `/skill` from a typed `/dir` or absolute
    path. Both CM6 and the native-textarea picker retain intent only when the
    user clicks or keyboard-confirms a completion. At the user-submit boundary,
    an unselected leading slash receives an invisible U+2060 WORD JOINER; this
    prevents agent command dispatch without changing the visible editor text or
    path. Never infer intent merely from a command-shaped string, never blanket
    escape slashes, and keep app-generated lifecycle commands such as `/compact`
    outside this user-composer guard.

20. **Fullscreen row-edit chrome is one non-selectable two-track keyboard dock.**
    The upper track owns only horizontally scrolling formatting commands. The
    lower track owns completion and editor-level actions, with Settings fixed in
    its final 44pt slot. This keeps the completion action stable without mixing document formatting
    and message lifecycle in one crowded rail. Do not restore the wide Save pill,
    opaque detached rows, or a dismissal pill: on iOS each wastes the
    keyboard-adjacent area and detached labels can acquire native text-selection
    handles. The dock and its controls use `user-select: none`; this applies only
    to chrome, never the CM6 canvas, so native caret, selection, long-press Paste,
    and IME behavior remain unchanged. Desktop row editing retains Done; Mobile
    shows Hide keyboard, auto-commits the row buffer when dismissal completes,
    and returns to the default Queue/Draft card. The top-right
    ignore-modifications action and confirmation dialog remain separate.

21. **The native iOS shell can intermittently leave a gray strip above the
    keyboard when UIKit's predicted keyboard frame is taller than its final
    layout.** `UIKeyboardWillChangeFrame` and even `UIKeyboardDidShow` are not a
    durable geometry source: predictive/IME bars and third-party keyboards can
    settle in later phases without another dependable notification. The web
    must keep `--kb-inset` disabled in the native shell; applying
    `visualViewport` overlap there double-lifts the composer. The native
    `CowboyKeyboardAvoider` instead follows notification frames during the
    animation, then reconciles the WKWebView at 0/120/350/700ms against the
    owning view's authoritative iOS 15+ `keyboardLayoutGuide.layoutFrame`.
    Generation guards cancel stale corrections on a newer frame or hide. Ignore
    guide overlaps below 80px so a hidden keyboard's safe-area guide cannot
    shrink the WebView. Simulator verification must include repeated keyboard
    close/open cycles, equal layout/visual viewport heights, settled-overlap
    logs, and a screenshot with no band between app chrome and keyboard.

22. **An iPad split/floating keyboard can leave the composer and navbar near
    the top with a large blank region below.** UIKit first reports a predictive
    full-width keyboard end frame, so shrinking the WKWebView from that frame
    makes the web layout only a few hundred points tall. The default
    `UIKeyboardLayoutGuide` does not follow undocked keyboards; its collapsed
    safe-area frame therefore could not correct that early shrink. The native
    avoider must set `followsUndockedKeyboard = YES`. Both notification and
    settled-guide geometry resize the viewport only when the keyboard frame
    reaches the parent's bottom edge: a docked split keyboard receives its real
    bottom overlap, while a genuinely floating keyboard overlays the document
    and leaves the WKWebView full-height. A collapsed (<80px) guide remains a
    transient non-authoritative reading. Do not compensate in web CSS or
    `--kb-inset`; that would double-lift ordinary docked keyboards. Verify on an
    iPad-sized Simulator with repeated docked keyboard open/close cycles and on
    a physical iPad with split and floating layouts.

    **2026-09-26, OPEN, and this time it is NOT the native shell.** The same
    band appeared on the Agent surface on a physical iPad with a split keyboard
    and a third-party IME (WeType). `client_runtime_identity` for that page load
    reports `native_shell: false`, so `useKeyboardInset` was live and the band is
    `--kb-inset` padding the session column (`App.tsx`, `pb: var(--kb-inset)`).
    The session nav did not collapse at the same time, i.e. `useKeyboardOpen()`
    read closed while `--kb-inset` read a full keyboard — the two hooks disagree
    because one measures `paintedLayoutHeight(...)` and the other raw
    `innerHeight`. Rotating to landscape and back cleared it, and the 300ms
    re-measure poll did not, so the inputs are *stably wrong* for as long as that
    keyboard layout stands rather than a missed settle frame. The 2026-09-17
    `sheet_keyboard_geometry` samples only caught healthy frames
    (874 → 496 with `inner == client == root == vv`), so the bad frame's numbers
    are still unknown. `keyboard_inset_geometry` now samples the ordinary
    surface on every published change, on the first unreliable reading of an
    episode, on rotation, and every 5s while an inset stands. Do not guess a
    clamp before reading those: the open question is specifically whether
    `interactive-widget=resizes-content` already trimmed the painted box (cover
    must then be 0) or the page is full height and the keyboard really covers it.

23. **Fullscreen Mobile needs an explicit way to inspect behind the keyboard.**
    Keep one trailing dock slot for keyboard ownership. While the software
    keyboard is up it is `KeyboardHide`: blur the first-responder only. It must
    not reconfigure CM6, mutate the document, collapse the fullscreen surface,
    auto-close on a later `visualViewport` close, or add a detached dismissal
    pill. Collapse stays on the upper-track CloseFullscreen control (and Escape).
    After the keyboard is already down, the same slot is Edit: `focusEnd()` in
    the same tap so iOS raises the keyboard with the caret at the document end.
    Tapping the editor canvas still restores native focus normally.

24. **Mobile session-title editing is explicitly saved from the sheet footer.**
    While the title field is focused or contains an unsaved change, replace the
    centred liquid-glass Close glyph with a check-shaped Save action. A plain
    soft-keyboard Enter must never rename the session; only tapping Save commits.
    Keep the pending action mounted through pointer-down so WebKit cannot blur
    the input, swap the footer back to Close, and swallow the tap. Closing the
    sheet discards the local title draft. This transaction is separate from the
    CM6 composer and must not add editor keymaps or IME interception.

25. **The first iPad keyboard presentation after rotating needs current-orientation
    native geometry.** A keyboard notification can briefly combine the new
    full-width keyboard with an old-orientation bottom coordinate. Treating that
    frame as undocked leaves the WKWebView full-height, so the docked keyboard
    covers the composer until a second, warm presentation. On a real orientation
    change, `CowboyKeyboardAvoider` must invalidate the old generation, restore
    the WebView to the parent's current bounds, and then settle from
    `keyboardLayoutGuide`. A substantial full-width notification is a docked
    fallback even if its transient bottom coordinate misses the edge; genuinely
    floating iPad keyboards remain narrow and continue to overlay. Reconcile the
    guide for a bounded two-second window because iPad interface coordinates may
    settle after the old 700ms final sample. **Both the full-width fallback and a
    bottom-edge intersection must be bounded by the keyboard rectangle's
    orientation-invariant short edge.** `convertRect` can swap a stale frame's
    axes and make its old screen width look like the current vertical depth;
    trusting either the converted `height` or an unbounded
    `parentBottom - frame.minY` then shrinks a 1376pt WebView to about 480pt and
    recreates the large blank region above an iPad split keyboard. An ordinary
    current-orientation frame still resolves to the same bottom intersection.
    Ignore face-up/face-down device motion so ordinary handling cannot reset a
    visible keyboard. Verify the exact cold sequence: keyboard hidden → rotate →
    first focus, in both directions, plus split and floating keyboard regressions.

26. **Mobile compact and fullscreen composers must preserve the same inline-image
    tokens.** Replacing compact CM6 with a native textarea made long-press text
    interaction reliable, but the follow-up workaround stripped
    `![name](cowboy-att:id)` tokens and rendered every image in an external tray.
    That destroyed document position, so expanding could not restore the image
    inline. `PlatformComposerEditor` therefore uses a deliberate hybrid: compact
    touch text with no image token mounts the native textarea so UIKit owns the
    caret and long-press menu; inserting the first image writes its placement
    token at the native caret and promotes the unchanged document to CM6 so the
    widget renders inline. Fullscreen and fill layouts follow the same hybrid:
    native while token-free, CM6 while an inline token needs its widget. Keep Vim
    disabled on touch and treat the token as the placement authority across
    compact → fullscreen → compact remounts. The attachment tray is only for
    ordinary files and legacy images without a token. Never delete placement
    tokens or move token-backed images out of the editor to repair interaction.
    Drafts already damaged by the retired demotion path cannot recover their
    original coordinates; on restore, append each unplaced image in attachment
    order and mint a token so it rejoins the authoritative inline lifecycle.

27. **Pasting the first image in compact Mobile must atomically transfer both the
    document and native keyboard focus.** Compact starts as a native textarea,
    but an inline-image token promotes it to CM6. Inserting asynchronously
    converted files one-by-one reused the textarea's stale render-time value, so
    later files could overwrite earlier tokens; unmounting that focused textarea
    after async encoding also dismissed the keyboard. A deferred `focus()` cannot
    reclaim UIKit's software-keyboard session once the Paste gesture has ended.
    Clipboard extraction must inspect both
    `DataTransfer.files` and item-only file entries used by iOS. Register all
    an object-URL placeholder and insert every token synchronously from the live
    DOM value/selection during the Paste event. React then freezes that token-bearing
    document as CM6's one-shot promotion seed and autofocuses the replacement in
    the same discrete UIKit gesture. Encode the durable ACP bytes asynchronously,
    disable send/persistence while placeholders are pending, replace them by stable
    id, refresh the widgets, and revoke their object URLs. File-picker attachment remains intentionally
    non-refocusing because picker dismissal owns a separate UIKit lifecycle.
    Never repair this by externalizing inline images or feeding live React text
    back into CM6.

28. **Desktop transactional-edit Escape must follow Vim mode ownership.** A
    queued/draft row once captured every Escape on its outer Paper before
    CodeMirror could process it. The first Insert-mode Escape therefore opened
    the discard dialog instead of merely returning to Normal. The outer capture
    remains necessary because Normal focus lives on the non-editable command
    sink, but it must query the mounted editor's actual CM Vim state. Insert,
    Visual, operator-pending, and partial key-prefix states belong to Vim; only
    plain Normal may delegate Escape to Cowboy's discard/stop chrome. Do not use
    asynchronously mirrored React mode text for this boundary, and do not move
    the check to Mobile or alter the contenteditable node. Verify first Escape
    Insert to Normal, Visual to Normal, and a second Normal Escape to the modal.

29. **Desktop CM6 callbacks must be stable across native composition.** A live
    production trace showed that the document transaction was followed by two
    effect-only editor dispatches for every typed character. The editor DOM and
    `extensions` identity stayed stable, but `ComposerWorkspace` recreated its
    draft `onChange` callback after mirroring each character into React.
    `@uiw/react-codemirror` includes `onChange` in the dependency list of the
    effect that dispatches `StateEffect.reconfigure`, so the callback churn
    reconfigured CM6 during macOS marked text. The visible failure is an
    underlined pinyin fragment left behind while the normal editor paint appears
    to vanish; the performance failure is a delayed next paint after otherwise
    short input processing. **Fix (`ComposerEditor.tsx` and
    `useComposerDraftController.ts`):** pass one lifetime-stable ref bridge to
    `@uiw`, and keep Desktop's uncontrolled document/draft hot path in refs plus
    the already-debounced draft store. React only observes semantic transitions
    such as empty to sendable or attachment placement; native touch controls keep
    their live React mirror. `reconcileDeletedInlineImages` must preserve the
    attachment-array identity when no image was removed. Never pass a render-time
    callback directly to `@uiw`, and never restore per-character Desktop text
    mirroring merely to enable an action—the authoritative ref already supplies
    submit, park, schedule, and persistence.

30. **Inline-image actions must not own focus.** MUI `Popover` is backed by a
    `Modal` and `FocusTrap`; opening it for Preview/Delete moved focus away from
    CM6, which immediately ended iOS's software-keyboard session. Render this
    contextual toolbar with non-modal `Popper`, keep the editor's native
    selection active, and prevent its buttons' pointer-down default so Delete
    does not focus chrome before it edits the document. Preview still prevents
    pointer-down default so the tap is not eaten, then explicitly dismisses the
    software keyboard and two-track chrome before opening the lightbox — leaving
    the keyboard up parks `∧ ∨ ✓` over the image. Keep action glyph sizes rem-based so the global
    font-size setting scales them with their labels. Never repair this with a
    delayed editor `focus()`: once the original UIKit gesture has ended, that is
    too late to preserve the keyboard session and can regress long-press menus.

    2026-12-10: UI-response telemetry observes the toolbar Paper ref on
    portal mount only; it does not change Popper, pointer handling, focus,
    selection, or layout. No physical iOS acceptance is implied.

31. **The iOS paste-permission alert temporarily hides the focused textarea.**
    Accepting “Cowboy would like to paste” resumes the native `paste` event, but
    `document.activeElement` can be `BODY` while the system alert returns. The
    first inline image still replaces compact Mobile's native textarea with CM6;
    checking only the active element therefore mounted CM6 without autofocus and
    dismissed the keyboard with the old textarea. `PlatformComposerEditor` now
    records an image-paste promotion intent synchronously in the resumed paste
    callback and consumes it in that same native-to-CM6 React commit. Non-image
    paste and file-picker attachment do not set the intent. Do not replace this
    with a timer or post-mount refocus: neither can inherit the original UIKit
    keyboard transaction, and both risk the native long-press menu.

32. **The whole visible compact input must be the native editing hit target.**
    MUI's default multiline `OutlinedInput` puts its vertical padding on a
    non-editable wrapper, so the 44px field contained only a roughly 14px-high
    textarea. A long press in the visually valid top/bottom inset therefore hit
    a DIV; UIKit treated it as an outside touch, and small long-press drift could
    additionally let Cowboy's pager or Session drawer capture the gesture and
    dismiss the keyboard. Move multiline padding onto the textarea, make that
    editable element at least 44px high, and mark both native and CM6 composer
    wrappers as pager/drawer-ignore regions. The writing surface owns every
    touch that starts inside it; navigation gestures begin outside it. Do not
    paper over an inert inset with delayed focus, pointer-down selection writes,
    or a larger non-editable wrapper.

    The same rule applies after an inline image promotes the focused compact
    textarea to CM6: propagate the expanded editor area's height through
    `.cm-theme-none`, `.cm-editor`, and `.cm-scroller` so `.cm-content` truly
    fills the visible canvas. A `min-height: 100%` contenteditable without that
    resolvable ancestor height still collapses to one text line and leaves the
    apparent writing area inert.

33. **Mobile formatting and completion actions share one two-track keyboard
    accessory dock.** The former single rail mixed Markdown transformations with
    keyboard, attachment, and completion lifecycle actions; overflow then made the
    stable Settings area look like a selected column. `MobileComposerAccessoryDock`
    now owns one 96px material with two semantic tracks. The upper track owns
    attachment, message lifecycle, and the non-scrolling right-edge primary
    group. The lower track owns Undo/Redo/Paste plus horizontally scrolling
    formatting; Hide keyboard is its non-scrolling final 48px slot nearest the
    keyboard. Fullscreen editors render that material as
    the same inset, rounded panel used by the compact composer, not as two
    edge-to-edge system bars. Both surfaces use the same 8px Mobile composer
    gutter; do not introduce a separate fullscreen inset. Its only internal
    separator is the quiet horizontal boundary between semantic tracks. Settings
    is an ordinary trailing 44pt formatting action inside the scrollable group,
    never a sticky selected-looking rail, gradient, or separately divided region.
    Main fullscreen compose also moves Collapse into the upper
    message-action track and uses that track's flexible center for Save Draft,
    Schedule, and state-gated Force Push; do not restore a mostly empty top app
    bar. The overlay
    itself must retain `safe-area-inset-top`: removing the app bar also removes
    the inset it used to consume, otherwise the first editor line sits beneath
    the iPhone status bar/Dynamic Island. Draft and
    Queue keep their separate overlay discard action and reuse the dock with Done
    editing, omitting the main composer's delivery actions.
    An inline Queue/Draft editor is the sole Mobile writing focus while active:
    the ordinary new-message composer yields its slot and the shared pending
    scrollport may grow to 56vh. Do not stack two complete composers above the
    keyboard or retain the ordinary 40vh list cap around the active editor.
    While any Mobile Composer has focus, its complete visible card owns every
    touch that begins inside it, including blank editor canvas, attachments, and
    both accessory tracks. The shell pager and Session drawer must test the
    closest `[data-mobile-focus-composer]` for `:focus-within` before reserving a
    horizontal gesture. Protecting only the textarea or CM6 content node leaves
    the deliberately generous writing canvas as an accidental navigation zone.
    Keep this focus-scoped: an unfocused compact card may still participate in
    the normal spatial navigation model.
    Keep every action in an equal 44pt slot:
    Send/Done uses primary color for hierarchy, not a circular container. Keep this dock in the
    WebView and adjacent to the native-resized keyboard, with a 6px outer breathing
    gap rather than padding either action track. That gap is owned by the surface
    positioning the complete composer, never by `MobileComposerAccessoryDock`
    itself: otherwise fullscreen compose double-counts it while an embedded dock
    gets none. In the native shell, a focused fullscreen editor must not add
    `safe-area-inset-bottom` above the already-resized WKWebView; use the 6px gap
    alone until focus leaves. Moving it into a native
    `inputAccessoryView` would split CM6 command/selection authority across a
    bridge. Compact compose reuses this interaction model as one adaptive dock:
    its message-action track is present at rest, and the formatting track expands
    above it while the persistent editor owns focus.
    Settings remains an ordinary equal-width formatting action, never a sticky
    contrasting block. The fixed lower slot is reserved for Hide keyboard across
    main, Queue, Draft, compact, and fullscreen surfaces. Focus may increase the editor canvas, but the card radius
    and horizontal outer edge stay on the shared Mobile panel geometry. Do not
    animate margin or width on focus: that makes the right border jump and reads
    as a different component replacing the compact composer. Coordinate the bottom session-nav
    exit with CSS `:focus-within`; the same focus transition may inset and round
    the whole composer into a keyboard-adjacent input card, but must preserve
    Cowboy's complete action rows rather than substituting another product's
    button model. Never mirror focus through controlled editor
    state. Toolbar changes must not add focus retries, controlled editor state,
    editor remounts, or a second floating compact-composer toolbar.
    Every pointer-operated accessory button prevents its pointer-down default so
    MUI cannot take focus from the editor before activation; click semantics and
    keyboard accessibility remain intact. The fixed primary slot must also
    commit a stationary touch on reliable `pointerup` and suppress the duplicate
    compatibility click: iOS WebKit can otherwise swallow the first Collapse or
    pending-edit completion tap during a focus/keyboard transition. Fullscreen
    Collapse is the one action that replaces the focused editor, so it alone
    owns the non-scrolling right-edge primary slot. Send/Queue remains the final
    message action before the flexible spacer; grouping it with Collapse falsely
    makes delivery look like view chrome and wastes the useful center slot.
    Synchronously mount the
    compact editor and transfer focus within the originating gesture. Never
    replace either rule with a timer, which runs after UIKit has ended the
    keyboard transaction.

34. **Mobile scrollback batches are measured in visible rows, not cursor
    pages.** History cursors are byte bounded, so a tool-heavy page may render
    only a few cards. One upward gesture keeps fetching sequentially until at
    least ten new `[data-key]` transcript rows have mounted and the reserved
    skeleton band is filled, or history ends. Keep the ten-page ceiling as a
    pathological-session safety bound. A remaining `beforeSeq` owns a quiet
    page-head skeleton group. Promote it before I/O and replace it from its lower
    edge as older rows mount. The placeholder
    should resemble compact thought headings plus tool cards; do not regress to
    a delayed, detached, or floating loading overlay. `loadOlder` must remain
    bounded by a client timeout and report cursor progress. HTTP completion is
    not mounted-content completion: iPhone render pacing may defer the new React
    rows, so replacement geometry must wait for a real row-count or content-height
    change before measuring. A suspended fetch or unchanged cursor must collapse
    the active band instead of leaving Mobile behind a permanent expanded skeleton.
    Permit one delayed automatic retry while the boundary remains near the
    viewport; after that, expose an explicit Retry action. Do not leave the
    threshold consumed with an inert loading-shaped block. A request uses compact
    thought-plus-tool rows; mounted content consumes the expansion back to the
    next quiet page-head group. Automatic visible-boundary requests are guarded
    once per `beforeSeq`, not once per session: advancing the cursor must re-arm
    the guard so a newly visible skeleton converges without requiring a scroll.
    Retained projections apply their saved offset after the first layout pass,
    so boundary detection must converge across the bounded viewport-restoration
    window rather than trusting one `requestAnimationFrame` measurement.
    A failure replaces the skeleton with a
    visible Retry row rather than clipping the action above placeholder cards.

35. **Desktop inline expansion is not a cross-surface preference.** The
    persisted `composer-expanded` and drag height describe Desktop's resizable
    inline Prompt canvas only. Mobile and tablet use their explicit fullscreen
    sheet for long-form writing; their ordinary composer must always pass
    `expanded=false` and no persisted height to the platform editor. Browser
    storage can survive a Desktop/iPad surface-classification change, so gating
    only the expand button is insufficient: gate the editor props at the shared
    workspace boundary. Otherwise a stale Desktop `true` silently promotes an
    empty Mobile native textarea to a 48vh CM6 canvas, producing a large blank
    composer while the UI still presents Mobile's fullscreen affordance.

36. **Fullscreen Mobile blank space must be real contenteditable height, not
    `scrollPastEnd()` padding.** `scrollPastEnd()` writes a viewport-sized inline
    bottom padding onto CM6 content. It is useful for reading/scroll positioning,
    but on iOS the visually empty area is an unreliable native edit-menu anchor:
    long press works near a real line yet often does nothing across the expanded
    canvas. The compact image-promoted editor was reliable because its complete
    height chain resolved to `.cm-content`. Fill mode now follows that same model:
    wrapper, theme, editor, scroller, and content all resolve to the visible height,
    while the `scrollPastEnd()` extension is omitted. Never compensate with a
    pointer-down selection dispatch or delayed focus; both cancel UIKit's active
    long-press recognizer.

37. **A modal Composer settings sheet must end the editor focus session before
    it paints.** Accessory actions normally prevent pointer-down default so
    formatting, attachment, and inline controls do not dismiss the iOS keyboard.
    Toolbar Settings is different: it opens a full-cover DetentSheet, which hides
    the keyboard. If the old textarea/CM contenteditable remains
    `document.activeElement`, the compact card's `:focus-within` height survives
    without a keyboard and leaves a large empty Composer after the sheet closes.
    The Settings trigger therefore releases only the active element whose
    closest owner is `[data-mobile-focus-composer]`, synchronously before it
    opens the sheet. This applies to an in-Composer toolbar trigger, the
    navbar's Session settings trigger, and the global App Settings trigger.
    Both navbar triggers sit outside that owner and must release focus on
    pointerdown before WebKit transfers focus to the navbar button.
    `ComposerToolbarSettings` repeats that narrow release in a
    layout effect only as a fallback for non-toolbar callers. Waiting for the
    effect alone is unreliable on iOS because modal focus transfer can replace
    `document.activeElement` before it runs while the old card still paints its
    focused geometry. Do not move that blur to the shared accessory button
    primitive: ordinary formatting and attachment actions must continue to
    preserve keyboard focus.

    The same scoped release marks the successful end of a Mobile delivery action.
    Send/Queue, Jump to front, Save draft, and confirmed Force push keep the
    editor alive until their authoritative operation resolves, then release both
    the editor and any toolbar button that became `document.activeElement` during
    the touch. Schedule releases after its local store commit. Confirmation
    cancellation, rejection, and invalid/no-op actions retain the keyboard and
    draft. Modal/Popover teardown can restore the old editor focus, so the shared
    dismissal repeats after the next paint. Desktop never uses this touch keyboard
    boundary.

38. **A full-height touch Composer without inline images stays a native
    textarea.** Resolving the complete CM6 height chain makes the blank canvas a
    real `contenteditable` hit target, but physical iPhone testing shows that
    WebKit still anchors its edit menu unreliably when a long press is far from
    the nearest real text line. The compact editor did not reproduce the bug
    because UIKit owned a native textarea. Fullscreen and expanded touch editors
    now use that same native control for plain token-free prose. Any *complete*
    construct mdlive already renders — heading, list, quote, fence, HR, setext,
    `*italic*` / `**bold**` / `_em_`, `~~strike~~`, `==highlight==`, `` `code` ``,
    and `[label](url)` / `![alt](url)` — promotes the same document to CM6 so
    Obsidian live preview can hide inactive-line markers. Incomplete pairs
    (`*hi`, `==`) stay native so IME can finish the wrap before the editor
    swaps. An inline-image token still promotes the document synchronously to
    CM6 so its widget remains in flow. Capture the native caret on markup
    promotion and inherit the keyboard in the same commit, the same way image
    paste does. Keep the live native value separate from CM6's frozen mount seed.

    Still not live-previewed (same as the v1 mdlive exclusions): GFM tables,
    `[[wiki]]`, `$math$` / `%%comment%%`, and callouts. Those either need a
    contenteditable widget (IME landmine) or have no lezer/mdlive node yet.
    Do not widen this list without adding a real inactive-line decoration.

    Do not split long-press into a UIKit path near text and a Cowboy-drawn Paste
    fallback in the blank canvas. The two menus have different appearance,
    placement, permissions, and gesture semantics, so an empty document appears
    to use a different editor. The fullscreen textarea already fills the visible
    writing canvas; leave its touch sequence untouched and let UIKit own the edit
    menu everywhere, including when the document is empty. The app may handle an
    actual native `paste` event for attachments, but must not intercept the hold
    that presents it. Do not replace this with a transparent overlay, synthetic
    pointer selection, `contextmenu`, or delayed refocus: those either suppress
    native selection/IME or cannot summon iOS's menu reliably.

    Keep the obsolete blank-canvas clipboard reader deleted as well as its
    visual menu. A dead `navigator.clipboard.read()` fallback makes it too easy
    to accidentally restore a second paste interaction later. Ordinary native
    paste still reaches the textarea's real `paste` event after UIKit completes
    the gesture. The fixed native-shell image action in pitfall #59 is a separate
    explicit button; it must not add a canvas overlay or browser clipboard
    preflight.

39. **Native-to-CM6 image promotion transfers selection, not only text and
    focus.** The first inline-image token immediately unmounts the native iOS
    textarea, so its `selectionStart` no longer exists when CM6 constructs its
    initial state. Record the caret at the end of the inserted token before the
    controlled `onChange`, then pass it as CM6's initial `selection` in the same
    render that transfers the token-bearing document and keyboard focus. A
    later `focusEnd()` is incorrect: it moves past unrelated trailing text and
    is too late to make the native-to-CM6 handoff atomic. Treat the previous
    editor kind and the pending caret as commit-owned state: React may replay or
    supersede render attempts, so mutating/clearing those refs during render can
    make the committed attempt see "already CM6" and fall back to offset 0.
    Release the one-shot caret and paste-focus claim only from a layout effect
    after the CM6 child has committed its initial EditorState.

40. **Starting a Mobile Queue/Draft edit must mount and focus the real editor
    inside the initiating tap.** Updating the parent `editingId` normally leaves
    the editor mount batched until after the click handler returns. A layout
    effect wrapped in `requestAnimationFrame` is later still: the card appears,
    but iOS has already closed its user-activation window and will not raise the
    software keyboard. For touch editing, synchronously commit the row editor
    with `flushSync`, then call `focusEnd()` on that real textarea before the tap
    returns. Do not substitute a hidden keyboard claim; it can preserve a raised
    keyboard across an existing focus transfer, but it does not arm the newly
    mounted editor's native Paste/Select recognizer. Do not repeat focus on the
    next frame, because that second programmatic focus can leave a caret visible
    while WebKit declines the keyboard.

41. **Mobile Composer focus and collapse use one motion timeline.** The editor
    canvas, formatting row, card surface, and bottom Session bar all use
    `mobileComposerFocusMotion`. On collapse, formatting controls fade first
    while their row and the editor height settle together; the Session bar
    rejoins during that same motion. On expansion, the Session bar yields
    immediately and controls appear after the card has started opening. Do not
    tune those durations independently: mismatched height, opacity, and padding
    transitions make keyboard dismissal look like several clipped panels.
    Preserve the same 4px stack gap between the transcript hairline and the
    first Composer surface as between Plan, Pending, and Composer children;
    removing it visually fuses the transcript and input surfaces.
    Once a real touch editor owns the visible keyboard, switch presentation to
    one floating Composer card: keep Plan/Queue/Draft state mounted but hide its
    surrounding panels, and suppress the shell's full-width glass and hairline.
    The focused card must then own its own clipped `backdrop-filter`; a translucent
    tint alone leaves transcript glyphs readable through the editor, especially
    in light mode. Keep the prefixed WebKit property beside the standard one.
    Queue/Draft edits keep their transaction-owning scrollport mounted while
    stripping its header, sibling panels, frame, and every non-editing row. The
    outer pending region must not scroll in this state; only the active editor
    owns any content overflow. Continue measuring the invisible shell so
    transcript bottom clearance follows the focused card.
    The transcript boundary uses one constant 4px separation across idle,
    focused, fullscreen, and Queue/Draft edit transitions; do not key that inset
    on focus, because fullscreen handoff otherwise makes the gap jump. Internal
    stack children use that same 4px rhythm so optional Pending panels have
    equal space above and below. Keep destructive Clear out of the card's
    top-right utility rail; only the compact main editor's Fullscreen action
    remains there. During keyboard focus, keyboard dismissal owns the lower
    bar's fixed trailing action slot and Clear stays in the scrollable
    message-action track above it. The touch editor area
    keeps an 80px minimum so that compact fixed rail never manufactures a tall
    blank canvas or overlaps itself; content growth remains textarea-owned.
    Keep keyboard dismissal outside every horizontal scroller, so iOS
    rubber-band cannot move it. Clear belongs immediately after Schedule in the
    scrollable delivery actions and stays mounted disabled when there is no
    clearable text or attachment.
    Keep Force push earlier in the scrollable action sequence and Schedule next
    to the fixed rail; two lightning-shaped glyphs beside each other make the
    terminal cluster visually ambiguous.
    Keep that dismissal control outside the horizontally scrollable action
    track: iOS rubber-band moves every descendant of the scroller, including a
    `position: sticky` child, before sticky settles back into place.
    The scrollable action track uses compact fixed gaps rather than
    `space-evenly`: distribution space made adjacent Schedule and Clear actions
    look unrelated and hid the fact that the row could scroll. Fade only the
    edge that has offscreen content, measured from the real scroll extent; the
    affordance disappears at either end and never animates either fixed trailing
    group with iOS rubber-band.

42. **The Mobile keyboard-dismiss action is an explicit focus boundary, not an
    editor mutation.** Keep the button in the lower editing track's fixed final
    slot and reveal that track from the composer's native `:focus-within` state; do not mirror
    focus or keyboard visibility through React state. Its `pointerdown` must
    prevent the button from stealing focus, and its click must call the shared
    keyboard-dismiss helper without changing text, selection, attachments, or
    expanded state. This makes the keyboard collapse predictably while leaving
    the draft exactly where the user stopped typing.

53. **Page View's conditional Composer must not unmount on delivery intent.** The
    mobile Page Dock mounts the new-question Composer only while its local
    compose intent is present. Calling the parent's `onSubmitted` callback as
    soon as the prompt command is created tears that Composer down during the
    originating iOS send gesture, while the keyboard and Page Dock are still
    reflowing; the first tap can then look like it only closed the editor. Keep
    the Composer mounted until the queue/chat acknowledgement succeeds, then
    release the keyboard and clear the Page intent. The send accessory may use a
    stationary touch `pointerup` fallback when WebKit drops the compatibility
    click after scroll momentum, but must retain native textarea focus on
    `pointerdown` and keep ordinary click/keyboard activation intact.

## Verification matrix (run the WHOLE thing after any editor change)

2026-11-27: the Mobile Clear composer (`DeleteOutline`) trigger and its non-modal
Popper were removed from `Composer.tsx`; `MobileBranchSwitcherButton` moved to
the trailing slot of the Mobile action row with `GitForkIcon`, leaving
`AccountTreeOutlined` reserved for background tasks / future orchestrator &
swarm. Historical note below retained for any future non-modal composer Popper:

2026-10-03: the Clear composer trigger and its non-modal Cancel/Clear all
buttons need both pointer-down and mouse-down focus prevention, matching the
expand control. iOS 26.5 WebKit still delivered a compatibility mouse-down after
the prevented pointer event during the Option 1 image regression run; the native
textarea blurred and the keyboard closed. Keep the Popper and editor mounted;
prevent the follow-up focus transfer as well. This does not change pitfall #69.

On the **iOS Simulator** (or device), in BOTH the inline composer and the
fullscreen editor:

- [ ] Type pinyin on a `**`/`# ` marker line — no dropped/garbled chars (pitfall #1).
- [ ] Caret is visible + stays visible while typing/scrolling (pitfall #2).
- [ ] With the software keyboard visible, open Clear all, cancel it, reopen it,
      and confirm it: the keyboard stays visible throughout, text clears only on
      confirm, and the same editor retains its caret (pitfall #43).
- [ ] With the software keyboard/action rail settling, tap Send once: exactly
      one message is submitted and the delayed compatibility click never opens
      Clear conversation (pitfall #100).
- [ ] Long-press → the Paste/Select menu appears; Paste works (pitfall #3).
- [ ] In fullscreen, long-press near text and in an empty canvas both use the
      same native iOS edit menu; no Cowboy-drawn Paste pill appears.
- [ ] No stray dot near the caret / rendered markdown (pitfall #4).
- [ ] `**`/`(`/`` ` ``/`[` then Backspace clears the whole pair (pitfall #5).
- [ ] Put the caret/selection in the middle of inline text → expand → type →
      collapse: text and the exact forward/backward selection are preserved,
      with no second focus write (pitfalls #6 and #58).
- [ ] Edit a Queue/Draft row, change text, then tap the panel header: the edit
      stays visible behind a Save/Discard/Keep decision; no hidden editor owns
      the composer slot. Save or Discard collapses the panel and restores the
      ordinary new-message composer (pitfall #17).
- [ ] Start an unchanged Queue/Draft edit and tap the panel header: it closes and
      folds directly without a confirmation flash (pitfall #17).
- [ ] Tap a Queue/Draft message to edit: the compact editor appears with its caret
      at the end and the software keyboard opens in the same interaction
      (pitfall #40).
- [ ] Dismiss the keyboard while editing a Queue/Draft row (inline and fullscreen):
      the latest non-empty buffer persists and the default pending card returns;
      the accessory action shows Hide keyboard rather than Save/Done (pitfall #18).
- [ ] In fullscreen, Hide keyboard only lowers the software keyboard. The
      surface stays open, the slot becomes Edit, and tapping it focuses the
      caret at the end and raises the keyboard. CloseFullscreen (not Hide)
      is what leaves fullscreen (pitfall #23).
- [ ] Toolbar quote/list/heading: caret lands AFTER the marker (pitfall #7).
- [ ] Toggle Source mode (toolbar `RAW` button, or workspace prefix → E on
      Desktop) with a caret mid-text: the document is byte-identical, markers
      become literal, the caret and selection survive, undo still crosses the
      flip, and typing pinyin on a marker line stays clean in BOTH modes
      (pitfall #108).
- [ ] Attach a photo, then type — keyboard returns, input works.
- [ ] Paste a photo in the middle of text — the image lands at the caret and the
      caret resumes immediately after the image, before the original trailing
      text; the keyboard stays visible.
- [ ] **OPEN (pitfall #69):** after a pasted image, software-keyboard Return
      (and Backspace back onto the image) must move the *painted* iPhone
      caret with CM6. Not accepted. Simulator CSS caret is not evidence.
- [ ] With an empty clipboard, a press on the Paste accessory changes nothing.
      With copied text it replaces the exact current range, leaves the
      caret after the inserted text, and keeps the keyboard open. Neither the
      text nor a copied photo is probed or read merely because the keyboard
      opened or the app focused or resumed (pitfall #59).
- [ ] In the main composer and Queue/Draft editing, test Paste in both compact
      and fullscreen states: copied text or an image replaces the exact current
      range, the keyboard remains open, and neither the button nor `BODY` owns
      focus after insertion. Repeat with an image supplied by the Screenshot/IME
      shelf so the provider data/file fallback is exercised (pitfall #59).
- [ ] Attach a photo, put the caret below it, press the SOFT-keyboard Backspace
      twice — the image is ringed then deleted (never on the first press), the
      token-free native textarea inherits the exact caret, and the keyboard
      stays open (pitfall #12; the keymap runs through CM6's iOS key replay).
- [ ] Headings/bold/italic/code/list render (inactive line) + reveal (active line).
- [ ] Native iOS Pinyin: type unmarked latin, tap a candidate in the
      system bar — the Chinese word commits and composition continues.
      Repeat after an inline image, and on the native textarea (no
      image / no complete markdown). WeChat IME still works (pitfall #80).
- [ ] Type pinyin and leave it marked, then tap Send, Clear all, or dock
      Paste (native textarea and CM6): the marked text commits, the action
      applies, the keyboard stays up, and the next keys still type
      (pitfall #110).

Desktop (Chrome bridge) covers render + vim + desktop IME, but **cannot** prove
#1–#3 — those are iOS-only.

Desktop Vim + IME checks:

- [ ] In Normal and Visual/operator-pending mode, `compositionstart` enters Insert.
- [ ] With a CJK input source active, physical `i` enters Insert without opening a
      candidate window; motions/operators remain Vim commands in Normal mode.
- [ ] `a/A/o/O/s/S/C/R` and `c{motion}` enter Insert with a visible native caret;
      for `o/O`, the Selection anchor is the new active `.cm-line`, not `.cm-content`.
- [ ] `.cm-content` stays the identical DOM node and remains `contenteditable=true`.
- [ ] Composition text is accepted with a visible, focused caret after the switch.
- [ ] Typing/composition keeps the same `.cm-content` node and emits no callback-
      identity `StateEffect.reconfigure` after the document transaction.
- [ ] Escape returns focus to the command sink and the status line shows `IME SAFE`.
- [ ] Workspace prefix then `L` focuses and expands a visible Plan from outside
      the editor and from Insert/Normal/Visual; bare `p/P` remains native Vim
      paste in Normal mode. Prefix then `P` returns to Prompt with the prior
      Insert/Visual mode, selection, and caret intact.
- [ ] At a mobile viewport, the Desktop Vim/IME chunk is not requested and Mobile
      editor behavior is unchanged.

43. **Editor chrome and input actions must not share one mobile overlay rail.** The touch composer reserves its top-right edge only for editor-level chrome: Fullscreen and Clear all. Extending that absolute rail into the delivery and formatting bands makes Force push appear to join the rail and causes the three rows to overlap on narrow phones. Hide keyboard is instead the sticky trailing action of the horizontally scrollable delivery row; it is shown only while the real editor owns focus. Clear all stays visible but disabled when the composer is empty. Its confirmation must use a non-modal `Popper`, not MUI `Popover`: disabling `Popover`'s auto/enforced/restored focus was insufficient because its underlying `Modal` lifecycle still ended the iOS software-keyboard session. Opening, cancelling, and confirming all prevent pointer-down focus transfer; confirmation clears the editor and attachments in the same still-focused editor, with no delayed refocus.

44. **Touch Composer action density follows available tablet width.** Portrait
    phones distribute the compact message actions across the row so every 44pt
    target remains easy to reach. At 700px and wider, including iPad split and
    full-width layouts, the same actions form a compact left-aligned group with
    a small fixed gap. Do not stretch a few actions across an iPad canvas or
    classify iPad as Desktop to obtain this layout; this is a visual density
    rule inside the touch product and does not change editor, focus, keyboard,
    or gesture ownership.

45. **A focused Mobile Composer is owned by the real editor, not by its outer
    card.** The compact card contains utility buttons, so card-wide
    `:focus-within` can remain true after the textarea/contenteditable has
    blurred and leave a tall canvas that looks editable but cannot summon the
    iOS keyboard. Promote the card canvas only from
    `[data-mobile-editor-area]:focus-within` together with a visible keyboard.
    The two-track formatting row is keyboard *presentation*: WKWebView can
    move `activeElement` to `body` during IME or the 123-pad while the caret
    and software keyboard stay, and requiring `:focus-within` then collapses
    that row so the action rail paints under the iOS `∧ ∨ ✓` accessory.
    Show the formatting row from `data-mobile-keyboard-open` alone. Hide
    keyboard / Settings still dismiss that surface by clearing the keyboard
    signal. The token-free native
    textarea must remain content-sized and grow through MUI's native autosizer
    up to its row limit. Do not give its parent an independent focused minimum
    height or force the MUI/textarea chain to `height: 100%`: that manufactures
    a large blank writing canvas below a short prompt. Every *visible* writing
    pixel must still belong to the native textarea; a larger editor is earned by
    wrapped/new lines or the explicit fullscreen surface. Inline-image CM6 keeps
    its resolvable height chain because its contenteditable widget canvas has a
    different ownership model. Do not replace either path with mirrored React
    focus state or delayed refocus. iOS and third-party keyboards may dismiss
    while leaving that real editor focused. Observe the shared
    `visualViewport` keyboard signal and, only after a proven open-to-closed
    transition, synchronously release the surviving Mobile Composer focus.
    This keeps native `:focus-within` authoritative while preventing a hidden
    keyboard from leaving the promoted canvas and toolbar behind. Never blur on
    the initial focused-but-not-yet-resized interval.

46. **Mobile editing ownership and software-keyboard visibility are separate
    layout signals.** Queue/Draft editing says which buffer owns the editor; it
    does not prove that the keyboard is visible. Plan/column layout likewise
    describes surrounding content, not permission to fill the phone viewport.
    Only the shared `keyboardOpen` signal may promote pending-editor height or
    keyboard-focused chrome. Keep `height: 100%`, flex-fill, and editor `fill`
    behavior Desktop-only, otherwise Plan plus Queue/Draft can leave a large
    empty Composer after keyboard dismissal. Desktop embedded controls must
    scale icon and keycap geometry through `--cowboy-font-scale` or root-relative
    units; fixed pixel or minimum-font-clamped glyph sizes drift from the global
    font-size setting.

47. **Queue/Draft editing chrome is keyboard-bound on touch surfaces.** The
    initiating tap may briefly mount the editor before `visualViewport`
    publishes an open keyboard, but once an open frame has been observed the
    first closed frame must render the ordinary pending card immediately.
    Buffer persistence and editing-ownership cleanup may finish in the next
    animation frame; stale ownership must never keep the expanded editor or its
    formatting/delivery rails visible without a software keyboard. Some iOS
    third-party keyboards shrink `innerHeight` and `visualViewport.height`
    together, so keyboard detection needs a keyboard-free baseline plus actual
    editable focus, not only their instantaneous height difference.

48. **Fullscreen delivery closes on acknowledgement, not on intent.** A main
    Composer Send/Queue remains expanded while its authoritative operation is
    pending, then closes only after success. Force push follows the same rule
    after its confirmation action resolves; closing only the confirmation
    Popover leaves an empty fullscreen editor behind. Cancellation, rejection,
    and invalid/no-op delivery retain the editor and its draft so the user can
    retry. Keep Draft/Queue row editing separate: its primary action finishes
    the edit transaction rather than delivering that pending item.

49. **The floating Composer stack has one border-box geometry owner.** Settled
    actionable status, Permission, Plan, Queue/Draft, attachments, and the
    primary Composer stay in one ordinary flex column with one 4px rhythm.
    Transient judge progress is different: it belongs to the live Transcript
    tail and must never mount a Composer stack slot. Its pill shares the settled
    status pill's height and relies on the existing Transcript bottom inset, so
    judge-progress removal and verdict-status insertion exchange the same visual
    band without another reservation or a boundary jump. Settled Status and
    Permission must not return to absolute positioning or publish a root-level
    height variable: separate mount/cleanup timing lets Transcript combine stale
    reservations after context clear, panel editing, and keyboard dismissal. App
    measures the complete stack once and publishes one settled Transcript bottom
    inset.
    Observe the AppBar and Composer with `ResizeObserver`'s `border-box`, not its
    default content box: iOS keyboard dismissal restores safe-area padding while
    leaving the content box unchanged, so the old observer kept a 44px navbar
    reservation after the real outer height returned to 60px. Viewport and focus
    settle measurements remain the final safety net for WebKit frames that omit
    the last resize callback. Every direct Mobile stack child is full-width with
    `min-width: 0`; a long editor or pending row must never transfer its intrinsic
    width to the stack. This changes layout ownership only—do not add editor
    remounts, delayed focus, controlled values, or IME event handling to repair
    geometry. The Mobile Transcript owns one DOM-first 6px tail spacer below
    whichever element is visually last: Markdown, Thinking, Judging, optimistic
    content, quiet recovery, or a Page footer. Keep this external to every item;
    type-specific padding recreates unequal boundaries whenever the final item
    changes. The Composer stack separately retains its 4px internal rhythm.
    Each Thought
    step owns a dedicated indicator grid lane: the bulb/dot centre is anchored to
    `0.5lh`, the inherited first-line centre, while the lane stretches with
    multi-line content for its connector. Do not restore separate current/done
    `em` top offsets; they drift whenever Reading font size or surface padding
    changes. A keyboard-focused Mobile Composer is also one bounded flex column:
    the shell, workspace, card, and editor may shrink with `min-height: 0`, while
    formatting and delivery rows never shrink. A short native textarea remains
    content-sized; only an overlong prompt is clamped by the available WebView
    height and scrolls inside the real textarea. Never cap or scroll the complete
    card, because that hides the rich-text row and moves editor chrome with text.

50. **Queue/Draft keyboard completion must survive native long-press setup.**
    iOS can briefly publish a keyboard-closed `visualViewport` frame while UIKit
    promotes a textarea long press into its Paste/Select menu. Pending-row edits
    used to treat that first false frame as completion, immediately auto-save,
    and unmount the textarea; UIKit then lost its native anchor and only the
    keyboard dismissal remained visible. Keep the real touch editor mounted for
    the shared 550ms keyboard settle window and finish only if the keyboard stays
    closed. A renewed open frame cancels the timer. The explicit Hide keyboard
    action remains immediate. In fullscreen pending-row editing, keep that
    keyboard-only action fixed at the lower track's right edge and use
    `CloseFullscreen` for the upper-right completion action that saves and
    returns to the ordinary card; two KeyboardHide glyphs falsely present
    different actions as duplicates. Do not
    intercept pointer, touch, `contextmenu`, or
    selection events to implement this guard: UIKit must continue to own the
    long-press sequence end to end.

51. **Focused Queue/Draft editors use the primary input's material, not a
    transparent pending-panel fill.** The pending row already shares the native
    textarea and keyboard accessory dock, but its old transparent Paper allowed
    the transcript to remain legible underneath the floating edit surface. That
    looked like editor text colliding with the conversation even though DOM
    geometry was correct. Keep the focused background, border, radius, blur, and
    shadow in `mobileFocusedComposerSurfaceSx` and apply that primitive to both
    the primary input and pending-row editor. The fill is fully opaque paper:
    CodeMirror's scroller is a separate iOS compositor layer, so any alpha
    still samples the transcript. Apply the same fill whenever the software
    keyboard is open, not only while `:focus-within` holds. This is a
    paint-only alignment: do not add focus handlers, editor remounts,
    controlled values, or custom touch handling.

52. **Touch-only pointers must not retain synthetic-hover tooltips.** MUI's
    `disableTouchListener` prevents its long-press path, but iOS WebKit can still
    synthesize mouse hover after tapping an icon and leave the tooltip visibly
    stuck. Keep focus and touch listeners disabled globally, and also disable
    the hover listener when `(hover: hover)` does not match. Real desktop hover
    keeps tooltips; touch controls remain named by their `aria-label`. Do not
    solve this with pointer/touch interception around the composer because that
    would compete with UIKit's native selection and paste sequence.

54. **Mobile Queue/Draft inline edits expose context actions in the first
    accessory track.** Keep `Expand editor` in that track's non-scrolling right
    group so it remains stable while Attach and contextual actions scroll; never
    put it back as an absolute button over the writing canvas. Draft editing
    exposes Send and Schedule; Queue editing exposes confirmation-gated Force push. Persist the
    latest editor buffer before any of these operations, close only after an
    authoritative delivery acknowledgement, and retain the editor on rejection.
    Scheduling may release the editor before opening its sheet because it commits
    the durable draft first. Keep every control's pointer-down focus protection;
    do not add custom touch, selection, or IME handling.

55. **Touch textarea value ownership must stay native across selection changes.**
    A React-controlled `value` can replace WebKit's live selection when iPad
    long-press publishes `select` and the parent re-renders before UIKit presents
    Paste/Select. Use `defaultValue` for the native textarea, mirror input to
    React without writing it back on every render, and synchronously apply only
    genuine external replacements with a mapped selection. Toolbar edits,
    undo/redo, and native-to-CM6 image promotion must write their value and caret
    in the same gesture; never restore them in a later animation frame. This
    preserves native paste/IME ownership and prevents repeated newline input from
    appearing to jump until the next character is typed.

56. **Popover image deletion must remove the same block that insertion created.**
    Image placement adds a line break before and after the token when it is
    inserted in the middle of text. Delete actions must consume that surrounding
    one-line range and map the old selection through it; removing only the token
    line leaves a stale separator and makes the caret appear on the wrong line.

57. **Queue Force push confirmation must not unmount its own anchor.** MUI
    `Popover` is backed by `Modal`; opening it moves focus out of the native
    textarea, dismisses the iOS keyboard, and completes the keyboard-bound Queue
    edit. The accessory button is then unmounted, so Popover loses `anchorEl` and
    falls back to the viewport's top-left under the status bar. Keep this confirm
    on non-modal `Popper` with click-away dismissal, prevent pointer-down focus
    transfer on both confirmation buttons, and close the editor only after the
    authoritative Force push acknowledgement. Do not repair the symptom with a
    safe-area offset: the missing anchor and lost edit transaction are the bug.

58. **Compact/fullscreen replacement must transfer the logical selection, not
    call `focusEnd()`.** Main and Queue/Draft expand/collapse used to preserve the
    document but place the replacement editor's caret at its end. The pending-row
    expand path also focused the new editor once from its layout effect and again
    after `flushSync`; that second selection write could leave an iOS caret with
    no keyboard. Both native textarea and CM6 handles expose `{anchor, head}` and
    restore it synchronously in the originating accessory gesture, including a
    backward selection. Pointer-down on the compact fullscreen control must not
    focus its button first. Initial Queue/Draft edit may still deliberately use
    `focusEnd()`; it has no replaced user selection.

    Image insertion follows the same range contract. Native textarea and CM6
    both replace the current selection, sanitize the token label, and land after
    the complete image batch. Queue/Draft paste must stage local image
    placeholders and insert their tokens synchronously before raster encoding or
    a native payload read, just like the primary Composer; delivery, persistence,
    and keyboard-dismiss
    completion remain disabled while any placeholder is pending. Waiting for
    encoding before the first token moves native-to-CM6 promotion outside the
    UIKit Paste gesture and loses its caret/keyboard transaction. When paste
    batches overlap, each completion may replace or remove only the placeholder
    ids it created; treating every `pending` attachment as part of the completed
    batch drops newer images and leaves orphaned document tokens.

59. **The dedicated Mobile Paste action is a native capability, not a
    browser clipboard menu.** Keep the action fixed immediately after Undo/Redo
    in the shared formatting row, independent of the user's configurable toolbar,
    so main, Queue, and Draft editors expose it in both compact and fullscreen
    states. When Paste is pressed, the iOS shell probes
    `UIPasteboard.hasStrings`, `hasImages`, plus
    loadable `NSItemProvider` text/URL/attributed-text capability and
    loadable/declared provider image capability, image count, and change count
    without reading a payload. Images
    take precedence when the pasteboard advertises both forms; otherwise text
    replaces the captured logical range and leaves a collapsed caret after it.
    Provider fallback is required because some source apps publish copied text
    or photos lazily rather than exposing an eager `UIPasteboard.string` or
    PNG/JPEG representation. On the explicit read, load provider-backed
    `NSString`, attributed text, or URL as plain text; for images, fall back
    from `UIImage` loading to registered image data and file representations.
    Capability without retrievable content is not a successful paste. Paste is
    enabled wherever a read bridge or the Clipboard API exists; an empty
    pasteboard is discovered on the press and must leave the selection
    untouched. Do not restore a
    privacy-gated `navigator.clipboard.read()` preflight or infer availability
    from a previous paste. Read text or encode image payloads only after the
    explicit tap.

    The accessory primitive prevents pointer-down focus transfer. Snapshot the
    editor's logical `{anchor, head}` on that pointer-down. iOS WebKit
    accessibility activation can still focus the button and retarget the later
    compatibility `click` to an ancestor, so commit a stationary touch on the
    button's reliable `pointerup` path and suppress its duplicate click; a
    click-only handler can dismiss the keyboard without ever starting paste.
    Synchronously insert pending tokens for the advertised image count against
    the captured range, and commit the native
    textarea -> CM6 focus transfer **before invoking** the privacy-gated payload
    bridge. The native textarea must own focus during that value/selection write
    so the open software keyboard transfers with the caret. Resolve those exact
    pending ids after bytes arrive; a stale count may add/remove only its own
    batch. **Nothing but a press on Paste may call the metadata bridge.** Until
    2026-12-25 the button probed when it mounted, which is when the keyboard
    opens, and then once a second without waiting for the previous answer, to
    keep a disabled state exact. The shell answers on the app's main thread, so
    answers slower than a second pile up and the app stands still until the
    pasteboard is fast again: with 2.5 s answers simulated, an open keyboard
    froze the iOS Simulator for 49 s. Page timers mostly keep running, so stall
    telemetry shows little of it. Ask on pointer-down: the answer
    is normally there at pointerup, so the placeholder is still staged inside the
    originating tap; wait for it otherwise (`createPasteProbe`,
    `tests/visual/pasteboard.spec.ts`). Text paste keeps the same editor mounted. Cache its last native
    selection so a click-only accessibility activation cannot replace the
    logical range with WebKit's post-blur `0...0`. Capture that remembered range
    and prevent the click's default focus action, then restore it synchronously
    before asking the native bridge for text. After a reliable touch pointerup,
    iOS may synthesize a separate compatibility `mousedown` even when its later
    click is retargeted outside the button; the shared accessory primitive must
    prevent that mousedown default as well as pointerdown or it will focus the
    button and close the keyboard after insertion. Do not disable the still-focusable
    Paste button while a text read is pending; guard duplicate reads internally
    instead. After the reply, replace that exact range rather than using the
    current or end position.

60. **Top-anchored Mobile Snackbars must clear the status-bar safe area.** MUI's
    narrow-screen default is `top: 8px`; on an iPhone that places the complete
    Move-draft Undo toast behind the status bar and leaves only a blank bottom
    shadow visible. Offset the toast by `safe-area-inset-top`, constrain it to the
    viewport's 8px horizontal gutters, and keep Undo available for the full
    acknowledgement window. This is distinct from a Popover that lost its anchor:
    the Snackbar is healthy and needs safe placement, not focus or anchor repair.

61. **Every paired Mobile action rail shares one right-edge fixed-slot geometry.**
    The upper message track once used symmetric horizontal padding while the
    keyboard-nearest editing track ran to the panel edge. Their otherwise
    identical 48px trailing actions therefore drew vertical dividers several
    pixels apart. The compact composer's absolutely positioned fullscreen action
    repeated the same drift by using its own two-pixel right inset. Keep every
    paired trailing action inside the same fixed-slot primitive, pin an overlay
    slot directly to the card edge, and let flowing upper tracks use left padding
    only. The compact overlay is a lone fullscreen control rather than one half
    of a paired rail, so it keeps the shared 48px geometry but draws no vertical
    divider; only expanded two-track docks need the aligned separators. This is
    layout-only: do not move focus ownership, pointer-down
    prevention, or keyboard actions to repair divider alignment.

62. **Touch session rows must not retain synthetic hover or focus paint.** iOS
    WebKit can synthesize `:hover` after a finger touches a MUI `ListItemButton`;
    the resulting gray band can remain on a non-selected session and compete
    with the real selected row. Mark rows activated by a touch pointer and
    neutralize only their latched hover/focus-visible background. Preserve the
    primary-tinted selected material, native `:active` feedback, real mouse
    hover, and keyboard focus. A real mouse enter or keyboard event clears the
    touch marker. Do not intercept the touch sequence or disable ripple/selection
    semantics to repair paint.

63. **The touch editor must be a literal textarea, not MUI
    TextareaAutosize.** iOS renders a textarea caret as a UIKit-owned selection
    overlay. MUI 7's TextareaAutosize wraps every input event and, when the value
    ends in a newline, calls `setSelectionRange(end, end)` even though the native
    selection is already there. That workaround was added for a Chromium paste
    bug; on a physical iPhone it races UIKit after Return and leaves the painted
    caret on the previous line until an ordinary character causes another native
    update. `overflow:hidden` and making `clientHeight === scrollHeight` do not
    remove this second selection transaction. Render the touch editor directly
    as `<textarea>` and use MUI Box only for theme-aware styling. Keep it
    uncontrolled during typing, use one static `rows` value, and let the focused
    writing canvas provide its height. While the field is focused, never reset
    `style.height` to `auto` to remeasure: that collapse/grow cycle is the same
    class of layout race as TextareaAutosize and leaves the painted caret on the
    previous line after a few Returns. Grow height monotonically while focused;
    fit exactly only after blur. That blur path must first reset the inline
    height to `auto` and only then read `scrollHeight`: clearing a long prompt
    while it is still focused intentionally preserves the tall box, and reading
    `scrollHeight` before releasing that box can measure the stale height again.
    Blur does not itself trigger a useful `ResizeObserver` update, so settle the
    exact height synchronously in the native blur handler. External document
    replacement and explicit toolbar edits may still map a selection
    synchronously; ordinary keyboard input must never call `setSelectionRange`,
    resize the DOM from an input callback, insert a zero-width sentinel,
    blur/refocus, or draw a fake caret.

64. **Do not change touch image decoration structure without physical paste
    acceptance.**
    **OPEN TODO: the current ledger is pitfall #69.** The paragraphs below
    are historical session notes, not a plan to re-apply.
    Touch documents with an image token intentionally promote to CM6 so the
    thumbnail stays in the writing flow. A `Decoration.replace({ block: true })`
    removes that document line's ordinary `.cm-line` and places the image widget
    directly under `.cm-content`. Physical iOS WebKit may then keep its native
    caret on an earlier empty line after Return, even though CM6's logical
    selection and `.cm-activeLine` advanced. Physical telemetry proved that the
    failure is deeper than a stale Selection node: after consecutive Returns,
    Selection was already collapsed at offset zero of the correct active line,
    but its native collapsed Range still had a negative top and zero height.
    Simulator reproduced the same state. The root cause is WKWebView retaining
    the preceding root block replacement's native caret geometry until a
    measurable text glyph causes another layout. A root-node-only Selection
    workaround was therefore structurally incomplete.
    An attempted repair changed touch to a non-block replacement nested in an
    ordinary `.cm-line`. Simulator paste and HID Return passed, but physical
    iPhone acceptance immediately regressed image paste. Merely changing that
    experimental presentation facet back to `true` was not a complete rollback:
    it left the alternate facet, widget constructor, and reconfiguration-aware
    StateField path installed, and physical paste still failed while Simulator
    paste passed. Remove the presentation branch entirely and keep the literal
    `Decoration.replace({ block: true })` field that existed before the
    experiment. Keep this proven block replacement on touch and Desktop until a
    replacement design passes the
    complete physical sequence: first image paste, second image paste while CM6
    is already mounted, permission-alert return, and trailing Return before any
    typing.

    Physical v1243–v1247 proved two negative results. (1) A one-paint
    editable U+200B widget measures the native caret (`caret_height=12`)
    only while it exists; after removal the Range returns to height 0.
    (2) Nesting the image in an ordinary `.cm-line` (`block: false`) still
    leaves `caret_height=0` and a negative `caret_top` on Return and on
    Backspace. The failure is therefore "empty line after a replaced image
    widget", not "root-level versus nested block".

    Keep the proven `Decoration.replace({ block: true })` on touch and
    Desktop. Physical v1250 showed the late-mount repair was the wrong
    trigger. After paste the landing line still had no text node, so first
    Return left the UIKit caret on the thumbnail (`caret_height=0`). The
    widget then appeared on the *next* empty line and ate the second Return
    as a native `<br>` (`line_height` 14→28, `document_lines` unchanged for
    ~280ms). Backspace onto that same landing line dropped the widget on
    `docChanged` and remounted it too late. The failure is specifically
    "empty line whose previous line is a block image", not every empty line.
    The image is not a `.cm-line`. `Decoration.replace({ block: true })`
    lifts the token out of the line flow, and `inlineImageTrailingLine`
    always keeps a second empty landing line so the caret is not trapped
    on the atomic thumbnail. After paste the document is already two
    lines that look like one image. Physical v1251 put a landing U+200B
    on that empty line and first Return finally moved the UIKit caret —
    but only by inserting a native `<br>` into the same landing node
    (`document_lines` stayed 2, `line_height` 14→28). A second Return
    stacked another `<br>` (`line_height` 42) while UIKit stayed in that
    node. On touch only, decorate the landing line while the caret is
    actually on it, including paste. When Return fires inside that node,
    preventDefault and insert a real CM6 newline so the caret leaves the
    landing line; then drop the widget. Do not keep the landing widget
    after the caret has moved — that is the magnet. When the widget first
    appears, map the DOM selection into it so the next Return is native
    input inside it. Hide the widget for IME. The image widget's vim
    probe must stay non-selectable. This is not accepted until physical
    first and second Return after paste, Backspace-up onto the landing
    line, second paste, long-press menu, and IME all pass.
    Physical v1253 debug proved `beforeinput.target` is `.cm-content`
    (`content_root`), so an `event.target` closest-to-widget check never
    preventDefaults. First Return then inserts a native `<br>`
    (`line_height` 14→28, still two lines). The next Return advances CM6
    while `caret_height` stays 0. Decide from EditorState — empty line in
    the image chain — and write a real CM6 newline with a destination
    U+200B in that same transaction.
    Physical v1255 then bounced twice on one Return: beforeinput wrote
    `\n` (`document_lines` 2→3) and iOS still delivered `keydown Enter`
    ~250ms later (`3→4`). Consume that trailing Enter for 500ms after a
    materialized image-chain line break. Do not leave the second insert
    to `defaultKeymap`.
    Physical v1256 made the document 1:1 (`mobile_caret_line_break_consumed`
    fired, no second `cm6_doc`). The remaining bounce was the landing
    remap 27ms later: `cm6_doc` was already `caret_anchor`, then
    `placeLandingSelection` called `removeAllRanges`. Skip that remap
    after our own newline, and no-op when the caret is already in the
    widget.
    Physical v1257 still bounced twice with no extra remap. Sequence:
    `cm6_doc` 2→3, then 242ms later `consumed` with no second document
    line. The second motion is UIKit moving on the delayed software-
    keyboard Enter after we already inserted on `beforeinput`. Do not
    write `\n` from `beforeinput`. PreventDefault the native `<br>`
    only, and let that single later Enter insert the line.
    Physical v1258 logs were enough: one keydown Enter = one `cm6_doc`.
    First Return stayed `caret_height=12` at the old `line_top`. Then
    the abandoned landing line grew 14px (`96.5→110.5`) and the native
    Range died (`caret_height=0`, `caret_top=-260`) while later Returns
    still advanced `.cm-activeLine`. Keep the landing U+200B after the
    caret leaves so that line never collapses, and reuse the widget DOM
    (`eq()` true) so a rebuild does not destroy the Range.
    Physical v1259 still died on the second Return. Two widgets were
    present (`caret_anchor_widgets=2`) but `eq()` returned true for
    every instance, so CM6 moved the landing node onto the new line.
    The landing line still collapsed. Key `eq()` by document position,
    and after a newline `Selection.collapse` into the *new* line's
    widget in the same view update — no `removeAllRanges`.
    Physical v1260: first Return kept `line_top` at 96.5 with
    `caret_anchor_widgets=1`. 1.3s later the second widget appeared,
    `line_top` jumped to 110.5, and the Range died until the next
    keydown collapse repaired it. Do not keep a U+200B on abandoned
    landing lines. Give `.cm-inline-image-widget + .cm-line` a 14px
    min-height so that row cannot collapse.
    Physical v1261 proved the earlier "landing height" story was not
    the Return stutter. First Return: `beforeinput insertLineBreak`
    `default_prevented=false`, `line_height` 14→28 (native `<br>`),
    then CM6 wrote `\n`. The plugin handler is too late; a `.cm-widgetBuffer`
    also sits between the block image and the landing line so the CSS
    sibling rule never applied. Prevent the native break on capture,
    and target `widget + .cm-widgetBuffer + .cm-line`.
    The actual mismatch is the image line itself. A block widget at
    `line.to` is still a visual break that is not a document newline.
    Physical v1263 showed the raw token, then first Return wrote a
    native `<br>` into that source line (`line_height` 14→28→42) and
    killed the UIKit caret (`caret_height=0`) while CM6 advanced.
    Replace only the token with an inline widget inside the `.cm-line`
    (same class as `@` chips). Physical v1264 still died: paste forced a
    following empty line (`document_lines=2`, `caret_height=0` before
    Return), then insertLineBreak wrote a native `<br>` (`14→28`).
    Physical v1265 put that space on the image line. The caret became
    an 88px bar beside the thumbnail, and first Return still wrote
    `<br>` into that tall line (`88→102`) before the native caret
    died. Keep the thumbnail on its own line; put the space on the
    next line so the caret is a 12px bar. PreventDefault native
    insertLineBreak on the image line or the line after it, and let
    the single later Enter insert the CM6 newline. Do not show
    cowboy-att markdown. v1268 followed Obsidian's source-line
    reveal; that flashes `![](cowboy-att:…)` in a chat composer and
    was withdrawn.


65. **A reliable touch action must pair `pointerup` with its actual synthetic
    `click`, never a timeout guess.** Mobile Safari can omit a click after
    stopping scroll momentum, so Cowboy commits stationary touch actions on
    `pointerup`. It can also delay the eventual synthetic click for longer than
    the old 700ms suppression timer while WKWebView scroll, keyboard, or layout
    work settles. Letting that timer expire turns one physical Send into two
    activations with different cmids and therefore two identical user bubbles.
    Keep the suppression claim until the next touch-owned or non-zero-detail
    click actually consumes it; a new pointerdown resets the claim, while
    keyboard and assistive clicks (`detail === 0`) remain native. The Composer draft
    controller also claims a commit synchronously for the current browser task
    so its editor-submit and toolbar-submit entry points cannot both mint a
    message before React applies the clear. Recommended Agent preset cards in
    the scrollable Session settings sheet use this same primitive: a user can
    reach them while sheet momentum is settling, where a click-only
    `ButtonBase` otherwise appears to ignore the first tap.

66. **A visible native keyboard is stronger evidence than transient DOM focus.**
    WKWebView can briefly move `document.activeElement` to `body` while UIKit's
    keyboard and caret remain visible, especially across attachment and IME
    transitions. `:focus-within` therefore cannot decide whether the focused
    composer owns its opaque writing material or whether a fullscreen native
    composer should remove the home-indicator inset already consumed by the
    resized WebView. Use the settled `visualViewport` keyboard state for those
    presentation decisions. Keep editor-specific expansion and selection rules
    focus-gated where they truly require an editable descendant; do not infer a
    keyboard from focus alone.

67. **iOS Simulator cannot accept the image-adjacent empty-line caret.**
    Physical v1252 and Simulator HID Return produce the same *document*
    telemetry after paste: first Return stays on two lines with
    `line_height` 14→28 and `caret_height=0` (a native `<br>` inside the
    landing node); the next Return advances CM6 onto a later empty
    `.cm-line` whose Range is still height 0. The Simulator screenshot
    still shows a purple caret on that empty line because Simulator
    WKWebView paints CSS `caret-color` from the focused contenteditable
    selection. A physical iPhone paints a UIKit `UITextSelectionView`
    overlay from `caretRect(for:)`, which keeps the last measurable text
    rect — the thumbnail / landing glyph — when the new line is only a
    `<br>`. HID `axe key 40` also never matches the software-keyboard
    path: `visualViewport` stays full-height, and `beforeinput.target` is
    `.cm-content`, not the landing node. A Simulator purple caret is
    therefore not evidence. The device-faithful signal is
    `caret_height=0` plus the user's painted caret. Do not treat
    Simulator HID Return as acceptance for this bug.

    Simulator and a physical iPhone will never paint the same caret.
    Alignment means forcing Simulator onto the *software-keyboard input
    path*, then judging it with the same telemetry the device emits —
    not making the purple CSS caret match UIKit.

    Simulator alignment protocol (this is the only way to get closer):

    1. **Disconnect the Mac keyboard.** Simulator → I/O → Keyboard →
       uncheck **Connect Hardware Keyboard**. `⌘⇧K` toggles it. If this
       stays on, iOS treats the Mac keyboard as a paired hardware
       keyboard: no software keyboard, no `insertLineBreak`, no
       `visualViewport` shrink, and Return is a HID `keydown Enter`.
    2. **Show the software keyboard.** `⌘K` / **Toggle Software
       Keyboard**. Tap the composer so the keyboard is actually
       on-screen. Paste the image with the long-press menu, not a Mac
       paste shortcut.
    3. **Tap 换行 on that software keyboard.** Do not press the Mac
       Return key and do not send `axe key 40`. The faithful sequence is
       `beforeinput insertLineBreak` then a later `keydown Enter`, with
       `software_keyboard=true` and `enter_path=software`.
    4. **Reject the run if debug says otherwise.** In Debug mode,
       `enter_path=hardware_or_hid` or `software_keyboard=false` on
       Return means the session is still the Mac-keyboard path. That
       run cannot accept or refute the physical caret bug.
    5. **Trust `caret_height` and the user's painted caret, not the
       Simulator screenshot.** A 12px CSS caret on Simulator can sit on
       a line whose UIKit `caretRect` is 0. Physical iPhone is still
       the acceptance surface.

    There is no WebKit flag, CSS property, or CM6 option that makes
    Simulator's CSS caret become `UITextSelectionView`. Product code
    must not try to emulate UIKit in CSS to "align" the two.

68. **Composer debug mode is the physical-input flight recorder.** Settings
    → Debug mode (Desktop and Mobile) turns on `composer_input_debug`
    samples. They ride the existing `/api/observability/batches` path into
    VictoriaLogs. Samples record CM6/DOM geometry, `inputType`, target
    relation, and viewport height — never document text, key characters,
    clipboard contents, or attachment ids. Off by default. Query
    `event_name:="composer_input_debug"` or `event_name:="composer_debug_mode"`.
    This does not make Simulator match a physical caret.

69. **TODO (OPEN): physical iPhone caret after a pasted composer image.**
    **Do not claim this fixed.** Status is OPEN as of cowboy-v1269 /
    `a9aaa415` (2026-08-15). Physical iPhone acceptance only. Simulator
    CSS caret and HID Return are not evidence (pitfall #67). Debug mode
    (pitfall #68) is the flight recorder. Historical session notes that
    led here live in pitfall #64; they are not a plan to re-apply.

    ### Reproduction (physical iPhone only)
    1. Mobile composer, software keyboard visible, Debug mode on.
    2. Long-press paste a photo (not a Mac / HID paste).
    3. Tap Return on the software keyboard (换行), not a hardware key.
    4. Repeat Return. Type a letter. Backspace back onto the image.
    Expected: the *painted* caret moves with CM6 on every Return and
    Backspace. Actual: CM6 selection / `.cm-activeLine` advance, the
    UIKit caret stays on the thumbnail or the last measurable rect
    until a normal character. The image is required; text-only Return
    is fine. `@` chips are fine.

    User-reported shapes of the same bug (all still this item):
    first Return bad / second good; first good / second bad; one
    Return bounces twice; Return lags; only text at the end of an
    image; Backspace will not walk the caret back up onto the image.
    2026-08-15 IME split (user, not yet agent-probed on a live
    device): native iOS Pinyin, first Return a bit wrong; WeType,
    first few Returns wrong. Same Return-after-image shape in
    Obsidian.

    ### Current code (cowboy-v1305+)
    Tray-only touch paste (v1304, candidate 2) was withdrawn: it
    bypassed the inline image instead of fixing the caret. Token is
    again `![name](cowboy-att:<id>)`. Touch promotes to CM6 on the
    first token. The token is replaced by an inline thumbnail widget
    (not `block: true`). Paste inserts a real following line with a
    trailing space and lands the caret there:

    ```
    lead + token(s) + "\\n " + optional trail
    caret = after the space on the next line
    ```

    Image-adjacent `insertLineBreak` is preventDefaulted; landing
    U+200B widgets are inert. Obsidian source-line reveal (`v1268`)
    was withdrawn because flashing `![](cowboy-att:…)` is too clumsy
    for chat.

    Primary files: `web/src/inlineImages.ts`,
    `web/src/inlineImageSelection.ts`,
    `web/src/composer/inlineImageCaretPolicy.ts`,
    `web/src/composer/mobileEmptyLineCaret.ts`,
    `web/src/composer/mobileLineBreakCaretTelemetry.ts`,
    `web/src/composer/composerInputDebug.ts`,
    `web/src/ComposerEditor.tsx`,
    `web/src/composer/PlatformComposerEditor.tsx`.

    ### Hard constraints
    No sentinel in EditorState / React / history / persistence /
    messages. No fake caret / `drawSelection`. No ordinary
    `setSelectionRange` / focus / blur loops. Keep iOS native paste,
    selection, long-press, and IME. Desktop must stay usable. Do not
    treat Simulator HID Return as acceptance.

    ### Proven facts (physical Debug logs + user)
    - After paste+Return, JS Selection can already be collapsed at
      offset 0 of the correct active `.cm-line` while the native
      Range has `caret_height=0` and a negative `caret_top`.
    - Software-keyboard Return is `beforeinput insertLineBreak` then
      a delayed `keydown Enter` (~250ms). HID / Simulator hardware
      Return is only `keydown Enter`. 2026-09-17: that delayed Enter is
      not iOS — it is CM6's `pendingIOSKey` replay (`keydown()` parks
      the real Enter; `flushIOSKey` replays it into the keymap when the
      native edit mutates the DOM, else a 250ms timer does). Cancelling
      the native `insertLineBreak` therefore always yields the timer
      replay, and any Enter handled at beforeinput time runs twice
      (pitfall #12). Whoever reopens #69 must model that replay.
    - When `insertLineBreak` is not preventDefaulted, `line_height`
      grows 14→28 or 88→102 (`<br>` in the current node) while
      `document_lines` stays put until CM6 later writes `\n`.
    - `beforeinput.target` is always `.cm-content`, never the widget.
    - A landing U+200B measures `caret_height=12` only while it is
      mounted; after removal the Range returns to height 0.
    - Nesting the image in an ordinary `.cm-line` (`block: false`)
      does not by itself give UIKit a live caret.
    - A touch-only decoration facet passed Simulator and broke
      physical paste. Facet was removed.
    - Writing `\n` from `beforeinput` double-inserts when the delayed
      Enter arrives. Consuming that Enter makes the document 1:1;
      UIKit still bounces.
    - `eq()`-always-true landing widgets migrate onto the new line.
    - Trailing space *on the image line* paints an 88px caret bar.
    - Obsidian reveal shows the raw token; user rejected it.
    - Simulator can match document telemetry and still paint a
      purple CSS caret. That is not the physical bug.
    - 2026-08-15 user: Obsidian fails the same way. Native Pinyin
      misbehaves on the first Return; WeType on the first few.
      Leading hypothesis, not a close. WeType is not installable on
      the iOS Simulator (no App Store; Mac WeType is desktop IMK).

    ### Best current diagnosis (not a shipped fix)
    Two layers. The IME layer is a 2026-08-15 user report and is not
    yet re-probed with Debug logs.

    **IME (leading new hypothesis).** After an image, WeType (and to a
    lesser degree native Pinyin) likely spends the first Return or
    first few Returns on candidate confirm / bar dismiss instead of a
    clean newline. That matches the native-vs-WeType severity split
    and the same failure in Obsidian. It does not by itself explain a
    painted caret that stays on the thumbnail after CM6 /
    `.cm-activeLine` have already advanced.

    **UIKit geometry (earlier physical logs).** Physical iPhone paints
    `UITextSelectionView` from `caretRect(for:)`. After an image
    widget (a replaced `<img>`, plus CM6's empty
    `<img class="cm-widgetBuffer">`), that rect binds to the last
    measurable replaced box. Software-keyboard `insertLineBreak`
    writes a native `<br>` into the current contenteditable node.
    CM6 then writes a document `\n` and remaps JS Selection. UIKit
    does not remount onto the new `.cm-line` until a real character
    creates a text node (`caret_height` returns to 12). Simulator
    still paints CSS `caret-color` from the JS Selection, so it looks
    fine.

    These can both be true: IME consumes or delays early Returns,
    then the remaining `insertLineBreak` still hits a dead
    `caretRect`. Do not drop the geometry facts. Do not treat
    "WeType did it" as a shipped fix.

    `@` chips work because they are text-height, not a tall `<img>`.

    The user's guess ("the image looks like a line but is not") was
    half-right for the old `Decoration.replace({ block: true })` path,
    which lifted the token out of `.cm-line`. After v1264 the token
    is a real source line with an inline widget, and the caret still
    dies.

    ### What others do
    Obsidian (same CM6 stack) hits the same bug. Staff called it an
    upstream CodeMirror problem. Their workarounds: Source mode, tap
    the image to reveal `![]()` then Return from that text, toolbar
    "move line". Changelog 1.4.12 only says it was "sometimes" fixed.
    Chat apps (iMessage / Slack) keep images *outside* the text field.
    CM6's recommended escape is `drawSelection`, which Cowboy cannot
    use (it kills the iOS long-press paste menu). No public write-up
    shows a working native caret next to an in-flow CM6 image widget
    on physical iOS.

    ### Debug
    Settings → Debug mode. VictoriaLogs:
    `event_name:composer_input_debug`. Useful fields: `build`,
    `input_type`, `document_lines`, `state_line`, `line_height`,
    `caret_height`, `caret_top`, `default_prevented`,
    `previous_line_is_image`, `has_image_widget`, `software_keyboard`,
    `enter_path`. Reject a Simulator run when `enter_path` is
    `hardware_or_hid` or `software_keyboard` is false on Return.

    Signature that the bug is still open: after software-keyboard
    Return next to an image, `state_line` advanced (or
    `.cm-activeLine` moved) and `caret_height` is 0 or `caret_top`
    is stuck / negative, while the user still sees the caret on the
    thumbnail. A log with `caret_height=12` is not acceptance if the
    user says the painted caret did not move.

    ### Failed attempts (do not repeat without new physical evidence)

    | Ship | Attempt | Physical result |
    |---|---|---|
    | ~v1240 | Treat paste/caret as already fixed | User: not fixed |
    | v1243–v1247 | Transient editable U+200B; nest widget in `.cm-line` | Measures only while mounted; Return/Backspace still `caret_height=0` |
    | facet / `inlineImagePresentation` | Touch vs Desktop decoration branch | Physical paste broke; Simulator passed. Branch removed |
    | v1250 | Late-mount landing U+200B | First Return still on thumbnail; second Return ate `<br>` |
    | v1251 | Persistent landing U+200B | First Return moved only via native `<br>` (`14→28`); second stacked `<br>` (`42`) |
    | v1253 | preventDefault from `event.target` closest-to-widget | `target` is always `.cm-content`; never fired |
    | v1255 | Write `\n` from `beforeinput` | One Return → two `cm6_doc` (beforeinput + delayed keydown Enter) |
    | v1256 | Consume trailing Enter 500ms | Document 1:1; remaining bounce was `removeAllRanges` remap |
    | v1257 | Skip remap after our newline | Bounce remained: UIKit still moves on delayed Enter |
    | v1258 | preventDefault `<br>` only; let later Enter insert | First Return `caret_height=12` at old `line_top`; abandoned line grew; Range died |
    | v1259 | Keep U+200B after leave; `eq()` always true | Second Return: widget moved onto new line; landing collapsed |
    | v1260 | Position-keyed `eq()` + `Selection.collapse` | Late second widget 1.3s later; Range died |
    | v1261 | CSS min-height on `widget + .cm-line` | Selector missed `.cm-widgetBuffer`; stutter was native `<br>` |
    | v1262 | Capture-phase preventDefault + buffer sibling CSS | First Return still 2→3 with `line_top` stuck |
    | v1263 | Hang block widget at `line.to`; show token when active | Raw token visible; Return wrote `<br>` into source line `14→28→42` |
    | v1264 | Inline replace; caret on following empty line | Caret already dead after paste; Return `<br>` `14→28` |
    | v1265 | Trailing space on the image line | 88px caret bar; Return `<br>` `88→102`; then `caret_height=0` |
    | v1266 | Space on the *next* line + preventDefault adjacent Return | Telemetry sometimes kept `caret_height=12`; user: Return still wrong |
    | v1268 | Full Obsidian source-line reveal | User: too clumsy for chat. Withdrawn in v1269 |
    | v1304 | Keep new touch images in the tray; never promote | User: bypass, restore inline |
    | event patches in general | consume Enter, remap DOM Selection, focus/blur | Double bounce, dead Range, or paste-menu regressions |

    ### Do not retry
    `drawSelection` / fake caret. Sentinels in EditorState. Ordinary
    `setSelectionRange` / focus / blur. Claiming Simulator HID Return
    as success. Re-shipping Obsidian token reveal. Another
    beforeinput/`<br>` intercept without a new structural reason.
    Another landing U+200B `eq()` / remap tweak. Another
    "already fixed" close-out without physical user confirmation.

    ### Next candidates if this is reopened
    1. Physical iPhone probe with Debug mode: same paste+Return
       sequence on WeType, native Pinyin, and English. Count Returns
       until `document_lines` / painted caret move. Log composition /
       `insertFromComposition` vs `insertLineBreak`. Simulator WeType
       is not a substitute.
    2. Keep images *out* of contenteditable on iPhone (attachment
       row / tray; textarea stays the editor). This is what native
       chat composers do.
    3. A widget that is not an in-flow `<img>` (and that does not
       leave `cm-widgetBuffer` as the UIKit caret box), only if a
       new physical probe shows `caretRect` bound to that `<img>`.
    4. Do not start another input-event patch unless that physical
       IME probe gives a new structural reason.
    5. The physical WeType event grammar and a Simulator plan for it are
       recorded in pitfall #111; that is the probe to build first.

    Re-open only with a new structural hypothesis and a physical
    iPhone probe. Rebase `origin/main` before any next caret change.

    ### Acceptance (unchanged)
    Physical iPhone, Debug mode on: paste image, first and second
    Return, type after the image, Backspace onto the image, second
    paste, long-press menu, IME. All must pass. User confirmation
    required. Never close this item from Simulator, telemetry
    alone, or an agent "it should be fixed now".

70. **A second dedicated Paste after an inline image must not replace
    the first thumbnail.** After the first paste the compact editor is
    already CM6. iOS often reports the first image's atomic range, or
    the whole document, as the captured selection. Staging a pending
    token into that range then settling an empty/failed payload deletes
    the only remaining token — a flash of a picture, then none.
    `inlineImagePasteInsertion` inserts after any overlapped
    `cowboy-att:` token instead of substituting it. The CM6 mount seed
    still ignores ordinary typed text (so @uiw cannot bounce IME), but
    it must follow a changed image-token set; otherwise a later React
    `value` sync resets the live doc back to the first-image seed and
    the second thumbnail disappears after one frame. This does not
    claim pitfall #69 fixed.

71. **A long inline-image prompt needs its own bounded editor scroll
    viewport when the software keyboard opens.** Keeping `.cm-scroller`
    at `overflow: hidden` clips the live selection under the fixed
    composer actions once several thumbnails make the document taller
    than the keyboard-open canvas. Keep the outer composer shell and
    editor wrapper clipped, but allow only the focused CM6 scroller to
    scroll within a viewport-height bound. Finger scrolling also needs
    `touch-action: pan-y pinch-zoom` on that scroller: Sessions drawer
    and product pager keep a non-passive ancestor listener, so iOS will
    not start `overflow-y: auto` without an explicit vertical contract.
    Do not restore `-webkit-overflow-scrolling: touch` here — that
    compositor tile hides the native caret (pitfall #2). On the
    closed-to-open keyboard transition, reveal the current CM6 selection
    without changing focus or selection; the native textarea
    implementation is intentionally a no-op so UIKit continues to own
    its selection and IME. This is a viewport-reveal fix only and does
    not claim the physical painted-caret behavior in pitfall #69 is
    fixed.

72. **A Queue/Draft kebab or Force tap must not start an edit.** The
    pending card's empty fill is an edit hit target (`pendingEditTap` on
    the preview box, not the whole Paper). iOS still delivers a
    bubbling `click` / `pointerup` after a nested `IconButton`, and a
    dismiss of the More menu can ghost-click the card underneath.
    Keep the tap target on the preview/attachments only, ignore the
    same nested-control selector as `useReliableTouchTap`, suppress
    edit for one gesture after the kebab opens or closes, and do not
    use `cursor: text` on the unread-only card. This does not claim
    pitfall #69 fixed.

73. **A transient Desktop Vim editor must focus the final interactive
    mount, not its loading placeholder.** `PlatformComposerEditor`
    deliberately mounts a disabled CM6 instance while the Vim chunk is
    loading, then replaces it with a Vim-enabled instance. A one-frame
    `focusEnd()` from Queue/Draft edit entry can land on the placeholder;
    the replacement then loses keyboard ownership, so `i` never reaches
    the Normal-mode command sink. Carry the end-selection intent through
    the runtime transition and autofocus only the final interactive CM6
    mount. Apply the same contract to inline and fullscreen pending edits;
    Draft and Queue share `PendingRow`. Keep touch entry on its synchronous
    native-textarea focus path so UIKit paste, selection, keyboard, and IME
    ownership remain unchanged. The outer Desktop command capture must also
    treat a Vim sink as an editor when its containing `prompt.draft` or
    `prompt.queued` region is focused; otherwise its list-level `i` edit command
    prevents the already-open editor from receiving Vim's Insert command. Do
    not focus the command sink until its codemirror-vim compatibility handle is
    connected, and retry that connection on the first keydown; an early focused
    sink with a null handle silently drops the user's first Normal command. The
    outer capture must consult the containing region's committed
    `data-desktop-focused` marker rather than an effect closure that can lag the
    edit-opening render and misroute that same first key to the list keymap.

74. **Pending edit surfaces must preserve unplaced attachment previews, and a
    completed mobile delivery must end its keyboard presentation immediately.**
    Older or cross-client Draft/Queue records can contain an image attachment
    without a matching `cowboy-att:` token. The parked card correctly shows that
    image in its tray. Seed pending edits through `promoteUnplacedImageTokens`
    so legacy images regain a deterministic inline position, and derive both
    compact and fullscreen fallback trays from
    `attachmentTrayForSurface(editAttachments, draft)`; filtering the edit tray
    to non-images makes the attachment appear to vanish. Separately,
    WKWebView can keep reporting its keyboard-resized viewport after delivery.
    Latch `mobileKeyboardDismissed` before blurring on authoritative success and
    do not clear that latch merely because the stale `keyboardOpen` signal stays
    true. Only a fresh pointer interaction in the editor may reopen the focused
    surface. Queue and Draft row taps are that same fresh interaction: clear the
    latch in `beginEdit` and on the pending editor-area pointer, and arm the
    focus-transfer window so a transient visualViewport close during the handoff
    cannot freeze the row as "N Drafts Editing" after the keyboard is already
    up. The pending card is a flex column that pins
    `MobileComposerAccessoryDock` and caps the editor/preview area so a tall
    image cannot clip the two-track chrome. Apply the focused surface whenever
    the measured keyboard is open, not only under `:focus-within`. This keeps a
    sent, empty composer content-tight without changing UIKit focus, paste,
    selection, or IME ownership.

75. **PWA `--kb-inset` must follow the painted page, not `window.innerHeight`.**
    Native shell keeps `--kb-inset` at 0 because WKWebView already resizes.
    Browser/PWA still need a visualViewport correction when iOS refuses to
    shrink the layout, but `innerHeight - visualViewport.height` is the wrong
    overlap: Safari often leaves `innerHeight` on the pre-keyboard viewport
    after `interactive-widget=resizes-content` or its compact URL bar has
    already shortened `html`/`#root`. Padding that stale delta paints a
    lavender band above chrome that is already outside the webview (WeType
    and the compact `matrix.example.com` bar make it intermittent). Measure
    `min(innerHeight, documentElement.clientHeight, #root.clientHeight)`
    against `visualViewport.height`. Subtract *clamped* `offsetTop` so a
    pan that keeps the focused field on screen is not counted as cover
    (a rubber-band spike is clamped and cannot inflate the inset).
    **Safari tabs after v1435 still showed the band:** resizes-content
    already parked the painted box above the keyboard; the remaining
    50–110px is iOS 26's compact URL pill sitting *outside* that box,
    usually with `offsetTop = 0`. Treat remainders at or below
    `keyboardOpenMinOverlapPx` (120, the same floor as "is the keyboard
    open") as chrome, not cover. Real keyboards are ~260–340px and still
    pad. PWA has no pill (remainder ≈ 0). Keyboard-open detection may
    keep using `innerHeight` so a stale-large window still counts as an
    open keyboard; only the padding uses the painted box.

76. **A parked/sent `cowboy-att` image must not become a blank rounded box.**
    Three things stacked into the reported "这里为什么不展示图片了呢":
    mdlive hides inactive `![alt](url)` for upstream `image-blocks` that Cowboy
    never vendors, so a read-only MessagePreview (every line inactive) erased
    the inline widget; `attachmentTrayForSurface` then hid the same token id
    from the tray, leaving only the surrounding text; and a reconstructed
    history/draft block whose `data` was externalized to `/api/artifacts/…`
    still minted `data:image/…;base64,` (empty), which `<img>` paints as a
    white hole. Leave `cowboy-att:` Image nodes to `inlineImages.ts`, treat
    empty/HEIC/`cowboy-att:` URLs as unloadable (tray fallback, no dead
    `<img>`), rebuild previews from `url` when `data` is gone, and strip
    placement tokens from transcript Markdown text.

77. **PWA cannot strip the iOS form accessory (∧ ∨ ✓); lift content instead.**
    The native shell removes `inputAccessoryView`. Safari / installed PWA
    cannot. `interactive-widget=resizes-content` often shrinks the painted
    page to the *keyboard* top, so `--kb-inset` becomes 0 (pitfall #75).
    A content-height New Session sheet then parked Title against that
    bar. **Fix:** make New Session a mobile `cover` like Session info
    so Title lives at the top. Do **not** fold 44px into `--kb-inset`:
    after resizes-content the accessory sits *below* the visual
    viewport, and that extra pad becomes an empty band between the
    composer and `∧ ∨ ✓`. Native shell stays at `--kb-inset: 0`. Do
    not try to hide the accessory from the web page.
    **Safari tabs:** html stays tall, `100dvh` cover is taller than the
    visual viewport, and `offsetTop` pans the window onto the cover's
    empty body + Cancel/Create (Title gone). Pin covers to
    `--vv-offset` / `--vv-height`. Leave compact Obsidian cards on
    their own bottom docking.
    **New Session footer (2026-10-01):** zero `--kb-inset` is not
    keyboard-closed under resizes-content. The cover now receives the existing
    baseline-aware `useKeyboardOpen` result and keeps 8px footer padding in
    either keyboard mode; it restores home-indicator clearance when closed.
    Do not infer footer safe-area padding solely from the overlap amount.
    The form uses flat decision actions without an upward gradient or shadow.
    Synthetic browser geometry passes; physical iPhone/IME confirmation is
    still separate.

78. **Dock Paste is a clipboard port, not a native-only bridge.** The
    native shell can probe UIPasteboard and read image bytes without a
    browser permission prompt. Safari / PWA cannot: the dedicated Paste
    button used to stay disabled, and keyboard-shelf photos ("拷贝的图片")
    often arrive as an empty DataTransfer on a `<textarea>`. One
    `ClipboardPort` picks `native` vs `web`; the dock never branches on
    `isNativeShell()`. Web offers Paste when the Clipboard API exists
    and reads on the tap. The textarea still owns the OS paste event
    and falls back to the web port only when the DataTransfer has no
    files. Do not poll the web pasteboard.

79. **Expand → collapse must not forget the software keyboard is up.**
    Fullscreen compose remounts the compact editor. In that focus gap
    `layoutHeight === visualHeight` (PWA already shrank to the keyboard)
    and `inferKeyboardOpen` is false. Learning that shrunken height as
    the rest baseline then leaves `data-mobile-keyboard-open` off after
    focus returns: session nav reappears, the format dock stays collapsed,
    and the compact card fills the leftover canvas. Keep the tall
    baseline unless the visible height is within 80px of it; ignore
    visualViewport "close" during `beginMobileEditorFocusTransfer`;
    reseed the baseline on `orientationchange`.

80. **Native iOS Pinyin candidate taps must commit; do not abort composition.**
    Symptom: tap a word in the system candidate bar (`的` / `调整` / …);
    the word never appears and marked text dies (`tue w` leftover). WeChat
    IME is fine; Obsidian is fine. This is **not** pitfall #69 (Return
    after image). Native Pinyin confirms a candidate with
    `insertReplacementText` / `insertFromComposition` while composition
    is still open. WeChat often commits later as `insertText`.
    Cowboy was aborting that transaction in two Obsidian-divergent
    ways: (1) `mobileEmptyLineCaret` dispatched a CM6 effect on
    `compositionstart` / `insertCompositionText` / `compositionend` —
    iOS Safari first *clears* marked text then reinserts the finished
    word, and a mid-composition `view.dispatch` makes the reinsert
    miss; (2) a live-preview promotion could remount textarea ↔ CM6
    during the same composition. **Fix:** never dispatch or
    `preventDefault` IME beforeinput types; hold the committed editor
    host until `compositionend`. Aligns with Obsidian (same CM6 stack,
    no host swap, no composition-time transactions). Do **not** add
    another Return/`<br>` intercept; #69 stays open.

81. **Obsidian compact sheets are opaque cards with a hairline, not frost.**
    Clear/Symbols used a translucent `backdrop-filter` slab with no
    border. That read as a hollow frame of dimmed page around the card
    (Obsidian has a 1px stroke and solid fill; the 8px edge gap is only
    an optical inset). Keep `background.paper`, a 1px hairline, and
    left/right Cancel/Confirm. Do not restore frost on `ObsidianSheet`.
    Separately, a focused Mobile **draft** dock must keep Send on the
    primary right slot (same place as the main composer Send). Expand
    stays in the left cluster so the empty middle of the top track is
    not a missing action.

82. **Chromium clipboard files need representation-level deduplication.** A
    desktop image paste can expose the same underlying image in both
    `DataTransfer.files` and the file entries of `DataTransfer.items`.
    Chromium may return a different `File` wrapper from `item.getAsFile()`, so
    object-identity deduplication inserts two attachment tokens and thumbnails.
    Pair item entries one-to-one with direct files by stable file metadata
    (name, MIME type, size, and modification time), while retaining item-only
    files for iOS and retaining genuinely repeated equal-metadata files. Keep
    this normalization in `clipboardFiles`; do not add browser checks or a
    second paste-event guard to the editors.

    **macOS wrapper metadata (2026-08-20):** Chrome can expose equal-length
    `files` and file-item lists for one paste while assigning the two wrappers
    different names or modification times. Equal representation counts are the
    stronger signal that these are parallel views of the same ordered list;
    return the direct files once. Only unequal counts use metadata pairing so
    WebKit item-only entries remain available.

83. **iOS native Pinyin backspace must not rewrite the editable.** Symptom:
    while composing (`放到` + pinyin for `右上角吧`), Backspace sometimes
    leaves latin fragments in the document (`u o|sa`) with a stuck caret
    in the middle. Native Pinyin often shrinks marked text with
    `deleteContentBackward` + `isComposing` (not `deleteCompositionText`)
    and may update the textarea DOM without a React `input` event. The
    candidate bar then resizes `visualViewport`, React re-renders, and
    ComposerTextarea's `[value]` layout effect wrote the stale React
    draft over the live marked text. CM6's image/token `backspaceChain`
    on the same `deleteContentBackward` could `preventDefault` in that
    window. Obsidian never writes the editable or intercepts beforeinput
    during composition. **Fix:** skip the native value write and height
    measure while composing; treat composing `deleteContentBackward` as
    IME-protected (no `backspaceChain`). Do not claim pitfall #69 fixed.

84. **iOS Pinyin compositionend is not a safe caret-write window.** Symptom:
    while backspacing native Pinyin, the caret jumps forward and leaves a
    latin letter (`调|a`). Distinct from #83 (`u o|sa` from writing stale
    React *during* composing=true). iOS Pinyin backspace often fires
    `compositionend` (commits CJK, clears marked text) then
    `compositionstart` with leftover latin. React 18 flushes the
    compositionend `onChange` between those events: ComposerTextarea's
    `[value]` layout effect sees `composingRef=false`, native already has
    leftover `a`, and writes `ta.value` + `setSelectionRange` from the
    committed snapshot. The IME then inserts `a` at its stored range while
    the host caret sits before it. The `input` handler can also set
    `composingRef=false` from `isComposing=false` on the input that
    follows compositionend, defeating a composing-only skip. A same-turn
    textarea↔CM6 remount in that gap does the same. Obsidian/CM6 never
    write the editable; they set `composing=-1` on end and delay flushing
    composition ~50ms in case start returns
    (`@codemirror/view` InputState). **Fix:** `imeOwnsEditable` treats
    50ms after compositionend as still IME-owned; input `isComposing=false`
    must not clear the flag; skip value/selection/height writes and host
    swap in that hold; keep `lastNativeValueRef` on the live DOM so a later
    stale React render cannot clobber leftover latin. Do not
    `preventDefault` IME beforeinput. Do not claim pitfall #69 fixed.

85. **A parked Queue/Draft image is a preview target, not an edit target.**
    `MessagePreview` keeps its read-only CodeMirror canvas pointer-inert so text
    taps enter the row edit transaction, but that also made inline thumbnails
    pass through to the outer pending-card tap handler. Re-enable pointer events
    only on `.cm-inline-image`. In a read-only EditorView, mark that image as a
    nested pending-content action and open the shared lightbox directly; editable
    Composer images retain their Preview/Delete popper. Keep the rest of the
    preview non-interactive and do not add card-wide pointer or touch interception.

86. **A Move-draft acknowledgement must preserve both recovery and navigation.**
    The Composer owns the post-move Snackbar because the source Draft panel may
    unmount when its last row moves. Keep the destination session id in that
    state: Undo moves the row back, while Open uses the same active-session and
    revive-on-open path as first-level session navigation. Save the source
    transcript viewport before switching. Do not make the destination title a
    label-only acknowledgement that forces the user to reopen Sessions and find
    the target manually. The destination picker itself must portal out of the
    transformed floating Composer: otherwise its fixed `bottom: 0` resolves
    against the Composer containing block and leaves the Mobile navbar-height
    strip exposed below a tall picker instead of docking to the viewport. A
    portaled scrim still cannot paint the native standalone status bar, so the
    Obsidian surface must dim and restore `theme-color` with its scrim. A tall
    destination list also keeps the shared Close island as an overlay, with
    scroll clearance inside the list rather than a separate solid footer.

87. **Main Composer Force push must keep the native editor as first responder.**
    The Queue-row confirmation already used a non-modal `Popper`, but the main
    Composer Bolt still opened MUI `Popover`. Its `Modal`/focus lifecycle blurred
    the textarea and lowered the iOS keyboard before the user chose Cancel or
    Force push. Keep both Force push confirmations on anchored, non-modal
    `Popper` cards; prevent pointer-down focus transfer on the trigger and both
    decision buttons, and release the editor only after authoritative delivery
    success. Anchored decision cards use the medium 12px Cowboy radius rather
    than the 16–20px floating-card radius.

88. **Inline-image Preview/Delete need both pointerup and native-click paths.**
    Their non-modal Popper must preserve the iOS keyboard, but preventing the
    touch `pointerdown` also suppresses WebKit's compatibility click. If a
    keyboard or scroll transition then cancels pointerup, neither action fires.
    Route both image actions through `useReliableTouchTap`, leave touch
    pointerdown unprevented, and prevent only the later compatibility
    `mousedown` from transferring focus. A stationary touch commits on
    pointerup and consumes its paired click; an omitted pointerup can still use
    the native click fallback. Do not add a delayed refocus, modify the image
    decoration, or intercept touches on the editor canvas.

89. **Reversible inline-image deletion must retain bytes for CM6 Undo.**
    The Markdown token, React attachment array, and render registry are separate
    state. Delete removes the token and reconciles it out of the authoritative
    attachment array, but must not immediately forget the registry entry: CM6
    history restores only document text. When Undo reintroduces a `cowboy-att:`
    token, recover the matching cached image into the attachment array so both
    the widget and a later send regain the original bytes. The attachment array,
    not the cache, remains authoritative after an unreversed deletion.

90. **Review mode selection paint must derive from `aria-pressed`.**
    On iOS, the Changes / Worktree ButtonBase icon can repaint for the new mode
    while a dynamic-class background or TouchRipple tile remains under the old
    button. Disable ripple and style both color and fill from the button's own
    `aria-pressed` attribute. Mark touch activation and override latched hover
    and focus-visible paint with the same authoritative selected/unselected
    material; preserve ordinary mouse hover and keyboard focus behavior.

91. **Mobile module recovery must change the failed module identity.**
    iOS WebKit can retain a rejected dynamic-import record across same-window
    navigations, so cache-busting only `index.html` reloads the same failed
    `MobileApp` chunk until the installed PWA is killed. First prove the network
    index and entry are ready. Then navigate with `cowboy-recover` and make that
    URL select a separately emitted Vite recovery chunk. Keep explicit
    checking/retry feedback while the deploy hand-off or network is not ready;
    never reload the same failed module URL in a loop.

92. **A newly queued or drafted message is an item navigation target, not a
    nearest-edge hint.** `block: nearest` and a single early geometry sample can
    leave only the new card's thumbnail visible: the Queue/Draft Collapse is
    still opening, or its image decodes after WebKit first decides the row is
    already visible. Anchor the arrived row inside its own pending scrollport,
    then repeat that same idempotent reveal after the Collapse settles and after
    images inside that row load. A card taller than the scrollport falls back to
    its top edge; an ordinary card is fully visible after browser scroll-range
    clamping. Keep this as a short-lived arrival effect—do not add a persistent
    panel `ResizeObserver`, per-frame React state, or editor focus/selection
    writes merely to repair preview geometry.

93. **Fullscreen collapse must not give the compact editor a second height
    owner.** The compact native textarea remounts and measures its real content
    during the synchronous fullscreen-to-inline focus transfer. A separate
    keyboard-focused `80px` minimum on `[data-mobile-editor-area]` then made the
    parent taller than the empty/one-line `48px` textarea, producing a blank band
    only when collapse successfully preserved the keyboard. Keep keyboard-open
    state for the formatting dock and IME transaction, but let the resting
    editor-area minimum plus the textarea/CM6 content determine compact height.
    Apply the same rule to Queue/Draft editors. Do not clear the keyboard flag,
    delay focus restoration, or add another viewport measurement to hide the
    extra space.

94. **A returned cover sheet must not make `innerHeight` the PWA layout
    authority.** iOS can change viewport modes after a portaled Settings/Info
    cover closes. On the next keyboard presentation, `innerHeight` may already
    equal the short visual viewport while the percentage-height `html` and
    `#root` boxes still paint to the old bottom. Taking the minimum across all
    three reports a false zero keyboard overlap and leaves the Composer behind
    the native form accessory and keyboard. Measure the painted height from the
    two DOM boxes (using their smaller valid height) and use `innerHeight` only
    when neither DOM measurement exists. The inverse case remains safe: when
    resizes-content really shortened either DOM box, that smaller box still
    prevents a double lift. Do not add an unconditional accessory constant or
    move the Composer with focus effects; both reintroduce the ordinary PWA
    blank band and disturb native selection/IME ownership.

95. **A tap while the keyboard is already open must reveal the new CM6 caret.**
    The multi-image Composer has a bounded internal `.cm-scroller`. Its existing
    reveal effect runs only when the shared keyboard signal changes from closed
    to open. Tapping a different document position while that keyboard remains
    open changes CodeMirror's logical selection without crossing that boundary,
    so the caret can stay below the editor viewport. Observe the completed CM6
    `click`, then on the next animation frame dispatch only
    `EditorView.scrollIntoView` for the current selection. Do not prevent the
    click, write a selection, focus again, or add a pointerdown handler: UIKit
    must keep ownership of long-press Paste/Select and IME. Native textarea
    selection reveal remains browser-owned and unchanged.

96. **An idle macOS input source must not make Vim steal the Desktop workspace
    sequence.** A CJK input source can label physical `Cmd+K` and its following
    key as `Process` / keyCode 229 even when no marked-text transaction exists.
    Treating every such marker as active composition returns early from the
    Window capture owner and lets CodeMirror/Vim Insert consume the shortcut.
    Resolve the exact physical workspace prefix and armed continuation before
    that generic marker guard. They may preempt idle markers only while both the
    browser event and shared IME lifecycle say composition is inactive; a real
    `compositionstart` still cancels the armed sequence and owns every key.
    Once Cowboy claims a stroke, use `stopImmediatePropagation` on the Window
    capture listener so another listener on that same node cannot also hand it
    to Vim. Do not weaken the generic IME guard, capture bare editor input, or
    infer composition from the selected keyboard layout.

97. **ResizeObserver callbacks are measurement notifications, not layout-write
    transactions.** On iOS, focusing the compact native composer while the
    keyboard begins to resize can make the textarea height fitter and the
    floating stack geometry owner synchronously write dimensions from inside
    ResizeObserver delivery. WebKit then reports `ResizeObserver loop completed
    with undelivered notifications`; in a quiet provider turn this looks like
    the send froze even though ACP accepted it. Keep the existing single
    border-box owner and native textarea fitter, but coalesce their observer
    callbacks onto the next animation frame before writing height or CSS
    variables. Preserve the textarea's IME ownership check and monotonic focused
    growth. Do not add another observer, per-frame React geometry state, editor
    remount, focus write, or selection repair.

98. **The iPad standalone status/window band is system chrome, not a Web blur
    layer.** Affected iPadOS 26/27 WebKit builds keep a visible top band outside
    the DOM while `safe-area-inset-top` reports zero, so removing
    `backdrop-filter`, changing z-index, or extending a fixed page surface cannot
    paint over it. Use the shared `--cowboy-system-top-clearance`: preserve the
    real inset everywhere, and on wide coarse-pointer standalone displays floor
    it at 24 px so Cowboy titles, drawer headers, failure banners, and transient
    glass sit below the system material. The backing remains opaque
    `background.default`; `theme-color` uses the same token family so the
    unreachable band and reachable page do not form a second material seam. Do
    not use `black-translucent`, remove desktop window-control manifest behavior,
    or add user-agent detection as a workaround. Chrome emulation can validate
    the layout contract, but only an updated physical iPad PWA can accept the
    system-drawn pixels. An iPhone PWA gets no such floor: with
    `status-bar-style` `default` it starts below the opaque system bar and
    reports a zero inset, so a synthetic strip there only adds a blurred band
    under that bar. (The former `cowboy-phone-standalone` 32 px shelf did
    exactly that and was removed on 2026-09-19.)

99. **User-authored delivery and pending edits need a durable hand-off, not an
    optimistic-paint hand-off.** A Queue/Transcript row can render immediately
    while its outbox mutation is still inside a debounced IndexedDB write; a
    service-worker reload in that interval clears the source composer and loses
    the only copy. Commit the outbox transaction before transport and before the
    source editor clears, serialize IndexedDB saves, and flush queue clients on
    `visibilitychange`/`pagehide`. If WebSocket opens before a slow IndexedDB
    hydrate, merge the late outbox into the live base and re-send it after the
    read; never let a stale cache overwrite an already-applied server patch. A
    failed discard or return must restore the pending mutation; a replacement
    is persisted before its source is removed.
    Queue/Draft edit buffers also need their own per-row local recovery record:
    a transient empty selection is not deletion, explicit Save is the durable
    boundary, and a row that disappears during reload is recovered once as a
    parked draft. Keep the server queue head pinned through a short reconnect
    grace using connection-owned epochs so an old socket cannot release a new
    editor's hold. These are transaction and lifecycle rules only—do not remount
    the native textarea/CM6 host or write focus, selection, or IME state to make
    persistence appear reliable.

100. **A Mobile Send touch owns its compatibility click across action-row
    reflow.** Send commits a stationary touch on `pointerup` so iOS cannot lose
    the action while scroll momentum or the software keyboard settles. That
    commit immediately clears the draft and can replace or move the Send button
    before WebKit delivers its later synthetic `click`. Button-local suppression
    then never runs when WebKit retargets that click to a sibling such as Clear,
    which opens the destructive confirmation from one Send gesture. Arm a
    one-shot guard on the stable action-row owner immediately before the
    pointerup activation and consume the paired click in capture phase before a
    sibling action sees it. A fresh primary pointerdown resets the claim so the
    user's next deliberate action remains native; keyboard and assistive clicks
    (`detail === 0`) pass through without consuming it. Do not use a timeout,
    defer the submit, remove the pointerup fallback, or intercept touches on the
    editor canvas.

101. **Sending an unconfirmed draft must move its identity, not copy its content.**
    A local `pending`/`sending` row may already exist on the server while its
    create acknowledgement is still travelling. Submitting a fresh copy and
    dropping only the local create mutation leaves the original server draft
    behind; its late echo then shows the sent text and image a second time.
    Persist an `activateDraft` intent that retains the source creation cmid,
    hide that source across both local and server-assigned ids, and resolve the
    existing `activate_draft` command when the create echo supplies its id. The
    UI moves immediately after its local durability barrier; only transport
    depends on the source acknowledgement. Keep that intent and its image bytes
    through reload, do not interpret a pre-creation empty snapshot as success,
    and preserve the source when persistence fails. Resolve ids from the hydrated
    authoritative base, not the optimistic view or a transient map. Flush the
    source acknowledgement before sending activation; the normal debounced save
    otherwise leaves a crash window that replays the consumed creation. Recheck
    that the move is still pending after that write. A single reconnect snapshot
    must also settle an activation whose return-to-drafts dependency has already
    completed. Lazy bootstrap omits unfocused queues, and an idempotent duplicate
    create has no echo: actively request HTTP bootstrap when the source id is
    still missing. If a concurrent discard rolls back after a failed write,
    restore a retryable delivery phase rather than leaving `committing` forever
    or automatically sending against the cancellation intent.
    This is a delivery-state repair shared by Desktop and Mobile;
    native editor, touch, focus, selection, and IME ownership remain unchanged.
    For current-turn delivery, one HTTP receipt owner spans the queued wait and
    the active read. A terminal refusal offers explicit draft recovery instead
    of a new native send; unknown receipts never replay. Returning a held
    composer message preserves its bytes before retiring its outbox entry.
    Steers from an existing saved row keep that row's server reservation.
    These are delivery-state and action-label changes only; no editor
    extension, caret, IME, selection, or touch workaround is changed.

102. **A Mobile Queue/Draft card's primary delivery arrow needs the same
    stationary-touch fallback as the main Composer Send action.** These cards
    sit inside a momentum scrollport. iOS WebKit can deliver `pointerup` and omit
    the following compatibility `click`, leaving an enabled Send-now arrow with
    no network action or progress feedback. Opt the two pending-row delivery
    arrows into `NetworkIconButton`'s `useReliableTouchTap` path on Mobile: a
    stationary touch commits on `pointerup`, its paired click is consumed, and
    movement remains native scrolling. Keep Desktop mouse, keyboard, and
    assistive activation on the ordinary click path. Do not add a timeout or
    enable this behavior for unrelated network controls without checking their
    focus and layout ownership.

103. **Queue creation acknowledgements are not Send-now acknowledgements.** A
    queued send has a new operation id but retains the original message cmid.
    Repeated queue snapshots confirm that original cmid while the source still
    exists. Do not clear the new send's status or reconcile its transcript bubble
    from those creation confirmations. Keep the pending transition (including a
    timeout failure) until delivery settles or the user explicitly returns it.
    Otherwise the bubble becomes `pending` with no effective failure timer and
    appears to wait forever even on a healthy LAN.

104. **Agent settings must expose custom acknowledged configuration.** Keep a
    current-value summary above recommendations and under the folded Customize
    control. Read labels from live Provider options, preserving unknown values.
    A pending preset gets an Applying status, not an optimistic selection; only
    acknowledged options determine the selected recommendation. Default preset
    describes the recommendation, not the current session. This changes settings
    presentation only; editor focus, IME, and caret behavior stay untouched.

105. **Live session updates must not detach Composer geometry refs.** Inline
    callback refs in `App.tsx` changed identity on every parent render. React
    detached and reattached those refs even though the AppBar and Composer DOM
    nodes survived. Each false detach reset `useFloatingComposerGeometry`'s
    observer and disclosure hold, published zero/incomplete stack heights, and
    forced synchronous layout before restoring the same nodes. This makes a
    disclosure more expensive when session updates coincide with its animation.
    Keep both attachment callbacks stable with `useCallback`, including their
    drawer-follower ref assignments. Real surface changes and unmounts still
    detach normally. Do not change CodeMirror, image previews, native scroll
    layers, keyboard focus, or animation timing to compensate for this lifecycle
    error. The isolated iPad Simulator comparison and its limits are recorded in
    [the performance note](../../../docs/pending-disclosure-performance.md).

106. **Native keyboard predictions must not become persistent viewport height.**
    The notification-driven avoider wrote the predicted keyboard overlap into
    `WKWebView.frame`, then sampled `keyboardLayoutGuide` for only two seconds.
    A guide shorter than 80 points was discarded, retaining the previous frame.
    A stale/over-tall prediction could therefore survive indefinitely, leaving
    a large blank band outside the WebView. Replaying a 480-point prediction
    against a collapsed guide on the iPad Simulator reproduced that persistent
    over-shrink. On iOS 17+, constrain the WebView's bottom directly to the
    parent's keyboard guide, with `usesBottomSafeArea = NO` and
    `followsUndockedKeyboard = NO`. UIKit continuously owns docked keyboard
    geometry; floating/undocked keyboards overlay the page, and dismissal
    restores the full parent height. Never run the legacy frame writer or its
    settling timers alongside those constraints. iOS 15/16 retain the existing
    compatibility path. This keeps the Obsidian/Capacitor native-resize model;
    Web keyboard padding, text input, IME, selection and caret ownership stay
    unchanged. See [Simulator evidence](../../../docs/ios-simulator.md#keyboard-viewport-ownership).

107. **Session usage refresh uses the declared account identity.** The session
    information sheet used the agent ID (`codex`) for an API keyed by account
    (`openai`), then discarded the server's explanation and showed only HTTP
    400. Share the exact Provider account lookup between display and refresh,
    and preserve contextual HTTP failure messages. This is a data-request
    change only: it adds no editor, DOM, focus, selection, IME, layout, or touch
    behavior. Validate the API contract and Web gates; the editor verification
    matrix applies to editor changes. See the
    [failure analysis](../../../docs/usage-refresh-http-errors.md).

108. **Source mode drops the decoration engine; it must never edit the
    document.** Obsidian's live-preview ↔ Source toggle
    (`composerSourceMode.ts` → `livePreviewExtensions({sourceMode})`) is the one
    supported way to run this editor without mdlive's decorations. Rules, in
    order of how badly each bites:

    - **Omit the engine, never suppress it.** mdlive has no off switch, and
      leaving `inlinePreviewPlugin` mounted while trying to neutralise its
      ranges is exactly the coupled half-state the cardinal rule forbids. The
      branch in `composerExtensions.ts` is the whole mechanism.
    - **Both modes share one document and one keymap.** Only decorations
      differ, so a toggle can never rewrite, re-serialize or normalise text.
      Enter is Obsidian's list continuation in both modes (pitfall #109);
      mdlive's tight-list Enter was removed as a LOCAL edit (SYNC.md).
    - **The flip is a CM6 reconfigure**, dispatched by @uiw/react-codemirror
      when the memoised extension array changes — the same path Vim already
      uses. Document, selection and undo history are state, not configuration,
      so they survive; a reconfigure during native marked text does not, which
      is why nothing toggles this automatically. It is a user action only.
    - **Cowboy's own widgets stay in BOTH modes** (@-file tokens, `cowboy-att:`
      inline images). They represent attachments and references, not markdown
      formatting, and their Backspace/trailing-line handling is load-bearing on
      iOS. Revealing raw `![…](cowboy-att:…)` text in Source mode is a separate,
      deliberate piece of work — note that Obsidian's own workaround for the
      open image-caret bug (#69) is Source mode, so if that is ever attempted it
      must be verified against #69 rather than assumed to fix it. **Do not claim
      #69 fixed because Source mode exists.**
    - **Presentation only.** The composer geometry, frost, focus handling and
      touch paths are untouched, so the mobile swipe contract is unaffected.
      Source mode still needs the caret/IME/paste rows of the verification
      matrix, because it changes which decorations the caret walks through.

109. **Input details follow Obsidian 1.13's shipped editor, not upstream CM6
    defaults.** A 2026-09-17 audit compared Cowboy against Obsidian 1.13.8's APK
    and 1.13.7's desktop `app.js` (both bundle CM6). Every row below was a
    reproducible Cowboy defect or divergence; the fixes are ports, not new
    heuristics. None of them touches pitfall #69's image-line Return path, and
    none adds pointer/touch interception, delayed focus, or a composition-time
    dispatch.

    - **Typing pairs (`composer/obsidianAutoPair.ts`).** Upstream closeBrackets
      pairs a same-character token whenever the next character is not a word
      character, and the vendored `extendEmphasisPair` grew `*|*` into
      `**|**`; typed `**bold**` ended as `**bold**|****`, and `中文**bold**`
      left a stray `*`. Obsidian's fork pairs `* _ \`` only between
      whitespace/line edges and never right after the same token, steps over
      tracked closers, opens a fence on the third backtick (closer indented for
      a list/quote), wraps a selection with `= ~ $ %`, and on iOS restores a
      line-start `—` to `--`. Lezer (unlike Obsidian's HyperMD tokens)
      reports a closing `**` as its own node, so a closing delimiter is
      stepped over rather than treated as a node start. All handlers bail
      during composition (`compositionStarted`, or `composing` on Android).
    - **Line commands (`composer/markdownEditing.ts`).** One pure module ports
      Obsidian's `processLines` list/quote/checklist/heading toggles,
      `toggleMarkdownFormatting`, `insertBlock`, `insertMarkdownLink`,
      quote-aware indent/outdent and `newlineAndIndentContinueMarkdownList`.
      CM6 (`markdownEditingCommands.ts`) and the native touch textarea apply
      the same edits, so the engines can no longer disagree. Fixed: Enter at
      the start of a list item duplicated its marker; `1.`/quote exit took
      three Enters; the code-block button split a line mid-sentence;
      Bullet on `- [ ] foo` produced `[ ] foo`; toggles ignored multi-line
      selections; Bold on a caret did not wrap the word; Italic inside
      `**bold**` stripped a star.
    - **Native textarea undo.** Writing `textarea.value` discards the
      browser undo stack, so toolbar Undo could not revert a toolbar edit or
      anything typed before it. Toolbar and picker edits now replace only the
      changed span through `execCommand("insertText")` in the same gesture
      (value write remains the fallback) and never run while the IME owns the
      textarea on iOS (#83/#84). That hold is a UIKit marked-text rule only:
      Android keyboards keep every word in composition, so applying it there
      would make the toolbar and `@`/`/` picker dead; Chrome commits the
      composition on a value write. `clear()` no longer refocuses after
      delivery.
    - **Soft-keyboard Backspace** no longer has a `beforeinput` channel
      (pitfall #12): CM6 replays the parked iOS key into the keymap, and the
      old channel made one press delete an @-token plus a character, an empty
      pair plus a character, and an inline image without its ring.
    - **Image landing line.** Obsidian's list Enter dedents an
      indentation-only line instead of breaking it. The `\n ` landing line
      under a pasted image (#69) is such a line, so the first Return only
      removed the space; `obsidianMarkdownKeymap` skips the Obsidian command
      there and lets `insertNewlineAndIndent` break the line as before.
    - **Fence auto-close** tests the line text, not lezer node starts: a line
      typed under a paragraph is that paragraph's continuation in lezer, so
      `text:` then ``` would never close.
    - **Code-fence Backspace** only removes an exact empty pair found by
      CommonMark fence pairing; it used to delete a block whose info string was
      being edited and to merge adjacent blocks.
    - **IME.** Obsidian sets `EditorView.EDIT_CONTEXT = false`; Android
      Chrome otherwise moves composition events off the DOM, where Cowboy's
      holds listen. Obsidian maps (never rebuilds) live-preview decorations
      while composing; mdlive's preview plugin and the `@` chip plugin now do
      the same and rebuild after `compositionend`. The send/draft chord checks
      live composition (`isComposing`/`view.composing`), not keyCode 229: an
      idle macOS CJK source reports ⌘⏎ as 229/`Process` (#96) and the chord
      fell through to a blank line. Picker queries do not open from marked
      text.
    - **Content attributes.** CM6 defaults spellcheck, autocorrect and
      autocapitalize off; Obsidian turns them on. The touch CM6 editor now
      matches the native textarea it replaces, so promoting a message no longer
      drops QuickType, autocapitalization and double-space period mid-typing.
      Desktop keeps OS autocorrect off (WKWebView honors it, Electron did not)
      and enables spellcheck only. Attributes are constant for the editor
      lifetime; never reconfigure them during composition.
    - **Paste.** Obsidian's order is rich text → URL-over-selection link →
      files → text. Office/spreadsheet copies carry a rendered PNG beside real
      HTML/text and used to arrive as a screenshot; files now lose to text
      unless the HTML is only that picture. A URL pasted over a single-line
      selection becomes `[selection](url)`. CRLF is normalized before the
      `insertText` caret offset (a raw CRLF threw at document end). An empty
      payload no longer deletes the CM6 selection, the textarea never cancels a
      paste that has plain text, and the native shell never issues a second
      web-clipboard read. Pastes carry `input.paste` so undo never joins them
      with typing. Desktop CM6 converts semantic clipboard HTML to Markdown
      (Obsidian's "Auto convert HTML", `composer/htmlToMarkdown.ts`); touch
      and the native textarea keep the plain-text path unchanged.
    - **Pickers.** Like Obsidian's EditorSuggest, a visible list owns
      Enter/Tab/arrows even while an async `@file` refresh marks it pending;
      Enter pressed while it refreshes accepts the highlighted option once the
      refreshed list arrives; Tab accepts; Escape closes only a visible list and
      otherwise ends the hidden query and reaches the surface, including the
      Desktop Queue/Draft discard capture. `/` queries
      stop at a second slash and use the same substring filter in both engines.
      The native picker gained arrow/Enter/Tab selection, opens only from
      typing (never from focus or a long-press selection), and in fullscreen
      follows the caret line instead of rendering under the status bar.

    Simulator evidence (iPhone 17, iOS 26.5, Safari, 2026-09-17; real
    software-keyboard taps via AXe, native Simplified Pinyin): candidate tap,
    space select, mid-composition Backspace, partial commit with leftover
    pinyin, Return during composition, `@` query narrowing while composing,
    Return accepting the native picker, toolbar Bold blocked while composing
    and promoting to CM6 after commit, pinyin inside `**…**`, on a new line,
    beside an `@` chip and over a selection, CM6 autocorrect / double-space
    period / autocapitalize, keymap-only Backspace for tokens, pairs and the
    two-stage image delete, and the fullscreen picker beside the caret all
    pass. Not covered: WeType, physical iPhone caret paint (#69), Android.

    Not ported (recorded decisions): HTML→Markdown paste, drop of files onto a
    touch CM6 editor, numbered-list renumbering on arbitrary edits, and
    typing-time pairing in the native textarea (that would need beforeinput
    interception, forbidden by #55/#80). Verification: the whole matrix above
    plus pinyin on a list/marker line, `**bold**` typed after Chinese text,
    toolbar Bold/List/Checklist then toolbar Undo in the native textarea, and a
    spreadsheet paste on Desktop.

110. **An explicit rewrite under live iOS marked text must commit the
    composition first.** Send, Clear all, dock Paste and image delete can
    arrive while pinyin is still marked. Assigning `textarea.value`,
    `setRangeText`, or dispatching a CM6 transaction that re-renders
    `.cm-content` then removes the node WebKit's composition lives in
    without any `compositionend`: the keyboard keeps its own composition
    state, every later key arrives as a bare keydown with `isComposing`
    and no text, and Cowboy's IME hold (`composingRef` /
    `imeOwnsEditable`) stays true forever, so toolbar, picker and clear
    writes are blocked until the field is refocused (iPad Air, iOS 26.5
    Simulator, 2026-09-17). Obsidian never edits the document while
    composing, so it has no equivalent path.

    Blur is the clean exit on iOS: WebKit commits the marked text as typed,
    refocuses the editable to insert it, and fires `compositionend`
    asynchronously — but its refocus is transient and it may finish the blur
    afterwards. A synchronous `blur()` + rewrite still kills the session, so
    `composer/nativeComposition.ts` runs the rewrite from that
    `compositionend` (after the editor's own handler, via a microtask) or a
    250ms fallback, restoring focus first because the same explicit action
    took it. Apple touch only: Chrome Android finishes a Gboard composition
    on a DOM write and would lose its keyboard to the blur. An editable that
    does not own focus cannot be blurred, so the rewrite then runs at once.
    Write right after that compositionend: the commit is complete, so the
    leftover-latin hold (#84) does not apply, and waiting it out lets WebKit
    finish the blur. Both hosts use it: CM6 for clear / insertText /
    insertImages / deleteImage on touch (a deferred paste takes the
    refocused editor's own selection and skips a swapped view), the native
    textarea for clear and dock Paste. The textarea's own clear and image insertion additionally go
    through `execCommand`, which WebKit keeps in step with the IME (a
    Simulator experiment showed `execCommand("delete")` under marked text
    leaves the composition alive and consistent, while a value write does
    not). Toolbar and picker writes stay blocked while composing, as in
    Obsidian. Do not "fix" the stuck hold by resetting it on `focusout`:
    WKWebView moves `activeElement` to `BODY` during a live composition
    (#45), and the reset would let the `[value]` layout effect rewrite marked
    text (#83).

111. **WeType (微信键盘) has its own event grammar; the Simulator's native
    keyboards never produce it.** Mined from the physical iPhone's
    `composer_input_debug` telemetry (VictoriaLogs, 2026-09-08 → 09-17,
    ~44k samples, keyboard identity is not logged). Three shapes appear:

    - Native Pinyin (also what the Simulator produces):
      `insertCompositionText* → deleteCompositionText* →
      insertFromComposition* → compositionend`. Rare on the phone (94
      samples, 09-14/15 only).
    - WeType with marked text (dominant 09-08 → 09-13): `compositionstart* →
      insertCompositionText* … → deleteCompositionText* (≈250–600 ms after the
      candidate tap) → compositionend → keydown(non-safe key) →
      insertText(whole word, composing=false)`. The keydown and the
      insertText occasionally swap order.
    - WeType without marked text (dominant from 09-14; 09-16: 671 inserts,
      0 composition events): no composition at all, only
      `keydown(non-safe key) → insertText(whole word)`. The pinyin buffer
      stays inside the keyboard.

    Return from WeType in CM6 looked like `keydown(Enter) [2 lines] →
    cm6_doc [3 lines] → beforeinput:insertLineBreak → cm6_doc [4 lines]`: the
    document grew BEFORE the native line break, then grew again. Likely
    mechanism, not yet proven: a third-party keyboard's Enter keydown does not
    carry keyCode 13, so CM6 never parks it as `pendingIOSKey` (pitfall #12)
    and the keymap breaks the line at keydown, while the keyboard's
    `insertText("\n")` still inserts natively. This may be the WeType half of
    #69's "one Return bounces twice" and would not be image-specific.
    `composerInputDebug` does not record `keyCode`; adding it (an integer,
    no privacy cost) is the cheapest way to settle this from the phone.

    WeType itself cannot run on the Simulator: it is an App Store keyboard
    extension (no store in the Simulator; the IPA is device-platform and
    FairPlay-encrypted, and converting it would circumvent DRM). What can:

    1. A repository-owned probe keyboard extension (XcodeGen spec, built for
       the Simulator, installed with `simctl install` and enabled through
       Settings). It shares WeType's only channel, `UITextDocumentProxy`:
       `setMarkedText` per key plus unmark + `insertText(word)` for the
       marked-text grammar, plain `insertText(word)` for the direct grammar,
       `insertText("\n")` for Return, `deleteBackward()` for Backspace, and a
       scripted-replay entry so the matrix runs unattended. Calibrate it until
       the harness event log matches the phone windows above, then run the
       matrix (Return double-break first, Backspace through chips, Send/Clear
       during composition, `@` query, image landing line).
    2. Physical Debug-mode captures (pitfall #68) of fixed WeType sequences —
       one word, two Returns, Backspace — as the ground truth for 1.
    3. Optional cross-check with an open-source Rime keyboard (Hamster) built
       from source; a real third-party IME, but not WeType's grammar.

    Recorded 2026-09-17 and deliberately not pursued in that session.

112. **Inline images share one image ROW; one picture per line turns the
    composer into a blank box.** A thumbnail is capped at 80px tall and about
    a third of the composer's width, and every insertion used to open its own
    line plus its own whitespace landing line. Two pasted screenshots
    therefore cost 2×(88px image row + 24px landing line) and stacked down the
    left edge, so a 290px composer card showed two small thumbnails against a
    mostly empty canvas (reported 2026-09-20). `inlineImageInsertion` now joins
    a batch with no separator, appends to the image row the caret already sits
    on (or the one directly above its landing line), and mints a landing line
    only when that row has none. The caret contract is unchanged: it still
    never rests on the image row, and the row still ends in a real
    whitespace text line for iOS (v1265). `isLoneImageTokenLine` therefore
    means "a line holding nothing but image tokens" — do not narrow it back to
    a single token, or Return/Backspace/landing-line repair will stop
    recognising a multi-image row. Per-image deletion already falls back to a
    token-only range when a row carries more than one token, so removing the
    last one still takes the whole row.

113. **Desktop Prompt is a pane, not a nested input card.** Its pane header
    and workspace status line own focus indication. The Desktop canvas has no
    rounded border, outer focus ring, reading-width cap or Mobile safe-area
    gutters. The Desktop toolbar uses its actual container width and root font
    size to disclose formatting and labels; delivery actions stay present, with
    Send/Queue at the right and utility actions allowed to wrap for narrow panes
    or enlarged fonts. Prefix shortcuts share the existing IME/modal dispatcher.
    A claimed direct shortcut must stop propagation, not just prevent default:
    CM6's Alt+Enter handler otherwise also saves a draft after the Desktop Force
    push command, including when Force push is unavailable. Formatting reuses
    the Obsidian-aligned editor handle and its selection/undo ownership. No CM6
    extension, image decoration, touch geometry or native keyboard path changes;
    the physical iPhone caret issue in #69 remains open. Browser acceptance uses
    the real product theme, editor and command dispatcher at 320–1560px, enlarged
    fonts, both themes, focus transfer, IME holds and menu ownership.

114. **Desktop Queue/Drafts are disclosure rails, not another input card.**
    This optimization is Desktop-only, per the user's explicit correction on
    2026-10-04: "我只是让你优化 desktop，没让你改 mobile 啊". Desktop uses a
    quiet divider, paint-only focus feedback, 32px rail, separate count and
    width-dependent shortcut hints; reorder appears after expansion. Mobile
    keeps its established framed/tinted cards, count-first wording, gutters,
    chevron width, icon sizing and collapsed reorder access. Preserve exclusive
    accordion, dirty-edit confirmation and floating keyboard editor ownership.
    No CM6, IME, caret, attachment or swipe recognizer changes. Browser checks
    cover both themes, 320–1200px and enlarged fonts, including Mobile restoration;
    physical iPhone acceptance is not established by them, and #69 remains open.

115. **Desktop draft destinations use the Sessions tree.** Mount the live
    destination subscription only while the Desktop dialog is open, so other
    agents' status updates cannot repaint the active writing canvas. Reuse
    `buildSessionTree`, `displayedSessionOrder`, explicit Global placement and
    project bindings; directories disclose sessions, never receive a draft
    themselves. Search includes folder ancestry and stable project context;
    generated execution paths remain in tooltips. Keep IME ownership of candidate
    arrows, id-based selection, and source-session exclusion. Mobile keeps its
    existing picker. No editor, native keyboard or image/caret code changes.

116. **Desktop pending reorder grips follow global font scale.** Draft and
    Queue row grips, their leading slots and grip padding use rem on Desktop;
    fixed 44px slots otherwise dwarf their scaled icon and jump keycap at the
    default 65% font size. Mobile retains its 44px touch target. No editor,
    CM6, caret, IME or native keyboard behavior changes. Browser checks cover
    both panels and surfaces at 50%, 65%, 100% and 150% in both themes.


117. **Independent Drafts use the same `PlatformComposerEditor` as Sessions.**
    The context is a document id, never a fake Session or Machine. Submit and
    file-completion capabilities are optional; a document cannot send a prompt.
    CM6 receives a frozen mount seed. A remote save, rename, folder move or
    trash operation must not replace the live document, reset undo, or unmount
    marked text. Concurrent content stays local until explicitly recovered.
    Draft full-height native-textarea styles are scoped to the new workspace.
    Desktop toolbar sizing, tabs and sidebar use available canvas width; touch
    retains native promotion, composition-end hold and its own layout.

    The shared editor-extension facade follows the gateway lifetime. Child
    imperative handles change during focus/renders: tying plugin ownership to
    those refs closed the tools sheet on focus and revoked ordinary commands.
    A stable forwarding facade keeps the actual current native/CM6 child,
    while a layout-effect owner revokes access on unmount. Do not freeze a child
    handle or keep its authority alive after the gateway closes. Extension
    writes compare text/revision/selection, respect the existing IME hold, and
    use the existing undo transaction. No CM6 or Vim/IME extension is removed.

    The `draft-documents` browser suite covers StrictMode, real CM6/IDB,
    Unicode, offline replay, independent content/placement clocks, conflict
    recovery, templates/undo, IME fences, 84k text viewport rendering and
    Desktop 320–1440px/8–24px fonts. Force fine-pointer/hover in the
    headless fixture and assert the actual Desktop context: Firefox otherwise
    takes the touch branch. Keep rem-sized toolbar padding proportional too. Existing `desktop-composer` checks both
    themes and touch layout. These are browser checks, not physical IME
    acceptance. The isolated native-input fixture uses the actual shared
    component in WKWebView; record its native results separately. #69 remains
    open, including physical WeType behaviour.

    Architecture reference (checked 2026-10-04): Obsidian stable Desktop
    1.13.7; 1.14.4 is early access. Retain Cowboy's current editor and borrow
    Obsidian's versioned Editor facade, commands, scoped resource ownership and
    unload cleanup: https://docs.obsidian.md/Plugins/Editor/Editor and
    https://docs.obsidian.md/plugins/guides/lifecycle-management . Built-in
    templates and outline/statistics exercise this contract in both contexts.
    This is an extension host, not Obsidian binary compatibility or an alternate
    plugin installer. Future distributable extensions must enter Cowboy's
    existing signed Plugin lifecycle and declared capabilities; core Web does
    not download/evaluate arbitrary community JavaScript.


### 2026-10-05 — Integrated workspace document navigation

Draft now occupies the existing App main area and Sessions drawer instead of
unmounting App for a separate library. DraftEditor continues to mount the same
PlatformComposerEditor; no CM6 extension, Vim/IME fence, native editor or keyboard
adapter was changed. Navigation flushes document-local persistence first. The
Mobile product pager guards Draft with a ref and starts on Agent; existing
drawer tracking, gesture geometry and finger-time transform writes remain
unchanged. Grip center-drop detection is opt-in, uses cached pickup geometry
and publishes only discrete target changes. Do not add nested shadows or
transforms to the Draft canvas to polish its moving peek. Native integrated
fixture evidence and its coverage limits belong in the acceptance receipt;
Firefox IME fences are not native input evidence. Physical iPhone/WeType #69
is still unresolved.

### 2026-10-05 — Desktop Draft toolbar typography and grouping

Desktop Draft header/format/attachment actions use rem-based targets, padding
and SVG glyphs. Adjacent formatting commands are grouped without changing the
user's toolbar order; groups and auxiliary controls wrap within the pane.
Mobile keeps its existing targets and horizontal toolbar flow. No editor,
composition handler, Vim binding, keyboard adapter or gesture changed. Browser
layout checks cover both themes and 8–24px root sizes; this CSS-only Desktop
change supplies no new physical iOS/WeType acceptance or fix for #69.

### 2026-10-05 Desktop save and document commands

Queue/Session Draft transactional edits use Mod+S; Mod+Enter retains send
semantics in the new-prompt composer. Desktop row mounts omit the CM6 submit
callback, and the expanded Desktop row dialog owns its Mod+S locally (exclusive
modals suppress workspace commands). It consumes Mod+Enter without committing;
IME/native-service markers and nested dialogs are fenced. Mobile keeps its
existing submit callbacks and live-save/keyboard actions. No editor extensions,
Vim/IME logic, native focus transfer, or Mobile geometry were changed. Independent
Draft Desktop commands reuse the existing command host and actual editor handle;
Mod+S flushes existing local persistence without awaiting network delivery.
Shared fixed-size glyphs use a SurfaceProvider unit: 1rem on Desktop, 16px on
touch, so global reading size affects Desktop without changing touch pixels.
Physical iPhone/WeType pitfall #69 remains open; browser checks are not native
input acceptance.

### 2026-10-05 Editor plugins, Desktop chords and rich paste

Installable editor plugins (docs/editor-plugins.md) edit only through the
existing version-bound `EditorPort`: a replacement is refused while
`imeOwnsEditable` holds, after the document or selection changed, or after the
editor unmounted, and lands as one ordinary CM6 transaction. No extension,
DOM handler, keyboard adapter or composition code is added to the editor for
plugins; the sandbox has no editor DOM access. Desktop gains Mod+B/Mod+I (off
macOS only in Vim Insert or without Vim) as workspace commands, and the CM6
paste handler converts semantic clipboard HTML to Markdown when `!touchInput`
and not composing. Touch, the native textarea and every iOS path are unchanged.
No physical iPhone or real input method was available to this change, so it
adds no evidence for #69, which remains open; the Desktop chords and paste were
exercised with synthetic events only.

118. **A mobile Draft is a focus-on-writing page (Obsidian).** The bottom
    session nav and its glass slab are not rendered for a Draft; the page owns
    a floating Sessions button and an actions capsule at the top, and the
    format capsule (plus a hide-keyboard control) appears only while the
    Draft body has focus, via a CSS `:has(:focus-within)` rule rather than
    keyboard geometry. Format buttons keep `preventDefault` on pointer/mouse
    down so the editor never loses focus. The native textarea still carries
    `data-mobile-drawer-ignore` so caret and selection drags stay native; the
    Draft body adds `data-mobile-drawer-idle-swipe`, which lets a swipe on an
    unfocused editor open Sessions (`drawerIgnoresTouch`). While editing, the
    textarea keeps the gesture. No editor extension, IME or composition code
    changed. Verified in Chrome touch emulation (idle, focused, swipe to
    Sessions); physical iPhone keyboard placement is not yet accepted.
    While the body is not focused a floating navigation capsule always rests
    at the bottom (Back, Forward, Create, Settings), as in Obsidian; it hides
    while editing. Back/Forward use the Navigation API and stay disabled
    without an in-app entry, so they can never leave Cowboy for the native
    loader. The page chrome uses Lucide-style stroke icons
    (`documents/draftChromeIcons.tsx`) on shadow-lifted capsules.

### 2026-10-05 Touch Draft formatting bar stays at rest

User request: the touch Draft formatting capsule must not disappear when the
software keyboard is put away. It now always renders; at rest it sits above the
navigation capsule (which keeps its place), and only Hide keyboard and the nav
swap are tied to `[data-draft-body]:focus-within`. Buttons keep
`preventDefault` on pointer/mouse down, so tapping one at rest does not move
focus. No editor, IME, caret, paste or keyboard-geometry code changed; #69 is
unaffected. Checked in the integrated Mobile shell fixture (Firefox, 390px),
not on a physical iPad/iPhone.

119. **A read-only inline image opens its preview on click, not mousedown.**
    Opening the shared lightbox on a mouse press put its backdrop under the
    pointer before the release, and the release dismissed it as a backdrop
    tap, so a Desktop click on a Queue/Draft preview image never stayed open.
    Touch only worked because WebKit emits the compatibility mouse events
    after the touch ends. The mousedown still `preventDefault`s (no caret into
    the atomic widget); editable images still hand off on mousedown to the
    host's non-modal action popper. Verified with trusted CDP mouse input in
    Chrome; the lightbox's Desktop key map (H/L or ←/→ image or pan, J/K pan,
    + − zoom, 0 fit, 1 2x, Esc close) is shown only on the Desktop surface.

120. **A Queue/Draft fold must not re-render its rows.** Field report: the
    first disclosure tap sometimes stalls, later ones do not. Disclosure state
    lives in `PendingPanel`, and every fold re-rendered every `PendingRow`
    (the heaviest subtree, all MUI `sx`) through fresh inline callbacks; the
    first fold after a load runs that code cold. In an 8-row fixture at 4x
    CPU throttle, script per fold fell from 50–63 ms first / 37–56 ms later to
    27–33 ms / 10–16 ms once rows were memoized (`PendingPanelRow`, stable
    id-taking callbacks, parent closures read through a ref). Ruled out:
    CodeMirror previews measure only on the first expansion and take ~1–3 ms;
    full-size inline images do stall a first *instant* reveal in iOS
    Simulator WebKit, but in the real panel, revealed by `Collapse` from zero
    height, box-sized thumbnails gave no measurable gain (`decoding="async"`
    and `img.decode()` did not help the instant case either). Measured in
    Chrome and the iOS 26.5 Simulator, not on a physical iPhone.

121. **A pending card's Show more / Show less needs the stationary-touch
    fallback too.** Field report: expanding or collapsing a Draft sometimes
    does nothing until a second tap. The disclosure sits in the same Mobile
    30vh momentum scrollport as the pending Send arrow (#102), and an expanded
    long draft is exactly what the user scrolls before reaching Show less.
    WebKit delivered `pointerup` but dropped the compatibility `click`, and the
    toggle was click-only. It now uses `useReliableTouchTap`: a stationary
    touch toggles on `pointerup`, its paired click is consumed so it cannot
    toggle back, movement stays native scrolling, and mouse/keyboard use the
    ordinary click. `stopPropagation` still keeps the click from opening the
    card's edit. Diagnosed from code and #65/#102, not reproduced on a
    physical iPhone.

### 2026-10-05 Touch Draft drops the navigation capsule

User request: the touch Draft page has no Back/Forward/Create/Settings capsule.
The formatting capsule is the only bottom bar; at rest it sits on the home
indicator inset, and Create/Settings remain in the Sessions drawer. The
Navigation-API back/forward hook was removed with it. No editor, IME, caret or
keyboard code changed; checked in the integrated Mobile shell fixture only.

### 2026-10-05 Touch Draft bar: no focus-driven jump

Field report: as the keyboard opened, the Draft formatting capsule flashed,
and a frame with the editor focused but the keyboard still down showed the
capsule on the home indicator with a useless Hide keyboard button. Cause: the
capsule's bottom clearance and Hide keyboard were keyed to
`[data-draft-body]:focus-within`, which flips before `--kb-inset` starts to
grow. Now the clearance is `max(4px, max(safe-bottom, 8px) - --kb-inset)`, so
it shrinks continuously as the App column's `--kb-inset` padding grows, and
Hide keyboard renders from `useKeyboardOpen()`. The Mobile shell fixture checks
that focus alone does not move the bar and that a keyboard inset lifts it; it
does not reproduce iOS keyboard animation timing (physical check pending).

### 2026-10-11 Prompt drafts must survive a session switch and a reload

Field report: a prompt being written lost data after a mouse click on another
session. The click moved the caret out of the composer and opened a session
with an empty draft, the update gate read that as idle and reloaded for a
deployed build, and the reloaded page dropped the pasted image: its first
read of the attachment bytes ran before the account was bound, failed, and
was treated as "the bytes are gone". Reproduced on the production Desktop
shell; the storage contract is in `docs/offline-first-sync.md`.

Editor-facing rules that follow from it:

- The controller stores the text on every change, directly, on every surface.
  It used to skip the store while a pasted image was encoding, and on touch it
  stored from a React effect; both leave a window in which a session switch
  unmounts the composer with unsaved typing. Do not gate text persistence on
  attachment state or on a render.
- A replaced composer's refs are a snapshot of the past. Its late results go
  through the draft store (`composer/draftHandOff.ts`), and its send
  acknowledgement clears the stored draft only while that is still exactly
  what was sent.
- `PlatformComposerEditor` still seeds CM6 once and never feeds live text back
  into a living view. The one addition: when the CM6 lifetime key changes
  (Vim turned on for the first time: placeholder, then the real editor), the
  new document starts from the latest text instead of the mount-time seed.
  The seed changes only in the same render as the remount, so the living-view
  rule and IME are untouched.
- `@uiw/react-codemirror` discards its view when React disconnects layout
  effects without unmounting (a Suspense boundary above the editor hides its
  content because a sibling suspended) and rebuilds it from `value` when the
  boundary shows again. With the frozen seed that reverted the document to
  the text the editor opened with, and the next keystroke stored it
  (reproduced in Chrome). `PlatformComposerEditor` now adopts the latest text
  as the seed in its own layout-effect cleanup, which runs in the same
  disconnect, so the rebuilt view starts from what was typed. The caret
  returns to the document start; the editor had lost focus by being hidden.
  This covers every consumer of the gateway: prompt, Queue/Draft row edits,
  fullscreen and Draft documents.

No extension, IME, caret, paste or keyboard path changed. Verified with the
Web gate and on the Desktop shell in Chrome; not run on iOS.

122. **A paged-in old prompt is not a new send.** Field report: on Desktop,
    scrolling up through a long tool-heavy turn snapped the transcript back to
    the latest row. Following releases deep history to a short tail; that tail
    can hold tool rows and no human prompt. The pin-on-new-prompt check
    compared incoming prompt seqs with the previous *prompt* keys, so with
    none the next older page's prompt looked newer than seq 0 and forced
    Following (`scrollTop = 0`) mid-read. Compare against the newest seq of
    every row already presented (`newestTranscriptSeq`): history pages are
    always older, a real echo is always newer. Reproduced and verified in
    Chrome with a replayed real session and live streaming; the optimistic
    local-send pin is unchanged.

123. **Desktop Prompt rails and the row editor share one geometry.** Field
    report: the Plan dock still rendered the Mobile rounded card with a 4px
    bar under the borderless Queue/Drafts rails, and the Queue/Draft row
    editor's icons kept their size when the global font changed. The row
    editor reused the touch bar: fixed 40px IconButtons with keycaps stacked
    under them. Desktop Plan is now the Calls/Queue disclosure rail (scaled
    22px chevron + 0.375rem gap = Queue's 28px column, caption label, N/M,
    hairline progress), and the row editor uses `DesktopRowEditToolbar`,
    built on the prompt toolbar's `desktopToolbarActionSx` (all rem, keycap
    inline, Save as the one contained action). Rail headers, chevron columns,
    Sessions grips and small Desktop spinners use `desktopSize`. Mobile is
    unchanged. Verified at 50-150% font scale in fine-pointer Chromium, both
    themes, and with `just desktop-browser-gate`.

### 2026-10-17 Settings before the first worker starts

2026-10-20: account metadata in Session Settings follows the immutable session
binding. Named subscriptions render their own sign-in management and reported
quota, never the Service credential editor or Provider-wide quota. The session's
exhausted-quota notice uses that same binding and never refreshes another account.
This changes settings data/presentation only, with no editor, IME, caret or
gesture changes.

New sessions are workerless. Never hide the session settings entry point just
because no ACP options have arrived. Mobile settings and Desktop Run
configuration accept the Controller's signed preview; preferences are saved
without waking the session. Empty and cleared sleeping conversations retain
their welcome/settings surface, and the prompt keeps its ordinary placeholder.
The empty-state settings event carries the session id so a split pane cannot
open another pane's modal. No editor extension, caret, IME, paste or keyboard
focus-transfer path changed. Browser fixtures cover both themes and settings
interactions; they do not establish physical iPhone IME or swipe acceptance.

### 2026-10-18 Draft keyboard opening and viewport changes

Reference checked against the official Desktop release manifest on 2026-10-18:
Obsidian 1.14.4, `obsidian-1.14.4.asar.gz`, SHA-256 (base64)
`0e1CjDY5aHdPDzkG5n2KU6BY7OC2zdkksHhll3sq2iE=`. This is inspection of the
distributed JavaScript/CSS, not access to Obsidian's private source repository
or proof of the shipped iOS native implementation. Sources:
[release manifest](https://github.com/obsidianmd/obsidian-releases/blob/master/desktop-releases.json),
[release](https://github.com/obsidianmd/obsidian-releases/releases/tag/v1.14.4).

The shared bundle's mobile toolbar retains a keyboard-toggle element, avoids
rebuilding commands when their configured IDs are unchanged, prevents mouse
focus theft, and animates its position from native `keyboardWillShow` /
`keyboardWillHide` geometry. Its editor uses nearest-selection scrolling.
Cowboy borrows those interaction principles, without importing proprietary
code or assuming PWA visualViewport events provide native animation timing:

- Draft's Edit/Hide keyboard slot remains mounted and keeps its width, so the
  formatting strip and its horizontal scroll do not jump when the keyboard
  arrives. Edit resumes the existing caret rather than focusing the end.
  Keyboard state lives in this small control rather than re-rendering the
  entire document. Focus alone still does not lift the bar.
- Observe the actual writing canvas. After a height reduction or width change,
  coalesce a selection reveal into one animation frame, only for the focused
  editor and outside composition (including the candidate-commit hold).
  Height expansion does not pull the document back to the caret. The native
  textarea's reveal method remains a no-op: UIKit owns its scrolling. No
  editor remount, focus retry, selection write, or new CM6 extension is used.
- Desktop Readable width preserves pointer focus, so rewrapping keeps the
  current writing position visible. The fallback Attach control also preserves
  selection before opening the file picker, matching formatting controls.

Browser acceptance exercises stable toolbar identity, width and scroll across
synthetic keyboard opening/closing, resumed focus, and long-Markdown caret
visibility after the canvas shrinks. Physical iOS keyboard animation, native
Pinyin/WeType, caret, long-press paste, image and expand/collapse acceptance
remain separate device checks. This does not resolve pitfall #69. Native
keyboard curves are deliberately not copied onto PWA layout: that would add
a second animation after the browser has already moved the viewport.

Follow-up: touch Draft titles advertise the system keyboard's `next` action.
An unmodified Return enters the existing body at its start, in that same user
gesture; composition, the candidate-commit hold, modified Enter, and Desktop
title navigation retain their existing ownership. The touch formatting strip
now hints only the edges with hidden commands. Its independent scroll/content
ResizeObserver handles rotation, font changes and configured command counts;
passive scroll updates coalesce to one frame without rendering the editor.
The capsule shadow stays outside the mask. Browser checks cover both scroll
ends, an all-visible strip, title Next, and candidate-confirmation ownership;
these do not establish physical iOS keyboard acceptance.

Trash is read-only on touch and on the Desktop fallback toolbar too: disable
document formatting, attachment insertion and attachment removal until Restore.
Keep the source-view toggle available because it does not edit the document.
Previously the disabled editor could still receive imperative formatting calls
from enabled buttons, producing changes the server would refuse. Browser checks
exercise Trash and Restore with an attachment and verify content is unchanged
by disabled formatting. No deletion, persistence or sync protocol changes.

### 2026-10-18 Touch Draft title belongs to the scrolling document

Physical iPhone report: the keyboard moved the document body while the title
stayed pinned below the top controls. The title and Synced status were siblings
of a fill-height editor, whose textarea/CM6 scroller owned all vertical motion.
The same report showed a disproportionately small title at a reduced font size.

Rechecked the official release manifest and the hash-verified 1.14.4 archive
listed above. Obsidian prepends `inlineTitleEl` to its editing `cm-sizer`, which
is inside the document scroller. Its title is part of the document, separate
from the mobile navigation chrome. Cowboy now uses that document model on touch:

- Title, status, body and attachment chips share one scrollport; the
  top controls and formatting capsule stay outside it. Keyboard reveal can move
  the title off screen together with the body. Growing the viewport does not
  programmatically reset the reading position.
  Save-error/conflict notices and Restore remain outside the scrollport so a
  document read at its bottom cannot hide the recovery action.
  An exclusive iOS 26.5 Simulator WebKit check found native text painting over
  the sibling format capsule despite correct DOM bounds. Give the document
  scrollport `position: relative; z-index: 0` and its sibling format bar
  `position: relative; z-index: 1`. This restored the capsule in Simulator
  screenshots after a native vertical gesture, without transforms, containment,
  focus writes or editor changes. The retained Debug shell is not evidence of a
  current native-binary release or physical-keyboard animation acceptance.
- Draft opts out of the chat input's bounded fill-height layout. Its existing
  native textarea fitter grows plain prose; rich Markdown can measure its
  visible viewport against the external scrolling ancestor. Non-shrinking auto
  flex bases preserve the measured textarea height instead of silently clipping
  it back to the available viewport. No CM6 extension, marked-text handling,
  caret paint, focus retry or native input replacement is added.
- The common scrollport is outside both editor engines, rather than adding an
  editable title widget inside CM6. This preserves the native plain-text path
  required for reliable iOS long-press selection in blank writing space. The
  nested rich-editor scrollport is disabled only on this touch Draft surface;
  bounded chat/row editors and Desktop retain their own scroll owners (#71).
- Title size is `1.75rem`: the root already incorporates the user's font scale.
  Multiplying by `--cowboy-font-scale` again made a 50% title smaller than its
  body. Apply the title typography to the actual input as well.

Browser checks cover long plain prose without a nested textarea scroll,
proportional title/body movement, a stationary format bar, rich-editor keyboard
reveal against the common viewport, and 50–150% title/body font ratios. Native
Pinyin/WeType, the painted iPhone caret, long-press menu, image Return and real
keyboard animation remain device acceptance boundaries; #69 is still open.

### 2026-10-18 Native keyboard focus reveal can pan the locked root

The top Draft navigation sometimes moved above the screen while the keyboard
opened. It is outside the document scrollport, so document scrolling is not
the cause. An isolated iOS 26.5 Simulator WKWebView reproduced the extra root
focus reveal: `scrollY` and `visualViewport.offsetTop` became 335 while the
WebView shrank from 874 to 539; the header moved from y=70 to y=-265. After the
inner document revealed the caret, the root returned to zero. This depends on
the focused selection and opening path: direct DOM focus reproduced it, while
`focus({preventScroll:true})` did not in the same trial. A physical tap still
needs normal UIKit cursor placement, so intercepting touch focus is not a fix.

The existing JavaScript pin deferred correction to rAF. In an 81-frame trial
it captured two shifted frames. Synchronous JS correction removed those frames
but could leave the format bar unpainted after repeated keyboard cycles, so it
was rejected. Pre-focusing on touch with preventScroll removed the root pan
but a real physical tap in Simulator left the caret at the old position; also
rejected. `overflow:clip` on html/body still allowed the 335px native reveal.
Do not retry these as fixes or claim the geometry-only samples prove paint or
caret placement. No fixed body, transforms, selection writes or prevented taps.

The native owner now clamps only the main WKWebView scroll view's contentOffset
setters to its adjusted-inset rest position. Child scroll views remain ordinary
UIScrollViews, and zoomed root views are excluded. The existing JavaScript pin
remains a fallback for older installed shells. This corrects root motion before
it reaches the compositor instead of interfering with text focus or selection.
The native conformance app checks both root offset setters and child scrolling.
The final 2026-10-18 iOS 26.5 run passed all 16 checks with the real system
keyboard: viewport 852→517, all 15 JavaScript frame samples at zero root/visual
offset, 38 native root samples at zero drift, and the logical selection kept.
It waits for the actual viewport shrink, then samples its settling period;
an initial 1.2s deadline missed first-use keyboard loading under host load.
This is native bridge/keyboard geometry acceptance, not a physical IME test.

The native integrated Draft fixture must mount `useKeyboardInset`, which the
real app mounts in main.tsx, and match the root's locked flow and safe-area
clearance. Without that hook it cannot validate the production root guard.
The retained Debug shell proves the diagnosis and rejected Web-only trials;
it is not evidence of the new native fix shipping or physical IME acceptance.
The browser/PWA inset calculation and its cover-sheet viewport ownership are
unchanged. Physical third-party keyboard and image Return (#69) remain separate.

### 2026-10-18 Draft floating navigation and keyboard reveal scheduling

The navigation capsules looked floating but occupied a full flex row outside
`data-draft-document-scroll`. The scrollport clipped the title and prose across
the whole row, including the transparent gap between the buttons. Touch Draft
now overlays the controls on the document; only buttons receive pointer input.
Initial document padding keeps the title below the controls at rest, and scroll
padding supports native focus reveal. Restore/error notices retain their own
clearance. Desktop and the bottom formatting scroll boundary are unchanged.

The viewport observer also added rAF before CM6's already deferred scroll
measurement. An isolated iOS 26.5 WKWebView using the shipped 0.1.35 native
bridge and the actual Draft fixture showed a 69ms gap from viewport shrink to
caret reveal on a physical Simulator tap (root offset remained zero). Remove
that extra scheduling hop: the observer dispatches the existing editor effect,
which still owns measurement and nearest-selection scrolling. No synchronous
layout writes, focus/selection changes or IME handling were added. A follow-up
tap retained scale 1, root offset 0 and all 15 rendered lines, but still measured
64ms from viewport shrink to scrolling; this is not evidence that physical
flashing is resolved. Third-party keyboard and physical iPhone acceptance remain
separate. Diagnostic fixtures must copy the production viewport metadata,
including maximum-scale/user-scalable, or a small-font tap introduces an
unrelated automatic zoom (observed scale 1.6 for 10px text).

### 2026-10-18 Explicit current-turn delivery

Add to turn uses the existing draft controller and durable outbox. Persist its
identity and payload before transport. As of 2026-10-19, clear only the matching
editor revision after local durable admission; the Current turn Queue row owns
the payload and pending/unknown receipt, so late native acknowledgement cannot
clear a newer draft. A restored outbox and explicit Retry only observe
that receipt, never POST an old current-turn message into a later turn. The
busy Send opens the delivery picker, including confirmation-gated interruption.

Desktop and touch use the shared send action. The picker deliberately yields the
software keyboard; cancellation restores the saved logical selection in the
user gesture. While open, visual-viewport resize/scroll repositions the popup
against the send anchor without changing focus; iOS keyboard dismissal need not
emit a window resize. MUI MenuItem's own Enter handling must also be suppressed during
IME composition, otherwise ignoring the custom command still activates a row.
Held Return never selects or confirms. Interrupt requires fresh Mod+Enter or an
explicit pointer confirmation. Touch retains stationary-tap/click suppression.
No editor extension, native input, selection, IME or caret logic changes. The
physical image-adjacent caret issue #69 remains open; browser coverage is not
physical iOS acceptance.

The 2026-10-19 mobile Send polish uses one unfilled icon button. Latest user
feedback removes both the persistent circular background and all dropdown
decorations. Retain the plane and global font
scaling: use rem for the button, spacing, glyphs and spinner, with
a 40px minimum touch target. Button-scoped SvgIcon selectors must override the
global IconButton descendant rule. Width and height
remain equal, with the same minimum touch size and no state-dependent resizing.
The final `SendDeliveryIcon` refines MUI Send's filled 24×24 silhouette with
softened wing tips and a clean negative-space fold. Idle and busy use the exact
same glyph, inheriting currentColor and the same rem size. Busy still opens the
delivery picker through its existing action and accessible menu semantics;
no extra glyph or layout slot may shift the plane or adjacent controls.
Retain the unfilled button and minimum touch target.
Queue first also lives in the delivery picker, rather than a permanent toolbar
slot. A nonempty queue opens this picker even while idle, so reordering remains
reachable without disturbing direct Send for an idle, empty queue. It uses the
existing durable front submission, retains Pause and checks captured editor
ownership before submission. Desktop retains its explicit Queue-first shortcut.
The compact delivery menu has icons, no title/dividers and no selected state
or checkmark. Send & pause confirms the queue hold before enqueueing. Interrupt
& send, its confirmation/shortcut and queued-row Force push are removed;
independent Stop and historical receipt recovery remain. Popover retains the
last visible anchor rectangle when keyboard dismissal or a busy/idle render
replaces the button; it must not fall back to document.body. Loading, unsupported or
expired Steer is disabled, unselected and names its reason; native capability
admission must never be bypassed to make a row look interactive.
This is toolbar presentation only:
the existing stationary-tap handling, picker focus and keyboard lifecycle stay
with their current owners. It is not a change to Obsidian-derived editor or
caret behavior and does not resolve physical iPhone issue #69.

### 2026-10-27 Vim keys for Desktop menus and completion

Desktop menus, listboxes and the delivery picker follow the Vim list grammar
(`desktop/commands/menuNavigation.ts`): `j/k`, `gg/G`, `l`, `h`. The central
dispatcher re-dispatches them as the native Arrow/Home/End/Enter/Escape keys
MUI already handles, resolved from physical codes so a CJK input source on
menu chrome still moves. A text field inside a popup keeps its own keys.
Rows moved by a captured key show the cursor through native `:focus-visible`
(fine pointers only); the Desktop delivery picker always paints its focused
row.

In the Composer, `Ctrl-n` / `Ctrl-p` walk a visible completion list, as in Vim
Insert completion. Without a visible list the chord falls through to the
editor (macOS next/previous line). This is a keymap entry above
`completionKeymap` only: no extension, IME, caret, selection or paste behaviour
changes, and it does not touch physical iPhone issue #69.

### 2026-10-31 Predicted next prompt (ghost text and chip)

Agents may publish a predicted next prompt
(`session_info_update._meta.promptSuggestions`; `promptSuggestions.ts`).
Desktop draws it as CM6 ghost text in an empty document
(`composer/promptSuggestionExtension.ts`): one `StateField`, a widget
decoration at offset 0 and a class that hides `.cm-placeholder` while the ghost
shows. The suggestion reaches the editor as a `StateEffect`, never as a new
`placeholder` prop, because a placeholder change rebuilds the extension memo
and reconfigures CM6 (Vim and IME must never span a reconfigure). The effect
is skipped while `view.composing`; a composing document is not empty anyway.
`Tab` takes it only after a visible completion declined the key and only in an
empty document; any other edit ends it. Nothing sends.

Mobile does not touch either editor: the compact native textarea keeps its
placeholder, and a small chip above it (shown only while the composer is empty
and idle) inserts the text through the handle's `insertText`, which commits any
marked text first. The chip's mouse-down default is prevented so a focused
textarea stays the first responder. No extension, caret, selection, paste or
IME behaviour changes, and it does not touch physical iPhone issue #69. Like
any composer-adjacent change, physical iOS acceptance of the chip is still
outstanding until checked on a device.

### 2026-11-24 Filtered CM6 defaultKeymap chords (`composer/composerKeymap.ts`)

`ComposerEditor` previously spread `@codemirror/commands`'s raw `defaultKeymap`,
which binds `Mod-Enter` (`insertBlankLine`), `Mod-i` (`selectParentSyntax`),
and `Shift-Mod-k` (`deleteLine`). On surfaces where Cowboy did not intercept a
chord directly (such as Draft documents or row editors), those chords fell
through to unexpected blank lines, syntax selection, or deleting the current
line. `composerDefaultKeymap` filters out those three chords only; all other
CM6 navigation, selection, history, IME, caret, and live-preview extensions are
unchanged, and this does not affect physical iPhone issue #69.

### 2026-11-27 Desktop Vim Insert escape (`jj`) under CJK IME (`desktop/vim/imeInsertEscape.ts`)

Under macOS CJK input methods (WeType, Pinyin), pressing physical `j` twice in
Insert mode starts a native composition (`j` → `j'j`) before JS `keydown` can
prevent it, so `@replit/codemirror-vim` never receives the letters. Desktop-only
`ImeInsertEscapeTracker` (shared by `imeAutoInsertVim.ts` for CodeMirror and
`inputVim.ts` for native inputs) tracks physical letter keys and normalized
composition text (`j'j` → `jj`) from the start of a fresh composition. Any
non-prefix key (`ji`, `w…`, Backspace, candidate pick) or pause past
`timeoutlen` disqualifies the composition so ordinary Chinese pinyin stays
intact. When a configured `inoremap <seq> <Esc>` completes, CodeMirror blurs
`contentDOM` into its non-editable Vim Normal sink (`inputVim` sets `readOnly`
and bounces focus), waits for `compositionend` and CM6's DOM flush, restores
the exact pre-composition slice `[from, doc.length - tailLen]`, exits Insert
via `<Esc>`, and clears `nativeCompositionEndedAt` so the next Normal key works
immediately. The abort moves focus before publishing Normal; if the IME omitted
or delayed compositionend and CM6 still reports composition, send a compositionend
notification to CM6 after the explicit blur, then restore the slice and clear the
stale editable Selection synchronously. If a candidate-window blur left BODY
focused, restore the sink only while that editor's region still owns focus.
Do not detach the editor or toggle `contenteditable`. Mobile/iOS touch editors do not load this module, and physical
iPhone issue #69 is untouched; macOS WeType/Pinyin live spot-check still
depends on the host OS IME beyond CDP `Input.imeSetComposition`.
Keep `physicalKeys` (`keydown`) and `compositionText` (`compositionupdate`) on
separate channels, never trigger escape before `compositionstart`, ignore
`event.repeat`, pass live DOM `composing` (not CM6's post-end `view.composing`
hold), and clear `codemirror-vim`'s `keyBuffer` across compositions: under
macOS WebKit/IMK delivery `compositionstart` + `compositionupdate("j")` can
precede `keydown(KeyJ, 229)` for the same first keypress, which previously
double-counted a single lowercase `j` as `jj` and immediately exited Insert.

### Desktop intermittent cursor missing — diagnostic (2026-12-10)

Report: an empty Prompt in the focused work pane on macOS occasionally has
neither a native caret nor a Vim block. The exact WKWebView failure is not yet
reproduced. On the dedicated Workshop Chrome 151 fixture, trusted `i/a/Esc`,
IME composition/commit, clear (the send-settlement path), leader dismissal
and pane return preserved the expected owner. Empty Normal had sink focus,
no `cm-focused` or `cm-vim-native-caret`, and a visible 11.5×22 CSS-pixel
Vim piece. Empty Insert had content focus, both root classes, hidden Vim
layer, and a collapsed native Selection in content. Its Range had **no
client rect** on the BR-only line even though the DOM anchor was valid.
Nonempty Insert had a zero-width, 22px-high Range. Accordingly a literal
nonzero Range width, or a missing empty-line Range rect, is not proof that
the native caret vanished.

No speculative cursor repair: retain one owner, no `drawSelection()`, no
native caret/Selection writes, no focus retries. The Desktop CM6 monitor
checks only after a transition + next frame + 300ms, ignoring background
windows, exclusive layers, native marked text and intentional selections.
WebKitGTK 2.54.2 in an isolated MiniBrowser/Xvfb session with real X keys
also preserved Normal/Insert ownership. Its first typed character left a
collapsed Selection at the line DIV offset 1 with a zero Range rect, yet
the screenshot visibly showed the native caret after the character. A
subsequent append had a text-node anchor and a 22px-high Range. For an
element-boundary native caret (including BR-only lines) the monitor checks
the exact CM position/geometry rather than treating a zero Range rect as
missing. It emits at most one
`richtext.anomaly.cursor_missing` incident per page per minute, using only
closed mode/owner/class/empty/transition/time fields, no text or identifiers.
Live Vim mode is read independently of the published sink mode. A Normal
sink with the native-caret class indicates a stale owner; a sink without
that class but no piece indicates a measurement problem; a focused region
container instead of an editor indicates failed handoff. Geometry cannot
identify a native WKWebView caret that failed to repaint despite a valid
Selection. Transition labels describe the observed handoff (clear is the
send-settlement path; a new same-session editor lifetime is a host swap).
No Mobile caret changes; #69 remains open.

### Desktop mid-composition stray `i` (2026-12-11)

A real Composer/CM6/Vim browser replay with an inline image and
`inoremap jj <Esc>` reproduced a stranded romanization letter in the middle
of an existing document. After an ordinary `ji` candidate committed
correctly, the final marked fragment `i` arrived on an editable
`KeyI`/229 (Process) stroke. The candidate-window blur left BODY focused;
`compositionend` arrived before the final native `beforeinput(insertText)`
commit. `settleFocusExit` treated BODY as an outside exit as soon as both
composition flags cleared. The implicit Vim Escape moved the logical
caret onto the marked `i`. Returning native focus was redirected to the
Normal sink, which canceled the final commit. The next already-targeted
editable KeyI was interpreted as Normal `i`; the next Chinese candidate
landed before the abandoned mark. The failing Chromium replay's document
ended with `前缀机机i后缀` instead of `前缀机试机后缀`. The letter was
native preedit, not text inserted by the programmatic Vim `i` command or
the explicit `jj` slice-restoration path.

**Fix:** `desktop/vim/vimFocusExit.ts` makes the exit decision per editor.
Capture a native-owned blur at the event boundary; hold known focus exits
through the existing 50 ms IME commit fence. BODY with no new focus
destination is not an exit even after that fence expires: wait for actual
focusin or destruction, not a timeout that guesses Normal. A returning
editable keeps its native selection (no caret repair or refocus in the
handoff). A real destination still gets the previous policy: preserve mode
for a workspace-region hop, normalize for a true exit, never steal focus.
Explicit IME `jj` abort clears the fence and retains its slice-restoration
and sink handoff. Ordinary Latin `i` is not filtered; no composition
text is rewritten to hide symptoms.

The deterministic regression replays both blur/end orders, actual DOM
mutations via CM6's input observer, a late candidate commit, resumed
Pinyin, a real outside destination and explicit `jj`/literal `i` input.
The unit focus tests additionally guard the native selection, imperative
Insert, workspace preservation and delayed concrete destination. Browser
event replays demonstrate this application fault; they are not a capture
of the owner's physical macOS input method. Do not claim physical OS IME
acceptance from Chromium or Firefox. The fix is contained in the
Desktop-only Vim runtime; no Mobile/touch extensions, contenteditable
attributes, Obsidian-derived editing, or #69 caret paths changed.

### Desktop cold Vim startup (2026-12-12)

The first Prompt started the Vim import only after constructing a disabled
CM6 view. The Desktop workspace now starts the shared import while sessions
restore when Vim is enabled. The isolated 250-session fixture went from three
CM6 views to two on cold startup, with zero discarded disabled views in three
runs. A slow chunk can still lose the race. Keep the existing disabled fallback
and initial interactive EditorState boundary so Vim never attaches during
native composition. The diagnostic Desktop profile counts cold views before
typing. This change leaves touch editors and the physical iPhone issue alone.

### 2026-12-13 Bounded `mdlive` foreground parse & quiet-period cursor telemetry

Post-`3b72e041e` field telemetry on macOS Desktop WebKit still showed elevated
`prompt_long_input` (high `input_delay`) and IME typing frame gaps. Source audit
identified two composer-adjacent synchronous costs:
1. `mdlive/inline-preview.ts` called `ensureSyntaxTree(state, doc.length, 200)`
   on interactive doc/selection/composition-resume updates and rebuilt the
   whole-document `DecorationSet` even on same-line horizontal cursor moves on
   plain text. Capped the foreground parse budget to `8ms` (`tree-progress.ts`
   idle ticks to `12ms`) and added an unchanged `doc`+`tree`+active-line-key
   skip while keeping composition mapping, active-link / mid-typing emphasis
   reveal, and non-viewport scroll stability intact.
2. `composer/cursorMissingTelemetry.ts` scheduled a 300ms timer after every
   `compositionend`, running `getComputedStyle` and `Range.getBoundingClientRect`
   on every ~1s Chinese IME phrase commit and even while anomaly rate-limiting
   was already active. Deferred `compositionend`-originated inspections behind a
   1200ms typing-quiet period (reset by `beforeinput`/`compositionstart`) and
   short-circuited geometry reads when the anomaly rate limiter cannot admit.
   No selection, focus, caret ownership, or iOS #69 behavior changed.

### Desktop Vim Normal block on an empty Prompt (2026-12-19)

After deleting the last newline and ending composition, Vela's empty
Prompt had no visible Normal block. The trace did not record coordinates.
In the browser fixture, forcing coordsAtPos to return null during Escape
leaves the Vim layer without a piece. A stationary empty editor may have
no subsequent selection or geometry change to request a fresh measurement.

For Desktop Vim only, mark an empty document via editorAttributes. Normal
paints its single cell directly at the first line's inline origin using
an absolutely positioned pseudo-element. Suppress the measured layer in
that state, sharing solid and resting colors with ordinary Vim blocks.
Insert drops the cell synchronously. A nonempty document uses measured
glyphs as before. Keep telemetry and keyboard probes aware of both shapes.
No native Selection writes, extra focus calls or Mobile changes. Physical
macOS WebKit still needs confirmation.

### Empty-editor Insert caret & coordsAtPos(0) with promptSuggestion (2026-12-19)

When an empty Desktop Composer showed a predicted next prompt
(`promptSuggestionExtension`), `dynamicPlaceholder` still mounted CodeMirror's
built-in `Placeholder` widget (`side: 1` at offset 0) and
`promptSuggestionExtension` hid it via CSS (`&.cm-has-prompt-suggestion
.cm-placeholder { display: none }`). That left a `display: none` uneditable
`<span class="cm-placeholder" contenteditable="false">` ahead of
`<span class="cm-prompt-suggestion">` inside `.cm-line`:

1. CodeMirror's `LineTile.resolveInline(0, 1)` selected the hidden
   `Placeholder` widget first, so `view.coordsAtPos(0)` / `coordsAtPos(0, 1)`
   returned `null` (firing `richtext.anomaly.cursor_missing` in Insert mode and
   breaking any coordinate-based cursor/overlay measurement at offset 0).
2. In WebKit (macOS Safari/WKWebView and WebKitGTK), placing the collapsed
   native Selection at `(.cm-line, 1)` directly before a `display: none`
   `contenteditable="false"` sibling caused WebKit to paint no native Insert
   caret at all (both with Vim Insert and with Vim off).

Fix: `dynamicPlaceholder.ts` now owns its own `EmptyPlaceholderWidget` (matching
CM6's `Placeholder` DOM, `aria-placeholder`, and `coordsAt`) and returns
`Decoration.none` whenever `promptSuggestionVisible(state)` is true instead of
hiding `.cm-placeholder` with CSS `display: none`. `SuggestionWidget` shares the
same `inlineHintCoordsAt` measurement for wrapped lines. At most one visible
`side: 1` widget now exists at offset 0. No extra `StateEffect.reconfigure`, no
native Selection writes, and no Mobile/iOS #69 behavior change. Verified in
Chromium, Firefox, and WebKitGTK (screenshots confirm painted green Insert caret
and Normal block across mount, live arrival, live clear, and Vim-off); physical
macOS WebKit acceptance still pending user refresh.

### Desktop Prompt blank after Send: no placeholder and no Vim block (2026-12-20)

On macOS, sending from Vim Normal left the empty Prompt fully blank. The UI
log shows the send's programmatic clear, sink ownership and no
`cursor_missing` incident: placeholder and anchored block both had geometry
and style, yet neither was painted. Their only common ancestor below the
scroller is `.cm-content`, and `clear()` was the only writer of its opacity:
one frame at `0.999`, then back. That nudge is from the iOS PWA
(`a18e4209d`), where WebKit kept the sent text on screen.

Fix: `clear()` nudges touch editors only. Desktop content never enters or
leaves a transient layer. Mobile behavior and #69 are unchanged. WebKitGTK
paints correctly with and without the nudge, also with forced compositing, so
the macOS paint failure is inferred, not reproduced; confirm on a physical
Mac. Computed style and WebDriver screenshots cannot show this class of bug:
read the display's framebuffer.
