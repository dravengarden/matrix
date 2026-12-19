// vendored from kenforthewin/atomic-editor@eba2066, MIT — see ./SYNC.md
// DO NOT EDIT by hand (except `// LOCAL:`-tagged lines logged in SYNC.md).
// @ts-nocheck — LOCAL: vendored third-party code, not re-typechecked under
// cowboy strict tsconfig (noUncheckedIndexedAccess flags upstream index access
// as noise; runtime is unaffected). Re-apply on every upstream sync. See SYNC.md.
import { ensureSyntaxTree, syntaxTree } from '@codemirror/language';
import type { SyntaxNode } from '@lezer/common';
import {
  StateEffect,
  StateField,
  type Extension,
  type Range,
  type Text,
} from '@codemirror/state';
import {
  Decoration,
  EditorView,
  ViewPlugin,
  WidgetType,
  type DecorationSet,
  type ViewUpdate,
} from '@codemirror/view';
import { treeGrowthEffect, treeProgressPlugin } from './tree-progress';
import { shouldFreezePreviewPointer } from '../touchGestures'; // LOCAL: native touch owns text interaction.

// Inline preview — the Obsidian "Live Preview" model.
//
// Goals:
//   1. No layout shifts between active/inactive state. The raw markdown
//      source is always the DOM text; we only apply line-level CSS
//      classes (setting font-size / weight unconditionally) and hide
//      syntax tokens on inactive lines via empty Decoration.replace.
//      Line heights are driven by CSS class, not by token visibility.
//
//   2. No reveal during mouse interaction. Clicking a heading places the
//      cursor on its line, which would normally "reveal" the `# ` prefix
//      — and that reveal shifts the heading text rightward under the
//      user's cursor, sometimes turning a click into a micro-drag.
//      Obsidian sidesteps this by delaying the reveal until the mouse
//      has been released for a moment; we do the same via a freeze flag.

export interface InlinePreviewConfig {
  /**
   * Called when the user plain-clicks a rendered link. Defaults to
   * `window.open(url, '_blank', 'noopener,noreferrer')`. Consumers in
   * platform-specific shells (Tauri, Electron, Capacitor) should pass
   * their own opener so links route through the host's external-URL
   * mechanism.
   */
  onLinkClick?: (url: string) => void;
}

function defaultOnLinkClick(url: string): void {
  try {
    window.open(url, '_blank', 'noopener,noreferrer');
  } catch {
    // window.open can throw in sandboxed iframes etc. — silent failure
    // is fine; the caller can supply an opener that handles this.
  }
}

const FREEZE_TAIL_MS = 100;

// ---- freeze plumbing -----------------------------------------------------

const setFrozen = StateEffect.define<boolean>();

const previewFrozenField = StateField.define<boolean>({
  create: () => false,
  update(prev, tr) {
    for (const effect of tr.effects) {
      if (effect.is(setFrozen)) return effect.value;
    }
    return prev;
  },
});

function linkIconHitTarget(event: MouseEvent, root?: HTMLElement): HTMLElement | null {
  const target = event.target;
  if (!(target instanceof Element)) return null;
  const linkEl = target.closest<HTMLElement>('.cm-atomic-link');
  if (!linkEl || (root && !root.contains(linkEl))) return null;

  // The icon is a `::after` pseudo-element, so it doesn't have its own
  // event target. Compute the same trailing hit-zone used by the click
  // opener and treat pointerdown in that zone as "on the icon", not
  // "inside editable link text".
  const rects = Array.from(linkEl.getClientRects());
  if (rects.length === 0) return null;
  const lastRect = rects[rects.length - 1];
  const emSize = parseFloat(window.getComputedStyle(linkEl).fontSize);
  const iconZone = emSize * 1.25;
  const onIcon =
    event.clientX >= lastRect.right - iconZone &&
    event.clientX <= lastRect.right &&
    event.clientY >= lastRect.top &&
    event.clientY <= lastRect.bottom;

  return onIcon ? linkEl : null;
}

