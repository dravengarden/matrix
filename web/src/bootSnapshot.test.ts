// The boot presentation's pure policy, plus the contract that index.html's
// inline loader and this module still agree (docs/offline-first-sync.md
// §Boot presentation). The capture itself needs a live document and is
// verified in the browser.
import { readFile } from "node:fs/promises";
import { runInNewContext } from "node:vm";
import { test } from "bun:test";
import { assert, assertEquals, assertFalse } from "../../tools/test-assert.ts";
import {
  BOOT_SNAPSHOT_CACHE,
  BOOT_SNAPSHOT_HINT_KEY,
  BOOT_SNAPSHOT_URL,
  BOOT_SNAPSHOT_VERSION,
  BOOT_SURFACE_KEY,
  BOOT_THEME_KEY,
  classTokens,
  keepStyleRule,
  outsideViewport,
  restorableHtmlStyle,
  scopedSelector,
  splitSelectorList,
  strippedAttribute,
} from "./bootSnapshot.ts";

test("a selector list splits only on its top-level commas", () => {
  assertEquals(splitSelectorList(".a, .b > .c"), [".a", ".b > .c"]);
  assertEquals(splitSelectorList(":is(.a, .b) .c"), [":is(.a, .b) .c"]);
  assertEquals(splitSelectorList("[title='a,b'], .c"), ["[title='a,b']", ".c"]);
});

test("classTokens reads every class a selector names", () => {
  assertEquals(classTokens(".css-1ab .css-2cd:hover"), ["css-1ab", "css-2cd"]);
  assertEquals(classTokens("div[data-x='.y']"), ["y"]); // harmless over-read
  assertEquals(classTokens("html"), []);
});

test("a rule survives only when some alternative can still match", () => {
  const used = new Set(["css-a", "css-b"]);
  // Global rules always survive: they carry the reset and the type styles.
  assert(keepStyleRule("html, body", used));
  assert(keepStyleRule("*, *::before", used));
  assert(keepStyleRule(".css-a", used));
  // Every class of a plain compound must be present, or it cannot match.
  assertFalse(keepStyleRule(".css-a.css-missing", used));
  assertFalse(keepStyleRule(".css-missing .css-a", used));
  // One matching alternative is enough.
  assert(keepStyleRule(".css-missing, .css-b", used));
  // A functional pseudo-class breaks the implication, so any hit keeps it.
  assert(keepStyleRule(".css-a:not(.css-missing)", used));
  assertFalse(keepStyleRule(".css-missing:not(.css-other)", used));
});

test("document-level selectors are retargeted at the shadow host", () => {
  assertEquals(scopedSelector(":root"), ":host");
  assertEquals(scopedSelector("html, body"), ":host, :host");
  assertEquals(scopedSelector("body .css-a"), ":host .css-a");
  assertEquals(scopedSelector("html body .css-a"), ":host .css-a");
  // Never rewrite a class, attribute value or custom element that merely
  // contains the word.
  assertEquals(scopedSelector(".bodybuilder"), ".bodybuilder");
  assertEquals(scopedSelector("[data-x='body']"), "[data-x='body']");
  assertEquals(scopedSelector(".css-a"), ".css-a");
});

test("only presentation-critical html declarations are restorable", () => {
  // Every `rem` in the snapshot depends on the global font scale.
  assert(restorableHtmlStyle("font-size"));
  assert(restorableHtmlStyle("background-color"));
  assert(restorableHtmlStyle("--cowboy-font-scale"));
  assert(restorableHtmlStyle("--cb-surface-canvas"));
  assert(restorableHtmlStyle("--vv-height"));
  assert(restorableHtmlStyle("--kb-inset"));
  assertFalse(restorableHtmlStyle("position"));
  assertFalse(restorableHtmlStyle("--other-app"));
});

test("a static copy carries no script surface", () => {
  assert(strippedAttribute("onclick", "run()"));
  assert(strippedAttribute("ONCLICK", "run()"));
  assert(strippedAttribute("href", " javascript:run()"));
  assert(strippedAttribute("autofocus", ""));
  assert(strippedAttribute("contenteditable", "true"));
  // `id` stays: the shadow root scopes it, and SVG `url(#id)` paint servers
  // stop rendering without it.
  assertFalse(strippedAttribute("id", "gradient-1"));
  assertFalse(strippedAttribute("class", "css-a"));
  assertFalse(strippedAttribute("href", "/sessions/1"));
});

