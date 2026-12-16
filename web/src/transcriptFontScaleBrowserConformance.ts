/** Loaded beside the built SPA by tools/transcript-font-scale-browser.ts.
 * Only browser controls and the real DOM are used: no alternate theme,
 * renderer, preference store or mock layout hook.
 */

import { FONT_SCALE_DEFAULT, FONT_SCALE_PRESETS, physicalFontScale } from "./readingSettings";
import { minTranscriptMarkdownFontPx } from "./transcript/transcriptScale";

type Surface = "desktop" | "mobile";
type Projection = "History" | "Explore";

const PRESETS = [100, ...FONT_SCALE_PRESETS.map((scale) => Math.round(scale * 100)), 100];
const SCROLLER = '[data-transcript-session="font-scale"]';
const BODY = "[data-transcript-message-body]";
const SETTINGS = "[data-desktop-settings-workbench], [data-settings-list]";
const FRAME = "[data-transcript-markdown-frame]";
const CONTENT = "[data-transcript-markdown-content]";
const USER = '[data-key="3"]';
const SETTLED = '[data-key="5"]';
const STREAM = '[data-key="6"]';

function query<T extends HTMLElement = HTMLElement>(
  selector: string,
  root: ParentNode = document,
): T {
  const node = root.querySelector<T>(selector);
  if (!node) throw new Error(`Missing ${selector}`);
  return node;
}

async function waitFor<T>(read: () => T | null | false, label: string): Promise<T> {
  for (let i = 0; i < 300; i++) {
    const value = read();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  const dialogs = [...document.querySelectorAll('[role="dialog"],[data-detent-sheet]')];
  throw new Error(
    `Timed out: ${label}; ${document.getElementById("root")?.textContent?.slice(0, 500)}; dialogs: ${dialogs.map((el) => el.textContent?.slice(0, 500)).join(" | ")}`,
  );
}

async function paint(): Promise<void> {
  await document.fonts.ready;
  await new Promise<void>((resolve) =>
    requestAnimationFrame(() =>
      requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
    ),
  );
}

function textByLabel(
  selector: string,
  label: string,
  root: ParentNode = document,
): HTMLElement | null {
  return (
    [...root.querySelectorAll<HTMLElement>(selector)].find(
      (el) => el.textContent?.trim() === label,
    ) ?? null
  );
}

async function clickSettingsScale(surface: Surface, percent: number): Promise<void> {
  if (surface === "desktop") {
    query('[data-desktop-global-action="settings"]').click();
    const panel = await waitFor(
      () => document.querySelector<HTMLElement>("[data-desktop-settings-workbench]"),
      "Settings Center",
    );
    const appearance = query<HTMLElement>('nav[aria-label="Settings sections"] button', panel);
    if (!appearance.textContent?.includes("Appearance"))
      throw new Error("Missing Appearance route");
    appearance.click();
    const button = await waitFor(
      () => panel.querySelector<HTMLElement>(`[data-settings-choice][aria-label="${percent}%"]`),
      `Font scale ${percent}%`,
    );
    button.click();
    await waitFor(() => button.getAttribute("aria-pressed") === "true", "active font-scale choice");
  } else {
    // The same Settings request used by the mobile Sessions drawer.
    globalThis.dispatchEvent(new CustomEvent("cowboy:open-app-settings", { detail: {} }));
    const reading = await waitFor(
      () => document.querySelector<HTMLElement>('[data-mobile-settings-route="reading"]'),
      "Reading layout",
    );
    reading.click();
    const select = await waitFor(
      () => document.querySelector<HTMLElement>("[data-settings-list] [role=combobox]"),
      "Font size dropdown",
    );
    select.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, button: 0 }));
    const option = await waitFor(
      () => textByLabel("[role=option]", `${percent}%`),
      "Font size option",
    );
    option.click();
  }
  await waitFor(
    () =>
      (localStorage.getItem("cowboy:font-scale") ?? String(FONT_SCALE_DEFAULT)) ===
      String(percent / 100),
    "persisted font scale",
  );
  await waitFor(
    () =>
      document.documentElement.style.getPropertyValue("--cowboy-font-scale").trim() ===
      String(physicalFontScale(percent / 100)),
    "global layout hook",
  );
  query('[aria-label^="Close settings"]').click();
  await waitFor(() => document.querySelector(SETTINGS) === null, "Settings closed");
  await paint();
}

