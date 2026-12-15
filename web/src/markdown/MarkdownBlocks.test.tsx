import { spyOn, test } from "bun:test";
import assert from "node:assert/strict";
import { act, createElement } from "react";
import * as jsx from "react/jsx-runtime";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { Box, IconButton } from "@mui/material";
import ReactMarkdown from "react-markdown";
import { PrismAsyncLight } from "react-syntax-highlighter";
import MarkdownImpl from "../MarkdownImpl";
import { planBlocks } from "./MarkdownBlocks";

const prefix = Array.from({ length: 100 }, (_, i) => "Paragraph " + i + "\n\n").join("");
const fence = "```ts\nconst a = 1;";

// As in promptTyping, run the real React reconciler and replace unrelated MUI
// leaves. The host only needs text, attributes and child identity, no layout.
function hostNode(doc, tagName) {
  const children = [];
  return Object.assign(new EventTarget(), {
    nodeType: 1, ownerDocument: doc, tagName, children, style: {},
    setAttribute() {}, removeAttribute() {},
    appendChild(node) { children.push(node); },
    removeChild(node) { children.splice(children.indexOf(node), 1); },
    insertBefore(node, next) { children.splice(children.indexOf(next), 0, node); },
    querySelectorAll: () => children.flatMap((node) =>
      node.tagName === "PRE" ? [node] : node.querySelectorAll?.() ?? []),
  });
}

test("[ci-count] streaming parses 100 completed paragraphs once and highlights only the closed fence", () => {
  const doc = Object.assign(new EventTarget(), {
    createElement: (tag) => hostNode(doc, tag.toUpperCase()),
    createTextNode: (nodeValue) => ({ nodeType: 3, nodeValue }),
  });
  const host = hostNode(doc, "DIV");
  const globals = ["document", "window", "IS_REACT_ACT_ENVIRONMENT"].map(
    (key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)] as const,
  );
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  globalThis.document = doc;
  globalThis.window = Object.assign(new EventTarget(), { document: doc, HTMLIFrameElement: class {} });
  const inputs = [];
  let highlights = 0;
  let disabled;
  const render = (factory) => (type, props, key) => {
    if (type === ReactMarkdown) inputs.push(props.children);
    if (type === PrismAsyncLight) {
      highlights++;
      return createElement("code", null, props.children);
    }
    if (type === IconButton) {
      disabled = props.disabled;
      return null;
    }
    if (type === Box) return factory("div", { ref: props.ref, children: props.children }, key);
    return factory(type, props, key);
  };
  const { jsx: single, jsxs: multiple } = jsx;
  const spies = [spyOn(jsx, "jsx").mockImplementation(render(single)), spyOn(jsx, "jsxs").mockImplementation(render(multiple))];
  const root = createRoot(host);
  const update = (text, streaming = true) => act(() => root.render(createElement(MarkdownImpl, { text, streaming })));
  try {
    update(prefix);
    const content = host.children[0];
    const paragraphs = content.children.filter((node) => node.tagName === "DIV");
    assert.equal(paragraphs.length, 100);
    let text = prefix + fence;
    update(text);
    const pre = content.children.at(-1).children[0];
    assert.equal(pre.tagName, "PRE");
    pre.scrollLeft = 37;
    for (const delta of ["\n", "\n", "const b = ", "2;", "\n``"]) {
      text += delta;
      update(text);
      assert.equal(highlights, 0);
      assert.equal(disabled, true);
    }
    text += "`";
    update(text);
    assert.equal(highlights, 1);
    assert.equal(disabled, false);
    assert.equal(content.children.at(-1).children[0], pre);
    assert.equal(pre.scrollLeft, 37);
    update(text + "\n\nMore");
    assert.equal(highlights, 1);
    paragraphs.forEach((node, i) => assert.equal(content.children[2 * i], node));
    assert.equal(inputs.filter((input) => input.includes("Paragraph")).length, 1);
    update(text, false);
    assert.equal(inputs.at(-1), text);
    assert.equal(content.querySelectorAll()[0].scrollLeft, 37);
    const shape = (node) => [node.tagName, node.nodeValue, node.textContent, node.children?.map(shape)];
    const settled = shape(content);
    act(() => root.render(null));
    update(text, false);
    assert.deepEqual(settled, shape(host.children[0]));
  } finally {
    act(() => root.unmount());
    for (const spy of spies) spy.mockRestore();
    for (const [key, descriptor] of globals) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
  }
});

test("[ci-count] ambiguous documents use canonical Markdown even when syntax arrives late", () => {
  for (const suffix of [
    "[target]: https://example.org",
    "[^1]: note",
    "a | b\n---|---\n1 | 2",
    "- first\n\n- second",
    "    indented\n\n    code",
    "$$\nx\n\ny\n$$",
    "<div>\n\nhtml",
  ]) {
    const start = "See [link][target] and [^1].\n\n";
    const text = start + suffix;
    assert.deepEqual(planBlocks(text, planBlocks(start)), { prefix: [], tail: text });
    const render = (streaming) => renderToStaticMarkup(createElement(MarkdownImpl, { text, streaming }));
    assert.equal(render(true), render(false));
  }
});


test("[ci-count] safe slices preserve Markdown separators and invalidate on edits", () => {
  const start = "A **bold** paragraph.\n\n";
  const text = start + "The next paragraph.";
  const plan = planBlocks(text, planBlocks(start));
  assert.deepEqual(plan.prefix, [start]);
  assert.deepEqual(planBlocks("edited", plan), { prefix: [], tail: "edited" });
  const render = (streaming) => renderToStaticMarkup(createElement(MarkdownImpl, { text, streaming }));
  assert.equal(render(true), render(false));
});
