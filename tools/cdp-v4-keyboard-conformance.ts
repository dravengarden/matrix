/**
 * Desktop Cockpit v4 keyboard conformance (`just v4-key-audit`).
 *
 * Drives the real MatrixLiveApp DesktopApp in Hawk Chrome (anonymous, isolated
 * BrowserContext) with real `Input.dispatchKeyEvent` keys through a scripted
 * set of states, at each reading scale, and asserts the keyboard-ownership
 * rules of specs/ui/web/desktop-cockpit-and-shortcuts.md and
 * specs/ui/web/desktop-layout-and-controls.md (historical L-row labels):
 *
 *   I1  one live binding per key (L70/L74/L79): at most one visible
 *       `available`/`active` keycap for each of Esc, ↵ and ⌘↵
 *       (`data-shortcut-reference` caps excluded).
 *   I2  exclusive layers own the keyboard (L74/L82): with a
 *       `[data-ui-exclusive-layer]` open, `x`, `j` and Space reach no
 *       background pane, open no Trash confirm, keep the sidebar cursor and
 *       leave `<html data-desktop-leader>` idle (unless the layer passes the
 *       leader).
 *   I3  browser/OS chords pass through (L82): app code never
 *       `preventDefault()`s ⌘R ⌘W ⌘T ⌘L ⌘C ⌘V ⌘X ⌘A ⌘Z ⌘[ ⌘] ⌘Q; ⌘, is
 *       reported separately (declared Settings exception). A physical
 *       Ctrl-[ into Normal is allowed only from a scoped palette/widget
 *       editing field; verify the exact transition, not just the cancel.
 *   I4  the leader works from every focused pane: `␣K` opens the CommandMenu.
 *   I5  one Esc closes exactly the topmost layer (L72/L79).
 *   I6  (informational) single-line chips/tabs do not clip text at rest at the
 *       largest supported display scale.
 *
 * Exit 1 when I1–I5 fail anywhere. Writes report.json and failing-state
 * screenshots under the output directory.
 */
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import {
  FONT_SCALE_DEFAULT,
  FONT_SCALE_PRESETS,
  physicalFontScale,
  readingSettingsFixture,
} from "../web/src/readingSettings.ts";
import { Command } from "./lib/command.ts";
import { CdpSession, MOD } from "./cdp-v4-keyboard-client.ts";

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

const USAGE = `usage: bun tools/cdp-v4-keyboard-conformance.ts [options]
  --url <origin>       origin of the stories (dev server or built site)
                       default: build and serve this checkout locally
  --cdp <endpoint>     loopback CDP endpoint (default http://127.0.0.1:9222)
  --out <dir>          absolute output dir (default $TMPDIR/v4-key-audit/<timestamp>)
  --scales <a,b>       physical font scales (default 0.455,0.65,0.8125; display 70%,100%,125%)
  --platform mac|linux|both (default both)
  --only <regex>       run only states whose id matches`;

const MAX_PHYSICAL_SCALE = physicalFontScale(Math.max(...FONT_SCALE_PRESETS));

function displayScale(physical: number): number {
  const preset = FONT_SCALE_PRESETS.find((scale) => physicalFontScale(scale) === physical);
  if (preset === undefined) throw new Error(`Unsupported physical font scale: ${physical}`);
  return preset;
}

function parseArgs(argv: string[]) {
  const opts = {
    url: "",
    cdp: "http://127.0.0.1:9222",
    out: "",
    scales: [
      physicalFontScale(Math.min(...FONT_SCALE_PRESETS)),
      physicalFontScale(FONT_SCALE_DEFAULT),
      MAX_PHYSICAL_SCALE,
    ],
    platform: "both" as "mac" | "linux" | "both",
    only: null as RegExp | null,
  };
  for (let i = 0; i < argv.length; i++) {
    const [flag, inline] = argv[i]!.split(/=(.*)/s, 2) as [string, string | undefined];
    const value = () => inline ?? argv[++i] ?? "";
    if (flag === "--url")
      opts.url = value()
        .replace(/\/+$/, "")
        .replace(/\/iframe\.html.*$/, "");
    else if (flag === "--cdp") opts.cdp = value();
    else if (flag === "--out") opts.out = value();
    else if (flag === "--scales") opts.scales = value().split(",").map(Number);
    else if (flag === "--platform") {
      const platform = value();
      if (platform !== "mac" && platform !== "linux" && platform !== "both")
        throw new Error("invalid --platform");
      opts.platform = platform;
    } else if (flag === "--only") opts.only = new RegExp(value());
    else if (flag === "--help" || flag === "-h") {
      console.log(USAGE);
      process.exit(0);
    } else throw new Error(`unknown argument ${flag}\n${USAGE}`);
  }
  if (!/^http:\/\/(127\.0\.0\.1|localhost):\d+$/.test(opts.cdp))
    throw new Error("--cdp must be a loopback http endpoint");
  opts.scales.forEach(displayScale);
  if (!opts.out) {
    // `nix develop` points TMPDIR at a per-shell nix-shell.* dir; keep reports
    // beside it so they outlive the shell.
    const tmp = (process.env.TMPDIR ?? "").replace(/\/nix-shell\.[^/]+\/?$/, "");
    if (!tmp) throw new Error("set TMPDIR or pass --out");
    const stamp = new Date().toISOString().replace(/[:.]/g, "-");
    opts.out = join(tmp, "v4-key-audit", stamp);
  }
  if (!opts.out.startsWith("/")) throw new Error("--out must be absolute");
  return opts;
}

const opts = parseArgs(process.argv.slice(2));
// Audit the exact task checkout, not a deployment of another branch. Build
// once for both platforms. The child always receives an explicit origin so
// it never builds recursively. No product account or persistent Chrome tab.
if (!opts.url || opts.platform === "both") {
  let directory: string | undefined;
  let server: ReturnType<typeof Bun.serve> | undefined;
  try {
    let url = opts.url;
    if (!url) {
      directory = await mkdtemp(join(process.env.TMPDIR ?? "/tmp", "cowboy-v4-key-"));
      const build = new Command("node_modules/.bin/construct-build", {
        cwd: "stories",
        args: ["--stories", "src/stories", "--public", "../web/public:/", "--out", join(directory, "site")],
      }).spawn();
      const { code } = await build.status;
      if (code !== 0) throw new Error(`Story build exited ${code}`);
      const root = join(directory, "site");
      server = Bun.serve({
        hostname: "127.0.0.1",
        port: 0,
        fetch(request) {
          return new Response(Bun.file(root + new URL(request.url).pathname));
        },
      });
      url = `http://127.0.0.1:${server.port}`;
    }
    let exit = 0;
    for (const platform of opts.platform === "both" ? ["mac", "linux"] : [opts.platform]) {
      const out = opts.platform === "both" ? join(opts.out, platform) : opts.out;
      const child = new Command(process.execPath, {
        args: [
          import.meta.path,
          "--url",
          url,
          "--cdp",
          opts.cdp,
          "--out",
          out,
          "--platform",
          platform,
          "--scales",
          opts.scales.join(","),
          ...(opts.only ? ["--only", opts.only.source] : []),
        ],
      }).spawn();
      const { code: status } = await child.status;
      if (status !== 0) exit = status;
    }
    process.exitCode = exit;
  } finally {
    server?.stop(true);
    if (directory) await rm(directory, { recursive: true, force: true });
  }
  process.exit(process.exitCode ?? 0);
}
/** The platform's primary modifier: ⌘ on macOS, Ctrl elsewhere. */
const PRIMARY = opts.platform === "mac" ? MOD.meta : MOD.ctrl;
const PRIMARY_LABEL = opts.platform === "mac" ? "⌘" : "Ctrl+";

// ---------------------------------------------------------------------------
// Page-side helpers (serialized into every document before the app loads)
// ---------------------------------------------------------------------------

