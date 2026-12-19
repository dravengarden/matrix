import { test } from "bun:test";
import { strict as assert } from "node:assert";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { HintTooltip } from "../../HintTooltip";
import { resolveLayerTTitle } from "./LayerTTooltip";

test("[PERF-CI-04] resting lazy hint does not allocate the tooltip widget or alter anchor name", () => {
  let calls = 0;
  const anchor = createElement("button", { "aria-label": "Session" }, "Open");
  const html = renderToStaticMarkup(
    createElement(HintTooltip, {
      title: "Session",
      widget: () => {
        calls++;
        return "Full identity";
      },
      children: anchor,
    }),
  );
  assert.equal(calls, 0);
  assert.match(html, /aria-label="Session"/);
  assert.doesNotMatch(html, /Full identity/);
});

test("admitted lazy hint produces the identical React content as an eager widget", () => {
  const widget = createElement("div", { role: "note" }, "Full identity");
  let calls = 0;
  const factory = () => {
    calls++;
    return widget;
  };
  assert.equal(resolveLayerTTitle(factory, false), "");
  assert.equal(calls, 0);
  assert.equal(
    renderToStaticMarkup(resolveLayerTTitle(factory, true)),
    renderToStaticMarkup(resolveLayerTTitle(widget, true)),
  );
  assert.equal(calls, 1);
  assert.equal(resolveLayerTTitle("Native title", false), "Native title");
});

test("[ci-count] resting LayerTTooltip renders anchor directly without mounting MUI Tooltip or Popper", () => {
  const html = renderToStaticMarkup(
    createElement(HintTooltip, {
      title: "Action",
      shortcut: "Mod+K",
      detail: "Detail",
      children: createElement("button", { type: "button", "aria-label": "Action" }, "Go"),
    }),
  );
  assert.match(html, /^<button[^>]*aria-label="Action"[^>]*>Go<\/button>$/);
  assert.doesNotMatch(html, /role="tooltip"|MuiTooltip|MuiPopper|data-ui-layer-t/);
});
