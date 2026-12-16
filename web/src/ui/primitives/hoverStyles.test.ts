import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ThemeProvider, type TooltipProps } from "@mui/material";
import { createMatrixTheme } from "../../theme";
import { resolvedTheme, themeForAppearance } from "../themes/registry";
import { UI_MOTION, UI_TYPE, UI_WEIGHT, uiSize, uiTokenReferences } from "../tokens/designTokens";
import { MicroBadge, MicroBadgeLine } from "./MicroBadge";
import { LoadingMark } from "./StatusBadge";
import { uiHoverBadge, uiHoverControl, uiHoverGhost, uiHoverRow } from "./hoverStyles";

const hover = (style: ReturnType<typeof uiHoverRow>) =>
  style["@media (hover: hover)"]["&:hover:not(:disabled)"];

test("every hover tier is fine-pointer enabled, disabled-safe and paint-only", () => {
  for (const mode of ["light", "dark"] as const) {
    const tokens = uiTokenReferences(mode);
    const styles = [
      uiHoverControl(tokens),
      uiHoverControl(tokens, "primary"),
      uiHoverControl(tokens, "danger"),
      uiHoverControl(tokens, "neutral", true),
      uiHoverGhost(tokens),
      uiHoverGhost(tokens, true),
      uiHoverRow(tokens, false),
      uiHoverRow(tokens, true),
      uiHoverBadge(tokens, { clickable: true }),
      uiHoverBadge(tokens, { clickable: false }),
    ];
    for (const style of styles) {
      assert.ok(style.transition.includes(UI_MOTION.instant));
      assert.deepEqual(Object.keys(style["@media (hover: hover)"]), ["&:hover:not(:disabled)"]);
      assert.ok(
        !JSON.stringify(style).includes(tokens.border.focusItem),
        "hover must not paint focus",
      );
      for (const key of Object.keys(hover(style))) {
        assert.ok(["bgcolor", "borderColor", "color"].includes(key), `${key} reflows geometry`);
      }
    }
    assert.deepEqual(hover(uiHoverControl(tokens)), {
      bgcolor: tokens.surface.hover,
      borderColor: tokens.border.strong,
      color: tokens.text.primary,
    });
    assert.equal(hover(uiHoverControl(tokens, "primary")).bgcolor, tokens.accent.solidHover);
    assert.equal(hover(uiHoverControl(tokens, "danger")).borderColor, tokens.tones.error.solid);
    assert.equal(hover(uiHoverGhost(tokens)).bgcolor, tokens.surface.hover);
    assert.equal(hover(uiHoverRow(tokens, false)).bgcolor, tokens.surface.hover);
    for (const selected of [
      uiHoverRow(tokens, true),
      uiHoverGhost(tokens, true),
      uiHoverControl(tokens, "neutral", true),
    ]) {
      assert.equal(hover(selected).bgcolor, tokens.element.selectedHover);
      assert.notEqual(hover(selected).bgcolor, tokens.surface.hover);
    }
    const clickable = uiHoverBadge(tokens, { clickable: true });
    const inspectable = uiHoverBadge(tokens, { clickable: false });
    assert.equal(clickable.cursor, "pointer");
    assert.equal(hover(clickable).borderColor, tokens.border.strong);
    assert.equal(inspectable.cursor, "default");
    assert.equal(hover(inspectable).borderColor, undefined);
  }
});

test("MicroBadge has canonical numeric geometry, optional tooltip, and inheriting LoadingMark ring", () => {
  for (const mode of ["light", "dark"] as const) {
    const theme = createMatrixTheme(resolvedTheme(themeForAppearance(mode)));
    const render = (tooltip?: boolean) =>
      renderToStaticMarkup(
        h(ThemeProvider, {
          theme,
          children: h(MicroBadge, {
            id: "test",
            label: "3 running",
            tone: "info",
            icon: h(LoadingMark, { tone: "accent", size: 10.5, decorative: true }),
            count: 3,
            tooltip,
          }),
        }),
      );
    const html = render(false);
    assert.doesNotMatch(html, /data-mui-internal-clone-element/);
    assert.match(render(), /data-mui-internal-clone-element/);
    assert.match(html, /aria-label="3 running"/);
    assert.match(html, /data-ui-micro-badge="info"/);
    for (const style of [
      `height:${uiSize(16)}`,
      `border-radius:${uiSize(4)}`,
      `padding-left:${uiSize(4)}`,
      `padding-right:${uiSize(4)}`,
      `gap:${uiSize(3)}`,
      `font-size:${UI_TYPE.xs}`,
      `font-weight:${UI_WEIGHT.strong}`,
      "font-variant-numeric:tabular-nums",
      "line-height:1",
      "color:var(--cb-status-info-fg)",
      "border-top-color:currentColor",
      "border-right-color:currentColor",
      uiSize(1.75),
      uiSize(10.5),
    ])
      assert.ok(html.includes(style), style);
  }
});

test("an aggregate MicroBadgeLine never mounts its hint slot, including folded overflow", () => {
  const TooltipSlot = ({ children }: TooltipProps) =>
    h("span", { "data-fixture-tooltip": "" }, children);
  const badges = Array.from({ length: 7 }, (_, index) => ({
    id: String(index),
    label: `Count ${index}`,
    count: index,
    tooltip: false,
  }));
  const aggregate = renderToStaticMarkup(
    h(MicroBadgeLine, { badges, max: 3, tooltipSlot: TooltipSlot }),
  );
  assert.match(aggregate, />\+4</);
  assert.doesNotMatch(aggregate, /data-fixture-tooltip|data-mui-internal-clone-element/);
  const independent = renderToStaticMarkup(
    h(MicroBadge, {
      id: "a",
      label: "One",
      count: 1,
      tooltipSlot: TooltipSlot,
    }),
  );
  assert.match(independent, /data-fixture-tooltip/);
});
