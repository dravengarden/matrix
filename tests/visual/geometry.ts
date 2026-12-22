import { type Page, test } from "@playwright/test";
import { expect } from "./harness.ts";

/** Nothing leaves the page sideways, touch controls are 44px, none overlap. */
export async function expectSoundGeometry(
  page: Page,
  state: string,
  smallTargets: readonly RegExp[],
): Promise<void> {
  const touch = test.info().project.name !== "desktop";
  const found = await page.evaluate((isTouch) => {
    const name = (node: Element): string =>
      (node.getAttribute("aria-label") ?? node.textContent ?? node.tagName).trim().slice(0, 50);
    const shown: { node: Element; rect: DOMRect }[] = [];
    for (const node of document.querySelectorAll(
      'button, a[href], [role="button"], [role="tab"], input:not([type="hidden"]), textarea',
    )) {
      const rect = node.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;
      if (rect.left < 0 || rect.top < 0 || rect.right > innerWidth || rect.bottom > innerHeight)
        continue;
      if (!node.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
      const top = document.elementFromPoint(
        (rect.left + rect.right) / 2,
        (rect.top + rect.bottom) / 2,
      );
      if (top === null || !node.contains(top)) continue;
      shown.push({ node, rect });
    }
    const overlaps: string[] = [];
    shown.forEach((a, index) => {
      for (const b of shown.slice(index + 1)) {
        // A button inside a text field's box is laid out there on purpose.
        if ([a, b].some(({ node }) => node.matches("input, textarea"))) continue;
        if (a.node.contains(b.node) || b.node.contains(a.node)) continue;
        const x = Math.min(a.rect.right, b.rect.right) - Math.max(a.rect.left, b.rect.left);
        const y = Math.min(a.rect.bottom, b.rect.bottom) - Math.max(a.rect.top, b.rect.top);
        if (x > 2 && y > 2) overlaps.push(`${name(a.node)} / ${name(b.node)}`);
      }
    });
    return {
      overflow: document.documentElement.scrollWidth - innerWidth,
      overlaps,
      small: isTouch
        ? shown
            // A tap anywhere in a field's box focuses its input.
            .map(({ node, rect }) => ({
              node,
              rect: node.closest(".MuiInputBase-root")?.getBoundingClientRect() ?? rect,
            }))
            .filter(({ rect }) => rect.width < 43.5 || rect.height < 43.5)
            .map(
              ({ node, rect }) =>
                `${name(node)} ${Math.round(rect.width)}x${Math.round(rect.height)}`,
            )
        : [],
    };
  }, touch);
  expect.soft(found.overflow, `${state}: sideways overflow`).toBeLessThanOrEqual(0);
  expect.soft(found.overlaps, `${state}: overlapping controls`).toEqual([]);
  expect
    .soft(
      found.small.filter((target) => !smallTargets.some((known) => known.test(target))),
      `${state}: touch targets under 44px`,
    )
    .toEqual([]);
}

/** Scrolled to its end, a list's lowest line is not behind bottom chrome. */
export async function expectLastRowClear(page: Page, text: string, state: string): Promise<void> {
  const clear = await page.getByText(text).evaluateAll((nodes) => {
    const shown = nodes.filter((node) => node.checkVisibility());
    let scroller = shown[0]?.parentElement ?? null;
    while (scroller && !/auto|scroll/.test(getComputedStyle(scroller).overflowY))
      scroller = scroller.parentElement;
    scroller?.scrollTo({ top: scroller.scrollHeight });
    const last = shown
      .map((node) => ({ node, rect: node.getBoundingClientRect() }))
      .sort((a, b) => b.rect.bottom - a.rect.bottom)[0];
    if (last === undefined) return ["not found"];
    const { node, rect } = last;
    return [rect.top + 2, rect.bottom - 2].map((y) => {
      const top = document.elementFromPoint(rect.left + Math.min(20, rect.width / 2), y);
      return top !== null && (node.contains(top) || top.contains(node))
        ? "clear"
        : `behind ${top?.outerHTML.slice(0, 160)} at ${Math.round(y)}`;
    });
  });
  expect.soft(clear, `${state}: last row is behind bottom chrome`).toEqual(["clear", "clear"]);
}