// Tracks mouse state on the editor and drives the freeze flag. We listen
// on the content DOM for pointerdown and on the window for pointerup —
// users can release outside the editor after a drag, and we'd miss the
// up event if we listened on the content DOM only.
const freezeMousePlugin = ViewPlugin.fromClass(
  class {
    private down = false;
    private releaseTimer: number | null = null;
    private readonly onDown = (event: PointerEvent) => {
      // LOCAL: this freeze only prevents desktop mouse clicks from revealing
      // Markdown beneath the pointer. A CM dispatch during iOS touch down/up
      // cancels the native Paste/Select menu after its magnifier appears.
      if (!shouldFreezePreviewPointer(event.pointerType, event.button)) return;
      // Only freeze when the pointerdown lands inside the content. The
      // scrollbar (on the outer .cm-scroller) would otherwise engage the
      // freeze too — which keeps decorations stale for the whole drag
      // and the syntax only "pops in" on release. Gesture/wheel scroll
      // doesn't have this issue because it never fires a pointerdown on
      // the scrollbar chrome.
      const target = event.target;
      if (!(target instanceof Node) || !this.view.contentDOM.contains(target)) {
        return;
      }
      if (linkIconHitTarget(event, this.view.contentDOM)) {
        // Let the follow-up click open the link, but stop CM6 from
        // interpreting the icon press as a text-editing click. Without
        // this, pointerdown moves the selection into the Link node and
        // reveals `[label](url)` before the click handler opens it.
        event.preventDefault();
        event.stopImmediatePropagation();
        return;
      }
      this.down = true;
      if (this.releaseTimer != null) {
        window.clearTimeout(this.releaseTimer);
        this.releaseTimer = null;
      }
      if (!this.view.state.field(previewFrozenField)) {
        this.view.dispatch({ effects: setFrozen.of(true) });
      }
    };
    private readonly onUp = () => {
      if (!this.down) return;
      this.down = false;
      if (this.releaseTimer != null) window.clearTimeout(this.releaseTimer);
      this.releaseTimer = window.setTimeout(() => {
        this.releaseTimer = null;
        if (!this.view.state.field(previewFrozenField)) return;
        try {
          this.view.dispatch({ effects: setFrozen.of(false) });
        } catch {
          // view destroyed while timer was pending.
        }
      }, FREEZE_TAIL_MS);
    };

    constructor(readonly view: EditorView) {
      // Capture-phase listener on view.dom so we dispatch setFrozen(true)
      // BEFORE CM6's own pointerdown handler runs its selection logic.
      // Without capture, CM6's listener can win the order race and
      // rebuild decorations (revealing `# `/`**`) before we freeze.
      view.dom.addEventListener('pointerdown', this.onDown, true);
      window.addEventListener('pointerup', this.onUp);
      window.addEventListener('pointercancel', this.onUp);
    }

    update(_: ViewUpdate) {
      // No-op — we don't drive freeze off doc changes.
    }

    destroy() {
      this.view.dom.removeEventListener('pointerdown', this.onDown, true);
      window.removeEventListener('pointerup', this.onUp);
      window.removeEventListener('pointercancel', this.onUp);
      if (this.releaseTimer != null) window.clearTimeout(this.releaseTimer);
    }
  },
);

// ---- decoration building --------------------------------------------------

import {
  BULLET_WIDGET,
  editorOwnsCursor,
  HIDEABLE_SYNTAX,
  INLINE_MARK_CLASS,
  LINE_CLASS_BY_BLOCK,
  LINK_CHILD_SYNTAX,
  pushReplace,
  supplementMidTypingEmphasis,
  TaskCheckboxWidget,
} from './inlinePreviewWidgets';

// LOCAL: cap synchronous foreground parsing so interactive typing and IME
// commits cannot block a keystroke for 200ms on large Markdown drafts;
// `treeProgressPlugin` finishes incomplete trees incrementally in idle ticks.
export const INLINE_PREVIEW_FOREGROUND_PARSE_BUDGET_MS = 8;

const ACTIVE_LINE_DYNAMIC_MARK = /[*_~=[\]()]/;

export function inlinePreviewStateKey(view: EditorView): string {
  const focused = editorOwnsCursor(view);
  if (!focused) return 'blur';
  const { doc, selection } = view.state;
  const parts: string[] = [];
  for (const r of selection.ranges) {
    const firstLine = doc.lineAt(r.from);
    const lastLine = r.to === r.from ? firstLine : doc.lineAt(r.to);
    let dynamic = false;
    for (let n = firstLine.number; n <= lastLine.number; n++) {
      if (ACTIVE_LINE_DYNAMIC_MARK.test(doc.line(n).text)) {
        dynamic = true;
        break;
      }
    }
    parts.push(
      dynamic
        ? `${firstLine.number}-${lastLine.number}:${r.from}-${r.to}`
        : `${firstLine.number}-${lastLine.number}`,
    );
  }
  return `focus:${parts.join(',')}`;
}