test("only boxes wholly off the viewport are dropped", () => {
  const box = (top: number, bottom: number) => ({ left: 0, right: 390, top, bottom });
  assertFalse(outsideViewport(box(0, 100), 390, 844));
  assertFalse(outsideViewport(box(800, 900), 390, 844)); // straddles the fold
  assertFalse(outsideViewport(box(-40, -10), 390, 844, 64)); // inside the margin
  assert(outsideViewport(box(-900, -800), 390, 844));
  assert(outsideViewport(box(2000, 2100), 390, 844));
});

test("index.html's inline loader and this module agree", async () => {
  const html = await readFile(new URL("../index.html", import.meta.url), "utf8");
  assert(html.includes(JSON.stringify(BOOT_SNAPSHOT_CACHE)), BOOT_SNAPSHOT_CACHE);
  assert(html.includes(JSON.stringify(BOOT_SNAPSHOT_URL)), BOOT_SNAPSHOT_URL);
  assert(html.includes(JSON.stringify(BOOT_THEME_KEY)), BOOT_THEME_KEY);
  assert(html.includes(JSON.stringify(BOOT_SURFACE_KEY)), BOOT_SURFACE_KEY);
  assert(html.includes(JSON.stringify(BOOT_SNAPSHOT_HINT_KEY)), BOOT_SNAPSHOT_HINT_KEY);
  assert(html.includes(`snap.v !== ${BOOT_SNAPSHOT_VERSION}`), "snapshot format version");
  // The document must never be left on a bare canvas: every path that
  // declines the saved screen has to bring the skeleton back.
  assert(html.includes("boot-restoring"), "boot-restoring class");
  // One predicate, read synchronously before the first paint and again when
  // Cache Storage answers. Two copies drifted apart once already: the
  // document held the skeleton back for a snapshot the loader then refused.
  assertEquals(html.split("__cowboyBootEligible").length - 1, 3, "shared eligibility predicate");
  // Whatever the loader decides, it must never end on a bare canvas.
  assert(html.includes("return reveal()"), "declining the saved screen reveals the skeleton");
  assert(html.includes(".catch(reveal)"), "a failed lookup reveals the skeleton");
  // The skeleton's chrome follows the app's own last answer, not a width.
  assert(html.includes("html.boot-desktop"), "boot-desktop class");
  assert(html.includes("html.boot-touch"), "boot-touch class");
  // The overlay must stay inert, unfocusable and out of the accessibility
  // tree: it is a picture, not the app.
  assert(html.includes("host.inert = true"));
  assert(html.includes('attachShadow({ mode: "closed" })'));
  // A stuck app must never hide behind a picture of itself.
  assert(/setTimeout\(\(\) => boot\.ready\(\), \d+\)/.test(html));
  // The same declarations restorableHtmlStyle captures, split by where they
  // may be applied: only `font-size` has to reach <html>, because `rem`
  // resolves against the document root. Putting the captured viewport
  // variables there too would lay the booting app out against stale values.
  assert(html.includes(`name === "font-size" || name === "background-color"`));
  assert(html.includes("^--(cowboy|vv|kb|cb)-[\\w-]+$"));
  assert(html.includes("host.style.setProperty(name, value)"));
  // The saved screen must not be shown in a face that is about to change:
  // the same text in a fallback has different metrics, so revealing it early
  // makes the whole screen reflow when the app repaints it.
  assert(html.includes("opacity:0"), "the overlay mounts rendered but invisible");
  // By the text this screen contains, not by family alone: a bare family name
  // only pulls the default unicode subset, so a Chinese transcript would be
  // drawn in a fallback and reflow when the real subset arrived.
  assert(html.includes("document.fonts.check(spec, sample)"), "checked against its own text");
  assert(html.includes("document.fonts.load(spec, sample)"), "and loaded with it");
  assert(/BOOT_FONT_WAIT_MS = \d+/.test(html), "with a bounded wait");
  assert(/BOOT_FONT_WAIT_MS = \d+/.test(html), "with a bounded wait");
});

test("the static boot shell and BootSkeleton render the same markup", async () => {
  const html = await readFile(new URL("../index.html", import.meta.url), "utf8");
  const skeleton = await readFile(new URL("./BootSkeleton.tsx", import.meta.url), "utf8");
  // Both must paint one shape, or the document's first frame would jump when
  // React takes over.
  for (const name of ["boot-shell", "boot-rail", "boot-main", "boot-feed", "boot-card", "boot-own", "boot-composer", "boot-tools", "boot-nav", "boot-gap", "boot-dot", "boot-bar"]) {
    assert(html.includes(name), `index.html is missing .${name}`);
    assert(skeleton.includes(name), `BootSkeleton is missing .${name}`);
  }
  const count = (source: string, token: string): number =>
    source.split(token).length - 1;
  assertEquals(count(html, 'class="boot-card'), count(skeleton, 'className="boot-card'));
});

