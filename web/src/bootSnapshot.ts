import { readNativeGlobal } from "./nativeBridge";
import { isStallActivityBusy } from "./stallContext";
import { isUiTelemetryBusy } from "./uiTelemetry";

// Last-screen snapshot for an instant, progressive open
// (docs/offline-first-sync.md §Boot presentation).
//
// The app is client-rendered and per-user, so it cannot be pre-rendered at
// build time. Instead it pre-renders ITSELF: when the screen is at rest it
// saves a sanitized static copy of what `#root` shows, plus the CSS that copy
// uses. On the next open `index.html` mounts that copy in a closed shadow root
// above the booting app and cross-fades it away once the live app has painted.
// The user sees their real last screen in the first frames, and live content
// replaces it in place.
//
// This module has no store or React dependency: the auth layer clears the
// snapshot and must never open the product socket.

export const BOOT_SNAPSHOT_CACHE = "cowboy-boot-snapshot-v1";
/** Version 4 excludes conversations still shown as source text; version 3
 * excluded Desktop Review stream patches; version 2 editable content. */
export const BOOT_SNAPSHOT_VERSION = 4;
export const BOOT_SNAPSHOT_URL = "/__boot/snapshot.json";
/** What the document can learn about the saved screen SYNCHRONOUSLY, before
 *  Cache Storage answers: enough to decide whether one is coming, so the
 *  skeleton is not painted only to be replaced a moment later. */
export const BOOT_SNAPSHOT_HINT_KEY = "cowboy:boot-snapshot";
export const BOOT_THEME_KEY = "cowboy:boot-theme";
export const BOOT_SURFACE_KEY = "cowboy:boot-surface";
/** Parsing a snapshot larger than this costs more than the wait it saves. */
export const BOOT_SNAPSHOT_MAX_CHARS = 1_000_000;
const INLINE_IMAGE_MAX_CHARS = 65_536;
/** The overlay cannot scroll, so only the viewport is worth keeping. The
 * margin leaves room for shadows and just-off-screen sticky chrome. */
const VIEWPORT_MARGIN_PX = 64;

export interface BootSnapshot {
  readonly v: typeof BOOT_SNAPSHOT_VERSION;
  readonly user: string;
  readonly sessionId: string | null;
  readonly width: number;
  readonly height: number;
  readonly scheme: "light" | "dark";
  /** `system` follows the OS scheme, so a changed scheme invalidates it. */
  readonly themeMode: string;
  readonly savedAt: number;
  readonly htmlClass: string;
  readonly htmlStyle: readonly (readonly [string, string])[];
  readonly css: string;
  /** `@font-face` is ignored inside a shadow tree; it goes to the document. */
  readonly fontCss: string;
  readonly html: string;
}

export interface BootSnapshotContext {
  readonly user: string;
  readonly sessionId: string | null;
  readonly themeMode: string;
  /** A streaming turn repaints constantly, so the periodic capture skips it.
   * Leaving the app still saves the screen the user actually last saw. */
  readonly busy: boolean;
}

// --- Pure policy (unit-tested) ----------------------------------------------

/** Split a selector list on its top-level commas. */
export function splitSelectorList(selector: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let quote = "";
  let start = 0;
  for (let index = 0; index < selector.length; index += 1) {
    const char = selector[index]!;
    if (quote !== "") {
      if (char === "\\") index += 1;
      else if (char === quote) quote = "";
    } else if (char === '"' || char === "'") quote = char;
    else if (char === "(" || char === "[") depth += 1;
    else if (char === ")" || char === "]") depth -= 1;
    else if (char === "," && depth === 0) {
      parts.push(selector.slice(start, index).trim());
      start = index + 1;
    }
  }
  parts.push(selector.slice(start).trim());
  return parts.filter((part) => part !== "");
}

/** Class names a selector mentions. */
export function classTokens(selector: string): string[] {
  return [...selector.matchAll(/\.(-?[_a-zA-Z][\w-]*)/g)].map((match) => match[1]!);
}

