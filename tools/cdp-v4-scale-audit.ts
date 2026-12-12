/** Desktop v4 production scale/layout evidence. Run through just v4-scale-audit.
 * Only CowboyLiveApp stories are measured, in a disposable browser context. */
import { mkdir, writeFile, readFile } from "node:fs/promises";
import { CdpSession, MOD } from "./cdp-v4-keyboard-client.ts";
import {
  FONT_SCALE_DEFAULT,
  FONT_SCALE_PRESETS,
  physicalFontScale,
  readingSettingsFixture,
} from "../web/src/readingSettings.ts";

type Item = {
  path: string;
  component: string;
  sizes: Record<string, number>;
  issues: string[];
  example?: string;
};
type Control = { item: Item; element: Element; rect: DOMRect };
type Finding = {
  rule: string;
  component: string;
  path: string;
  problem: string;
  cases: string[];
  example?: string;
};
const findings = new Map<string, Finding>();
function flag(
  rule: string,
  component: string,
  path: string,
  problem: string,
  context: string,
  example?: string,
) {
  const key = JSON.stringify([rule, component, path, problem]);
  if (rule === "R2" && !findings.has(key))
    console.error(`R2 ${context} ${component}: ${problem}`, example ?? path);
  const entry = findings.get(key) ?? {
    rule,
    component,
    path,
    problem,
    cases: [],
    ...(example ? { example } : {}),
  };
  if (!entry.cases.includes(context)) entry.cases.push(context);
  findings.set(key, entry);
}

