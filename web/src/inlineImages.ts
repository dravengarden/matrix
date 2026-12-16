// TODO(pitfall #69): physical iPhone caret after paste+Return is OPEN.
// Do not claim it fixed. Ledger: mdlive/PITFALLS.md #69.
//
// Obsidian/Zed-style INLINE images for the composer. A pasted/attached image is
// written into the literal doc as a token `![name](cowboy-att:<id>)` at the caret
// (see attachments.ts `IMG_TOKEN_RE`); this module renders that token as an
// atomic, read-only thumbnail widget right there in the text flow, click → the
// shared lightbox. Atomic + non-editable = the SAME class as the `@`-token chip
// (fileTokenWidget.ts), so it is IME-safe — it is NOT a contenteditable widget
// (the only IME hazard, table-widget.ts, stays excluded; see mdlive/PITFALLS.md).
//
// The bytes stay with the editor state or its actual Undo/Redo event. The host
// remains responsible for persisting and delivering the current attachments.
import { invertedEffects } from "@codemirror/commands";
import {
  Decoration,
  type DecorationSet,
  EditorView,
  WidgetType,
} from "@codemirror/view";
import { EditorState, Facet, type Range, StateEffect, StateField, Transaction } from "@codemirror/state";
import {
  imageBelowSource,
  imageSourceRevealed,
  setVimImageMode,
} from "./inlineImageSourceReveal";
import {
  type Attachment,
  ATTACHMENT_TOKEN_SCHEME,
  containsAttachmentToken,
  isLoadablePreviewUrl,
  LEGACY_ATTACHMENT_TOKEN_SCHEME,
} from "./attachments";
import { openLightbox } from "./ResourceLightbox";
import { finishPendingImageUrl } from "./pendingImageUrls";
import { setProtectedImageSource } from "./imageSources";
import {
  imageDeletionRange,
  inlineImagePasteInsertion,
  isImageOnlyLine,
  mapImageDeletionPosition,
} from "./inlineImageSelection";

const imageLifetimes = new WeakMap<HTMLElement, () => void>();
const imageElementLookup = new WeakMap<HTMLElement, () => Attachment | undefined>();

// Bridge from the (non-React) image widget to the host's selection popover. The
// host (Composer) registers a handler; a tap on an inline image calls it with the
// image id + its DOM node (to anchor the popover). Falls back to opening the
// lightbox directly when no host has registered (e.g. a stray mount). Single
// module-level slot is fine: only one composer surface is mounted at a time.
let imageTapHandler:
  | ((id: string, el: HTMLElement, x: number, y: number) => void)
  | null = null;
export function setImageTapHandler(
  fn: ((id: string, el: HTMLElement, x: number, y: number) => void) | null,
): void {
  imageTapHandler = fn;
}

interface ImageAttachmentCell {
  attachment: Attachment;
}

// Encoding can settle after Delete, while the original token is still in Undo.
// The pending input itself is the key, so completion cannot create a new owner.
const pendingCells = new WeakMap<Attachment, ImageAttachmentCell>();

function attachmentCell(attachment: Attachment): ImageAttachmentCell {
  if (!attachment.pending) return { attachment };
  let cell = pendingCells.get(attachment);
  if (!cell) {
    cell = { attachment };
    pendingCells.set(attachment, cell);
  }
  return cell;
}

export function finishInlineImageEncoding(
  pending: readonly Attachment[],
  completed: readonly Attachment[],
): void {
  const byId = new Map(completed.map((attachment) => [attachment.id, attachment]));
  for (const input of pending) {
    finishPendingImageUrl(input.previewUrl);
    const cell = pendingCells.get(input);
    if (!cell) continue;
    const replacement = byId.get(input.id);
    if (replacement) {
      cell.attachment = replacement;
    } else {
      const { previewUrl: _, ...failed } = input;
      cell.attachment = failed;
    }
  }
}

