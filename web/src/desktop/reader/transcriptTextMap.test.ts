import { test } from "bun:test";
import assert from "node:assert/strict";
import { TranscriptTextMap } from "./transcriptTextMap";

// A small test double for the APIs the linearizer actually uses. Bun's web
// tests intentionally have no DOM; real Range geometry is exercised by the
// isolated Desktop browser gate. This fixture gives every DOM point a
// document-order rank (including element-container Selection endpoints).
type Style = Partial<
  Pick<CSSStyleDeclaration, "display" | "visibility" | "userSelect" | "whiteSpace">
>;

class FakeText {
  parentElement: FakeElement | null = null;
  order = 0;
  points: number[] = [];
  constructor(readonly data: string) {}
}

class FakeElement {
  parentElement: FakeElement | null = null;
  order = 0;
  points: number[] = [];
  readonly children: (FakeElement | FakeText)[];
  ownerDocument!: Document;
  constructor(
    readonly tagName: string,
    readonly style: Style,
    readonly marked: string[],
    children: (FakeElement | FakeText | string)[],
  ) {
    this.children = children.map((child) =>
      typeof child === "string" ? new FakeText(child) : child,
    );
    for (const child of this.children) child.parentElement = this;
  }

  contains(node: FakeElement | FakeText): boolean {
    return (
      node === this ||
      this.children.some(
        (child) => child === node || (child instanceof FakeElement && child.contains(node)),
      )
    );
  }

  matches(selectors: string): boolean {
    return selectors
      .split(", ")
      .some(
        (selector) => selector.toUpperCase() === this.tagName || this.marked.includes(selector),
      );
  }

  querySelectorAll(tag: string): FakeElement[] {
    return this.children.flatMap((child) =>
      child instanceof FakeElement
        ? [...(child.tagName === tag.toUpperCase() ? [child] : []), ...child.querySelectorAll(tag)]
        : [],
    );
  }

  compareDocumentPosition(other: FakeElement | FakeText) {
    return other.order > this.order ? 4 : 2;
  }
}

const e = (tag: string, ...children: (FakeElement | FakeText | string)[]) =>
  new FakeElement(tag.toUpperCase(), {}, [], children);
const styled = (tag: string, style: Style, ...children: (FakeElement | FakeText | string)[]) =>
  new FakeElement(tag.toUpperCase(), style, [], children);
const marked = (tag: string, selector: string, ...children: (FakeElement | FakeText | string)[]) =>
  new FakeElement(tag.toUpperCase(), {}, [selector], children);
const t = (data: string) => new FakeText(data);

function fixture(
  body: FakeElement,
  run: (map: TranscriptTextMap, info: { ranges: number; measured: number[][] }) => void,
) {
  const texts: FakeText[] = [];
  let position = 0;
  const assign = (node: FakeElement | FakeText) => {
    node.order = position++;
    node.points = [position++];
    if (node instanceof FakeText) {
      texts.push(node);
      for (let at = 0; at < node.data.length; at++) node.points.push(position++);
    } else {
      for (const child of node.children) {
        assign(child);
        node.points.push(position++);
      }
    }
  };
  assign(body);
  const info = { ranges: 0, measured: [] as number[][] };
  const doc = {
    defaultView: {
      getComputedStyle(node: FakeElement) {
        return { ...node.style, getPropertyValue: () => "" };
      },
    },
    createTreeWalker() {
      let index = 0;
      return { nextNode: () => texts[index++] ?? null };
    },
    createRange() {
      info.ranges++;
      let start = 0;
      let end = 0;
      return {
        setStart(node: FakeElement | FakeText, offset: number) {
          start = node.points[offset]!;
          end = Math.max(start, end);
        },
        setEnd(node: FakeElement | FakeText, offset: number) {
          end = node.points[offset]!;
        },
        collapse() {
          end = start;
        },
        comparePoint(node: FakeElement | FakeText, offset: number) {
          const point = node.points[offset]!;
          return point < start ? -1 : point > end ? 1 : 0;
        },
        getClientRects() {
          info.measured.push([start, end]);
          return [{ top: 0, left: 0, right: 10, bottom: 16, width: 10, height: 16 }];
        },
      };
    },
  } as unknown as Document;
  body.ownerDocument = doc;
  const oldNode = globalThis.Node;
  const oldFilter = globalThis.NodeFilter;
  Object.defineProperty(globalThis, "Node", {
    configurable: true,
    value: { DOCUMENT_POSITION_FOLLOWING: 4 },
  });
  Object.defineProperty(globalThis, "NodeFilter", { configurable: true, value: { SHOW_TEXT: 4 } });
  try {
    run(new TranscriptTextMap(body as unknown as HTMLElement), info);
  } finally {
    if (oldNode === undefined) Reflect.deleteProperty(globalThis, "Node");
    else Object.defineProperty(globalThis, "Node", { configurable: true, value: oldNode });
    if (oldFilter === undefined) Reflect.deleteProperty(globalThis, "NodeFilter");
    else Object.defineProperty(globalThis, "NodeFilter", { configurable: true, value: oldFilter });
  }
}