function clipBounds(e: Element, r: DOMRect, allowTextClamp: boolean) {
  let clipped = false;
  // Fixed-position portal ancestors escape layout clipping. Scrollable
  // viewports deliberately crop their contents and allow reaching them by
  // scrolling. Hidden/non-scrolling bounds must not crop live controls.
  let boundary = { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
  let visual = { left: r.left, right: r.right, top: r.top, bottom: r.bottom };
  for (let p = e.parentElement; p; p = p.parentElement) {
    const style = getComputedStyle(p);
    const b = p.getBoundingClientRect();
    if (/auto|scroll/.test(style.overflowX)) {
      visual.left = Math.max(visual.left, b.left);
      visual.right = Math.min(visual.right, b.right);
    } else if (/hidden|clip/.test(style.overflowX) && b.width) {
      boundary = {
        ...boundary,
        left: Math.max(boundary.left, b.left),
        right: Math.min(boundary.right, b.right),
      };
    }
    if (
      /auto|scroll/.test(style.overflowY) ||
      (allowTextClamp && Number.parseInt(style.webkitLineClamp, 10) > 0)
    ) {
      visual.top = Math.max(visual.top, b.top);
      visual.bottom = Math.min(visual.bottom, b.bottom);
    } else if (/hidden|clip/.test(style.overflowY) && b.height) {
      boundary = {
        ...boundary,
        top: Math.max(boundary.top, b.top),
        bottom: Math.min(boundary.bottom, b.bottom),
      };
    }
    if (visual.right <= visual.left || visual.bottom <= visual.top) clipped = true;
    if (style.position === "fixed") break;
  }
  return { clipped, boundary, visual };
}

function paintedRect(element: Element): DOMRect {
  const r = element.getBoundingClientRect();
  // The MUI circular progress indicator rotates a square SVG viewBox.
  // Rotation expands that square's DOM bounding box, not the painted
  // circular track. Measure the circle's actual layout diameter.
  if (
    element.matches("svg.MuiCircularProgress-svg") &&
    element.clientWidth > 0 &&
    element.clientWidth === element.clientHeight
  ) {
    const size = element.clientWidth;
    return new DOMRect(r.x + (r.width - size) / 2, r.y + (r.height - size) / 2, size, size);
  }
  return r;
}

// ChromeAction/Action use pseudo-elements to extend the hit target. Those
// increase scrollWidth without painting any clipped label or icon. Verify
// actual text/child geometry before calling it a visual overflow.
function contentOverflows(e: Element, r: DOMRect): boolean {
  if (e.scrollWidth <= e.clientWidth + 2 || !e.clientWidth) return false;
  const left = r.left + e.clientLeft;
  const right = left + e.clientWidth;
  const outside = (b: DOMRect) => b.width > 0 && (b.left < left - 2 || b.right > right + 2);
  for (const node of e.childNodes) {
    if (node instanceof Element) {
      if (
        !/absolute|fixed/.test(getComputedStyle(node).position) &&
        outside(node.getBoundingClientRect())
      )
        return true;
    } else if (node.nodeType === Node.TEXT_NODE && node.textContent?.trim()) {
      const range = document.createRange();
      range.selectNodeContents(node);
      if ([...range.getClientRects()].some(outside)) return true;
    }
  }
  return false;
}

// Serialized into the isolated page (no closure dependencies).
function measure(): Item[] {
  const items: Item[] = [];
  const selector = (e: Element): string => {
    const tag = e.localName;
    if (!e.parentElement) return tag;
    const siblings = [...e.parentElement.children].filter((s) => s.localName === tag);
    return (
      selector(e.parentElement) + " > " + tag + ":nth-of-type(" + (siblings.indexOf(e) + 1) + ")"
    );
  };
  const controls: Control[] = [];
  for (const e of document.querySelectorAll("body *")) {
    if (e.parentElement?.closest("svg") || e.closest("script,style")) continue;
    const r = paintedRect(e);
    const c = getComputedStyle(e);
    if (
      !r.width ||
      !r.height ||
      c.visibility !== "visible" ||
      e.closest(
        "[hidden],[inert],[data-ui-fold-measurer],[data-ui-strip-measure],.cm-announced,.MuiTouchRipple-root,.MuiModal-hidden,.cm-measure",
      )
    )
      continue;
    if (!e.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    // A covered layer has no interactive geometry to inspect; measure the
    // background at rest and the dialog when it is the topmost surface.
    if (e.closest('[aria-hidden="true"]:not(svg):not([role="img"])')) continue;
    const interactive = e.matches(
      "button,a,input,textarea,select,[role=button],[role=tab],[role=menuitem],[role=combobox]",
    );
    const { clipped, boundary, visual } = clipBounds(e, r, !interactive);
    if (clipped) continue;
    const ownText = [...e.childNodes]
      .filter((n) => n.nodeType === 3)
      .map((n) => n.textContent ?? "")
      .join("")
      .trim();
    const glyph =
      e.matches("svg,img,[role=img]") ||
      (!e.children.length &&
        !ownText &&
        c.borderRadius !== "0px" &&
        c.backgroundColor !== "rgba(0, 0, 0, 0)");
    const sizes: Record<string, number> = {};
    if (ownText || e.matches("input,textarea") || glyph) sizes.fontSize = parseFloat(c.fontSize);
    if (glyph) {
      sizes.width = r.width;
      sizes.height = r.height;
    }
    if (interactive) sizes.height = r.height;
    if (e.matches("[data-ui-keycap],[data-ui-status-glyph],[data-ui-status-badge]")) {
      sizes.width = r.width;
      sizes.height = r.height;
    }
    if (ownText || interactive || glyph) {
      for (const prop of [
        "paddingLeft",
        "paddingRight",
        "paddingTop",
        "paddingBottom",
        "columnGap",
        "rowGap",
      ] as const) {
        const n = parseFloat(c[prop]);
        if (n > 1) sizes[prop] = n;
      }
    }
    let owner: Element | null = e;
    let component = "";
    while (owner && !component) {
      component =
        [...owner.attributes].find(
          (a) =>
            a.name.startsWith("data-ui-") ||
            a.name.startsWith("data-desktop-") ||
            a.name.startsWith("data-tool-"),
        )?.name ?? "";
      if (!component) component = owner.getAttribute("aria-label") ?? "";
      owner = owner.parentElement;
    }
    const item: Item = {
      path: selector(e),
      component: component || e.localName,
      sizes,
      issues: [],
    };
    const overflow = e.scrollWidth > e.clientWidth + 2;
    if (
      (interactive || ownText) &&
      contentOverflows(e, r) &&
      !/auto|scroll/.test(c.overflowX) &&
      c.textOverflow !== "ellipsis" &&
      e.clientWidth
    )
      item.issues.push("horizontal overflow");
    if (overflow && c.textOverflow === "ellipsis" && ownText.length >= 3) {
      const ctx = document.createElement("canvas").getContext("2d")!;
      ctx.font = c.font;
      if (
        ctx.measureText(ownText.slice(0, 3) + "…").width >
        e.clientWidth - parseFloat(c.paddingLeft) - parseFloat(c.paddingRight)
      )
        item.issues.push("ellipsis leaves fewer than 3 characters");
    }
    if (
      (interactive ||
        glyph ||
        ownText ||
        e.matches("[data-ui-overlay],[role=dialog],[role=menu]")) &&
      (visual.left < boundary.left - 2 ||
        visual.right > boundary.right + 2 ||
        visual.top < boundary.top - 2 ||
        visual.bottom > boundary.bottom + 2)
    )
      item.issues.push("clipped by a non-scrolling boundary");
    if (
      e.matches("[data-ui-overlay],[role=dialog],[role=menu]") &&
      (r.width > innerWidth + 2 || r.height > innerHeight + 2)
    )
      item.issues.push("overlay exceeds viewport");
    if (interactive && !e.matches("[disabled],[aria-disabled=true]"))
      controls.push({ item, element: e, rect: r });
    if (item.issues.length)
      item.example = JSON.stringify({
        element: e.outerHTML.slice(0, 300),
        rect: r.toJSON(),
        boundary,
        visual,
        width: [e.clientWidth, e.scrollWidth],
        text: ownText.slice(0, 120),
      });
    if (Object.keys(sizes).length || item.issues.length || interactive) items.push(item);
  }
  checkOverlaps(controls);
  return items;
}

function checkOverlaps(controls: Control[]) {
  for (let i = 0; i < controls.length; i++) {
    const a = controls[i]!;
    for (const b of controls.slice(i + 1)) {
      if (a.element.contains(b.element) || b.element.contains(a.element)) continue;
      const x = Math.max(a.rect.left, b.rect.left),
        y = Math.max(a.rect.top, b.rect.top);
      if (
        Math.min(a.rect.right, b.rect.right) - x <= 2 ||
        Math.min(a.rect.bottom, b.rect.bottom) - y <= 2
      )
        continue;
      // Do not count covered background controls as overlapping a modal.
      const stack = document.elementsFromPoint(x + 1, y + 1);
      if (stack.some((e) => a.element.contains(e)) && stack.some((e) => b.element.contains(e))) {
        const layer = (e: Element) =>
          e.closest(
            "[data-ui-exclusive-layer],[data-ui-modal-layer],[data-ui-overlay],[data-desktop-leader-menu],.MuiModal-root,[role=menu],[role=dialog],[role=alertdialog],[data-ui-btw-overlay]",
          );
        if (layer(a.element) === layer(b.element)) a.item.issues.push("overlaps " + b.item.path);
      }
    }
  }
}

const [endpoint, origin, output, ...diagnostic] = process.argv.slice(2);
if (!endpoint?.startsWith("http://127.0.0.1:") || !origin || !output?.startsWith("/"))
  throw new Error("usage: <loopback CDP endpoint> <storybook origin> <absolute out-dir>");
await mkdir(output, { recursive: true });
const index = await (await fetch(origin + "/index.json")).json();
const stories = Object.values(
  index.entries as Record<string, { id: string; title: string; type: string }>,
)
  .filter((s) => s.type === "story" && s.title === "App/Matrix Live App")
  .sort((a, b) => a.id.localeCompare(b.id));
if (!stories.length) throw new Error("No v4 stories");
const c = await CdpSession.connect(endpoint);
const failures: string[] = [];
const coverage: string[] = [];
const bases = new Map<string, Map<string, Item>>();
const WORKSPACE = "app-matrix-live-app--desktop-live-workspace";
const APPROVAL = "app-matrix-live-app--desktop-pending-approval";
const EMPTY = "app-matrix-live-app--desktop-empty-workspace";
const WORK = "[data-cowboy-live-app=desktop][data-cowboy-live-ready=true] [data-cockpit-shell]";
const READY = `!!window.__cowboyMockServer && !!document.querySelector(${JSON.stringify(WORK)})`;
const READER = "[data-ui-conversation-reader]";
const PROMPT = '[data-desktop-region="prompt.composer"]';
const ARTIFACT = "[data-artifact-browser]";
const SETTINGS = "[data-desktop-settings-workbench]";
const RUN_CONFIG = "[data-run-config-panel]";
const OVERLAY = "[data-ui-overlay=confirm],[role=alertdialog]";
const storyReady = (story: string) =>
  story === EMPTY
    ? READY
    : `${READY} && !!document.querySelector(${JSON.stringify(READER)}) && !!document.querySelector("[data-cockpit-prompt-editor] .cm-content")`;
const quoted = JSON.stringify;
function selectorExpr(selector: string) {
  return `document.querySelector(${quoted(selector)})`;
}
async function waitFor(expression: string) {
  for (let t = 0; t < 4000; t += 100) {
    if (await c.evaluate<boolean>(`!!(${expression})`).catch(() => false)) return;
    await Bun.sleep(100);
  }
  throw new Error(`Missing state: ${expression}`);
}
async function clickExpr(expression: string) {
  const hit = await c.evaluate<boolean>(
    `(()=>{const e=${expression};if(!e)return false;e.scrollIntoView({block:"nearest",inline:"nearest"});e.focus?.();e.click();return true})()`,
  );
  if (!hit) throw new Error(`No trigger: ${expression}`);
  await c.settle();
}
async function click(selector: string) {
  await clickExpr(selectorExpr(selector));
}
async function focus(selector: string) {
  await c.evaluate(`${selectorExpr(selector)}?.focus({preventScroll:true})`);
  await c.settle();
}
async function leader(...keys: string[]) {
  await focus(READER);
  await c.keys([" ", ...keys]);
}
async function revealNavigator() {
  const visible = selectorExpr("[data-cockpit-navigator]:not([hidden])");
  if (!(await c.evaluate<boolean>(`!!${visible}`))) {
    await leader("z", "s");
    await waitFor(visible);
    await c.settle(250);
  }
}
async function openPromptMenu(key: string) {
  await c.keys([" ", "p"]);
  await c.key("Escape");
  await c.keys([" ", key]);
}
// Only an explicit @1.5 diagnostic exercises the old 15.6px stress case.
// It is a CSS override, never a persisted setting or part of preset coverage.
const STRESS_SCALE = 1.5;

async function load(story: string, width: number, height: number, scale: number) {
  await c.open(
    `${origin}/iframe.html?id=${story}&viewMode=story&sbr=1~desktop-1512~p~browser~d`,
    {
      width,
      height,
      mac: false,
      localStorage: {},
      initScript: `localStorage.clear();Object.assign(localStorage,${quoted(readingSettingsFixture(scale === STRESS_SCALE ? FONT_SCALE_DEFAULT : scale))});`,
    },
    storyReady(story),
  );
  const physical = physicalFontScale(scale);
  const expected = physical * 16;
  if (scale === STRESS_SCALE) {
    await c.evaluate(`{
      const style = document.documentElement.style;
      style.fontSize = "${expected}px";
      style.setProperty("--cowboy-font-scale", "${physical}");
      style.setProperty("--cowboy-ui-unit", "${expected}px");
      style.setProperty("--cowboy-transcript-zoom", "${physical}");
    }`);
  }
  const size = await c.evaluate<number>(
    "parseFloat(getComputedStyle(document.documentElement).fontSize)",
  );
  if (Math.abs(size - expected) > 0.3) throw new Error(`root font ${size}, expected ${expected}`);
  await c.settle(250);
}
async function capture(story: string, viewport: string, scale: number, stage: string) {
  await c.settle();
  const context = `${story}/${viewport}/${scale}/${stage}`;
  const items = await c.evaluate<Item[]>(
    "(() => {" +
      checkOverlaps.toString() +
      ";" +
      clipBounds.toString() +
      ";" +
      paintedRect.toString() +
      ";" +
      contentOverflows.toString() +
      ";return (" +
      measure.toString() +
      ")()})()",
  );
  const baselineKey = `${story}/${viewport}/${stage}`;
  if (scale === FONT_SCALE_DEFAULT) bases.set(baselineKey, new Map(items.map((i) => [i.path, i])));
  const base = bases.get(baselineKey);
  for (const item of items) {
    for (const problem of item.issues)
      flag("R2", item.component, item.path, problem, context, item.example);
    const before = base?.get(item.path);
    if (!before || before.component !== item.component) continue;
    for (const [prop, size] of Object.entries(item.sizes)) {
      const expected =
        ((before.sizes[prop] ?? 0) * physicalFontScale(scale)) /
        physicalFontScale(FONT_SCALE_DEFAULT);
      if (expected > 0 && Math.abs(size - expected) > Math.max(1, expected * 0.08))
        flag("R1", item.component, item.path, `${prop} does not scale`, context);
    }
  }
  await writeFile(`${output}/${context.replaceAll("/", "--")}.png`, await c.screenshot());
  coverage.push(context);
}
interface AuditContext {
  shot(stage: string, selector?: string): Promise<void>;
  reload(): Promise<void>;
  attempt(stage: string, run: () => Promise<void>): Promise<void>;
}
async function workspaceStates(ctx: AuditContext) {
  await ctx.shot("initial", READER);
  await ctx.attempt("leader", async () => {
    await leader();
    await ctx.shot("leader", "[data-desktop-leader-menu]");
    await c.key("Escape");
  });
  await ctx.attempt("layout", async () => {
    await click('[data-ui-choice-menu="Layout"]');
    await ctx.shot("layout", '[data-ui-choice-menu-popup="Layout"]');
    await c.key("Escape");
    await c.settle(250);
  });
  await ctx.attempt("create", async () => {
    await revealNavigator();
    await leader("n");
    await ctx.shot("create", '[data-ui-choice-menu-popup="Create"]');
    await c.key("Escape");
    await c.settle(250);
  });
  await ctx.attempt("palette", async () => {
    await leader("k");
    await ctx.shot("palette", "[data-desktop-palette]");
    await c.key("Escape");
  });
  await ctx.attempt("prompt-file", async () => {
    await focus(READER);
    await openPromptMenu("f");
    await ctx.shot("prompt-file", "[role=menu]");
    await c.key("Escape");
  });
  await ctx.attempt("prompt-queue", async () => {
    await c.evaluate("__cowboyMockServer.setQueuedCount(3)");
    await c.settle();
    await click('[data-composer-action="companion-queue"]');
    await ctx.shot("prompt-queue", '[data-desktop-region="prompt.queued"]:not([hidden])');
    await click('[data-composer-action="companion-queue"]');
  });
  await ctx.attempt("plan", async () => {
    await c.evaluate("__cowboyMockServer.setPlanSteps(3)");
    await leader("w", "p");
    await waitFor(
      `${selectorExpr(`${ARTIFACT} [data-desktop-item="plan.md"]`)} && ${selectorExpr(ARTIFACT)}?.textContent.includes("Verify keyboard and layout")`,
    );
    await ctx.shot("plan", ARTIFACT);
    await clickExpr(
      '[...document.querySelectorAll("button")].find(e=>e.textContent.trim()==="Live agent plan")',
    );
    await ctx.shot("doc-review", "[data-ui-doc-review]");
    await c.keys([" ", "c"]);
  });
  await ctx.attempt("code", async () => {
    await leader("v");
    await ctx.shot("code", "[data-desktop-review-workbench]");
    await c.keys([" ", "c"]);
  });
  await ctx.attempt("tool-inspector", async () => {
    await click('[data-desktop-widget-toggle="tool"]');
    await ctx.shot("tool-inspector", "[role=dialog]");
    await c.key("Escape");
  });
}
async function settingsStates(ctx: AuditContext) {
  await ctx.attempt("settings", async () => {
    await leader(",");
    await waitFor(selectorExpr(SETTINGS));
    for (let index = 0; index < 8; index++) {
      await click(`${SETTINGS} nav button:nth-of-type(${index + 1})`);
      await ctx.shot(`settings-${index + 1}`, SETTINGS);
    }
    await click(`${SETTINGS} nav button:first-of-type`);
    await click('[data-settings-shortcut="b"] button[data-settings-choice]');
    await waitFor(
      '[...document.querySelectorAll("[role=dialog]")].some(e=>e.textContent.includes("Theme picker"))',
    );
    await ctx.shot("settings-theme", "[role=dialog]");
  });
  // A nested picker belongs to Settings. Start Run Config in a clean
  // workspace instead of moving focus behind the still-open parent layer.
  await ctx.reload();
  await ctx.attempt("run-config", async () => {
    await leader("t", "r");
    await ctx.shot("run-config", RUN_CONFIG);
    await c.key("Escape");
  });
  await ctx.attempt("confirm", async () => {
    await c.evaluate("__cowboyMockServer.setRunState('running')");
    await c.settle();
    await c.key(".", MOD.ctrl);
    await ctx.shot("confirm", OVERLAY);
    await c.key("Escape");
  });
}

async function audit(story: string, width: number, height: number, scale: number) {
  const viewport = `${width}x${height}`;
  const reload = () => load(story, width, height, scale);
  const ctx: AuditContext = {
    reload,
    shot: async (stage, selector) => {
      if (selector) await waitFor(selectorExpr(selector));
      await capture(story, viewport, scale, stage);
    },
    attempt: async (stage, run) => {
      try {
        await run();
      } catch (cause) {
        const failure = `${story}/${viewport}/${scale}/${stage}: ${String(cause)}`;
        failures.push(failure);
        console.error(failure);
        await reload();
      }
    },
  };
  await reload();
  if (story === WORKSPACE) {
    await workspaceStates(ctx);
    await reload();
    await settingsStates(ctx);
  } else if (story === APPROVAL) {
    await ctx.shot("approval", "[data-desktop-approval-dock]");
    await ctx.attempt("attention-peek", async () => {
      await revealNavigator();
      await focus('[data-cockpit-navigator] [data-desktop-item="sess-live-ui"]');
      await c.key("Enter");
      await ctx.shot("attention", "[data-desktop-attention-banner]");
      await click('[data-desktop-attention-action="peek"]');
      await ctx.shot("attention-peek", "[data-desktop-attention-peek]");
    });
  } else await ctx.shot("empty", WORK);
  console.log(
    story,
    viewport,
    scale,
    "R2:",
    [...findings.values()].filter((row) => row.rule === "R2").length,
  );
}

try {
  if (![WORKSPACE, APPROVAL, EMPTY].every((id) => stories.some((s) => s.id === id)))
    throw new Error("Production LiveApp stories missing");
  // Default first because capture compares the other presets against it.
  const only = diagnostic[0];
  const scales = only?.endsWith("@1.5")
    ? [STRESS_SCALE]
    : [FONT_SCALE_DEFAULT, Math.min(...FONT_SCALE_PRESETS), Math.max(...FONT_SCALE_PRESETS)];
  if (
    only &&
    !scales.some((scale) =>
      ["1280x800", "1512x945", "1920x1080"].some((size) => only === `${size}@${scale}`),
    )
  )
    throw new Error("diagnostic case must be <width>x<height>@<display scale> (1.5 for stress)");
  if (!FONT_SCALE_PRESETS.includes(FONT_SCALE_DEFAULT)) throw new Error("Invalid default scale");
  for (const [width, height] of [
    [1280, 800],
    [1512, 945],
    [1920, 1080],
  ] as const) {
    for (const scale of scales) {
      if (only && only !== `${width}x${height}@${scale}`) continue;
      for (const story of [WORKSPACE, APPROVAL, EMPTY]) {
        try {
          await audit(story, width, height, scale);
        } catch (cause) {
          failures.push(`${story}/${width}x${height}/${scale}: ${String(cause)}`);
        }
        // Keep partial evidence on an interrupted run without ever treating
        // it as the complete matrix receipt written by the finally block.
        await writeFile(
          output + "/progress.json",
          JSON.stringify(
            { coverage, failures, findings: [...findings.values()].filter((r) => r.rule === "R2") },
            null,
            2,
          ),
        );
      }
    }
  }
} finally {
  await c.close();
  for (const dir of ["web/src/desktop", "web/src/ui"]) {
    for (const file of [...new Bun.Glob("**/*.{ts,tsx,css}").scanSync(dir)].sort()) {
      if (file.endsWith(".test.ts")) continue;
      const path = dir + "/" + file;
      (await readFile(path, "utf8")).split("\n").forEach((line, i) => {
        if (
          /\bfontSize\s*:\s*(?:["'`](?:[\d.]+(?:px|rem)|small|medium)["'`]|\d+(?:\.\d+)?\b)|font-size\s*:\s*[\d.]+(?:px|rem)|\b(?:width|height|minWidth|minHeight|maxWidth|maxHeight|gap)\s*:\s*["'`](?:[2-9]|\d{2,})(?:\.\d+)?px/.test(
            line,
          )
        ) {
          flag("R1-static", file, path + ":" + (i + 1), line.trim(), "source");
        }
      });
    }
  }
  const rows = [...findings.values()].sort(
    (a, b) =>
      a.rule.localeCompare(b.rule) ||
      a.component.localeCompare(b.component) ||
      a.path.localeCompare(b.path),
  );
  const counts = Object.fromEntries(
    ["R1", "R1-static", "R2"].map((r) => [r, rows.filter((x) => x.rule === r).length]),
  );
  await writeFile(
    output + "/report.json",
    JSON.stringify({ counts, coverage, failures, findings: rows }, null, 2),
  );
  await writeFile(
    output + "/report.md",
    [
      "# Desktop v4 production scale audit",
      JSON.stringify(counts),
      `Captured ${coverage.length} states; ${failures.length} missing states.`,
      ...failures,
      ...rows.map(
        (r) =>
          `- **${r.rule} / ${r.component}** ${r.problem} — \`${r.path}\` — ${r.cases.join(", ")}`,
      ),
    ].join("\n"),
  );
  console.log(counts, output);
  if (failures.length || counts.R2) process.exitCode = 1;
}