export function getInlineAttachment(state: EditorState, id: string): Attachment | undefined {
  return state.field(inlineImageField, false)?.attachments.get(id)?.attachment;
}

export function getInlineImageElementAttachment(element: HTMLElement): Attachment | undefined {
  return imageElementLookup.get(element)?.();
}

export const refreshInlineImages = StateEffect.define<null>();
export const inlineAttachmentSource = Facet.define<() => readonly Attachment[] | undefined>();
const putInlineAttachments = StateEffect.define<readonly ImageAttachmentCell[]>();

export function insertInlineAttachments(attachments: readonly Attachment[]): StateEffect<readonly ImageAttachmentCell[]> {
  return putInlineAttachments.of(attachments.filter((attachment) => attachment.isImage).map(attachmentCell));
}

export function seedInlineAttachments(view: EditorView, attachments: readonly Attachment[]): void {
  if (!attachments.some((attachment) =>
    attachment.isImage && getInlineAttachment(view.state, attachment.id) !== attachment
  )) return;
  view.dispatch({
    effects: insertInlineAttachments(attachments),
    annotations: Transaction.addToHistory.of(false),
  });
}

class InlineImageWidget extends WidgetType {
  constructor(
    private readonly id: string,
    private readonly name: string,
    // True when the doc selection covers this image's block line (Backspace-armed
    // delete, or a range select) — draws the selection ring.
    private readonly selected: boolean,
    private readonly previewUrl: string | undefined,
    // On its own row below a source line that Vim has revealed.
    private readonly below = false,
  ) {
    super();
  }
  override eq(other: InlineImageWidget): boolean {
    return other.id === this.id && other.name === this.name &&
      other.selected === this.selected && other.previewUrl === this.previewUrl &&
      other.below === this.below;
  }
  override toDOM(view: EditorView): HTMLElement {
    const att = getInlineAttachment(view.state, this.id);
    if (att?.isImage && isLoadablePreviewUrl(att.previewUrl)) {
      const readOnly = !view.state.facet(EditorView.editable);
      const widget = document.createElement("span");
      widget.className = "cm-inline-image-widget";
      widget.contentEditable = "false";
      if (this.below) widget.style.display = "block";
      // @replit/codemirror-vim walks into the DOM immediately after an EOL
      // cursor to borrow its font style. A block widget whose first descendant
      // is an empty <img> makes that walk end at `undefined`, so its cursor
      // measurement aborts and the Normal-mode block disappears on the text
      // line above the image. Keep a zero-size text node first: it is inert for
      // layout and accessibility, but gives the upstream measurement a safe
      // terminal node. Mark it non-selectable so physical iOS cannot park the
      // caret on this probe instead of the image source line.
      const probe = document.createElement("span");
      probe.setAttribute("aria-hidden", "true");
      probe.style.userSelect = "none";
      probe.textContent = "\u200b";
      widget.appendChild(probe);
      const img = document.createElement("img");
      img.className = this.selected
        ? "cm-inline-image cm-inline-image-selected"
        : "cm-inline-image";
      const release = setProtectedImageSource(img, att.previewUrl);
      const listeners = new AbortController();
      const listenerOptions = { signal: listeners.signal };
      imageElementLookup.set(img, () => getInlineAttachment(view.state, this.id));
      imageLifetimes.set(widget, () => {
        listeners.abort();
        imageElementLookup.delete(img);
        release();
        img.removeAttribute("src");
      });
      img.alt = att.name;
      img.draggable = false;
      if (readOnly) {
        // A parked Queue/Draft preview is otherwise one large edit hit target.
        // Mark the thumbnail as an independent nested control so the outer
        // reliable touch handler does not begin editing before the synthetic
        // mouse event opens the lightbox.
        img.dataset.pendingContentAction = "attachment-preview";
        img.role = "button";
        img.tabIndex = 0;
        img.setAttribute("aria-label", `Preview ${att.name}`);
      }
      // Keep the caret visible after a paste: a tall inline image only gets its
      // real height once the <img> LOADS, so a scrollIntoView at insert time would
      // measure it as 0 and under-scroll — leaving the just-landed caret below the
      // image, hidden behind the keyboard. Re-scroll once it lays out. Gated on
      // focus so seeding a draft's images on mount (editor unfocused) doesn't yank
      // the view; `y: "nearest"` only scrolls if the caret is actually off-screen.
      img.addEventListener("load", () => {
        if (!view.hasFocus) return;
        view.dispatch({
          effects: EditorView.scrollIntoView(view.state.selection.main.head, {
            y: "nearest",
          }),
        });
      }, listenerOptions);
      const id = this.id;
      const activatePreview = (): void => {
        const current = getInlineImageElementAttachment(img);
        if (current) openLightbox([current], 0);
      };
      // mousedown (not click): beat CM's own pointer handling and stop the press
      // from moving the caret into the atomic widget. Hand off to the host's
      // selection popover (preview / delete). Read-only pending cards bypass the
      // editing popover and open their image preview directly.
      img.addEventListener("mousedown", (e) => {
        e.preventDefault();
        e.stopPropagation();
        // A read-only preview opens on click. Opening on a mouse press put
        // the lightbox under the pointer before the release, and that release
        // dismissed it as a backdrop tap, so a Desktop click never stayed
        // open. (Touch emits its mouse events after the touch ends, which is
        // why only Desktop failed.)
        if (readOnly) return;
        // Hand the tap point to the host so the popover opens at the finger, not
        // anchored to this (possibly tall) image's bottom edge.
        if (imageTapHandler !== null) imageTapHandler(id, img, e.clientX, e.clientY);
        else activatePreview();
      }, listenerOptions);
      img.addEventListener("click", (event) => {
        // Keep the click from bubbling into the pending row's edit target;
        // an editable image was already handed to the host on mousedown.
        event.preventDefault();
        event.stopPropagation();
        if (readOnly) activatePreview();
      }, listenerOptions);
      if (readOnly) {
        img.addEventListener("keydown", (event) => {
          if (event.key !== "Enter" && event.key !== " ") return;
          event.preventDefault();
          event.stopPropagation();
          activatePreview();
        }, listenerOptions);
      }
      widget.appendChild(img);
      return widget;
    }
    // Bytes not locally available (e.g. a synced token with no blob on this
    // device) — a compact chip keeps the token visible + deletable.
    const chip = document.createElement("span");
    chip.className = "cm-token-chip";
    chip.textContent = `🖼 ${this.name || "image"}`;
    return chip;
  }
  // Ignore only pointer activation so a tap opens the popover. Keyboard,
  // IME, and line-break events stay on the source `.cm-line`.
  override ignoreEvent(event: Event): boolean {
    return event.type === "mousedown" || event.type === "click";
  }
  override destroy(dom: HTMLElement): void {
    imageLifetimes.get(dom)?.();
    imageLifetimes.delete(dom);
  }
}