function pageHelpers() {
  const LAYER =
    "[data-ui-exclusive-layer],[data-ui-confirm-layer],[data-desktop-exclusive],.MuiModal-root:not(.MuiModal-hidden),[role=dialog],[role=alertdialog],[role=menu]";
  const MEASURE = "[data-ui-fold-measurer],[data-ui-strip-measure],[aria-hidden=true],[hidden]";
  const visible = (e: Element): boolean => {
    if (e.closest(MEASURE)) return false;
    const r = e.getBoundingClientRect();
    if (r.width < 1 || r.height < 1) return false;
    if (r.right <= 0 || r.bottom <= 0 || r.left >= innerWidth || r.top >= innerHeight) return false;
    return e.checkVisibility({ opacityProperty: true, visibilityProperty: true } as any);
  };
  const describe = (e: Element | null): string => {
    if (!e) return "null";
    const parts: string[] = [];
    for (
      let n: Element | null = e;
      n && parts.length < 4 && n !== document.body;
      n = n.parentElement
    ) {
      if (n.hasAttribute("data-ui-modal-layer")) {
        parts.push(
          `div[data-ui-modal-layer order=${n.getAttribute("data-ui-modal-order") ?? "?"}${n.getAttribute("data-ui-modal-top") === "true" ? " top" : ""}]`,
        );
        continue;
      }
      const attr = [...n.attributes].find(
        (a) =>
          a.name === "aria-label" ||
          (a.name.startsWith("data-ui-") && a.name !== "data-ui-keycap") ||
          a.name.startsWith("data-desktop-") ||
          a.name === "role",
      );
      if (attr)
        parts.push(
          `${n.localName}[${attr.name}${attr.value ? `="${attr.value.slice(0, 40)}"` : ""}]`,
        );
    }
    return parts.reverse().join(" > ") || e.localName;
  };
  // A layer root may be `display: contents` (no box): any visible child counts.
  const layerVisible = (l: Element): boolean =>
    visible(l) || [...l.children].some((ch) => visible(ch) || [...ch.children].some(visible));
  // The ownership rule (desktopKeyOwnership) counts any mounted
  // `[data-ui-exclusive-layer]` outside `[hidden]`, even an empty marker
  // (the sidebar Jump layer); ARIA-role fallbacks must be visible.
  const layers = (): Element[] =>
    [...document.querySelectorAll(LAYER)].filter(
      (l) =>
        !l.closest("[hidden], .MuiModal-hidden") &&
        (l.hasAttribute("data-ui-exclusive-layer") || layerVisible(l)),
    );
  // MUI temporarily aria-hides a parent dialog under a nested Dialog. Track
  // actual element identity so revealing the parent cannot masquerade as
  // the still-open child when they have identical descriptors.
  const layerIdentity = new WeakMap<Element, string>();
  let nextLayerId = 0;
  const layerIds = (all: Element[]): string[] => {
    return all.map((l) => {
      const known = layerIdentity.get(l);
      if (known) return known;
      const id = `layer:${describe(l).replaceAll(" top]", "]")}#${++nextLayerId}`;
      layerIdentity.set(l, id);
      return id;
    });
  };
  /** The topmost open exclusive layer root (outermost element of that layer). */
  const topLayer = (): Element | null => {
    const modal = [...document.querySelectorAll("[data-ui-modal-top=true]")]
      .filter(layerVisible)
      .at(-1);
    if (modal) return modal;
    const all = layers();
    const outer = all.filter((l) => !all.some((o) => o !== l && o.contains(l)));
    return outer.at(-1) ?? null;
  };
  const kc = {
    last: null as KeyboardEvent | null,
    bubble: null as null | { key: string; dp: boolean },
    stoppedDp: null as boolean | null,
    prevented: [] as { key: string; by: string; stack: string }[],
    bg: [] as { key: string; root: string; target: string }[],
    describe,
    visible,
    topLayer,
    /** Live keycaps per key (I1). */
    liveCaps() {
      const out: Record<string, { label: string; state: string; where: string }[]> = {
        Esc: [],
        "↵": [],
        "⌘↵": [],
      };
      for (const cap of document.querySelectorAll("[data-ui-keycap]")) {
        const state = cap.getAttribute("data-shortcut-state") ?? "available";
        if (state === "inactive" || cap.closest("[data-shortcut-reference]") || !visible(cap))
          continue;
        const label = (cap.getAttribute("aria-label") ?? cap.textContent ?? "").trim();
        for (const raw of label.split(/\s*\/\s*|\s+·\s+/)) {
          const t = raw
            .trim()
            .replace(/^Ctrl\+?↵$/i, "⌘↵")
            .replace(/^(esc|escape)$/i, "Esc")
            .replace(/^(enter|return)$/i, "↵");
          const bucket = out[t];
          const host =
            cap.closest("button,[role=option],[role=menuitem],[role=tab]") ?? cap.parentElement;
          const text = (host?.textContent ?? "").replace(/\s+/g, " ").trim().slice(0, 40);
          if (bucket)
            bucket.push({ label, state, where: `${describe(cap.parentElement)} "${text}"` });
        }
      }
      return out;
    },
    /** Open layers + app-level modes, for I5's "what did one Esc close". */
    signature(): string[] {
      const sig = layerIds(layers());
      if (document.documentElement.dataset.desktopLeader === "armed") sig.push("mode:leader-armed");
      if (document.querySelector("[data-desktop-attention-peek]")) sig.push("mode:peek");
      if (document.activeElement?.closest("[data-desktop-widget-toggle]"))
        sig.push("mode:widget-entered");
      // Esc-able modes inside a layer or pane (a field's Esc, Vim Insert).
      const a = document.activeElement as HTMLElement | null;
      if (
        a &&
        !a.matches("[data-vim-input-mode=normal],[readonly]") &&
        (a.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(a.tagName))
      )
        sig.push(`mode:editing@${a.closest(LAYER) ? "layer" : "background"}`);
      if (document.querySelector("[data-ui-fuzzy-mode-badge=insert]"))
        sig.push("mode:fuzzy-insert@layer");
      return sig;
    },
    /** Descriptors of the given roots' layers (themselves + nested layer elements). */
    rootSignature(root: Element | null | (Element | null)[]): string[] {
      const roots = (Array.isArray(root) ? root : [root]).filter((r): r is Element => !!r);
      const all = layers();
      const ids = layerIds(all);
      return ids.filter((_, i) =>
        roots.some((r) => r === all[i] || r.contains(all[i]!) || all[i]!.contains(r)),
      );
    },
    background() {
      const cursor =
        document.querySelector("[data-cockpit-navigator] [data-desktop-item]:focus") ??
        document.querySelector("[data-cockpit-navigator] [data-desktop-current=true]");
      const trash = [
        ...document.querySelectorAll("[data-ui-overlay=confirm],[role=alertdialog],[role=dialog]"),
      ].filter((e) => {
        const title = e.getAttribute("aria-labelledby");
        const heading =
          (title && document.getElementById(title)) ||
          e.querySelector("h1,h2,h3,[data-ui-overlay-title]");
        return (
          visible(e) &&
          (/trash|delete/i.test(heading?.textContent ?? "") ||
            !!e.querySelector("[data-delete-session-name],[data-delete-folder-item]"))
        );
      }).length;
      // FOCUS.md gives Run Configuration its own modal label mode. The
      // dispatcher uses the same html "armed" marker for that mode, but
      // it must not expose a workspace which-key group or label anything
      // outside the focused dialogue.
      const dialog = document.activeElement?.closest("[role=dialog]");
      const dialogBox = dialog?.getBoundingClientRect();
      const menus = [...document.querySelectorAll("[data-desktop-leader-menu]")];
      const hints = [...document.querySelectorAll("[data-desktop-hint]")]
        .map((e) => e.getBoundingClientRect())
        .filter((r) => r.width > 0 && r.height > 0);
      const modalLabels =
        !!dialogBox &&
        menus.length === 1 &&
        menus[0]?.getAttribute("data-desktop-leader-menu") === "modal" &&
        hints.length > 0 &&
        hints.every((r) => {
          const x = r.left + r.width / 2;
          const y = r.top + r.height / 2;
          return (
            x >= dialogBox.left - 12 &&
            x <= dialogBox.right + 12 &&
            y >= dialogBox.top - 12 &&
            y <= dialogBox.bottom + 12
          );
        });
      return {
        cursor: cursor
          ? describe(cursor) + "|" + (cursor.textContent ?? "").trim().slice(0, 30)
          : null,
        trash,
        leader: document.documentElement.dataset.desktopLeader ?? null,
        modalLabels,
      };
    },
    /** Capture listeners on background pane roots (outside the top layer). */
    armBackground() {
      kc.bg = [];
      const top = topLayer();
      const roots = [
        ...document.querySelectorAll(
          "[data-cockpit-navigator],[data-desktop-stage-pane],[data-desktop-pane=prompt],[data-desktop-tabs]",
        ),
      ].filter((r) => !top || (!r.contains(top) && !top.contains(r)));
      for (const root of roots) {
        const listener = (e: Event) => {
          const t = e.target as Element;
          if (t?.closest?.(LAYER)) return;
          kc.bg.push({ key: (e as KeyboardEvent).key, root: describe(root), target: describe(t) });
        };
        root.addEventListener("keydown", listener, true);
        (kc as any).disarm = [
          ...((kc as any).disarm ?? []),
          () => root.removeEventListener("keydown", listener, true),
        ];
      }
      return roots.map(describe);
    },
    disarmBackground() {
      for (const off of (kc as any).disarm ?? []) off();
      (kc as any).disarm = [];
    },
    /** Re-add the bubbling `window` probe so it is the last listener (I3). */
    armBubble() {
      window.removeEventListener("keydown", bubble, false);
      kc.bubble = null;
      kc.stoppedDp = null;
      kc.prevented = [];
      window.addEventListener("keydown", bubble, false);
    },
    /** Single-line chips/tabs whose text is clipped (I6). */
    clipped() {
      const sel =
        "[role=tab],[data-ui-chrome-action],[data-ui-top-tab],[data-ui-work-tab],[data-ui-choice-menu],[data-ui-prompt-chip],[data-ui-agent-chip],[data-ui-status-badge],[data-ui-quota-account],[data-ui-action],button";
      const out: {
        where: string;
        text: string;
        scroll: number;
        client: number;
        ellipsis: boolean;
      }[] = [];
      const seen = new Set<Element>();
      for (const chip of document.querySelectorAll(sel)) {
        if (!visible(chip)) continue;
        // Only text-bearing elements: a chip's own box may overflow by a
        // keycap shadow or hit slop without hiding any text.
        for (const e of [chip, ...chip.querySelectorAll("*")]) {
          if (seen.has(e) || !visible(e) || e.closest("svg,[data-ui-keycap]")) continue;
          seen.add(e);
          const c = getComputedStyle(e);
          const ownText = [...e.childNodes]
            .filter((n) => n.nodeType === 3)
            .map((n) => n.textContent ?? "")
            .join("")
            .trim();
          if (!ownText) continue;
          if (c.whiteSpace !== "nowrap" && c.whiteSpace !== "pre" && e.getClientRects().length > 1)
            continue;
          if (e.scrollWidth > e.clientWidth + 1 && e.clientWidth > 0)
            out.push({
              where: describe(e),
              text: ownText.slice(0, 60),
              scroll: e.scrollWidth,
              client: e.clientWidth,
              ellipsis: c.textOverflow === "ellipsis",
            });
        }
      }
      return out;
    },
  };
  // Harness guard: after recording, stop the browser actually reloading,
  // closing or navigating the audited tab (Ctrl chords on Linux, ⌘ chords
  // when --cdp points at a macOS Chrome). Uses the unpatched preventDefault,
  // so it is never reported as app code.
  const DESTRUCTIVE = new Set(["r", "w", "t", "l", "q", "n", "[", "]"]);
  function bubble(e: KeyboardEvent) {
    kc.bubble = { key: e.key, dp: e.defaultPrevented };
    if ((e.metaKey || e.ctrlKey) && DESTRUCTIVE.has(e.key.toLowerCase()) && !e.defaultPrevented)
      prevent.call(e);
  }
  // First listener of all: keeps the event object so its final
  // `defaultPrevented` is readable after dispatch.
  window.addEventListener("keydown", (e) => (kc.last = e), true);
  const prevent = Event.prototype.preventDefault;
  Event.prototype.preventDefault = function (this: Event) {
    const k = this as KeyboardEvent;
    if (this.type === "keydown" && (k.metaKey || k.ctrlKey))
      kc.prevented.push({
        key: k.key,
        by:
          this.currentTarget instanceof Element
            ? describe(this.currentTarget)
            : this.currentTarget === window
              ? "window"
              : this.currentTarget === document
                ? "document"
                : "?",
        stack: (new Error().stack ?? "")
          .split("\n")
          .slice(2, 5)
          .map((s) => s.trim())
          .join(" ← "),
      });
    return prevent.call(this);
  };
  // Same guard when app code stops propagation before the window probe: the
  // microtask runs right after the stopping listener, still inside dispatch.
  const guarded = new WeakSet<Event>();
  for (const method of ["stopPropagation", "stopImmediatePropagation"] as const) {
    const original = Event.prototype[method];
    Event.prototype[method] = function (this: Event) {
      const k = this as KeyboardEvent;
      if (
        this.type === "keydown" &&
        (k.metaKey || k.ctrlKey) &&
        DESTRUCTIVE.has(k.key.toLowerCase()) &&
        !guarded.has(this)
      ) {
        // Once per event: a second stop must not read the guard's own verdict.
        guarded.add(this);
        queueMicrotask(() => {
          kc.stoppedDp = this.defaultPrevented;
          if (!this.defaultPrevented) prevent.call(this);
        });
      }
      return original.call(this);
    };
  }
  (window as any).__kc = kc;
}