function buildInlineDecorations(view: EditorView): DecorationSet {
  const { state } = view;
  const { doc } = state;
  const ranges: Range<Decoration>[] = [];
  const focused = editorOwnsCursor(view); // LOCAL

  const activeLines = new Set<number>();
  if (focused) {
    for (const r of state.selection.ranges) {
      const firstLine = doc.lineAt(r.from).number;
      const lastLine = doc.lineAt(r.to).number;
      for (let n = firstLine; n <= lastLine; n++) activeLines.add(n);
    }
  }

  // Decorate the whole parsed tree — not the current viewport — so
  // that scrolling never needs to rebuild the decoration set. Prior
  // design walked viewport-only and rebuilt on every scroll, which
  // on iOS caused scroll-up momentum halts whenever new decorations
  // were applied to lines at the top of the viewport (anchor
  // conflict with the scroll animation). Cost: a one-shot whole-doc
  // walk on every doc / selection / focus change instead of a
  // smaller walk on every scroll.
  //
  // `ensureSyntaxTree(..., doc.length, ...)` guarantees the tree
  // actually covers the whole doc before we walk it. Without this,
  // for moderately long atoms the incremental parser's initial
  // pass falls short of the end, we'd walk only a prefix, and
  // content past that point renders as raw `##`/`**` forever —
  // decorations don't rebuild on scroll anymore. Subsequent calls
  // are near-free because ensureSyntaxTree short-circuits once the
  // tree reaches the target.
  const tree = ensureSyntaxTree(state, state.doc.length, INLINE_PREVIEW_FOREGROUND_PARSE_BUDGET_MS) ?? syntaxTree(state);

  // `from` positions of Link nodes whose range overlaps a selection.
  // Link children (LinkMark/URL/LinkTitle) hide unless their parent
  // Link's `from` is in this set — i.e. the cursor has entered the
  // link specifically, not merely landed on the same line. Images
  // aren't included; they already have their own widget UX and the
  // line-based reveal is the right fit for `![alt](url)`.
  const activeLinkStarts = new Set<number>();

  // Single pre-order walk. A tree walk visits a parent before its
  // children, which lets us compute two pieces of look-ahead state on
  // the way in — right before the children that depend on them:
  //   - Fenced-code active expansion: clicking any line of a fence
  //     activates the whole block. FencedCode is entered before its
  //     CodeMark/CodeInfo children, so expanding activeLines here means
  //     those children hide/reveal consistently with the block.
  //   - activeLinkStarts: a Link is entered before its LinkMark/URL/
  //     LinkTitle children, so recording it here makes the link-scoped
  //     reveal rule ready when those children are processed.
  // (A previous version ran a separate pre-pass plus a taskMarkerByLine
  // map. Folding both into this one walk halves the per-rebuild tree
  // traversal — meaningful because this runs on every cursor move and
  // its cost scales with document size.)
  tree.iterate({
    enter: (node) => {
      if (node.name === 'FencedCode') {
        const firstLine = doc.lineAt(node.from).number;
        const lastLine = doc.lineAt(node.to).number;
        let anyActive = false;
        for (let n = firstLine; n <= lastLine; n++) {
          if (activeLines.has(n)) {
            anyActive = true;
            break;
          }
        }
        if (anyActive) {
          for (let n = firstLine; n <= lastLine; n++) activeLines.add(n);
        }
      }
      if (node.name === 'Link' && focused) {
        for (const range of state.selection.ranges) {
          // Inclusive overlap: cursor sitting exactly on either
          // boundary counts as inside, matching the UX where the
          // next keystroke affects the link.
          if (range.from <= node.to && range.to >= node.from) {
            activeLinkStarts.add(node.from);
            break;
          }
        }
      }
      const lineClass = LINE_CLASS_BY_BLOCK[node.name];
      if (lineClass) {
        const firstLine = doc.lineAt(node.from);
        const lastLine = doc.lineAt(node.to);
        for (let n = firstLine.number; n <= lastLine.number; n++) {
          const line = doc.line(n);
          ranges.push(Decoration.line({ class: lineClass }).range(line.from));
        }
      }

      const markClass = INLINE_MARK_CLASS[node.name];
      if (markClass && node.from < node.to) {
        ranges.push(Decoration.mark({ class: markClass }).range(node.from, node.to));
      }

      if (HIDEABLE_SYNTAX.has(node.name) && node.from < node.to) {
        const lineNum = doc.lineAt(node.from).number;

        // Link children use a link-scoped rule (cursor-inside-link)
        // rather than the line-based rule. A LinkMark under an
        // Image node falls through to line-based — images have
        // their own widget UX that the line-based reveal fits.
        let shouldHide: boolean;
        if (LINK_CHILD_SYNTAX.has(node.name)) {
          let parent = node.node.parent;
          while (parent && parent.name !== 'Link' && parent.name !== 'Image') {
            parent = parent.parent;
          }
          if (parent && parent.name === 'Link') {
            // LOCAL (./SYNC.md): a BARE autolink (e.g. https://… as the whole
            // link) has the URL as its ONLY visible content — there's no separate
            // `[label]` to fall back to — so hiding the URL makes it VANISH the
            // moment the cursor leaves its line (the reported "type a url, press
            // Enter, it disappears" bug). Keep it shown; only hide a URL that sits
            // inside a labelled `[text](url)` (there the URL starts AFTER the
            // `[label](`, so `node.from > parent.from`).
            const bareAutolink = node.name === 'URL' && node.from === parent.from;
            shouldHide = !bareAutolink && !activeLinkStarts.has(parent.from);
          } else {
            // LOCAL (./SYNC.md): a URL with no Link parent is a standalone
            // autolink — it IS the visible text, so never hide it (a stray
            // LinkMark/LinkTitle still follows the line rule).
            shouldHide = node.name !== 'URL' && !activeLines.has(lineNum);
          }
        } else {
          shouldHide = !activeLines.has(lineNum);
        }

        if (shouldHide) {
          let hideTo = node.to;
          if (node.name === 'HeaderMark' || node.name === 'QuoteMark') {
            while (hideTo < doc.length && doc.sliceString(hideTo, hideTo + 1) === ' ') {
              hideTo++;
            }
          }
          pushReplace(ranges, doc, node.from, hideTo);
        }
      }

      // Backslash escapes: `\.`, `\*`, `\(`, etc. RSS-to-markdown
      // converters escape a lot of punctuation defensively, and the
      // backslashes show through as literal chars without preview.
      // Hide just the leading backslash on inactive lines so the
      // escaped character remains visible — mirrors how Obsidian
      // renders escapes. The Escape node spans both characters
      // (`\` + escaped char), so we only replace the first position.
      if (node.name === 'Escape' && node.to - node.from >= 2) {
        const lineNum = doc.lineAt(node.from).number;
        if (!activeLines.has(lineNum)) {
          pushReplace(ranges, doc, node.from, node.from + 1);
        }
      }

      if (node.name === 'ListMark' && node.from < node.to) {
        const line = doc.lineAt(node.from);
        // Detect a task item from the line text. ListMark is visited
        // before the TaskMarker on its line, so a forward single-pass
        // walk can't look the marker position up from a map; the
        // capture group is the `- ` lead-in and its length lands
        // taskFrom exactly on the `[` (matching TaskMarker.from).
        const taskLead = line.text.match(/^(\s*[-*+]\s+)\[[ xX]\]/);
        const taskFrom =
          taskLead != null ? line.from + taskLead[1].length : undefined;

        // Hanging-indent every list item. Layout:
        //
        //   <--BASE--><--ALCOVE--> first-line text
        //             •            wrapped lines land at the
        //                          same column as the first-line
        //                          text, not back under the marker
        //
        // ALCOVE_EM is a fixed 1.2em regardless of list kind.
        // Every marker (bullet widget, checkbox widget, ordered
        // number via mark decoration) is forced into an
        // inline-block of exactly that width via CSS — so the
        // alignment math doesn't depend on per-font marker
        // widths. `padding-left` sets the content column;
        // negative `text-indent` of the same magnitude pulls the
        // first line back so the marker lands in the alcove.
        const rawIndent = node.from - line.from;
        const depth = Math.max(0, Math.floor(rawIndent / 2));
        const BASE_EM = 0.8;
        const ALCOVE_EM = 1.2;
        const LEVEL_EM = 0.6;
        const padding = BASE_EM + ALCOVE_EM + depth * LEVEL_EM;
        ranges.push(
          Decoration.line({
            attributes: {
              style: `padding-left: ${padding}em; text-indent: -${ALCOVE_EM}em`,
            },
          }).range(line.from),
        );

        // Figure out how far past node.to the mark's trailing
        // space lives. For tasks, CM6 pre-computed taskFrom as
        // the start of the `[ ]`; the `- ` span runs from
        // node.from to taskFrom, which already covers the space.
        // For bullets / ordered, include a single trailing space
        // if present so text flows from padding-left without a
        // spurious leading space.
        const hasTrailingSpace =
          doc.sliceString(node.to, node.to + 1) === ' ';
        const markEnd = hasTrailingSpace ? node.to + 1 : node.to;

        if (taskFrom !== undefined) {
          // LOCAL (Obsidian parity, ./SYNC.md): ALWAYS hide the `- ` task lead,
          // active line included, so the TaskMarker branch's checkbox widget
          // absorbs `- [ ] ` into a clean `☐`. Obsidian keeps the rendered
          // checkbox on the task line you're editing — it does NOT reveal `- [ ]`
          // raw — so a backspaced-to-empty task shows `☐`, never the `• [ ]`
          // half-state a prior reveal-on-active version produced (this branch's
          // bullet widget + the TaskMarker branch's raw `[ ]`).
          pushReplace(ranges, doc, node.from, taskFrom);
        } else {
          const markText = doc.sliceString(node.from, node.to);
          if (markText === '-' || markText === '*' || markText === '+') {
            // Bullet: substitute with the fixed-width marker widget, swallowing
            // the trailing space so content starts precisely at padding-left.
            // LOCAL (Obsidian parity, ./SYNC.md): only on INACTIVE lines — on the
            // active line leave the raw `- ` visible so backspacing turns the
            // bullet back into markdown, consistent with tasks + every other
            // marker (upstream rendered the bullet unconditionally).
            if (!activeLines.has(line.number)) {
              pushReplace(ranges, doc, node.from, markEnd, { widget: BULLET_WIDGET });
            }
          } else {
            // Ordered list (or anything else with a non-standard
            // mark text like `1.`, `42.`): keep the text visible
            // but mark it so CSS gives it the same fixed-width
            // alcove. Hide the trailing space separately so the
            // total marker-plus-space footprint matches ALCOVE.
            ranges.push(
              Decoration.mark({ class: 'cm-atomic-list-marker' }).range(
                node.from,
                node.to,
              ),
            );
            if (hasTrailingSpace) {
              pushReplace(ranges, doc, node.to, markEnd);
            }
          }
        }
      }

      // Tables are rendered by the separate `tables()` block-widget
      // extension (./table-widget.ts) — the whole Table range is
      // replaced with an interactive HTML `<table>`. Any inline
      // decorations on TableHeader/TableRow/TableDelimiter would
      // target ranges that are already hidden behind the replace
      // widget, so they're intentionally absent from this builder.

      if (node.name === 'HorizontalRule') {
        // CommonMark HR: a line of `***`, `---`, or `___` (3+, any
        // spacing between). On inactive lines we hide the characters
        // and render a horizontal rule via CSS `::after`. On active
        // lines we leave the raw characters visible so the user can
        // edit the marker without it vanishing.
        const line = doc.lineAt(node.from);
        if (!activeLines.has(line.number)) {
          ranges.push(Decoration.line({ class: 'cm-atomic-hr' }).range(line.from));
          pushReplace(ranges, doc, line.from, line.to);
        }
      }

      if (node.name === 'Image' && node.from < node.to) {
        const imageLine = doc.lineAt(node.from);
        const lineNum = imageLine.number;
        const imageText = doc.sliceString(node.from, node.to);
        // LOCAL: cowboy never vendors `image-blocks`. `cowboy-att:` tokens are
        // painted by `inlineImages.ts`. Hiding the source on inactive lines
        // (MessagePreview is always inactive) erased that widget and left a
        // blank hole, because the tray also refuses token-backed images.
        if (
          !activeLines.has(lineNum) &&
          !imageText.includes('matrix-att:') &&
          !imageText.includes('cowboy-att:')
        ) {
          // Hide the raw `![alt](url)` on inactive lines so only the
          // rendered image block (emitted by the image-blocks state
          // field below the line) shows. We deliberately keep the
          // now-empty source `.cm-line` at its default line-height
          // rather than collapsing it via `display: none`: on iOS
          // Safari, toggling a line from its text-measured height
          // to zero mid-scroll shifts every subsequent line up by
          // that amount, which the scroll engine reads as an
          // anchor conflict and halts kinetic momentum — visible
          // as "scroll stops right before an image when you scroll
          // back up." The tradeoff is one line of empty space
          // above each rendered image, which actually reads a bit
          // cleaner as visual separation anyway.
          pushReplace(ranges, doc, node.from, node.to);
        }
      }

      if (node.name === 'TaskMarker' && node.from < node.to) {
        const taskLineNum = doc.lineAt(node.from).number;
        const markText = doc.sliceString(node.from, node.to);
        const checked = /\[x\]/i.test(markText);
        // LOCAL (Obsidian parity, ./SYNC.md): render the checkbox widget — and the
        // done-line strike — on EVERY line, the active one included. Obsidian keeps
        // the rendered `☐`/`☑` on the task line you're editing (its marker is an
        // atomic widget), so it never flashes the raw `[ ]`. Together with the
        // ListMark branch always hiding `- `, an active task reads `☐`, not the
        // `• [ ]` half-state. Upstream also pushed the widget unconditionally.
        //
        // Swallow the single trailing space after `[ ]` / `[x]` so the checkbox
        // widget owns the alcove exactly (mirrors how bullet markers swallow their
        // trailing space). Without this the space stays visible, pushing first-line
        // content 0.3em right of where wrapped lines start.
        const hasTrailingSpace =
          node.to < doc.length &&
          doc.sliceString(node.to, node.to + 1) === ' ';
        const replaceTo = hasTrailingSpace ? node.to + 1 : node.to;
        pushReplace(ranges, doc, node.from, replaceTo, {
          widget: new TaskCheckboxWidget(checked),
        });
        if (checked) {
          const line = doc.line(taskLineNum);
          ranges.push(
            Decoration.line({ class: 'cm-atomic-task-done' }).range(line.from),
          );
        }
      }
    },
  });

  // Supplemental inline marks for the line containing the cursor.
  // CommonMark's flanking rules say that `**foo **` is not emphasis
  // because the closing `**` is preceded by whitespace — lezer
  // agrees and doesn't emit `StrongEmphasis`, so the walk above
  // misses it. Result: while the user types a sentence inside
  // `**...**`, the bold styling flicks on and off every time they
  // hit the spacebar. We patch the UX by scanning the active line
  // for matched delimiter pairs the cursor sits between and
  // emitting the mark ourselves regardless of flanking. Once the
  // cursor leaves, lezer's opinion wins and the visual reverts to
  // what will actually persist when the line is serialized.
  if (focused) {
    const head = state.selection.main.head;
    const line = doc.lineAt(head);
    if (activeLines.has(line.number)) {
      supplementMidTypingEmphasis(
        line.text,
        line.from,
        head - line.from,
        ranges,
      );
    }
  }

  return Decoration.set(ranges, true);
}