// Physical v1263: hanging a block widget at line.to still put the caret on a
// visual break that was not a document newline. iOS insertLineBreak then
// wrote <br> into the source line (height 14→28→42) and the native caret
// died. Keep the token on a real `.cm-line` and replace only the token with
// an inline widget, the same class as `@` chips. Never show cowboy-att
// markdown in the chat composer.
const LONE_TOKEN_RE = /^\s*!\[([^\]]*)\]\((?:matrix-att:|cowboy-att:)([^)]+)\)\s*$/;
const IMG_TOKEN_RE = /!\[([^\]]*)\]\((?:matrix-att:|cowboy-att:)([^)]+)\)/g;

interface ImageDecorations {
  readonly all: DecorationSet;
  /** The replaced tokens only: what the caret may not enter. */
  readonly atomic: DecorationSet;
  readonly attachments: ReadonlyMap<string, ImageAttachmentCell>;
}

// Identity means even the prefix is absent. A partial token must keep
// rebuilding when subsequent edits complete the Markdown around it.
const NO_IMAGES: ImageDecorations = { all: Decoration.none, atomic: Decoration.none, attachments: new Map() };

function buildImageDecorations(
  state: EditorState,
  available?: ReadonlyMap<string, ImageAttachmentCell>,
): ImageDecorations {
  if (!containsAttachmentToken(state.doc.toString())) return NO_IMAGES;
  const all: Range<Decoration>[] = [];
  const atomic: Range<Decoration>[] = [];
  const attachments = new Map<string, ImageAttachmentCell>();
  const { doc } = state;
  const sel = state.selection.main;
  const sources = state.facet(inlineAttachmentSource);
  for (let i = 1; i <= doc.lines; i++) {
    const line = doc.line(i);
    IMG_TOKEN_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = IMG_TOKEN_RE.exec(line.text)) !== null) {
      if (match[2] === undefined) continue;
      const from = line.from + match.index;
      const to = from + match[0].length;
      const selected = !sel.empty && sel.from <= from && sel.to >= to;
      let cell = available?.get(match[2]);
      if (!cell) {
        const id = match[2];
        for (const source of sources) {
          const attachment = source()?.find((entry) => entry.isImage && entry.id === id);
          if (!attachment) continue;
          cell = attachmentCell(attachment);
          break;
        }
      }
      if (cell) attachments.set(match[2], cell);
      const previewUrl = cell?.attachment.previewUrl;
      // Under the Desktop Vim cursor the token is its source text, with the
      // picture below the line (inlineImageSourceReveal.ts).
      if (imageSourceRevealed(state, from, to)) {
        all.push(
          imageBelowSource(
            new InlineImageWidget(match[2], match[1] ?? "", selected, previewUrl, true),
            line.to,
          ),
        );
        continue;
      }
      const token = Decoration.replace({
        widget: new InlineImageWidget(match[2], match[1] ?? "", selected, previewUrl),
      }).range(from, to);
      all.push(token);
      atomic.push(token);
    }
  }
  return { all: Decoration.set(all, true), atomic: Decoration.set(atomic), attachments };
}