// ---------------------------------------------------------------------------
// States
// ---------------------------------------------------------------------------

const COCKPIT = "app-matrix-live-app--desktop-live-workspace";
const APPROVAL = "app-matrix-live-app--desktop-pending-approval";
type Ctx = { c: CdpSession; notes: string[] };
interface StateDef {
  id: string;
  label: string;
  story: string;
  /** Drive the page from load into the state. */
  enter: (ctx: Ctx) => Promise<void>;
  /** JS expression, true while the state holds. */
  expect: string;
  /** I2 applies: an exclusive layer is open. */
  layer?: boolean;
  /** The layer itself legitimately arms/handles the leader. */
  passesLeader?: boolean;
  /** I2 probe keys (default x, j, Space): skip the layer's own confirm key. */
  probeKeys?: string[];
  /** I5: JS expression for the root of the top layer (default: topmost layer). */
  escTop?: string;
  /** I5: app modes (signature `mode:*`) the first Esc must end. */
  escModes?: string[];
  /** I5 applies. */
  esc?: boolean;
  /** I4 applies (leader from inside the focused pane). */
  leader?: boolean;
  /** I6 runs here at the largest supported scale. */
  clip?: boolean;
  /** I2 control: with no layer open, x must open Trash and j move the cursor. */
  control?: boolean;
}