async function projection(surface: Surface, next: Projection): Promise<void> {
  if (surface === "desktop") {
    const control = "[data-desktop-conversation-projection]";
    const button = await waitFor(
      () => document.querySelector<HTMLButtonElement>(`${control} button`),
      next,
    );
    if (!document.querySelector(`[data-desktop-conversation-projection="${next.toLowerCase()}"]`))
      button.click();
    await waitFor(
      () =>
        document.querySelector(`[data-desktop-conversation-projection="${next.toLowerCase()}"]`),
      `active ${next}`,
    );
  } else {
    query('[aria-label="options"]').click();
    const expand = await waitFor(
      () =>
        document.querySelector<HTMLElement>(
          '[aria-label="Expand queue and view"], [aria-label="Collapse queue and view"]',
        ),
      "Queue & view options",
    );
    if (expand.getAttribute("aria-expanded") !== "true") expand.click();
    const toggle = await waitFor(
      // MUI v7 uses the input slot; select the switch from its real labelled row.
      () =>
        textByLabel(
          ".MuiTypography-root",
          "Page view",
        )?.parentElement?.parentElement?.querySelector<HTMLInputElement>(
          'input[type="checkbox"]',
        ) ?? null,
      "Page view switch",
    );
    if (toggle.checked !== (next === "Explore")) toggle.click();
    await waitFor(() => toggle.checked === (next === "Explore"), `active ${next}`);
    query(
      '[data-detent-sheet] [aria-label="Close"], [aria-label="close session settings"]',
    ).click();
    await waitFor(() => !toggle.isConnected, "session settings closed");
  }
  await waitFor(
    () => document.querySelector(`${SCROLLER} ${STREAM}[data-streaming-row="true"] [data-md-root]`),
    "current streaming page",
  );
  await paint();
}

interface Glyph {
  fontSize: number;
  width: number;
  height: number;
}

function measureText(root: Element, sample: string): Glyph {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const start = node.textContent?.indexOf(sample) ?? -1;
    if (start < 0) continue;
    const range = document.createRange();
    range.setStart(node, start);
    range.setEnd(node, start + sample.length);
    const { width, height } = range.getBoundingClientRect();
    if (range.getClientRects().length !== 1 || width <= 0 || height <= 0)
      throw new Error(`Not a rendered single-line sample: ${sample}`);
    return { fontSize: parseFloat(getComputedStyle(node.parentElement!).fontSize), width, height };
  }
  throw new Error(`Missing sample ${sample} in ${root.textContent?.slice(0, 180)}`);
}

const SAMPLES = [
  ["prose", `${SETTLED} [data-md-p]`, "Reading prose"],
  ["heading", `${SETTLED} h1`, "Heading"],
  ["list", `${SETTLED} li`, "List item"],
  ["inline", `${SETTLED} [data-md-inline-code]`, "inlineCode"],
  ["code", `${SETTLED} pre`, "fencedCode"],
  ["table", `${SETTLED} td`, "Table cell"],
  ["user", `${USER} [data-md-p]`, "User prompt"],
  ["stream", `${STREAM} [data-md-p]`, "Streaming prose"],
  ["thought", "[data-thought-card] [data-md-p]", "Thinking sample"],
] as const;

function measureGlyphs(scroller: HTMLElement): Record<string, Glyph> {
  return Object.fromEntries(
    SAMPLES.map(([key, selector, sample]) => [key, measureText(query(selector, scroller), sample)]),
  );
}

