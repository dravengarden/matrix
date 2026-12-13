# mdlive — upstream sync procedure

This package is a **vendored fork** of an MIT engine. Syncing upstream bug fixes
must be a recorded, repeatable procedure — not archaeology. Read this before
touching any vendored file.

## Provenance

- Upstream: **[`github.com/kenforthewin/atomic-editor`](https://github.com/kenforthewin/atomic-editor)** (MIT).
- Baseline commit (this vendoring): **`eba2066`** — 2026-06-06, npm `v0.4.3`.
- Every vendored file carries the banner
  `// vendored from kenforthewin/atomic-editor@eba2066, MIT — see ./SYNC.md`.
- `LICENSE` here is upstream's MIT, verbatim (notice retention is required).

## Vendored files (upstream `src/…` → here `web/src/mdlive/…`)

| Upstream path | Here | Note |
|---|---|---|
| `src/inline-preview.ts` | `inline-preview.ts` | the core live-preview decorations |
| `src/tree-progress.ts` | `tree-progress.ts` | inline-preview's only sibling dep (bg-parse progress) |
| `src/atomic-theme.ts` | `atomic-theme.ts` | `atomicEditorTheme` + `atomicMarkdownSyntax` |
| `src/edit-helpers.ts` | `edit-helpers.ts` | `extendEmphasisPair` / `autoCloseCodeFence` |
| `src/styles/inline-preview.css` | `styles/inline-preview.css` | hide/reveal + layout CSS (kept verbatim; dead table/wiki rules are harmless) |

`index.ts` is cowboy-authored (not upstream — upstream ships a React wrapper we
don't use); it is the only public entry point.

## Excluded files (and why)

| Upstream file | Why excluded (v1) |
|---|---|
| `src/table-widget.ts` | **The ONLY contenteditable surface — the entire IME risk lives here.** A chat composer doesn't need tables. Excluding it keeps mdlive a pure CM6 text layer. |
| `src/wiki-links.ts` | Obsidian `[[…]]` — not needed for chat. |
| `src/image-blocks.ts` | Inline image widgets — deferred to v2. |
| `src/AtomicCodeMirrorEditor.tsx` | React wrapper; cowboy mounts CM6 via `@uiw/react-codemirror`. |
| `src/code-languages.ts` | Per-fence grammar catalog; cowboy passes `codeLanguages: []` (no embedded-code highlighting in v1). |

`inline-preview.ts` references tables/images only in **comments** (around
lines `:547` / `:571` of the baseline), never as imports — so excluding them
needs no code edit.

## Local modifications log

Keep edits minimal and `// LOCAL:`-tagged so the upstream diff stays small and
re-syncable. As of the `eba2066` vendoring, the local edits are:

1. **Per-file banner** (2 lines) at the top of each vendored file.
2. **`// @ts-nocheck` block** (3 lines, after the banner) on every vendored
   `*.ts`. Reason: cowboy's tsconfig is stricter than upstream's
   (`noUncheckedIndexedAccess`), which flags upstream's index access as ~16
   strict-null "errors" that are pure noise (runtime is unaffected). We do not
   re-typecheck third-party code we don't own. **Re-apply this on every sync.**
3. **Plain-bullet active-line reveal; tasks ALWAYS render the checkbox**
   (`inline-preview.ts`, the `ListMark` branch — task + plain-bullet paths — and
   the `TaskMarker` branch).
   - **Plain bullets** reveal on the active line like every other marker
     (HeaderMark, emphasis, quote, …): inactive → render the `•` widget; active →
     leave `- ` raw so backspacing edits the markdown. Gated on
     `!activeLines.has(line)` (the non-task `ListMark` else-branch). Upstream
     rendered the bullet unconditionally.
   - **Tasks ALWAYS render the `☐`/`☑` checkbox** (and the done-line strike),
     active line included, and ALWAYS hide the `- ` lead. This matches Obsidian,
     which keeps the rendered checkbox on the task line you're editing (its marker
     is an atomic widget) rather than flashing the raw `[ ]`. An earlier LOCAL
     version reveal-gated tasks too (active → bullet widget here + raw `[ ]` in the
     `TaskMarker` branch), which produced a `• [ ]` HALF-STATE on a backspaced task
     — reported against Obsidian's clean `☐`. So the task paths are now
     UNGATED (like upstream's unconditional pushes), while only the plain-bullet
     path keeps the `!activeLines` gate. On re-sync: keep the plain-bullet gate;
     leave the task checkbox + `- `-hide unconditional.
     NOTE: with no `atomicRanges` provided, backspacing THROUGH an empty task is
     stepwise (the `☐` persists until the `[ ]` itself is broken); a follow-up
     atomic-range + task-aware Backspace would make removal one-shot like Obsidian.

4. **Highlight node classes** (`inline-preview.ts`): `'HighlightMark'` added to
   `HIDEABLE_SYNTAX` and `Highlight: 'cm-atomic-highlight'` to
   `INLINE_MARK_CLASS`. cowboy adds a `==text==` highlight via a `@lezer/markdown`
   extension (`web/src/composerHighlight.ts`); these two entries let the generic
   mark hide/reveal + content-class machinery render it (marker hidden inactive /
   revealed active, content highlighted) with zero new logic. The colour is in
   cowboy's `cmTheme.ts` (`.cm-atomic-highlight`), not the vendored CSS. On
   re-sync, re-add both entries.

5. **Rendered-link handling** (`inline-preview.ts`): preserve both parts of the
   local link behavior:
   - bare/standalone autolinks (`URL` nodes whose URL is also the visible text)
     are never hidden, avoiding an empty rendered line or a link that only
     appears when its markers are active;
   - `InlinePreviewConfig.onLinkClick` is threaded through the widget/click
     handler. Cowboy supplies it from `composerExtensions.ts`, using Tauri opener
     in the native shell and `window.open` in a browser/PWA.

6. **Leave `cowboy-att:` Image nodes visible** (`inline-preview.ts`, the
   `Image` branch). Upstream hides inactive `![alt](url)` so `image-blocks`
   can paint the bitmap underneath. Cowboy does not vendor `image-blocks`;
   pasted chat images are `![name](cowboy-att:<id>)` widgets from
   `inlineImages.ts`. The hide replace and that widget share a range, and a
   parked MessagePreview is fully inactive — the hide won, the thumbnail
   vanished, and the tray had already filtered the same id. Skip the hide
   when the source contains `cowboy-att:`.

7. **Mouse-only preview freeze** (`inline-preview.ts`): the decoration freeze
   around pointer down/up is a desktop mouse affordance. Keep the LOCAL
   `shouldFreezePreviewPointer` gate imported from `../touchGestures`; touch and
   Pencil must remain entirely native so CM state updates cannot cancel iOS's
   long-press Paste/Select menu.

8. **No decoration rebuild during composition** (`inline-preview.ts`,
   `inlinePreviewPlugin.update`): while `view.composing`, map the existing
   decorations through the change and rebuild once composition ends. This is
   Obsidian's live-preview behavior; replacing decorations under marked text
   moves the IME anchor (PITFALLS #109). Re-apply on every sync.

9. **Tight-list Enter removed** (`inline-preview.ts`): upstream's
   `Prec.highest` `insertTightListItem` keymap and function are deleted.
   Cowboy binds Obsidian's list Enter in both live preview and Source mode
   (`web/src/composer/markdownEditing.ts`); upstream duplicated the marker when
   Enter was pressed at the start of an item. Do not re-add it on sync.
10. **The Vim command sink counts as editor focus** (`inline-preview.ts`,
    `editorOwnsCursor`): the three `view.hasFocus` tests that gate the
    active-line and active-link reveal also accept focus on the
    `[data-vim-command-sink]` element inside `view.dom`. Desktop Vim
    Normal/Visual keeps browser focus there, so upstream's test hid the
    markers of the cursor line and the block cursor sat on hidden characters
    (PITFALLS #0b). Re-apply on sync.
11. **Bounded foreground parse budget and redundant-rebuild skip**
    (`inline-preview.ts`, `tree-progress.ts`): cap `ensureSyntaxTree` in
    `buildInlineDecorations` to `8ms` (down from `200ms`) and `TICK_BUDGET_MS`
    in `tree-progress.ts` to `12ms` (down from `30ms`) so interactive typing
    and IME commits never stall a frame on long Markdown drafts while
    `treeProgressPlugin` completes the tree incrementally. Also skip
    `buildInlineDecorations` when `doc`, `syntaxTree`, and the active-line
    reveal key (`inlinePreviewStateKey`) are unchanged (e.g., horizontal caret
    moves on plain text or aborted compositions). Viewport-driven rebuilds
    remain off. Re-apply on sync.

`edit-helpers.ts` is kept verbatim but no longer wired: Cowboy uses
`web/src/composer/obsidianAutoPair.ts` instead of `extendEmphasisPair` and
`autoCloseCodeFence` (PITFALLS #109).

The CSS contents are unmodified.

## Sync workflow (run this to port an upstream fix)

```sh
# 1. Clone upstream and note the new tag/commit (e.g. v0.5.x → <new>).
git clone https://github.com/kenforthewin/atomic-editor
git -C atomic-editor log --oneline -5

# 2. Diff ONLY the vendored files between the baseline and the new commit:
git -C atomic-editor diff eba2066..<new> -- \
  src/inline-preview.ts src/tree-progress.ts src/atomic-theme.ts \
  src/edit-helpers.ts src/styles/inline-preview.css

# 3. Read the diff; apply the relevant fixes into web/src/mdlive/*, RE-APPLYING
#    every LOCAL edit in the ledger above where it overlaps.

# 4. Bump the baseline in this file + every per-file banner: eba2066 → <new>.

# 5. Re-run the VFC gates, VFC-0 (IME) FIRST, then VFC-1 / VFC-4 / VFC-6.
#    (Desktop: chrome-debug-bridge. Mobile: ios-sim MCP.)
```

If upstream adds a new sibling dep that `inline-preview.ts` imports, vendor it
too (and list it above); if it starts importing a previously-excluded file
(tables/images), that's a v2 decision — do NOT pull contenteditable in without
re-clearing VFC-0.


### Semantic colour themes (Cowboy)
- LOCAL: `atomic-theme.ts` and `styles/inline-preview.css` preserve the
  `--atomic-editor-*` interface; each colour fallback now aliases a
  `--cb-*` semantic token. Remove the upstream hard-coded light palette:
  the document owns both appearances. On re-sync, reapply this colour-only
  delta; retain all reveal, layout, caret and selection mechanics.