const js = (s: string) => JSON.stringify(s);
async function evalTrue(c: CdpSession, expr: string) {
  return c.evaluate<boolean>(`!!(${expr})`).catch(() => false);
}
async function click(c: CdpSession, expr: string): Promise<boolean> {
  const ok = await c.evaluate<boolean>(
    `(()=>{const e=${expr};if(!e)return false;e.scrollIntoView?.({block:"nearest"});e.focus?.();e.click();return true})()`,
  );
  await c.settle();
  return ok;
}
async function waitFor(c: CdpSession, expr: string, ms = 1500) {
  for (let t = 0; t < ms; t += 100) {
    if (await evalTrue(c, expr)) return true;
    await Bun.sleep(100);
  }
  return evalTrue(c, expr);
}
const node = (selector: string) => `document.querySelector(${js(selector)})`;
const visibleNode = (selector: string) =>
  `[...document.querySelectorAll(${js(selector)})].find(e=>__kc.visible(e))`;
async function focus(c: CdpSession, selector: string) {
  await c.evaluate(`(${visibleNode(selector)})?.focus({preventScroll:true})`);
  await c.settle();
}
const SIDEBAR = "[data-cockpit-navigator]";
const PROMPT = '[data-desktop-region="prompt.composer"]';
const READER = '[data-desktop-region="conversation.transcript"]';
const focusSidebar = async ({ c }: Ctx) => {
  await focus(
    c,
    `${SIDEBAR} [data-desktop-item="sess-live-ui"], ${SIDEBAR} [data-desktop-item="sess-live-approval-pending"], ${SIDEBAR} [data-desktop-item]:not([data-desktop-folder-row=true])`,
  );
};
const focusPrompt = async ({ c }: Ctx) => {
  await focus(c, READER);
  await c.keys([" ", "p"]);
  await c.key("Escape");
  await c.settle();
};
const focusReader = async ({ c }: Ctx) => focus(c, READER);
const leaderKeys =
  (...keys: string[]) =>
  async (ctx: Ctx) => {
    await focusSidebar(ctx);
    await ctx.c.keys([" ", ...keys]);
  };
const promptKeys =
  (...keys: string[]) =>
  async (ctx: Ctx) => {
    await focusPrompt(ctx);
    await ctx.c.keys([" ", ...keys]);
  };
const CMD_MENU = node("[data-desktop-palette]");
const CONFIRM = node("[data-ui-overlay=confirm], [role=alertdialog]");
const SETTINGS = node("[data-desktop-settings-workbench]");
const RUN_CONFIG = node("[data-run-config-panel]");
const ARTIFACT = "[data-artifact-browser]";
const SIDEBAR_FOCUSED = `document.activeElement?.closest(${js(SIDEBAR)})`;
const currentDialog = (text: string) =>
  `[...document.querySelectorAll('[role=dialog]')].find(e=>__kc.visible(e)&&e.textContent.includes(${js(text)}))`;

async function requireState(c: CdpSession, expr: string, label: string) {
  if (!(await waitFor(c, expr, 4000))) throw new StateLost(label);
}

async function enterPlan(ctx: Ctx) {
  await leaderKeys("w", "p")(ctx);
  await requireState(
    ctx.c,
    `${node(`${ARTIFACT} [data-desktop-item="plan.md"]`)} && ${node(ARTIFACT)}?.textContent.includes("Verify keyboard and layout")`,
    "Plan directory or file preview did not load",
  );
  await focus(ctx.c, ARTIFACT);
}

async function enterPeek(ctx: Ctx) {
  await focus(ctx.c, '[data-cockpit-navigator] [data-desktop-item="sess-live-ui"]');
  await ctx.c.key("Enter");
  await requireState(
    ctx.c,
    node("[data-desktop-attention-banner]"),
    "Foreign waiting request did not appear",
  );
  await click(ctx.c, node('[data-desktop-attention-action="peek"]'));
}

async function cacheConfirm(ctx: Ctx) {
  await leaderKeys("t", "r")(ctx);
  await requireState(ctx.c, RUN_CONFIG, "Run Config did not mount");
  // Change an actual staged Provider choice, then Apply. The mock returns
  // the real warm-cache facts; no mock-only popup or shortcut.
  await click(
    ctx.c,
    `[...document.querySelectorAll('[data-config-preset]')].find(e=>!e.disabled&&e.getAttribute("aria-pressed")==="false")`,
  );
  if (!(await evalTrue(ctx.c, node("[data-config-apply-bar]")))) {
    await click(
      ctx.c,
      `[...document.querySelectorAll('[data-config-option] [data-config-choice]')].find(e=>e.matches('button')&&!e.disabled&&e.getAttribute("aria-pressed")==="false")`,
    );
  }
  await requireState(
    ctx.c,
    node("[data-config-apply-bar] button[data-leader-key]"),
    "No changed Provider option",
  );
  await click(ctx.c, node("[data-config-apply-bar] button[data-leader-key]"));
}

/** The production stage, not a store-only simulation: a distinct sibling
 * draft must survive focus changes and an explicit pin must keep delivery
 * attached to its own session. The receipt is observed on the mock wire. */
async function enterPinnedPrompt(ctx: Ctx) {
  const { c } = ctx;
  const target = (id: string) => node(`[data-cockpit-prompt-session="${id}"] .cm-content`);
  const reader = (slot: number) => `[data-desktop-stage-pane="${slot}"] ${READER}`;
  await leaderKeys("w", "l", "2")(ctx);
  await requireState(c, node('[data-cockpit-layout="1x2"]'), "Split layout did not mount");
  await click(c, node('[data-desktop-stage-pane="2"] [data-ui-choice-menu="New work tab"]'));
  await requireState(
    c,
    node('[data-ui-choice-menu-popup="New work tab"]'),
    "Second-slot work tab picker did not open",
  );
  await click(
    c,
    `[...document.querySelectorAll('[data-ui-choice-menu-popup="New work tab"] [role=menuitem]')].find(e=>e.textContent.includes("4-Layer UI Boundary Review"))`,
  );
  await requireState(
    c,
    target("sess-live-review"),
    "Prompt did not follow the second writable session",
  );
  await focus(c, '[data-cockpit-prompt-session="sess-live-review"] .cm-content');
  if (await evalTrue(c, 'document.activeElement?.matches("[data-vim-command-sink]")'))
    await c.key("i");
  const text = "Pinned sibling fixture";
  await c.page("Input.insertText", { text });
  await c.settle();
  await requireState(
    c,
    `${target("sess-live-review")}?.textContent.includes(${js(text)})`,
    "Sibling draft was not typed",
  );
  await c.key("Escape");
  await focus(c, reader(1));
  await requireState(c, target("sess-live-ui"), "Prompt did not follow the main reader");
  if (await evalTrue(c, `${target("sess-live-ui")}?.textContent.includes(${js(text)})`))
    throw new StateLost("Sibling draft leaked into main");
  await focus(c, reader(2));
  await requireState(
    c,
    `${target("sess-live-review")}?.textContent.includes(${js(text)})`,
    "Sibling draft was lost after a target swap",
  );
  await click(c, node('[data-ui-choice-menu="Prompt target"]'));
  await requireState(
    c,
    node('[data-ui-choice-menu-popup="Prompt target"]'),
    "Prompt target menu missing",
  );
  await click(
    c,
    `[...document.querySelectorAll('[data-ui-choice-menu-popup="Prompt target"] [role=menuitem]')].find(e=>e.textContent.includes("Pin target"))`,
  );
  await focus(c, reader(1));
  await requireState(
    c,
    `${target("sess-live-review")}?.textContent.includes(${js(text)}) && document.querySelector("[data-cockpit-status]")?.textContent.includes("(PIN)")`,
    "Pin changed after focusing main",
  );
  await c.keys([" ", "p"]);
  await c.key("Enter", PRIMARY);
  const echoed = (id: string) =>
    `__cowboyMockServer.snapshotPreview().timelines.get(${js(id)})?.some(e=>e.kind==="update"&&e.update.sessionUpdate==="user_message_chunk"&&e.update.content?.text?.includes(${js(text)}))`;
  await requireState(
    c,
    echoed("sess-live-review"),
    "Pinned sibling did not receive the actual send",
  );
  if (await evalTrue(c, echoed("sess-live-ui")))
    throw new StateLost("Pinned send was delivered to main");
  await focus(c, reader(1));
  ctx.notes.push(
    "Sibling draft restored after A→B→A; the mock received the pinned send only on the sibling.",
  );
}