function measureBoxes(scroller: HTMLElement): string[] {
  const errors: string[] = [];
  const column = scroller.getBoundingClientRect();
  const outsideX = (bounds: DOMRect, boundary: DOMRect): boolean =>
    bounds.left < boundary.left - 2 || bounds.right > boundary.right + 2;
  if (
    column.left < -2 ||
    column.right > innerWidth + 2 ||
    outsideX(column, scroller.parentElement!.getBoundingClientRect())
  ) {
    errors.push(
      `Transcript escaped its pane: ${column.left}..${column.right} in ${innerWidth}px viewport`,
    );
  }
  // Tables/code may pan within their own overflow:auto viewport, but never
  // widen the bubble or the column-reverse Transcript scroller.
  for (const el of [
    scroller,
    ...scroller.querySelectorAll<HTMLElement>(
      `${BODY}, ${BODY} [data-md-root], [data-markdown-table-scroll], [data-code-lines]`,
    ),
  ]) {
    if (
      el.scrollWidth > el.clientWidth + 2 &&
      !["auto", "scroll"].includes(getComputedStyle(el).overflowX)
    ) {
      errors.push(
        `horizontal overflow ${el.tagName}.${el.className}: ${el.scrollWidth}/${el.clientWidth}`,
      );
    }
    if (el === scroller) continue;
    const bounds = el.getBoundingClientRect();
    const parent = el.parentElement;
    if (parent && outsideX(bounds, parent.getBoundingClientRect())) {
      errors.push(`box extends outside parent: ${el.tagName}.${el.className}`);
    }
    if (outsideX(bounds, column))
      errors.push(`box extends outside the reader: ${el.tagName}.${el.className}`);
  }
  // The transformed content's *painted* box must fill exactly the normal-flow
  // frame; untransformed scrollWidth is intentionally larger than that box.
  for (const frame of scroller.querySelectorAll(
    `${FRAME}[data-transcript-markdown-frame="transform"]`,
  )) {
    const outer = frame.getBoundingClientRect();
    const inner = query(CONTENT, frame).getBoundingClientRect();
    if (Math.abs(outer.width - inner.width) > 1 || Math.abs(outer.height - inner.height) > 1)
      errors.push(
        `transform frame mismatch: ${outer.width}×${outer.height} vs ${inner.width}×${inner.height}`,
      );
  }
  for (const list of scroller.querySelectorAll<HTMLElement>(`${BODY} ol[data-md-list="true"]`)) {
    const listStyle = getComputedStyle(list);
    const padLeft = parseFloat(listStyle.paddingLeft);
    const fontSize = parseFloat(listStyle.fontSize);
    if (padLeft < fontSize * 1.75) {
      errors.push(`ordered list indent too tight for markers: ${padLeft}px at ${fontSize}px font`);
    }
  }
  for (const proseBlock of scroller.querySelectorAll<HTMLElement>(
    `${BODY} [data-md-p], ${BODY} [data-md-quote], ${BODY} [data-md-list] > li`,
  )) {
    const frame = proseBlock.closest(FRAME);
    const boundary = (
      frame && getComputedStyle(frame).display !== "contents" ? frame : proseBlock.closest(BODY)
    )?.getBoundingClientRect();
    if (!boundary) continue;
    const walker = document.createTreeWalker(proseBlock, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (!node.textContent?.trim()) continue;
      if (node.parentElement?.closest("pre, [data-markdown-table-scroll], .katex-display"))
        continue;
      const range = document.createRange();
      range.selectNodeContents(node);
      for (const rect of range.getClientRects()) {
        if (rect.width <= 0) continue;
        if (rect.left < boundary.left - 2 || rect.right > boundary.right + 2) {
          errors.push(
            `prose text clipped outside frame: ${rect.left.toFixed(1)}..${rect.right.toFixed(1)} vs ${boundary.left.toFixed(1)}..${boundary.right.toFixed(1)}`,
          );
          break;
        }
      }
    }
  }
  return errors;
}

function minimumFontProbe(): { small: Glyph; reference: Glyph } {
  const measure = (size: number) => {
    const probe = document.createElement("span");
    probe.style.cssText = `position:fixed;top:0;left:0;white-space:nowrap;font:${size}px Arial,sans-serif;visibility:hidden;`;
    probe.textContent = "Minimum font probe";
    document.body.append(probe);
    try {
      return measureText(probe, "Minimum font probe");
    } finally {
      probe.remove();
    }
  };
  return { small: measure(6), reference: measure(16) };
}