test("snapshot handover retains font rules until the live lazy CSS arrives", async () => {
  const html = await readFile(new URL("../index.html", import.meta.url), "utf8");
  assert(html.includes('fonts.id = "boot-snapshot-fonts"'));
  assertFalse(html.includes('document.getElementById("boot-snapshot-fonts")?.remove()'));
  const reading = await readFile(new URL("./readingSettings.ts", import.meta.url), "utf8");
  const faces = reading.slice(reading.indexOf("export function useReadingFontFaces"));
  assert(faces.includes("useLayoutEffect"), "font family must be selected before first paint");
});

test("the document declines old snapshots before showing stale editor text", async () => {
  const html = await readFile(new URL("../index.html", import.meta.url), "utf8");
  const source = html.slice(html.indexOf("window.__cowboyBootEligible = (snap) => {"));
  const predicate = source.slice(0, source.indexOf("\n        };")) + "\n};";
  const window: { __cowboyBootEligible?: (snapshot: unknown) => boolean } = {};
  runInNewContext(predicate, {
    window,
    URLSearchParams,
    location: { search: "", pathname: "/" },
    localStorage: {
      getItem: (key: string) => key === "cowboy:auth-status-cache"
        ? JSON.stringify({ me: { user_id: "fixture-user" }, expiresAt: null }) : null,
    },
    innerWidth: 390,
    innerHeight: 844,
    matchMedia: () => ({ matches: false }),
  });
  const snapshot = {
    v: BOOT_SNAPSHOT_VERSION, user: "fixture-user", width: 390, height: 844,
    savedAt: Date.now(), sessionId: null, themeMode: "system", scheme: "light",
  };
  assert(window.__cowboyBootEligible!(snapshot));
  assertFalse(window.__cowboyBootEligible!({ ...snapshot, v: 1 }));
});