// All states drive the live product's DOM and command dispatcher. BTW is
// intentionally absent in v4.0 (D-02); these are reachable production states.
const STATES: StateDef[] = [
  {
    id: "rest-sidebar",
    label: "Navigator at rest",
    story: COCKPIT,
    enter: focusSidebar,
    expect: `${SIDEBAR_FOCUSED} && !__kc.topLayer() && document.documentElement.dataset.desktopLeader!=="armed"`,
    leader: true,
    control: true,
    clip: true,
  },
  {
    id: "rest-prompt",
    label: "Prompt Normal focus",
    story: COCKPIT,
    enter: focusPrompt,
    expect: `document.activeElement?.closest(${js(PROMPT)}) && !__kc.topLayer()`,
    leader: true,
    clip: true,
  },
  {
    id: "rest-reader",
    label: "Conversation reader focused",
    story: COCKPIT,
    enter: focusReader,
    expect: `document.activeElement?.closest(${js(READER)}) && !__kc.topLayer()`,
    leader: true,
  },
  {
    id: "leader",
    label: "Leader armed",
    story: COCKPIT,
    enter: leaderKeys(),
    expect: node('[data-desktop-leader-menu="root"]'),
    esc: true,
    escModes: ["mode:leader-armed"],
  },
  {
    id: "leader-group",
    label: "Top bar group",
    story: COCKPIT,
    enter: leaderKeys("t"),
    expect: node('[data-desktop-leader-menu="group:t"]'),
    esc: true,
    escModes: ["mode:leader-armed"],
  },
  {
    id: "choice-menu",
    label: "Layout dropdown",
    story: COCKPIT,
    enter: async ({ c }) => {
      await click(c, node('[data-ui-choice-menu="Layout"]'));
    },
    expect: node('[data-ui-choice-menu-popup="Layout"]'),
    layer: true,
    esc: true,
  },
  {
    id: "create-menu",
    label: "Create dropdown",
    story: COCKPIT,
    enter: leaderKeys("n"),
    expect: node('[data-ui-choice-menu-popup="Create"]'),
    layer: true,
    esc: true,
  },
  {
    id: "prompt-file",
    label: "Reference / Attach file",
    story: COCKPIT,
    enter: promptKeys("f"),
    expect: `${node("[role=menu]")}?.textContent.includes("Attach / upload local file")`,
    layer: true,
    esc: true,
  },
  {
    id: "prompt-more",
    label: "Prompt formatting menu",
    story: COCKPIT,
    enter: promptKeys("m"),
    expect: node("[role=menu]"),
    layer: true,
    esc: true,
  },
  {
    id: "command-menu",
    label: "Global fuzzy command palette",
    story: COCKPIT,
    enter: leaderKeys("k"),
    expect: CMD_MENU,
    layer: true,
    esc: true,
  },
  {
    id: "space-space",
    label: "Visible-row session jump",
    story: COCKPIT,
    enter: leaderKeys(" "),
    expect: node(
      '[data-desktop-leader-menu="sessions"],[data-desktop-hint-layer],[data-desktop-palette]',
    ),
    esc: true,
    escModes: ["mode:leader-armed"],
  },
  {
    id: "settings",
    label: "Settings center",
    story: COCKPIT,
    enter: leaderKeys(","),
    expect: SETTINGS,
    layer: true,
    esc: true,
  },
  {
    id: "settings-theme",
    label: "Settings + theme picker",
    story: COCKPIT,
    enter: async (ctx) => {
      await leaderKeys(",")(ctx);
      await requireState(ctx.c, SETTINGS, "Settings did not mount");
      await click(ctx.c, node('[data-settings-shortcut="b"] button[data-settings-choice]'));
    },
    expect: `${SETTINGS} && ${currentDialog("Theme picker")}`,
    layer: true,
    esc: true,
  },
  {
    id: "confirm-stop",
    label: "Stop confirm (busy mock session)",
    story: APPROVAL,
    enter: async ({ c }) => c.key(".", PRIMARY),
    expect: CONFIRM,
    layer: true,
    esc: true,
  },
  {
    id: "confirm-compact",
    label: "Compact confirmation",
    story: COCKPIT,
    enter: async (ctx) => {
      await focusPrompt(ctx);
      await ctx.c.key(">", PRIMARY | MOD.shift);
    },
    expect: CONFIRM,
    layer: true,
    esc: true,
  },
  {
    id: "confirm-trash",
    label: "Trash confirm on session cursor",
    story: COCKPIT,
    enter: async (ctx) => {
      await focusSidebar(ctx);
      await ctx.c.key("x");
    },
    expect: `${CONFIRM} || ${currentDialog("Trash")}`,
    layer: true,
    probeKeys: ["j", " "],
    esc: true,
  },
  {
    id: "run-config",
    label: "Run configuration",
    story: COCKPIT,
    enter: leaderKeys("t", "r"),
    expect: RUN_CONFIG,
    layer: true,
    passesLeader: true,
    esc: true,
  },
  {
    id: "run-config-cache",
    label: "Run Config + warm-cache confirm",
    story: COCKPIT,
    enter: cacheConfirm,
    expect: `${RUN_CONFIG} && ${node("[data-ui-cache-impact-confirm]")}`,
    layer: true,
    esc: true,
  },
  {
    id: "pinned-target",
    label: "Split stage, single pinned Prompt and wire receipt",
    story: COCKPIT,
    enter: enterPinnedPrompt,
    expect: `${node('[data-cockpit-layout="1x2"]')} && ${node('[data-cockpit-prompt-session="sess-live-review"]')} && document.querySelector("[data-cockpit-status]")?.textContent.includes("(PIN)") && !__kc.topLayer()`,
    leader: true,
  },
  {
    id: "pane-plan",
    label: "Artifact directory / Plan tab focused",
    story: COCKPIT,
    enter: enterPlan,
    expect: `document.activeElement?.closest(${js(ARTIFACT)}) && ${node(`${ARTIFACT} [data-desktop-item="plan.md"]`)} && !__kc.topLayer()`,
    leader: true,
  },
  {
    id: "pane-doc",
    label: "Document review of live ACP plan",
    story: COCKPIT,
    enter: async (ctx) => {
      await ctx.c.evaluate("__cowboyMockServer.setPlanSteps(3)");
      await enterPlan(ctx);
      await click(
        ctx.c,
        `[...document.querySelectorAll("button")].find(e=>e.textContent.trim()==="Live agent plan")`,
      );
      await focus(ctx.c, "[data-ui-doc-review]");
    },
    expect: `document.activeElement?.closest("[data-ui-doc-review]") && !__kc.topLayer()`,
    leader: true,
  },
  {
    id: "pane-reply",
    label: "Conversation reply opens a real document review",
    story: COCKPIT,
    enter: async (ctx) => {
      await focusReader(ctx);
      await ctx.c.key("L", MOD.shift);
      await focus(ctx.c, "[data-ui-doc-review]");
    },
    expect: `document.activeElement?.closest("[data-ui-doc-review]") && document.querySelector("[data-ui-doc-review]")?.textContent.includes("reply:") && !__kc.topLayer()`,
    leader: true,
  },
  {
    id: "pane-code-review",
    label: "Production Code Review focused",
    story: COCKPIT,
    enter: async (ctx) => {
      await leaderKeys("v")(ctx);
      await requireState(
        ctx.c,
        node("[data-desktop-review-workbench]"),
        "Code Review did not mount",
      );
      await focus(ctx.c, '[data-desktop-region="review.document"]');
    },
    expect: `document.activeElement?.closest("[data-desktop-review-workbench]") && !__kc.topLayer()`,
    leader: true,
  },
  {
    id: "tool-inspector",
    label: "Conversation tool inspector",
    story: COCKPIT,
    enter: async (ctx) => {
      await focusReader(ctx);
      await click(ctx.c, visibleNode('[data-desktop-widget-toggle="tool"]'));
    },
    expect: `__kc.topLayer()`,
    layer: true,
    esc: true,
  },
  {
    id: "approval-dock",
    label: "Semantic approval choices in conversation",
    story: APPROVAL,
    enter: focusReader,
    expect: `${node("[data-desktop-approval-dock]")} && !__kc.topLayer()`,
    leader: true,
    clip: true,
  },
  {
    id: "peek",
    label: "Foreign approval shown once in Peek",
    story: APPROVAL,
    enter: enterPeek,
    expect: `${node("[data-desktop-attention-peek]")} && document.documentElement.dataset.desktopLeader!=="armed"`,
    esc: true,
    escModes: ["mode:peek"],
  },
  {
    id: "peek-reader",
    label: "Peek alongside reader focus",
    story: APPROVAL,
    enter: async (ctx) => {
      await enterPeek(ctx);
      await focusReader(ctx);
    },
    expect: `${node("[data-desktop-attention-peek]")} && document.activeElement?.closest(${js(READER)})`,
    esc: true,
    escModes: ["mode:peek"],
    leader: true,
  },
];