// Delimiters we emit supplemental marks for, longest first so `**`
// is matched before `*` and `__` before `_`. Backticks don't need
// this treatment — CommonMark inline code isn't subject to
// flanking rules. Each entry carries both the content class (what
// lezer would style via `t.strong` / `t.emphasis` / `t.strikethrough`)
// and the delimiter class (matches how the EmphasisMark token
// renders when lezer *does* parse: parent tag's weight / style /
// decoration plus `processingInstruction`'s faint color).
const inlinePreviewPlugin = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    // LOCAL: set while native IME composition deferred a rebuild.
    composingRebuildPending = false;
    // LOCAL: skip redundant whole-doc rebuilds when doc, parsed tree and
    // active-line reveal key are unchanged (e.g. horizontal cursor moves on
    // plain text or aborted compositions).
    lastDoc: EditorView['state']['doc'];
    lastTree: ReturnType<typeof syntaxTree>;
    lastKey: string;

    constructor(view: EditorView) {
      this.decorations = buildInlineDecorations(view);
      this.lastDoc = view.state.doc;
      this.lastTree = syntaxTree(view.state);
      this.lastKey = inlinePreviewStateKey(view);
    }

    update(update: ViewUpdate) {
      // LOCAL: Obsidian's live-preview plugin only maps its decorations while
      // the view is composing and rebuilds after composition ends. Replacing
      // decorations under marked text (e.g. a reveal/hide flip) moves the IME
      // anchor and leaves latin fragments behind.
      if (update.view.composing) {
        if (update.docChanged) {
          this.decorations = this.decorations.map(update.changes);
        }
        this.composingRebuildPending = true;
        return;
      }
      const composingRebuild = this.composingRebuildPending;
      this.composingRebuildPending = false;

      const prevFrozen = update.startState.field(previewFrozenField);
      const nextFrozen = update.state.field(previewFrozenField);
      const justUnfroze = prevFrozen && !nextFrozen;

      // A doc change is unambiguous edit intent, so rebuild even while
      // frozen. Returning the stale (pre-edit) decoration set here would
      // hand CM6 ranges whose positions no longer match the document: a
      // hidden `## ` replace can end up spanning the newly-typed text's
      // line break ("Decorations that replace line breaks may not be
      // specified via plugins"), and the stale positions corrupt the
      // heightmap ("No tile at position …" → broken scrollIntoView). The
      // freeze only needs to suppress the *selection*-driven reveal that
      // makes a click jitter; typing should reveal syntax as normal.
      if (
        nextFrozen && !justUnfroze && !update.docChanged && !composingRebuild
      ) return;

      // Tree-growth effect: background parser advanced past where
      // we last walked. For docs large enough that the initial
      // parse didn't reach the end, later blocks (headings, lists,
      // etc.) render as raw `##`/`**` until this fires.
      let treeGrew = false;
      for (const tr of update.transactions) {
        for (const effect of tr.effects) {
          if (effect.is(treeGrowthEffect)) {
            treeGrew = true;
            break;
          }
        }
        if (treeGrew) break;
      }

      // Note: `update.viewportChanged` is intentionally NOT in this
      // list. Scrolling alone must not rebuild decorations — doing
      // so on iOS halts momentum whenever the rebuild produces new
      // decorations for lines at the top of a scroll-up viewport
      // (CM6 anchor conflict with the scroll animation). Walking
      // the whole parsed tree on the remaining triggers means
      // scroll-time cost is zero; the tree walk itself is
      // single-digit ms for typical atoms.
      if (
        justUnfroze ||
        composingRebuild ||
        update.docChanged ||
        update.selectionSet ||
        update.focusChanged ||
        treeGrew
      ) {
        const nextTree = syntaxTree(update.state);
        const nextKey = inlinePreviewStateKey(update.view);
        if (
          !treeGrew &&
          update.state.doc === this.lastDoc &&
          nextTree === this.lastTree &&
          nextKey === this.lastKey
        ) {
          return;
        }
        this.decorations = buildInlineDecorations(update.view);
        this.lastDoc = update.state.doc;
        this.lastTree = syntaxTree(update.state);
        this.lastKey = nextKey;
      }
    }
  },
  {
    decorations: (v) => v.decorations,
  },
);