/** Whether a style rule can still match something in the snapshot. One
 * alternative of a selector list matches only if EVERY class it names is
 * present — that is what prunes the bulk of an app-wide sheet. A functional
 * pseudo-class (`:not(.a)`, `:is(.a, .b)`) breaks that implication, so there
 * any one present class keeps the rule. A classless rule is global. */
export function keepStyleRule(selector: string, used: ReadonlySet<string>): boolean {
  return compileSelector(selector)(used);
}

function compileSelector(selector: string): (used: ReadonlySet<string>) => boolean {
  const alternatives = splitSelectorList(selector).map((part) => ({
    tokens: classTokens(part),
    any: /:(is|where|not|has|matches|any)\(/i.test(part),
  }));
  return (used) => alternatives.some(({ tokens, any }) =>
    tokens.length === 0 || (any ? tokens.some((token) => used.has(token)) : tokens.every((token) => used.has(token))));
}

/** A shadow tree contains no `html` or `body`, so the rules that carry the
 * document's custom properties and base typography are retargeted at the
 * host. Children inherit from it exactly as they did from `<html>`. */
export function scopedSelector(selector: string): string {
  return selector
    .replace(/(^|[\s>+~])(?::root|html|body)(?![\w-])/g, "$1:host")
    .replace(/:host\s*[\s>]\s*:host(?![\w-])/g, ":host");
}

/** The `<html>` inline declarations a snapshot may carry: the global font
 * scale (every `rem` depends on it), the canvas colour, and Matrix's own
 * custom properties. Mirrors the allow-list in `index.html`. */
export function restorableHtmlStyle(name: string): boolean {
  return /^(font-size|background-color|--(matrix|cowboy|vv|kb|cb)-[\w-]+)$/.test(name);
}

/** Attributes that must not survive into a static copy. `id` stays: the shadow
 * root scopes it away from the document, and SVG paint servers (`url(#id)`)
 * stop rendering without it. */
export function strippedAttribute(name: string, value: string): boolean {
  const lower = name.toLowerCase();
  return lower.startsWith("on") || lower === "tabindex" || lower === "autofocus" ||
    lower === "contenteditable" || lower === "srcdoc" || /^\s*javascript:/i.test(value);
}

/** Whether a box lies wholly outside the viewport the overlay will cover. */
export function outsideViewport(
  box: { left: number; top: number; right: number; bottom: number },
  width: number,
  height: number,
  margin = VIEWPORT_MARGIN_PX,
): boolean {
  return box.right < -margin || box.bottom < -margin ||
    box.left > width + margin || box.top > height + margin;
}

// --- Capture (browser only) --------------------------------------------------

const REMOVED_NODES = "script, style, link, meta, base, noscript, template, " +
  "[data-mobile-sync-pill], [data-boot-exclude]";
/** Live, editable or scripted content: keep its space, never its old contents. */
const BOXED_NODES = new Set([
  "IFRAME", "OBJECT", "EMBED", "CANVAS", "VIDEO", "AUDIO", "TEXTAREA", "INPUT",
]);

function restingScreen(root: HTMLElement): boolean {
  // Reject activity before scanning the entire document for open surfaces.
  if (isUiTelemetryBusy() || isStallActivityBusy()) return false;
  const focused = document.activeElement;
  if (focused instanceof HTMLElement && (
    focused.isContentEditable || focused.tagName === "TEXTAREA" || focused.tagName === "INPUT" ||
    focused.hasAttribute("data-vim-command-sink")
  )) return false;
  // Sheets, dialogs and menus portal to <body>; their presence means open.
  if (
    document.querySelector(
      "[data-detent-sheet='true'], [data-obsidian-sheet], .MuiModal-root, .MuiPopover-root, " +
        "[role='dialog'][aria-modal='true'], [data-mobile-pager-modal='true']",
    )
  ) return false;
  // A boot, setup or loading screen; text whose Markdown has not arrived; a drawer; a surface mid-gesture; the
  // keyboard; or the Review page, whose content is the workspace read over the
  // network (the boot script never shows a snapshot for it either).
  if (
    root.querySelector(
      "#app-splash, [data-boot-loading], [data-markdown-fallback], [data-machine-setup-gate], " +
        "[data-mobile-drawer-open='true'], [data-mobile-drawer-moving='true'], " +
        "[data-mobile-product-moving='true'], [data-mobile-keyboard-open='true'], " +
        "[data-mobile-product='review'], [data-review-all-stream]",
    )
  ) return false;
  return true;
}

function pinBox(copy: HTMLElement, box: DOMRect): void {
  copy.style.setProperty("box-sizing", "border-box");
  copy.style.setProperty("width", `${String(Math.round(box.width))}px`);
  copy.style.setProperty("height", `${String(Math.round(box.height))}px`);
  copy.style.setProperty("flex-shrink", "0");
}

type CaptureBounds = { left: number; top: number; right: number; bottom: number };

function childBounds(original: HTMLElement, box: DOMRect, bounds: CaptureBounds): CaptureBounds {
  const vertical = original.scrollHeight > original.clientHeight;
  const horizontal = original.scrollWidth > original.clientWidth;
  if (!vertical && !horizontal) return bounds;
  const style = getComputedStyle(original);
  const clipX = horizontal && /^(auto|scroll)$/.test(style.overflowX);
  const clipY = vertical && /^(auto|scroll)$/.test(style.overflowY);
  if (!clipX && !clipY) return bounds;
  return {
    left: clipX ? Math.max(bounds.left, box.left) : bounds.left,
    right: clipX ? Math.min(bounds.right, box.right) : bounds.right,
    top: clipY ? Math.max(bounds.top, box.top) : bounds.top,
    bottom: clipY ? Math.min(bounds.bottom, box.bottom) : bounds.bottom,
  };
}

/** Build a shallow shell before visiting any children. */
function* freeze(original: Node, bounds: CaptureBounds, used: Set<string>): Generator<void, Node | null> {
  if (!(original instanceof HTMLElement)) {
    const copy = original.cloneNode(false);
    if (copy instanceof Element && original instanceof Element) {
      if (original.matches(REMOVED_NODES)) return null;
      sanitize(copy, used);
    }
    for (const child of original.childNodes) {
      const frozen = yield* freeze(child, bounds, used);
      if (frozen) copy.appendChild(frozen);
    }
    yield;
    return copy;
  }
  if (original.matches(REMOVED_NODES)) return null;
  const copy = original.cloneNode(false) as HTMLElement;
  const box = original.getBoundingClientRect();
  if (
    BOXED_NODES.has(original.tagName) || original.isContentEditable ||
    original.classList.contains("cm-editor") || original.hasAttribute("data-review-all-stream")
  ) {
    const placeholder = document.createElement("div");
    placeholder.className = copy.className;
    placeholder.style.cssText = copy.style.cssText;
    placeholder.style.setProperty("display", "inline-block");
    pinBox(placeholder, box);
    sanitize(placeholder, used);
    yield;
    return placeholder;
  }
  sanitize(copy, used);
  if ((box.width > 0 || box.height > 0) && outsideViewport({ left: box.left - bounds.left, right: box.right - bounds.left, top: box.top - bounds.top, bottom: box.bottom - bounds.top }, bounds.right - bounds.left, bounds.bottom - bounds.top)) {
    pinBox(copy, box);
    yield;
    return copy;
  }
  if (original.scrollTop !== 0 || original.scrollLeft !== 0) {
    copy.setAttribute(
      "data-boot-scroll",
      `${String(Math.round(original.scrollTop))},${String(Math.round(original.scrollLeft))}`,
    );
  }
  if (original instanceof HTMLImageElement) {
    // Pin the box so a slow or missing image cannot reflow the picture.
    pinBox(copy, box);
    if (original.src.startsWith("data:") && original.src.length > INLINE_IMAGE_MAX_CHARS) {
      copy.removeAttribute("src");
      copy.removeAttribute("srcset");
    }
  }
  const clip = childBounds(original, box, bounds);
  yield;
  for (const child of original.childNodes) {
    const frozen = yield* freeze(child, clip, used);
    if (frozen) copy.appendChild(frozen);
  }
  return copy;
}

function sanitize(node: Element, used: Set<string>): void {
  for (let index = node.attributes.length - 1; index >= 0; index -= 1) {
    const attribute = node.attributes[index]!;
    if (strippedAttribute(attribute.name, attribute.value)) node.removeAttribute(attribute.name);
  }
  for (const name of node.classList) used.add(name);
}

function* staticCopy(root: HTMLElement): Generator<void, { clone: HTMLElement; used: Set<string> }> {
  const used = new Set<string>([...document.documentElement.classList, ...document.body.classList]);
  const clone = (yield* freeze(root, { left: 0, top: 0, right: globalThis.innerWidth, bottom: globalThis.innerHeight }, used)) as HTMLElement;
  return { clone, used };
}

function ruleHeader(rule: CSSRule): string {
  const text = rule.cssText;
  const brace = text.indexOf("{");
  return brace === -1 ? text : text.slice(0, brace).trim();
}

type IndexedRule = { rule: CSSStyleRule; matches: (used: ReadonlySet<string>) => boolean; selector: string; source: string };
const ruleIndex = new WeakMap<CSSStyleSheet | CSSRuleList, (IndexedRule | undefined)[]>();

function* serializeRules(
  rules: CSSRuleList,
  used: ReadonlySet<string>,
  css: string[],
  fonts: string[],
  key: CSSStyleSheet | CSSRuleList = rules,
): Generator<void> {
  let index = ruleIndex.get(key);
  if (!index || index.length > rules.length) {
    index = [];
    ruleIndex.set(key, index);
  }
  const length = rules.length;
  for (let i = 0; i < length; i++) {
    yield;
    const rule = rules[i];
    if (rule instanceof CSSFontFaceRule) {
      fonts.push(rule.cssText);
    } else if (rule instanceof CSSStyleRule) {
      let entry = index[i];
      const source = rule.selectorText;
      if (!entry || entry.rule !== rule || entry.source !== source) {
        entry = {
          rule,
          source,
          selector: scopedSelector(source),
          matches: compileSelector(source),
        };
        index[i] = entry;
      }
      if (!entry.matches(used)) continue;
      css.push(entry.selector === source ? rule.cssText : `${entry.selector} { ${rule.style.cssText} }`);
    } else if (rule instanceof CSSKeyframesRule) {
      css.push(rule.cssText);
    } else if (rule instanceof CSSImportRule) {
      try {
        if (rule.styleSheet) yield* serializeRules(rule.styleSheet.cssRules, used, css, fonts, rule.styleSheet);
      } catch {
        // A cross-origin import cannot be read.
      }
    } else if (rule && "cssRules" in rule && rule.cssRules instanceof CSSRuleList) {
      const inner: string[] = [];
      yield* serializeRules(rule.cssRules, used, inner, fonts);
      if (inner.length > 0) css.push(`${ruleHeader(rule)} { ${inner.join("\n")} }`);
    }
  }
  index.length = length;
}

function* usedStyles(used: ReadonlySet<string>): Generator<void, { css: string; fontCss: string }> {
  const css: string[] = [];
  const fonts: string[] = [];
  const sheets: CSSStyleSheet[] = [...document.styleSheets, ...document.adoptedStyleSheets];
  for (const sheet of sheets) {
    try {
      yield* serializeRules(sheet.cssRules, used, css, fonts, sheet);
    } catch {
      // A cross-origin sheet cannot be read.
    }
  }
  return { css: css.join("\n"), fontCss: fonts.join("\n") };
}

// Leave a frame for input and paint between slices, including on WebKit
// without requestIdleCallback. Serialization itself cannot be interrupted.
const FRAME_DELAY_MS = 16;
const yieldPhase = () => new Promise<void>((resolve) => setTimeout(resolve, FRAME_DELAY_MS));

// A newer capture or sign-out invalidates any suspended background capture.
let captureGeneration = 0;

interface CaptureOptions {
  cooperative?: boolean;
  signal?: AbortSignal;
  stillCurrent?: () => boolean;
}

/** Save the current resting screen. Resolves `false` when there is nothing
 * worth saving; never throws. */
export async function captureBootSnapshot(context: BootSnapshotContext, options: CaptureOptions = {}): Promise<boolean> {
  try {
    if (document.documentElement.hasAttribute("data-cb-theme-preview")) return false;
    const root = document.getElementById("root");
    if (!root || typeof caches === "undefined" || !restingScreen(root)) return false;
    const generation = ++captureGeneration;
    const visibility = document.visibilityState;
    const valid = (): boolean => generation === captureGeneration &&
      !options.signal?.aborted && (options.stillCurrent?.() ?? true) &&
      document.visibilityState === visibility && root.isConnected &&
      !document.documentElement.hasAttribute("data-cb-theme-preview") && restingScreen(root);
    if (options.cooperative && !valid()) return false;
    const drainSync = <T>(steps: Generator<void, T>): T => {
      let step = steps.next();
      while (!step.done) step = steps.next();
      return step.value;
    };
    const drain = async <T>(steps: Generator<void, T>): Promise<T> => {
      let start = performance.now();
      for (;;) {
        const step = steps.next();
        if (step.done) return step.value;
        if (options.cooperative && performance.now() - start >= 4) {
          await yieldPhase();
          if (!valid()) throw new Error("Capture superseded");
          start = performance.now();
        }
      }
    };
    const { clone, used } = options.cooperative ? await drain(staticCopy(root)) : drainSync(staticCopy(root));
    if (options.cooperative) {
      await yieldPhase();
      if (!valid()) return false;
    }
    const html = clone.innerHTML;
    if (html.length > BOOT_SNAPSHOT_MAX_CHARS) return false;
    if (options.cooperative) {
      await yieldPhase();
      if (!valid()) return false;
    }
    const { css, fontCss } = options.cooperative ? await drain(usedStyles(used)) : drainSync(usedStyles(used));
    if (html.length + css.length + fontCss.length > BOOT_SNAPSHOT_MAX_CHARS) return false;
    const style = document.documentElement.style;
    const htmlStyle: [string, string][] = [];
    for (let index = 0; index < style.length; index += 1) {
      const name = style.item(index);
      if (restorableHtmlStyle(name)) htmlStyle.push([name, style.getPropertyValue(name).trim()]);
    }
    const snapshot: BootSnapshot = {
      v: BOOT_SNAPSHOT_VERSION,
      user: context.user,
      sessionId: context.sessionId,
      width: globalThis.innerWidth,
      height: globalThis.innerHeight,
      scheme: globalThis.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light",
      themeMode: context.themeMode,
      savedAt: Date.now(),
      htmlClass: document.documentElement.className,
      htmlStyle,
      css,
      fontCss,
      html,
    };
    if (options.cooperative) {
      await yieldPhase();
      if (!valid()) return false;
    }
    const cache = await caches.open(BOOT_SNAPSHOT_CACHE);
    if (!valid()) return false;
    const response = new Response(JSON.stringify(snapshot), {
      headers: { "content-type": "application/json" },
    });
    if (options.cooperative) await yieldPhase();
    if (!valid()) return false;
    await cache.put(BOOT_SNAPSHOT_URL, response);
    try {
      const { css: _css, fontCss: _fontCss, html: _html, ...hint } = snapshot;
      globalThis.localStorage?.setItem(BOOT_SNAPSHOT_HINT_KEY, JSON.stringify(hint));
    } catch {
      // Without the hint the next open simply shows the skeleton first.
    }
    return true;
  } catch {
    return false;
  }
}

/** Forget the saved screen: sign-out, a login answer, another account. */
export function clearBootSnapshot(): void {
  captureGeneration += 1;
  try {
    globalThis.localStorage?.removeItem(BOOT_SNAPSHOT_HINT_KEY);
    if (typeof caches !== "undefined") {
      void caches.delete(BOOT_SNAPSHOT_CACHE).catch(() => undefined);
    }
  } catch {
    // No Cache Storage (native WKWebView): nothing was saved either.
  }
}

interface BootHandle {
  done: boolean;
  ready(): void;
}

/** The live app has painted what the user came for: let the overlay go. Two
 * frames later, so that paint is on screen before the cross-fade starts. */
export function signalBootReady(): void {
  const boot = readNativeGlobal<BootHandle>("__matrixBoot", "__cowboyBoot");
  if (boot === undefined || boot.done) return;
  const frame = globalThis.requestAnimationFrame ?? ((run: () => void) => setTimeout(run, 16));
  frame(() => frame(() => boot.ready()));
}

/** Record which chrome the app actually chose, so the next open's skeleton
 * wears the same one. The app's rule reads `navigator.maxTouchPoints` and the
 * native host, neither of which CSS can see; the static shell approximates it
 * with media queries only until this has been written once. */
export function rememberBootSurface(desktop: boolean): void {
  try {
    globalThis.localStorage?.setItem(BOOT_SURFACE_KEY, desktop ? "desktop" : "touch");
  } catch {
    // Privacy mode: the shell keeps its media-query approximation.
  }
}

/** Record the app's real canvas colours for the static boot shell, so the
 * first frame of the NEXT open already matches the chosen appearance. */
export function rememberBootTheme(
  colours: { bg: string; ink: string; paper: string; line: string },
): void {
  try {
    globalThis.localStorage?.setItem(BOOT_THEME_KEY, JSON.stringify(colours));
  } catch {
    // Privacy mode: the shell falls back to the OS scheme.
  }
}

const PLAIN_TEXT_RETRY_MS = 2_500;

/** Start background work only when the browser has an idle opportunity.
 * Re-read the context at dispatch and between phases, not at scheduling time. */
export function scheduleBootSnapshot(context: () => BootSnapshotContext | null): () => void {
  const abort = new AbortController();
  let later: ReturnType<typeof setTimeout> | undefined;
  const run = (): void => {
    const current = context();
    if (abort.signal.aborted || document.visibilityState !== "visible" || !current || current.busy) return;
    // Nothing else tells that the Markdown of this screen has arrived.
    if (document.querySelector("#root [data-markdown-fallback]")) {
      later = setTimeout(run, PLAIN_TEXT_RETRY_MS);
      return;
    }
    void captureBootSnapshot(current, {
      cooperative: true,
      signal: abort.signal,
      stillCurrent: () => {
        const next = context();
        return next !== null && !next.busy && next.user === current.user &&
          next.sessionId === current.sessionId && next.themeMode === current.themeMode;
      },
    });
  };
  const cancel = typeof globalThis.requestIdleCallback === "function"
    ? (() => {
      const id = globalThis.requestIdleCallback(run);
      return () => globalThis.cancelIdleCallback(id);
    })()
    : (() => {
      const id = setTimeout(run, FRAME_DELAY_MS);
      return () => clearTimeout(id);
    })();
  return () => {
    abort.abort();
    clearTimeout(later);
    cancel();
  };
}

/** Backstop for a screen that changes without the app noticing. */
const PERIODIC_CAPTURE_MS = 300_000;

/** Keep the saved screen current WHILE THE APP IS ALIVE.
 *
 * The obvious trigger — save the screen as the user leaves — does not work:
 * writing to Cache Storage is asynchronous and a document being discarded
 * does not stay alive to finish it. Keep the last cooperative capture on
 * pagehide and visibility loss. Walking layout and styles there blocks reload. */
export function installBootSnapshot(context: () => BootSnapshotContext | null): () => void {
  let cancelPeriodic: (() => void) | undefined;
  const onPeriodic = (): void => {
    cancelPeriodic?.();
    if (document.visibilityState === "visible") cancelPeriodic = scheduleBootSnapshot(context);
  };
  const timer = setInterval(onPeriodic, PERIODIC_CAPTURE_MS);
  return () => {
    clearInterval(timer);
    cancelPeriodic?.();
  };
}
