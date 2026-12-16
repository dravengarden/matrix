// Offsets are UTF-16, just like Range and Selection. The rendered message,
// not Markdown source or an editable mirror, is the only text authority.
export interface TextInterval {
  from: number;
  to: number;
}

export interface TranscriptDomPoint {
  node: Text;
  offset: number;
}

interface TextSpan extends TextInterval {
  node: Text;
  nodeFrom: number;
  nodeTo: number;
}

interface TextContext {
  block: Element;
  cell: Element | null;
  pre: boolean;
  preserveSpace: boolean;
}

const EXCLUDED = [
  "button",
  "input",
  "select",
  "textarea",
  "[role='button']",
  "[hidden]",
  "[inert]",
  "[aria-hidden='true']",
  "[data-message-action-bar]",
  "[data-ui-context-dock]",
  ".matrix-copy-btn",
].join(", ");
const BLOCK_TAGS = /^(?:P|LI|H[1-6]|TR|BLOCKQUOTE|PRE|DIV|SECTION|ARTICLE|DT|DD)$/;
const BLOCK_DISPLAYS = /^(?:block|flow-root|list-item|flex|grid|table|table-row)$/;

// Query each ancestor's computed style once, even when a syntax highlighter
// produces thousands of text nodes. No such cache exists outside selection.
function contextReader(root: HTMLElement) {
  const cache = new Map<Element, TextContext | null>();
  const read = (element: Element): TextContext | null => {
    if (cache.has(element)) return cache.get(element) ?? null;
    const parent =
      element === root
        ? { block: root, cell: null, pre: false, preserveSpace: false }
        : element.parentElement && read(element.parentElement);
    let context: TextContext | null = null;
    if (parent && !element.matches(EXCLUDED)) {
      const style = root.ownerDocument.defaultView?.getComputedStyle(element);
      if (
        style?.userSelect !== "none" &&
        style?.getPropertyValue("-webkit-user-select") !== "none" &&
        style?.display !== "none" &&
        style?.visibility !== "hidden" &&
        style?.visibility !== "collapse"
      ) {
        const pre = parent.pre || element.tagName === "PRE";
        const cell = element.tagName === "TD" || element.tagName === "TH" ? element : parent.cell;
        // Table cells share a logical row, separated by tabs. A pre is one
        // block regardless of how its highlighter has split/style-wrapped it.
        const block =
          !parent.pre &&
          !cell &&
          (BLOCK_TAGS.test(element.tagName) || BLOCK_DISPLAYS.test(style?.display ?? ""))
            ? element
            : parent.block;
        context = {
          block,
          cell,
          pre,
          preserveSpace:
            pre ||
            /^(?:pre|pre-wrap|break-spaces)$/.test(style?.whiteSpace ?? "") ||
            (!style && parent.preserveSpace),
        };
      }
    }
    cache.set(element, context);
    return context;
  };
  return read;
}

class TextBuilder {
  readonly spans: TextSpan[] = [];
  readonly blocks: TextInterval[] = [];
  private parts: string[] = [];
  private length = 0;
  private block: TextContext | null = null;
  private last = "";
  private space: { node: Text; from: number; to: number } | null = null;

  get text() {
    return this.parts.join("");
  }

  private append(value: string) {
    this.parts.push(value);
    this.length += value.length;
    this.last = value.at(-1) ?? this.last;
  }

  private enter(context: TextContext) {
    if (this.block?.block !== context.block) {
      this.space = null;
      if (this.blocks.length) {
        this.blocks.at(-1)!.to = this.length;
        if (this.last !== "\n") this.append("\n");
      }
      this.blocks.push({ from: this.length, to: this.length });
    } else if (this.block.cell !== context.cell) {
      this.space = null;
      if (this.block.cell && context.cell) this.append("\t");
    }
    this.block = context;
  }

  private write(node: Text, nodeFrom: number, nodeTo: number, value: string) {
    const span = { node, nodeFrom, nodeTo, from: this.length, to: this.length + value.length };
    const previous = this.spans.at(-1);
    // Ordinary adjacent runs of the same text node need only one span.
    if (
      previous?.node === node &&
      previous.to === span.from &&
      previous.nodeTo === nodeFrom &&
      previous.to - previous.from === previous.nodeTo - previous.nodeFrom &&
      value.length === nodeTo - nodeFrom
    ) {
      previous.to = span.to;
      previous.nodeTo = nodeTo;
    } else this.spans.push(span);
    this.append(value);
  }

  private flushSpace() {
    if (this.space) {
      const { node, from, to } = this.space;
      this.write(node, from, to, " ");
      this.space = null;
    }
  }

  addText(node: Text, context: TextContext) {
    const value = node.data;
    if (!value.length) return;
    if (context.preserveSpace) {
      this.enter(context);
      this.flushSpace();
      this.write(node, 0, value.length, value);
      return;
    }
    // Ignore ReactMarkdown's formatting-only whitespace between blocks.
    // Within prose, reproduce CSS's collapsed spaces (including soft LF);
    // never collapse indentation or actual line breaks inside code.
    for (const match of value.matchAll(/[ \t\r\n\f]+|[^ \t\r\n\f]+/g)) {
      const part = match[0];
      const from = match.index;
      const to = from + part.length;
      if (/^[ \t\r\n\f]/.test(part)) {
        if (
          this.block?.block === context.block &&
          this.block.cell === context.cell &&
          this.last !== "\n" &&
          this.last !== "\t" &&
          !this.space
        )
          this.space = { node, from, to };
      } else {
        this.enter(context);
        this.flushSpace();
        this.write(node, from, to, part);
      }
    }
  }