function lengthProbe(parent: HTMLElement, width: string): number {
  const probe = document.createElement("span");
  probe.style.cssText = `display:block;position:absolute;visibility:hidden;width:${width}`;
  parent.append(probe);
  try {
    return probe.getBoundingClientRect().width;
  } finally {
    probe.remove();
  }
}

function measureScale(scroller: HTMLElement, percent: number) {
  const root = document.documentElement;
  const md = query(`${SETTLED} [data-md-root]`, scroller);
  const content = query(CONTENT, query(SETTLED, scroller));
  const copyIcon = query<HTMLElement>(`${SETTLED} [aria-label="Copy code"] svg`, scroller);
  const user = query(`${USER} ${BODY}`, scroller);
  const userStyle = getComputedStyle(user);
  const userInsets = (
    ["paddingLeft", "paddingRight", "borderLeftWidth", "borderRightWidth"] as const
  ).reduce((sum, key) => sum + parseFloat(userStyle[key]), 0);
  return {
    percent,
    rootFont: getComputedStyle(root).fontSize,
    uiUnit: lengthProbe(document.body, "var(--matrix-ui-unit, var(--cowboy-ui-unit,1rem))"),
    zoom: getComputedStyle(content).zoom,
    transform: getComputedStyle(content).transform,
    scaleMode: content.parentElement?.getAttribute("data-transcript-markdown-frame"),
    mdFont: getComputedStyle(md).fontSize,
    bodyFont: getComputedStyle(query(`${SETTLED} ${BODY}`, scroller)).fontSize,
    columnWidth: scroller.getBoundingClientRect().width,
    glyphs: measureGlyphs(scroller),
    copyIconWidth: copyIcon.getBoundingClientRect().width,
    // Explicitly unit-sized descendant (the same sizing algebra as glyphSize
    // and nested MUI icon slots), not just an em-sized copy icon.
    nestedTokenWidth: lengthProbe(md, "calc(1.125 * var(--matrix-ui-unit, var(--cowboy-ui-unit,1rem)))"),
    userInteriorWidth: user.getBoundingClientRect().width - userInsets,
    overflow: measureBoxes(scroller),
  };
}

type Measurement = ReturnType<typeof measureScale>;

function checkNear(
  errors: string[],
  label: string,
  actual: number,
  expected: number,
  tolerance: number,
): void {
  if (!Number.isFinite(actual) || Math.abs(actual - expected) > tolerance)
    errors.push(
      `${label}: ${actual.toFixed(2)}, expected ${expected.toFixed(2)} ±${tolerance.toFixed(2)}`,
    );
}

function checkProjection(
  rows: Measurement[],
  mode: Projection,
  expectTransform: boolean,
  surface: Surface,
  floor: number,
): string[] {
  const baseline = rows[0]!;
  const errors: string[] = [];
  for (const row of rows) {
    const scale = row.percent / 100;
    const label = `${mode} ${row.percent}%`;
    const physical = physicalFontScale(scale);
    const expectedMode = expectTransform
      ? "transform"
      : minTranscriptMarkdownFontPx(surface, physical) < floor - 0.1
        ? "zoom"
        : "native";
    if (row.scaleMode !== expectedMode)
      errors.push(`${label}: expected ${expectedMode}, got ${row.scaleMode}`);
    checkNear(errors, `${label} UI unit`, row.uiUnit, 16 * physical, 0.1);
    for (const [key, glyph] of Object.entries(row.glyphs)) {
      const full = baseline.glyphs[key]!;
      // One rendered-glyph width, not CSSOM's unzoomed computed font-size.
      // Permit pixel/grid hinting at small sizes, not a font-floor plateau.
      checkNear(
        errors,
        `${label} ${key} width`,
        glyph.width,
        full.width * scale,
        Math.max(1.25, full.width * 0.025),
      );
      checkNear(errors, `${label} ${key} height`, glyph.height, full.height * scale, 2);
    }
    checkNear(
      errors,
      `${label} copy icon`,
      row.copyIconWidth,
      baseline.copyIconWidth * scale,
      0.75,
    );
    checkNear(errors, `${label} nested token`, row.nestedTokenWidth, 18 * physical, 0.25);
    checkNear(
      errors,
      `${label} compact user bubble`,
      row.userInteriorWidth,
      row.glyphs.user!.width,
      2,
    );
    errors.push(...row.overflow.map((error) => `${label}: ${error}`));
  }
  return errors;
}