test("cooperative capture yields before styles and abandons a newly focused editor", async () => {
  const { setUiTelemetryBusy } = await import("./uiTelemetry");
  const { installStallActivity } = await import("./stallContext");
  let busy = false;
  const uninstall = installStallActivity({
    busy: () => busy, activity() {}, stream() {}, message() {}, commit() {},
  });
  let serializations = 0;
  const delays: number[] = [];
  let onYield = () => {};
  const { captureBootSnapshot, scheduleBootSnapshot } = await import("./bootSnapshot");
  const originals = new Map<string, PropertyDescriptor | undefined>();
  const install = (key: string, value: unknown) => {
    originals.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    Object.defineProperty(globalThis, key, { configurable: true, value });
  };
  const documentStub = {
    activeElement: null as FakeElement | null,
    visibilityState: "visible",
    documentElement: {
      classList: [],
      className: "",
      style: { length: 0 },
      hasAttribute: () => false,
    },
    body: { classList: [] },
    getElementById: () => root,
    querySelector: () => null,
    styleSheets: [] as { cssRules: FakeStyleRule[] }[],
    adoptedStyleSheets: [],
  };
  class FakeElement {
    tagName = "DIV";
    isConnected = true;
    isContentEditable = false;
    classList = Object.assign([] as string[], { contains: () => false });
    childNodes: FakeElement[] = [];
    appendChild() {}
    style = { setProperty() {} };
    attributes = [];
    matches() { return false; }
    scrollHeight = 100;
    clientHeight = 100;
    scrollWidth = 100;
    clientWidth = 100;
    scrollTop = 0;
    scrollLeft = 0;
    get innerHTML() {
      serializations++;
      return "<p>Visible transcript</p>";
    }
    cloneNode(deep?: boolean) { assertFalse(deep === true); return new FakeElement(); }
    querySelector() { return null; }
    querySelectorAll() { return []; }
    removeAttribute() {}
    hasAttribute() { return false; }
    getBoundingClientRect() { return { left: 0, right: 100, top: 0, bottom: 100, width: 100, height: 100 }; }
  }
  class FakeStyleRule {
    classifications = 0;
    selectorText = Object.assign(new String("body"), {
      slice: (start: number, end?: number) => {
        this.classifications++;
        return "body".slice(start, end);
      },
    });
    cssText = "body { color: red; }";
    style = { cssText: "color: red;" };
  }
  const rule = new FakeStyleRule();
  const sheet = { cssRules: [rule] };
  documentStub.styleSheets.push(sheet);
  const root = new FakeElement();
  const outside = new FakeElement();
  outside.getBoundingClientRect = () => ({ left: 0, right: 100, top: 2000, bottom: 2100, width: 100, height: 100 });
  const hidden = new FakeElement();
  hidden.getBoundingClientRect = () => { throw new Error("Measured a pruned descendant"); };
  outside.childNodes.push(hidden);
  root.childNodes.push(outside);
  const scroller = new FakeElement();
  scroller.scrollHeight = 600;
  const clipped = new FakeElement();
  clipped.getBoundingClientRect = () => ({ left: 0, right: 100, top: 300, bottom: 400, width: 100, height: 100 });
  clipped.childNodes.push(hidden);
  scroller.childNodes.push(clipped);
  root.childNodes.push(scroller);
  const writes: Record<string, unknown>[] = [];
  try {
    install("setTimeout", (resume: () => void, delay: number) => {
      delays.push(delay);
      queueMicrotask(() => {
        onYield();
        resume();
      });
      return delays.length;
    });
    install("document", documentStub);
    install("HTMLElement", FakeElement);
    install("getComputedStyle", () => ({ overflowX: "visible", overflowY: "auto" }));
    install("CSSStyleRule", FakeStyleRule);
    install("CSSFontFaceRule", class {});
    install("CSSKeyframesRule", class {});
    install("CSSImportRule", class {});
    install("CSSRuleList", Array);
    install("HTMLImageElement", class {});
    install("innerWidth", 390);
    install("innerHeight", 844);
    install("matchMedia", () => ({ matches: false }));
    install("localStorage", { setItem: () => undefined });
    install("caches", { open: async () => ({ put: async (_url: string, response: Response) => {
      writes.push(await response.json());
    } }) });
    const context = { user: "fixture", sessionId: null, themeMode: "system", busy: false };
    assert(await captureBootSnapshot(context));
    let clock = 0;
    let tick = 9;
    install("performance", { now: () => (clock += tick) });
    let measured = false;
    const measure = outside.getBoundingClientRect;
    outside.getBoundingClientRect = () => {
      measured = true;
      return measure();
    };
    const sliced = captureBootSnapshot(context, { cooperative: true });
    assertFalse(measured, "capture yields before measuring the next subtree");
    assert(await sliced);
    assert(measured);
    const withoutTime = ({ savedAt: _savedAt, ...rest }: Record<string, unknown>) => rest;
    assertEquals(withoutTime(writes[0]!), withoutTime(writes[1]!));
    const classifications = rule.classifications;
    assert(classifications > 0);
    sheet.cssRules.push(new FakeStyleRule());
    assert(await captureBootSnapshot(context));
    assertEquals(rule.classifications, classifications);
    assertEquals(writes[2]!.css, ":host { color: red; }\n:host { color: red; }");
    for (const tag of ["INPUT", "DIV"]) {
      const pending = captureBootSnapshot(context, { cooperative: true });
      const focused = new FakeElement();
      focused.tagName = tag;
      focused.isContentEditable = tag === "DIV";
      documentStub.activeElement = focused;
      assertFalse(await pending);
      documentStub.activeElement = null;
    }
    tick = 0;
    const before = serializations;
    const sink = new FakeElement();
    sink.hasAttribute = (name?: string) => name === "data-vim-command-sink";
    for (const interrupt of [
      () => setUiTelemetryBusy("ime", true),
      () => setUiTelemetryBusy("scroll", true),
      () => { busy = true; },
      () => { documentStub.activeElement = sink; },
    ]) {
      measured = false;
      onYield = interrupt;
      assertFalse(await captureBootSnapshot(context, { cooperative: true }));
      assert(measured);
      assertEquals(serializations, before);
      measured = false;
      assertFalse(await captureBootSnapshot(context));
      assertFalse(measured);
      setUiTelemetryBusy("ime", false);
      setUiTelemetryBusy("scroll", false);
      busy = false;
      documentStub.activeElement = null;
    }
    // A new interaction after response construction must still veto Cache.put.
    let responses = 0;
    install("Response", class extends Response {
      constructor(body: string, init: ResponseInit) {
        super(body, init);
        responses++;
      }
    });
    onYield = () => { busy = responses > 0; };
    assertFalse(await captureBootSnapshot(context, { cooperative: true }));
    assertEquals(responses, 1);
    assert(busy);
    busy = false;
    onYield = () => {};
    install("requestIdleCallback", undefined);
    const beforeSchedule = delays.length;
    const cancel = scheduleBootSnapshot(() => null);
    await Promise.resolve();
    cancel();
    assertEquals(delays.length, beforeSchedule + 1);
    assert(delays.length > 0 && delays.every((delay) => delay >= 16));
    const pending = captureBootSnapshot(context, { cooperative: true });
    documentStub.visibilityState = "hidden";
    assertFalse(await pending);
    assertEquals(writes.length, 3);
  } finally {
    uninstall();
    setUiTelemetryBusy("ime", false);
    setUiTelemetryBusy("scroll", false);
    for (const [key, descriptor] of originals) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
  }
});