// ---------------------------------------------------------------------------
// Runner
// ---------------------------------------------------------------------------

type Verdict = "PASS" | "FAIL" | "INFO" | "-" | "SKIP";
interface Finding {
  invariant: string;
  detail: string;
  element?: string;
}
interface StateResult {
  state: string;
  label: string;
  scale: number;
  reached: boolean;
  attempts: number;
  verdicts: Record<string, Verdict>;
  findings: Finding[];
  info: Finding[];
  notes: string[];
  screenshots: string[];
  ellipsis?: unknown[];
}

const INVARIANTS = ["I1", "I2", "I3", "I4", "I5", "I6"] as const;
const CHORDS = ["r", "w", "t", "l", "c", "v", "x", "a", "z", "[", "]", "q"];
/**
 * Chrome reserves Ctrl+T/W/N/Q on Windows/Linux: the browser acts before the
 * page sees the key, so the page cannot prevent them and dispatching them
 * would open/close tabs. Linux mode skips them (reported in report.json).
 */
const RESERVED_CTRL = new Set(["t", "w", "n", "q"]);
/**
 * Declared Vim overrides on Windows/Linux (chromeShortcutPolicy
 * INTENTIONAL_CHROME_VIM_OVERRIDES: Ctrl+D/U/F/B/H/J/K/L; L82): the app may
 * take these from Normal, so they are not I3 failures in Linux mode.
 */
const INTENTIONAL_CTRL_OVERRIDES = new Set(["d", "u", "f", "b", "h", "j", "k", "l"]);
const chords =
  opts.platform === "linux"
    ? CHORDS.filter((ch) => !RESERVED_CTRL.has(ch) && !INTENTIONAL_CTRL_OVERRIDES.has(ch))
    : CHORDS;
const PROBE_KEYS = ["x", "j", " "];

const READY = `!!window.__kc && !!window.__cowboyMockServer && !!document.querySelector("[data-cowboy-live-app=desktop][data-cowboy-live-ready=true] [data-cockpit-shell] [data-ui-conversation-reader]") && !!document.querySelector("[data-cockpit-prompt-editor] .cm-content")`;

class StateLost extends Error {}

async function load(c: CdpSession, story: string, scale: number) {
  const url = `${opts.url}/iframe.html?id=${story}&theme=dark&kind=desktop`;
  await c.open(
    url,
    {
      width: 1512,
      height: 945,
      mac: opts.platform === "mac",
      localStorage: {},
      initScript: `localStorage.clear();Object.assign(localStorage,${JSON.stringify(readingSettingsFixture(displayScale(scale)))});(${pageHelpers.toString()})();`,
    },
    READY,
  );
  const root = await c.evaluate<number>(
    "parseFloat(getComputedStyle(document.documentElement).fontSize)",
  );
  if (Math.abs(root - scale * 16) > 0.3)
    throw new Error(`root font ${root}px, expected ${scale * 16}px`);
  await Bun.sleep(150);
  await c.settle();
}

function stateExpression(state: StateDef): string {
  return `(${state.expect})${state.layer ? " && !!__kc.topLayer()" : ""}`;
}

async function enterState(c: CdpSession, state: StateDef, scale: number, notes: string[]) {
  for (let attempt = 0; attempt < 2; attempt++) {
    await load(c, state.story, scale);
    const local: string[] = [];
    await state.enter({ c, notes: local });
    if (await waitFor(c, stateExpression(state), 2200)) {
      notes.push(...local.filter((n) => !notes.includes(n)));
      return;
    }
  }
  throw new StateLost(
    `state not reached: ${state.expect}; active=${await c.evaluate("document.activeElement?.outerHTML.slice(0,180)")}`,
  );
}