async function verifySelection(scroller: HTMLElement): Promise<string[]> {
  const errors: string[] = [];
  const previous = scroller.scrollTop;
  const follow = document.querySelector<HTMLElement>('[data-ui-follow-state="following"] button');
  follow?.click();
  await paint();
  try {
    for (const selector of ["h1", "[data-md-p]", "li"]) {
      const element = query(`${SETTLED} ${selector}`, scroller);
      element.scrollIntoView({ block: "center", behavior: "instant" });
      await paint();
      const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
      const node = walker.nextNode();
      if (!node) throw new Error(`No text in ${selector}`);
      const range = document.createRange();
      range.selectNodeContents(node);
      for (const rect of range.getClientRects()) {
        const x = (rect.left + rect.right) / 2;
        const y = (rect.top + rect.bottom) / 2;
        const hit = document.caretRangeFromPoint
          ? document.caretRangeFromPoint(x, y)?.startContainer
          : document.caretPositionFromPoint(x, y)?.offsetNode;
        if (hit !== node)
          errors.push(
            `Selection hit wrong text in ${selector} at ${x},${y}: ${hit?.textContent?.slice(0, 40)}; viewport ${scroller.getBoundingClientRect().top}..${scroller.getBoundingClientRect().bottom}`,
          );
      }
    }
  } finally {
    scroller.scrollTop = previous;
    follow?.click();
    await paint();
  }
  return errors;
}

async function verifyStreamGrowth(scroller: HTMLElement, mode: Projection): Promise<string[]> {
  const frame = query(`${STREAM} ${FRAME}`, scroller);
  const content = query(CONTENT, frame);
  const before = content.getBoundingClientRect().height;
  const marker = `${mode} growth`;
  const response = await fetch(`/fixture/stream?marker=${encodeURIComponent(marker)}`, {
    method: "POST",
  });
  if (!response.ok) throw new Error("Fixture could not stream a message");
  await waitFor(
    () => content.textContent?.includes(marker) ?? false,
    "live chunk appended to the same Markdown",
  );
  await paint();
  if (!frame.isConnected || content.getBoundingClientRect().height <= before)
    throw new Error("The streaming Markdown frame did not grow in place");
  return measureBoxes(scroller);
}

/** Standalone conformance fixtures set only the root font size. They must not
 * pick up a fixed 100% reading size in the absence of product scale variables.
 */
async function verifyStandaloneRemFallback(scroller: HTMLElement): Promise<string[]> {
  const root = document.documentElement;
  const names = [
    "--cowboy-font-scale",
    "--cowboy-ui-unit",
    "--cowboy-transcript-zoom",
    "--matrix-transcript-layout-unit",
  ];
  const previous = names.map((name) => root.style.getPropertyValue(name));
  const previousFont = root.style.fontSize;
  const errors: string[] = [];
  try {
    for (const name of names) root.style.removeProperty(name);
    const prose = query(`${SETTLED} [data-md-p]`, scroller);
    const sample = "Reading prose";
    let full: Glyph | undefined;
    for (const px of [16, 12.8, 20, 16]) {
      root.style.fontSize = `${px}px`;
      await paint();
      const glyph = measureText(prose, sample);
      full ??= glyph;
      // There is no zoom here, so CSSOM must follow rem exactly. WebKit's
      // unzoomed glyph advances can round to the device pixel grid: allow
      // half a pixel per character in the Range, not a minimum-font plateau.
      checkNear(
        errors,
        `standalone rem font ${px}px`,
        glyph.fontSize,
        (full.fontSize * px) / 16,
        0.1,
      );
      checkNear(
        errors,
        `standalone rem glyph ${px}px`,
        glyph.width,
        (full.width * px) / 16,
        Math.max(1.5, sample.length * 0.5),
      );
    }
  } finally {
    root.style.fontSize = previousFont;
    names.forEach((name, index) => {
      if (previous[index]) root.style.setProperty(name, previous[index]!);
    });
  }
  return errors;
}