export const inlineImageField = StateField.define<ImageDecorations>({
  create: (state) => buildImageDecorations(state),
  update(value, tr) {
    if (value === NO_IMAGES && !value.attachments.size) {
      // A deletion can join two halves. Check both seams in the new text.
      let found = false;
      tr.changes.iterChangedRanges((_a, _b, from, to) => {
        const overlap = Math.max(ATTACHMENT_TOKEN_SCHEME.length, LEGACY_ATTACHMENT_TOKEN_SCHEME.length) - 1;
        found ||= containsAttachmentToken(
          tr.newDoc.sliceString(Math.max(0, from - overlap), Math.min(tr.newDoc.length, to + overlap)),
        );
      });
      if (!found) return value;
    }
    let available: Map<string, ImageAttachmentCell> | undefined;
    let refresh = Boolean(tr.docChanged || tr.selection);
    for (const effect of tr.effects) {
      if (effect.is(putInlineAttachments)) {
        available ??= new Map(value.attachments);
        for (const cell of effect.value) available.set(cell.attachment.id, cell);
        refresh = true;
      } else if (effect.is(refreshInlineImages) || effect.is(setVimImageMode)) {
        refresh = true;
      }
    }
    return refresh ? buildImageDecorations(tr.state, available ?? value.attachments) : value;
  },
  provide: (f) => [
    EditorView.decorations.from(f, (value) => value.all),
    EditorView.atomicRanges.of(
      (view) => view.state.field(f, false)?.atomic ?? Decoration.none,
    ),
    invertedEffects.of((tr) => {
      const before = tr.startState.field(f).attachments;
      if (!tr.docChanged || before.size === 0) return [];
      const after = tr.state.field(f, false)?.attachments;
      const removed: ImageAttachmentCell[] = [];
      for (const [id, cell] of before) {
        if (!after?.has(id)) removed.push(cell);
      }
      return removed.length ? [putInlineAttachments.of(removed)] : [];
    }),
  ],
});