test("Markdown prose, CJK, lists, code and table rows form one text map without chrome", () => {
  const root = e(
    "div",
    e("p", "Hello ", e("strong", "世界"), " \n ", e("code", "foo_bar()")),
    "\n",
    e("button", "Copy"),
    marked("span", "[data-message-action-bar]", "Fork"),
    marked("span", "[aria-hidden='true']", "aria"),
    marked("span", ".matrix-copy-btn", "Copy code"),
    styled("span", { userSelect: "none" }, "no selection"),
    styled("span", { display: "none" }, "hidden"),
    e("h2", "Heading"),
    e("ul", e("li", "one"), e("li", "two")),
    e(
      "pre",
      e(
        "code",
        styled("span", { display: "block" }, "const x = "),
        e("span", "'中';\n  x++;\n"),
        styled("span", { display: "none" }, "123"),
      ),
    ),
    e("table", e("tr", e("th", e("div", "A")), e("th", "B")), e("tr", e("td", "C"), e("td", "D"))),
  );
  fixture(root, (map) => {
    assert.equal(
      map.text,
      "Hello 世界 foo_bar()\nHeading\none\ntwo\nconst x = '中';\n  x++;\nA\tB\nC\tD",
    );
    assert.deepEqual(
      map.blocks.map(({ from, to }) => map.sliceText(from, to)),
      [
        "Hello 世界 foo_bar()",
        "Heading",
        "one",
        "two",
        "const x = '中';\n  x++;\n",
        "A\tB",
        "C\tD",
      ],
    );
  });
});

test("block wrappers, nested blocks, hard breaks and preserved whitespace are distinct", () => {
  const root = e(
    "div",
    e("blockquote", e("p", "  Quote\t with \n spaces  "), e("p", "then", e("br"), "after")),
    e("div", e("span", "wrapper\u00a0text")),
    styled("div", { whiteSpace: "pre-wrap" }, "  a\n b "),
  );
  fixture(root, (map) => {
    assert.equal(map.text, "Quote with spaces\nthen\nafter\nwrapper\u00a0text\n  a\n b ");
  });
});

test("linear offsets round-trip real DOM points across inline seams, virtual LF and collapsed spaces", () => {
  const first = t("ab  \n cd");
  const middle = t("世界");
  const next = t("💡code");
  const p = e("p", first, e("em", middle));
  const second = e("p", next);
  const body = e("div", p, "\n", second);
  fixture(body, (map) => {
    assert.equal(map.text, "ab cd世界\n💡code");
    const chinese = map.text.indexOf("世");
    const newline = map.text.indexOf("\n");
    const code = newline + 1;
    assert.equal(map.offsetToDomPoint(chinese)?.node, middle as unknown as Text);
    assert.equal(map.offsetToDomPoint(chinese, "backward")?.node, first as unknown as Text);
    assert.equal(map.offsetToDomPoint(chinese, "backward")?.offset, first.data.length);
    assert.deepEqual(map.offsetToDomPoint(newline), { node: middle as unknown as Text, offset: 2 });
    assert.deepEqual(map.offsetToDomPoint(code), { node: next as unknown as Text, offset: 0 });
    assert.equal(map.domPointToOffset(first as unknown as Node, 2), 2);
    assert.equal(map.domPointToOffset(first as unknown as Node, 6), 3);
    assert.equal(map.domPointToOffset(middle as unknown as Node, 1), chinese + 1);
    assert.equal(map.domPointToOffset(second as unknown as Node, 0), code);
    assert.equal(map.domPointToOffset(body as unknown as Node, 2), code);
    assert.equal(map.domPointToOffset(t("other") as unknown as Node, 0), null);
    for (const offset of [
      0,
      1,
      2,
      3,
      chinese,
      chinese + 1,
      newline,
      code,
      code + 2,
      map.text.length,
    ]) {
      const point = map.offsetToDomPoint(offset)!;
      assert.equal(map.domPointToOffset(point.node, point.offset), offset, `offset ${offset}`);
    }
    assert.equal(map.sliceText(code + 2, chinese), "世界\n💡");
  });
});

test("charRect reuses a single Range and measures whole UTF-16 graphemes, not intervening UI", () => {
  const first = t("文");
  const emoji = t("💡a");
  const root = e("div", e("p", first, e("button", "ignore"), emoji));
  fixture(root, (map, info) => {
    assert.equal(map.text, "文💡a");
    assert(map.charRect(0));
    assert(map.charRect(1));
    assert(map.charRect(3));
    assert.equal(info.ranges, 1);
    assert.deepEqual(info.measured, [
      [first.points[0], first.points[1]],
      [emoji.points[0], emoji.points[2]],
      [emoji.points[2], emoji.points[3]],
    ]);
  });
});

test("empty or UI-only messages expose no DOM caret points", () => {
  fixture(e("div", e("button", "copy"), "  \n"), (map) => {
    assert.equal(map.text, "");
    assert.equal(map.offsetToDomPoint(0), null);
    assert.equal(map.charRect(0), null);
  });
});