async function run(c: CdpSession, state: StateDef, scale: number, result: StateResult) {
  const notes = result.notes;
  const fail = (invariant: string, detail: string, element?: string) =>
    result.findings.push({ invariant, detail, ...(element ? { element } : {}) });
  const info = (invariant: string, detail: string, element?: string) =>
    result.info.push({ invariant, detail, ...(element ? { element } : {}) });
  const mark = (inv: string, v: Verdict) => {
    const prev = result.verdicts[inv];
    if (prev === "FAIL") return;
    result.verdicts[inv] = v;
  };
  /** Re-enter the state if a key, chord or hot reload took it away. */
  const ensure = async () => {
    if (await evalTrue(c, `window.__kc && (${stateExpression(state)})`)) return;
    if (
      (state.layer || ["leader", "leader-group", "space-space"].includes(state.id)) &&
      (await evalTrue(c, "window.__kc && !__kc.topLayer()"))
    ) {
      try {
        await state.enter({ c, notes });
        if (await waitFor(c, stateExpression(state), 800)) return;
      } catch {
        // Stateful layers may need a fresh scenario to be re-entered.
      }
    }
    await enterState(c, state, scale, notes);
  };

  await enterState(c, state, scale, notes);
  result.reached = true;
  const shot = async (tag: string) => {
    const file = `${state.id}@${Math.round(scale * 100)}-${tag}.png`;
    await writeFile(join(opts.out, "shots", file), await c.screenshot());
    result.screenshots.push(file);
  };
  const entryShot = await c.screenshot();

  // I1 — one live keycap per key.
  const caps =
    await c.evaluate<Record<string, { label: string; state: string; where: string }[]>>(
      "__kc.liveCaps()",
    );
  mark("I1", "PASS");
  for (const [key, live] of Object.entries(caps))
    if (live.length > 1) {
      mark("I1", "FAIL");
      fail(
        "I1",
        `${live.length} live "${key}" keycaps`,
        live.map((l) => `${l.label}(${l.state}) @ ${l.where}`).join(" ; "),
      );
    }

  // I6 — clipped single-line chips (informational).
  if (state.clip && scale === MAX_PHYSICAL_SCALE) {
    const clipped =
      await c.evaluate<
        { where: string; text: string; scroll: number; client: number; ellipsis: boolean }[]
      >("__kc.clipped()");
    // Hard clips are reported; deliberate ellipsis truncation is counted only.
    const hard = clipped.filter((x) => !x.ellipsis);
    mark("I6", hard.length ? "INFO" : "PASS");
    for (const x of hard)
      info("I6", `"${x.text}" clipped: ${x.scroll}px in ${x.client}px`, x.where);
    const soft = clipped.length - hard.length;
    if (soft)
      notes.push(
        `I6: ${soft} single-line labels truncate with an ellipsis (by design; see report.json)`,
      );
    result.ellipsis = clipped.filter((x) => x.ellipsis);
  }

  // I5 — one Esc closes exactly the topmost layer. A first Esc that only
  // ends a mode inside the layer (a field's Esc, Vim Insert → Normal) is the
  // layer's own claim (L74/L79): then the next Esc must close the layer.
  if (state.esc) {
    await ensure();
    const plan = await c.evaluate<{ before: string[]; top: string[] }>(`(()=>{
      const root = ${state.escTop ?? "__kc.topLayer()"};
      return { before: __kc.signature(), top: __kc.rootSignature(root) };
    })()`);
    const top = new Set([...plan.top, ...(state.escModes ?? [])]);
    const layerMode = (d: string) => d.startsWith("mode:") && d.endsWith("@layer");
    let before = plan.before;
    let verdict: "PASS" | "FAIL" = "FAIL";
    for (let press = 1; press <= 2; press++) {
      await c.key("Escape");
      await c.settle(230);
      const after = await c.evaluate<string[]>("__kc.signature()");
      const removed = before.filter((d) => !after.includes(d));
      const extra = removed.filter((d) => !top.has(d) && !layerMode(d));
      const topGone = [...top].some((d) => before.includes(d) && !after.includes(d));
      if (topGone && !extra.length) {
        verdict = "PASS";
        break;
      }
      if (extra.length) {
        fail("I5", `Esc #${press} closed more than the topmost layer`, extra.join(" ; "));
        break;
      }
      const modeOnly = removed.length > 0 && removed.every(layerMode);
      if (press === 1 && modeOnly) {
        notes.push(`I5: Esc #1 ended ${removed.join(", ")} (mode Esc); checking Esc #2`);
        before = after;
        continue;
      }
      fail(
        "I5",
        press === 1
          ? "Esc did not close the topmost layer"
          : "Esc #2 (after a mode Esc) did not close the topmost layer",
        [...top].join(" ; ") || "(no layer found)",
      );
      break;
    }
    mark("I5", verdict);
    if (verdict === "FAIL") await shot("I5");
  } else mark("I5", "-");

  // I2 — exclusive layers own the keyboard.
  if (state.layer) {
    mark("I2", "PASS");
    for (const k of state.probeKeys ?? PROBE_KEYS) {
      await ensure();
      const name = k === " " ? "Space" : k;
      const before = await c.evaluate<{
        cursor: string | null;
        trash: number;
        leader: string | null;
        modalLabels: boolean;
      }>("__kc.background()");
      const roots = await c.evaluate<string[]>("__kc.armBackground()");
      await c.key(k);
      // Allow for the modal which-key menu's display delay before deciding
      // whether this is a legitimate local label mode.
      if (state.passesLeader && k === " ") await c.settle(350);
      const after = await c.evaluate<{
        cursor: string | null;
        trash: number;
        leader: string | null;
        modalLabels: boolean;
      }>("__kc.background()");
      const bg = await c.evaluate<{ key: string; root: string; target: string }[]>("__kc.bg");
      await c.evaluate("__kc.disarmBackground()");
      const stillOpen = await evalTrue(c, state.expect);
      const problems: [string, string | undefined][] = [];
      if (bg.length)
        problems.push([
          `${name} reached background pane`,
          bg.map((b) => `${b.root} (target ${b.target})`).join(" ; "),
        ]);
      if (after.trash > before.trash)
        problems.push([`${name} opened a Trash confirm behind the layer`, undefined]);
      if (stillOpen && after.cursor !== before.cursor)
        problems.push([
          `${name} moved the sidebar cursor behind the layer`,
          `${before.cursor} → ${after.cursor}`,
        ]);
      const localLabels = state.passesLeader && k === " " && stillOpen && after.modalLabels;
      if (before.leader !== "armed" && after.leader === "armed" && !localLabels)
        problems.push([
          `${name} armed the cockpit leader behind the layer`,
          "html[data-desktop-leader=armed]",
        ]);
      if (state.passesLeader && k === " " && (!localLabels || after.leader !== "armed"))
        problems.push(["Space did not arm only the modal's own control labels", undefined]);
      if (!roots.length) info("I2", "no background pane root found for the capture listener");
      if (!stillOpen && !problems.length)
        notes.push(`I2: ${name} was consumed by the layer (it closed)`);
      for (const [detail, element] of problems) {
        mark("I2", "FAIL");
        fail("I2", detail, element);
      }
      if (problems.length) await shot(`I2-${name}`);
    }
  } else if (state.control) {
    // Control: the same probes must have an effect with no layer open, or the
    // I2 checks above are blind.
    const effects: string[] = [];
    for (const [k, expr] of [
      ["j", "b.cursor !== a.cursor"],
      ["x", "a.trash > b.trash"],
    ] as const) {
      await ensure();
      const b = await c.evaluate<object>("__kc.background()");
      await c.key(k);
      const a = await c.evaluate<object>("__kc.background()");
      if (new Function("a", "b", `return ${expr}`)(a, b)) effects.push(k);
    }
    if (effects.length === 2) {
      mark("I2", "PASS");
      notes.push("I2 control: with no layer open, j moved the sidebar cursor and x opened Trash");
    } else {
      mark("I2", "FAIL");
      fail(
        "control",
        `I2 probes are blind: only [${effects.join(", ")}] of [j, x] had an effect with no layer open`,
      );
    }
    // I3 control: the app's own ⌘. (Stop, L65) is prevented, so the probe sees
    // preventDefault() when it happens.
    await ensure();
    await c.evaluate("__cowboyMockServer.setRunState('running');__kc.armBubble()");
    await c.settle();
    await c.key(".", PRIMARY);
    const stop = await c.evaluate<{ dp: boolean | null; n: number }>(
      "({dp: __kc.last ? __kc.last.defaultPrevented : null, n: __kc.prevented.length})",
    );
    if (stop.dp && stop.n > 0)
      notes.push(`I3 control: ${PRIMARY_LABEL}. (app Stop) observed as preventDefault()ed`);
    else
      fail(
        "control",
        `I3 probe is blind: ${PRIMARY_LABEL}. (app Stop) not observed as preventDefault()ed`,
      );
    await c.key("Escape");
  } else mark("I2", "-");

  // I4 — the leader works from inside the focused pane.
  if (state.leader) {
    await ensure();
    const focus = await c.evaluate<string>("__kc.describe(document.activeElement)");
    await c.key(" ");
    await c.key("k");
    const opened = await waitFor(c, CMD_MENU, 2000);
    mark("I4", opened ? "PASS" : "FAIL");
    if (!opened) {
      const leader = await c.evaluate<string>(
        "document.documentElement.dataset.desktopLeader ?? 'unset'",
      );
      fail("I4", `␣K did not open the CommandMenu (leader=${leader})`, focus);
      await shot("I4");
    } else {
      await c.key("Escape");
      await c.settle(230);
      if (await evalTrue(c, CMD_MENU)) notes.push("I4: CommandMenu did not close on Esc");
    }
  } else mark("I4", "-");

  // I3 — browser/OS chords pass through. Last: a chord the app acts on
  // (without preventing it) may change state the other checks rely on.
  mark("I3", "PASS");
  for (const ch of [...chords, ","]) {
    await ensure();
    const scopedInsertEscape =
      opts.platform === "linux" && ch === "["
        ? await c.evaluate<"palette" | "widget" | null>(`(() => {
            const field = document.activeElement;
            if (!field?.matches("input:not([readonly]),textarea:not([readonly])") ||
                field.matches("[data-vim-input-mode='normal']")) return null;
            const palette = field.closest("[data-desktop-palette]");
            if (palette && field.closest("[data-ui-fuzzy-mode='insert']")) {
              __kc.insertEscapeOwner = palette;
              return "palette";
            }
            const widget = field.closest("[data-ui-widget-field]");
            if (widget && field.closest("[data-desktop-keys='own']")) {
              __kc.insertEscapeOwner = widget;
              return "widget";
            }
            return null;
          })()`)
        : null;
    await c.evaluate("__kc.armBubble()");
    await c.key(ch, PRIMARY);
    const r = await c.evaluate<{
      dp: boolean | null;
      bubble: { dp: boolean } | null;
      prevented: { key: string; by: string; stack: string }[];
    }>(
      // The bubble probe saw the app's verdict before the harness guard ran.
      `({dp: __kc.bubble ? __kc.bubble.dp : __kc.stoppedDp ?? (__kc.last ? __kc.last.defaultPrevented : null), bubble: __kc.bubble, prevented: __kc.prevented})`,
    );
    const name = `${PRIMARY_LABEL}${ch.toUpperCase()}`;
    if (r.dp === null) {
      info("I3", `${name}: keydown not observed`);
      continue;
    }
    const by =
      r.prevented.map((p) => `${p.by} (${p.stack})`).join(" ; ") || (r.bubble?.dp ? "?" : "");
    if (ch === ",") {
      // Declared exception: Settings. Reported, never failing.
      info(
        "I3",
        `${name} (declared Settings exception): ${r.dp ? "preventDefault()ed" : "passes through"}`,
        by || undefined,
      );
    } else if (scopedInsertEscape) {
      const transitioned = await evalTrue(
        c,
        scopedInsertEscape === "palette"
          ? '__kc.insertEscapeOwner?.isConnected && __kc.insertEscapeOwner.querySelector("[data-ui-fuzzy-mode=normal]")?.contains(document.activeElement) && !document.activeElement?.matches("input,textarea")'
          : '__kc.insertEscapeOwner?.isConnected && __kc.insertEscapeOwner.contains(document.activeElement) && !document.activeElement?.matches("input,textarea")',
      );
      if (!r.dp || !transitioned) {
        mark("I3", "FAIL");
        fail(
          "I3",
          `${name} did not perform the scoped ${scopedInsertEscape} Insert → Normal transition`,
          by,
        );
      } else
        info(
          "I3",
          `${name} performed only the scoped ${scopedInsertEscape} Insert → Normal transition`,
        );
    } else if (r.dp) {
      mark("I3", "FAIL");
      fail("I3", `${name} preventDefault()ed`, by);
    } else if (!r.bubble)
      info("I3", `${name}: propagation stopped before window bubble (not prevented)`);
    if (!(await evalTrue(c, state.expect)))
      notes.push(`${name} changed app state (state re-entered)`);
  }

  if (c.contextEpoch !== 0)
    throw new StateLost(`page navigated or reloaded during the state (${c.contextEpoch})`);
  if (result.findings.length) {
    const file = `${state.id}@${Math.round(scale * 100)}-entry.png`;
    await writeFile(join(opts.out, "shots", file), entryShot);
    result.screenshots.unshift(file);
  }
}