function lastLineIsImageToken(text: string): boolean {
  const nl = text.lastIndexOf("\n");
  const last = nl === -1 ? text : text.slice(nl + 1);
  return last.length > 0 && isImageOnlyLine(last);
}

/// Seed-only: land on a normal-height line after the thumbnail, with a
/// real space so iOS has a text node. Do not leave the caret on the
/// image line — that paints an 88px bar and Return inserts <br> there.
export function ensureTrailingImageLine(text: string): string {
  if (text.endsWith("\n ")) return text;
  const trimmed = text.replace(/ +$/, "");
  if (!lastLineIsImageToken(trimmed)) return text;
  return `${trimmed}\n `;
}

/// No-op filter kept so ComposerEditor imports stay stable.
export const inlineImageTrailingLine = EditorState.transactionFilter.of(
  (tr) => tr,
);

/// Thumbnail sizing/look. Kept here so any host of `inlineImagePlugin` gets it.
export const inlineImageTheme = EditorView.theme({
  ".cm-inline-image-widget": {
    display: "inline-block",
    verticalAlign: "bottom",
    fontSize: "0",
    lineHeight: "0",
    userSelect: "none",
  },
  ".cm-inline-image": {
    display: "inline-block",
    verticalAlign: "bottom",
    // A SMALL tap-to-open thumbnail, not a full inline preview: the token is a
    // placeholder you tap to open the lightbox (full image), so it only needs to
    // be big enough to recognize + tap — a large inline image otherwise ate most
    // of the composer height. Aspect ratio preserved (no crop); the 80px cap +
    // 200px width keep it compact while staying a comfortable tap target.
    maxWidth: "min(100%, 200px)",
    maxHeight: "80px",
    width: "auto",
    height: "auto",
    borderRadius: "8px",
    // Images share one row, so the trailing gap separates neighbours. The row
    // has `font-size: 0`, so nothing but this margin can space them apart.
    margin: "4px 6px 4px 0",
    cursor: "pointer",
    // A theme-aware hairline guarantees the thumbnail has a visible EDGE on BOTH
    // themes. The old black drop-shadow vanished on the dark surface — a pasted
    // dark screenshot blended into the dark panel with no boundary.
    // `--atomic-editor-border` is the MUI divider (cmTheme): a faint dark line on
    // light, a faint light line on dark. Keep a soft shadow for a touch of depth
    // (negligible on dark, a light lift on light).
    border: "1px solid var(--atomic-editor-border, var(--cb-border-default))",
    boxShadow: "var(--cb-shadow-control)",
  },
  // Selection ring while the host's preview/delete popover is open for this image.
  // INSET (outline-offset negative) so the ring is drawn just inside the image's
  // own edges — an OUTSET ring (positive offset) gets clipped on the sides by the
  // editor's overflow container ("选中边框残/缺"). Modern WebKit rounds the outline
  // to the image's border-radius, so it tracks the rounded corners.
  ".cm-inline-image.cm-inline-image-selected": {
    outline: "2.5px solid var(--atomic-editor-accent-bright, var(--cb-editor-cursor))",
    outlineOffset: "-3px",
  },
});

/// Insert an image at the caret as an inline token (carries its bytes so
/// the decoration renders immediately). A trailing space keeps the atomic token
/// from gluing to following text and lands the caret after it to keep typing.
export function insertImageToken(view: EditorView, a: Attachment): void {
  const { state } = view;
  const selection = state.selection.main;
  const edit = inlineImagePasteInsertion(
    state.doc.toString(),
    selection.anchor,
    selection.head,
    [a],
  );
  view.dispatch({
    changes: { from: edit.from, to: edit.to, insert: edit.insert },
    effects: insertInlineAttachments([a]),
    selection: { anchor: edit.caret },
    // Best-effort immediate scroll (the image is still height-0 here); the
    // widget's load handler re-scrolls once it lays out for the real position.
    scrollIntoView: true,
  });
  view.focus();
}