function verifyNestedScrollers(scroller: HTMLElement): string[] {
  const errors: string[] = [];
  for (const selector of [`${SETTLED} pre`, `${SETTLED} [data-markdown-table-scroll]`]) {
    const el = query(selector, scroller);
    if (el.scrollWidth <= el.clientWidth + 2) {
      errors.push(`Expected fixture to exercise internal horizontal scrolling: ${selector}`);
      continue;
    }
    const previous = el.scrollLeft;
    el.scrollLeft = 12;
    if (el.scrollLeft === 0) errors.push(`Horizontal scroll was lost: ${selector}`);
    el.scrollLeft = previous;
  }
  return errors;
}

/** A background-clip:text on an ancestor cannot paint into a transformed
 * stacking context. Check the real active thought's mask, not just its
 * non-zero layout bounds (transparent text still has a Range).
 */
async function verifyStreamingThoughtPaint(): Promise<string[]> {
  const response = await fetch("/fixture/thought", { method: "POST" });
  if (!response.ok) throw new Error("Fixture could not stream a thought");
  const content = await waitFor(() => {
    const el = document.querySelector<HTMLElement>(`[data-thought-step-current="true"] ${CONTENT}`);
    return el?.textContent?.includes("Live thought paint") ? el : null;
  }, "active thought Markdown");
  await paint();
  const style = getComputedStyle(content);
  const owner = content.closest("[data-thought-step-content]")!;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (reduced) {
    return style.color === "rgba(0, 0, 0, 0)" ? ["Reduced-motion thought text is transparent"] : [];
  }
  return style.backgroundClip !== "text" ||
    style.backgroundImage === "none" ||
    getComputedStyle(owner).backgroundClip === "text"
    ? ["Streaming thought gradient masks the wrong paint context"]
    : [];
}

export async function runTranscriptFontScaleBrowserConformance(
  surface: Surface,
  floor: number,
  expectTransform: boolean,
) {
  const minimumFont = minimumFontProbe();
  const errors: string[] = [];
  checkNear(
    errors,
    "browser minimum-font preference (measured)",
    minimumFont.small.width / minimumFont.reference.width,
    Math.max(6, floor) / 16,
    0.05,
  );
  await waitFor(
    () => document.querySelector(`${SCROLLER} ${STREAM}[data-streaming-row="true"] [data-md-root]`),
    "live Transcript",
  );
  await waitFor(() => document.querySelector(`${SCROLLER} ${SETTLED} pre`), "fenced code");
  if (
    document.documentElement.style.getPropertyValue("--cowboy-font-scale") !==
    String(physicalFontScale(FONT_SCALE_DEFAULT))
  )
    throw new Error("Fresh profile did not mount the default font scale");
  if (surface === "desktop") query("[data-ui-conversation-reader]");
  else if (document.querySelector("[data-ui-conversation-reader]"))
    throw new Error("Expected the real Mobile surface");
  const measurements = [];
  for (const mode of ["History", "Explore"] as const) {
    await projection(surface, mode);
    const scroller = query(SCROLLER);
    const settled = query(`${SETTLED} ${CONTENT}`, scroller);
    const streaming = query(`${STREAM} ${CONTENT}`, scroller);
    const rows = [];
    for (const percent of PRESETS) {
      await clickSettingsScale(surface, percent);
      if (!settled.isConnected || !streaming.isConnected)
        throw new Error("Font scale remounted a message");
      rows.push(measureScale(scroller, percent));
      if (rows.at(-1)?.scaleMode === "native") errors.push(...(await verifySelection(scroller)));
      if (percent === 100 && rows.length === 1)
        errors.push(...(await verifyStreamGrowth(scroller, mode)));
    }
    errors.push(...checkProjection(rows, mode, expectTransform, surface, floor));
    errors.push(...verifyNestedScrollers(scroller));
    measurements.push({ mode, rows });
  }
  if (floor === 0) errors.push(...(await verifyStandaloneRemFallback(query(SCROLLER))));
  errors.push(...(await verifyStreamingThoughtPaint()));
  return { surface, floor, viewport: [innerWidth, innerHeight], minimumFont, measurements, errors };
}