  addBreak(context: TextContext) {
    this.enter(context);
    this.space = null;
    this.append("\n");
  }

  finish() {
    if (this.blocks.length) this.blocks.at(-1)!.to = this.length;
  }
}

function linearize(root: HTMLElement) {
  const builder = new TextBuilder();
  const context = contextReader(root);
  const walker = root.ownerDocument.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  // <br> has no text node. Merge its document order into the SHOW_TEXT
  // walk rather than ending up with unrelated words glued together.
  const breaks = [...root.querySelectorAll("br")];
  let index = 0;
  const addBreak = (element: Element) => {
    const owner = context(element);
    if (owner) builder.addBreak(owner);
  };
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    while (
      index < breaks.length &&
      breaks[index]!.compareDocumentPosition(node) & Node.DOCUMENT_POSITION_FOLLOWING
    )
      addBreak(breaks[index++]!);
    const owner = node.parentElement && context(node.parentElement);
    if (owner) builder.addText(node as Text, owner);
  }
  while (index < breaks.length) addBreak(breaks[index++]!);
  builder.finish();
  return builder;
}

function pointInSpan(span: TextSpan, offset: number): TranscriptDomPoint {
  const length = span.to - span.from;
  return {
    node: span.node,
    offset:
      span.nodeFrom + Math.round(((offset - span.from) / length) * (span.nodeTo - span.nodeFrom)),
  };
}

export class TranscriptTextMap {
  readonly text: string;
  readonly blocks: readonly TextInterval[];
  private readonly spans: readonly TextSpan[];
  private readonly range: Range;

  constructor(readonly root: HTMLElement) {
    const builder = linearize(root);
    this.text = builder.text;
    this.blocks = builder.blocks;
    this.spans = builder.spans;
    this.range = root.ownerDocument.createRange();
  }

  /** First span with start strictly greater than the linear offset. */
  private after(offset: number): number {
    let low = 0;
    let high = this.spans.length;
    while (low < high) {
      const mid = (low + high) >>> 1;
      if (this.spans[mid]!.from > offset) high = mid;
      else low = mid + 1;
    }
    return low;
  }

  offsetToDomPoint(
    offset: number,
    bias: "forward" | "backward" = "forward",
  ): TranscriptDomPoint | null {
    offset = Math.max(0, Math.min(this.text.length, offset));
    const index = this.after(offset);
    const left = this.spans[index - 1];
    const right = this.spans[index];
    const previous = this.spans[index - 2];
    if (!left) return right ? pointInSpan(right, right.from) : null;
    if (offset === left.from && bias === "backward" && previous?.to === offset)
      return pointInSpan(previous, offset);
    if (offset <= left.to) return pointInSpan(left, offset);
    // Virtual newline/tab: it has no text node of its own. Its two ends
    // nevertheless map to the real text on either side.
    if (right && bias === "forward") return pointInSpan(right, right.from);
    return pointInSpan(left, left.to);
  }

  /** Also accepts element-container points (e.g. a native drag finishing
   * between two inline nodes), not just Text nodes. */
  domPointToOffset(node: Node, nodeOffset: number): number | null {
    if (!this.root.contains(node) || !this.spans.length) return null;
    try {
      this.range.setStart(node, nodeOffset);
      this.range.collapse(true);
      let low = 0;
      let high = this.spans.length;
      while (low < high) {
        const mid = (low + high) >>> 1;
        const span = this.spans[mid]!;
        if (this.range.comparePoint(span.node, span.nodeTo) < 0) low = mid + 1;
        else high = mid;
      }
      const span = this.spans[low];
      if (!span) return this.text.length;
      if (span.node !== node || nodeOffset <= span.nodeFrom) return span.from;
      const share = (nodeOffset - span.nodeFrom) / (span.nodeTo - span.nodeFrom);
      return span.from + Math.round(share * (span.to - span.from));
    } catch {
      // React may replace a node between the last mutation and a pointer key.
      return null;
    }
  }

  sliceText(start: number, end: number): string {
    return this.text.slice(Math.min(start, end), Math.max(start, end));
  }

  /** The controller supplies a whole grapheme range. The default also
   * handles a surrogate pair for callers inspecting one code point. */
  charRect(
    offset: number,
    endOffset = offset + ((this.text.codePointAt(offset) ?? 0) > 0xffff ? 2 : 1),
  ): DOMRect | null {
    const start = this.offsetToDomPoint(offset);
    if (!start) return null;
    const span = this.spans[this.after(offset) - 1];
    const end = span && offset < span.to ? this.offsetToDomPoint(endOffset, "backward") : start;
    if (!end || !this.root.contains(start.node) || !this.root.contains(end.node)) return null;
    try {
      this.range.setStart(start.node, start.offset);
      this.range.setEnd(end.node, end.offset);
      const rects = [...this.range.getClientRects()];
      return (
        rects.find((rect) => rect.width > 0 && rect.height > 0) ??
        rects.find((rect) => rect.height > 0) ??
        null
      );
    } catch {
      return null;
    }
  }
}