/// Remove a specific image (by id) from the doc — the popover's Delete action.
/// Finds the lone-token line, deletes it plus its surrounding line breaks, and
/// lets the inverse transaction retain the image for Undo. The host attachment array remains
/// authoritative for persistence and sending. No-op if the token isn't present.
export function removeImageTokenById(view: EditorView, id: string): void {
  const { doc } = view.state;
  for (let i = 1; i <= doc.lines; i++) {
    const line = doc.line(i);
    IMG_TOKEN_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = IMG_TOKEN_RE.exec(line.text)) !== null) {
      if (match[2] !== id) continue;
      const tokenFrom = line.from + match.index;
      const tokenTo = tokenFrom + match[0].length;
      const { from, to } = LONE_TOKEN_RE.test(line.text)
        ? imageDeletionRange(line.from, line.to, doc.length)
        : { from: tokenFrom, to: tokenTo };
      const current = view.state.selection.main;
      view.dispatch({
        changes: { from, to },
        selection: {
          anchor: mapImageDeletionPosition(current.anchor, from, to),
          head: mapImageDeletionPosition(current.head, from, to),
        },
      });
      return;
    }
  }
}

// `\n?` token `\n?` — a whole image block line (token + its surrounding newlines).
const IMG_BLOCK_RE = /\n?!\[[^\]]*\]\((?:matrix-att:|cowboy-att:)([^)]+)\)\n?$/;

/// TWO-STAGE Backspace for inline images, so a stray keypress can't wipe a picture:
///   • caret right after an image block → SELECT it (don't delete) + ring it;
///   • that image block already selected → DELETE it (token + newlines), retaining
///     the render cache so CM6 Undo can restore the picture.
/// Returns false otherwise so the normal / @-token Backspace still runs. Wire it
/// BEFORE deleteTokenBackward.
export function deleteImageTokenBackward(view: EditorView): boolean {
  const { state } = view;
  const range = state.selection.main;

  // Stage 2: an image block is the current selection → delete it.
  if (!range.empty) {
    const sel = state.sliceDoc(range.from, range.to);
    const m = /^\n?!\[[^\]]*\]\((?:matrix-att:|cowboy-att:)([^)]+)\)\n?$/.exec(sel);
    if (m === null) return false; // a normal selection → default Backspace
    view.dispatch({
      changes: { from: range.from, to: range.to },
      selection: { anchor: range.from },
    });
    return true;
  }

  // Stage 1: caret just after an image block → select it (a second Backspace, or
  // the popover's Delete, confirms). The selection drives the ring via the field.
  const head = range.head;
  const before = state.doc.sliceString(Math.max(0, head - 600), head);
  const m = IMG_BLOCK_RE.exec(before);
  if (m === null) return false;
  const from = head - m[0].length;
  view.dispatch({ selection: { anchor: from, head } });
  return true;
}

const meta = import.meta;
if (import.meta.env?.NODE_ENV === "test" && "require" in meta && typeof meta.require === "function") {
  const { test } = meta.require("bun:test");
  const { assertEquals } = meta.require("../../tools/test-assert.ts");
  test("[ci-count] plain document edits skip image line reads and detect a joined token", () => {
    const state = EditorState.create({ doc: "text\n![x](cowboy- att:a)", extensions: [inlineImageField] });
    const edit = state.update({ changes: { from: 1, insert: "x" } });
    let lines = 0;
    const doc = edit.newDoc;
    const line = doc.line.bind(doc);
    doc.line = (index) => { lines++; return line(index); };
    const next = edit.state;
    assertEquals(next.field(inlineImageField) === NO_IMAGES, true);
    assertEquals(lines, 0);
    const from = doc.toString().indexOf(" att:");
    const joined = next.update({ changes: { from, to: from + 1 } }).state;
    assertEquals(joined.field(inlineImageField).atomic.size, 1);
  });
}