await mkdir(join(opts.out, "shots"), { recursive: true });
const c = await CdpSession.connect(opts.cdp);
const results: StateResult[] = [];
const started = new Date().toISOString();
try {
  const states = STATES.filter((s) => !opts.only || opts.only.test(s.id));
  for (const scale of opts.scales) {
    for (const state of states) {
      let result!: StateResult;
      for (let attempt = 1; attempt <= 3; attempt++) {
        result = {
          state: state.id,
          label: state.label,
          scale,
          reached: false,
          attempts: attempt,
          verdicts: Object.fromEntries(INVARIANTS.map((i) => [i, "-"])) as Record<string, Verdict>,
          findings: [],
          info: [],
          notes: [],
          screenshots: [],
        };
        try {
          await run(c, state, scale, result);
          break;
        } catch (error) {
          const msg = error instanceof Error ? error.message : String(error);
          // Hot reloads / context loss: retry the state up to twice.
          if (
            attempt < 3 &&
            /context|navigat|Target|detached|closed|timeout/i.test(msg) &&
            !msg.includes("state not reached")
          ) {
            console.error(`  retry ${state.id}@${scale}: ${msg}`);
            continue;
          }
          result.notes.push(`error: ${msg}`);
          if (!result.reached)
            for (const inv of INVARIANTS) result.verdicts[inv] = inv === "I6" ? "-" : "SKIP";
          result.findings.push({ invariant: "setup", detail: msg });
          try {
            const file = `${state.id}@${Math.round(scale * 100)}-error.png`;
            await writeFile(join(opts.out, "shots", file), await c.screenshot());
            result.screenshots.push(file);
          } catch {}
          break;
        }
      }
      results.push(result);
      const v = INVARIANTS.map((i) => `${i}:${result.verdicts[i]}`).join(" ");
      console.error(
        `${state.id.padEnd(20)} @${String(Math.round(scale * 100)).padStart(3)}%  ${v}`,
      );
      for (const finding of result.findings)
        console.error(`  ${finding.invariant}: ${finding.detail} ${finding.element ?? ""}`);
    }
  }
} finally {
  await c.close();
}

// ---------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------

const failing = results.flatMap((r) =>
  r.findings.map((f) => ({ state: r.state, scale: r.scale, ...f })),
);
const report = {
  started,
  finished: new Date().toISOString(),
  url: opts.url,
  platform: opts.platform,
  primaryModifier:
    opts.platform === "mac" ? "Meta (navigator.platform=MacIntel emulated)" : "Control",
  chords: chords.map((ch) => `${PRIMARY_LABEL}${ch.toUpperCase()}`),
  skippedChords:
    opts.platform === "linux"
      ? CHORDS.filter((ch) => RESERVED_CTRL.has(ch)).map(
          (ch) => `Ctrl+${ch.toUpperCase()} (browser-reserved, never reaches the page)`,
        )
      : [],
  scales: opts.scales,
  invariants: {
    I1: "at most one live (available/active) visible keycap per key for Esc, ↵, ⌘↵",
    I2: "exclusive layer owns x/j/Space: no background pane, Trash confirm, sidebar cursor or leader effect",
    I3: "browser/OS chords never preventDefault()ed (⌘, and exact scoped Ctrl-[ Insert transitions audited separately)",
    I4: "␣K opens the CommandMenu from inside the focused pane",
    I5: "one Esc closes exactly the topmost layer",
    I6: "informational: clipped single-line chips/tabs at rest at maximum supported display scale",
  },
  pass: failing.length === 0,
  failures: failing,
  results,
};
await writeFile(join(opts.out, "report.json"), JSON.stringify(report, null, 2));

const pad = (s: string, n: number) => s.padEnd(n);
const lines = [
  `Desktop v4 keyboard conformance — ${opts.url} — platform ${opts.platform}`,
  "",
  `${pad("state", 22)}${pad("scale", 7)}${INVARIANTS.map((i) => pad(i, 6)).join("")}`,
  ...results.map(
    (r) =>
      `${pad(r.state, 22)}${pad(`${Math.round(r.scale * 100)}%`, 7)}${INVARIANTS.map((i) => pad(r.verdicts[i] ?? "-", 6)).join("")}`,
  ),
  "",
  `Failures (${failing.length}):`,
  ...failing.map(
    (f) =>
      `- ${f.state}@${Math.round(f.scale * 100)}% ${f.invariant}: ${f.detail}${f.element ? ` — ${f.element}` : ""}`,
  ),
  "",
  "Notes / informational:",
  ...results.flatMap((r) => [
    ...r.notes.map((n) => `- ${r.state}@${Math.round(r.scale * 100)}%: ${n}`),
    ...r.info.map(
      (f) =>
        `- ${r.state}@${Math.round(r.scale * 100)}% ${f.invariant}: ${f.detail}${f.element ? ` — ${f.element}` : ""}`,
    ),
  ]),
  "",
  `Report: ${join(opts.out, "report.json")}`,
];
console.log(lines.join("\n"));
process.exit(failing.length ? 1 : 0);