// LOCAL: upstream's Prec.highest tight-list Enter (`insertTightListItem`)
// is removed. Matrix's composer uses Obsidian's list Enter in both live preview
// and Source mode (web/src/composer/markdownEditing.ts); the upstream version
// duplicated the marker when Enter was pressed at the start of an item.

function makeLinkClickHandler(onLinkClick: (url: string) => void): Extension {
  return EditorView.domEventHandlers({
    click: (event, view) => {
      if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return false;
      if (event.button !== 0) return false;
      const linkEl = linkIconHitTarget(event, view.contentDOM);
      if (!linkEl) return false;

      const pos = view.posAtDOM(linkEl);
      if (pos < 0) return false;

      const tree = syntaxTree(view.state);
      let node: SyntaxNode | null = tree.resolveInner(pos, 1);
      while (node && node.name !== 'Link') node = node.parent;
      if (!node) return false;
      const urlNode = node.getChild('URL');
      if (!urlNode) return false;

      const url = view.state.doc.sliceString(urlNode.from, urlNode.to);
      if (!url) return false;

      event.preventDefault();
      event.stopPropagation();
      onLinkClick(url);
      return true;
    },
  });
}

/**
 * Assemble the inline-preview extension set. Call once per editor and
 * include the result in your EditorState `extensions` list. Accepts an
 * `onLinkClick` callback so consumers can route link opens through
 * their platform's external-URL mechanism (Tauri IPC, Capacitor
 * browser, etc.) instead of the default `window.open`.
 */
export function inlinePreview(config: InlinePreviewConfig = {}): Extension {
  const { onLinkClick = defaultOnLinkClick } = config;
  return [
    previewFrozenField,
    inlinePreviewPlugin,
    freezeMousePlugin,
    treeProgressPlugin,
    makeLinkClickHandler(onLinkClick),
  ];
}
