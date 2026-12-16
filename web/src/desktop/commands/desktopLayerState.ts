import { createContext, useLayoutEffect, useState } from "react";
import { DESKTOP_EXCLUSIVE_LAYER_SELECTOR, layerVisible, trackExclusiveLayers } from "./desktopKeyOwnership";

/** UI-only snapshot of the top layer. Keyboard dispatch drains pending
 * mutations synchronously. Only legacy keycaps wait for the next frame. */
export const DesktopExclusiveLayerContext = createContext<Element | null>(null);

const NON_LAYER_CONTENT_SELECTOR = ".cm-content, [data-transcript-message-body]";
const CSS_CUSTOM_PROP_RE = /--[A-Za-z0-9_-]+\s*:[^;]*;?/g;

function nonCustomStyle(value: string | null | undefined): string {
  return (value ?? "").replace(CSS_CUSTOM_PROP_RE, "").replace(/\s+/g, " ").trim();
}

export function styleMutationAffectsLayer(record: MutationRecord): boolean {
  if (record.attributeName !== "style") return true;
  if (!(record.target instanceof Element)) return false;
  return nonCustomStyle(record.oldValue) !== nonCustomStyle(record.target.getAttribute("style"));
}

function containsLayer(node: Node): boolean {
  return (
    node instanceof Element &&
    (node.matches(DESKTOP_EXCLUSIVE_LAYER_SELECTOR) ||
      node.querySelector(DESKTOP_EXCLUSIVE_LAYER_SELECTOR) !== null)
  );
}

export function layerMutation(record: MutationRecord, candidates: readonly Element[]): boolean {
  if (record.type === "attributes") {
    const target = record.target;
    if (!(target instanceof Element)) return false;
    // Include previously hidden candidates and layers which just lost their
    // marker; mutations within ordinary layer content cannot change ownership.
    if (candidates.some((layer) => target.contains(layer))) return true;
    return target.matches(DESKTOP_EXCLUSIVE_LAYER_SELECTOR);
  }
  // Typing/IME spans inside CM6 and streaming transcript prose never host
  // exclusive modal/popover layers. Skip selector walks on those mutations.
  if (record.target instanceof Element && record.target.closest(NON_LAYER_CONTENT_SELECTOR)) {
    return false;
  }
  for (const node of record.addedNodes) if (containsLayer(node)) return true;
  for (const node of record.removedNodes) if (containsLayer(node)) return true;
  return false;
}

/** Observe layer creation/removal/visibility, not general workspace render
 * state. The provider publishes only a changed topmost layer identity. */
export function useDesktopExclusiveLayer(): Element | null {
  const [top, setTop] = useState<Element | null>(null);
  useLayoutEffect(() => observeLayers(setTop), []);
  return top;
}

function observeLayers(setTop: (top: Element | null) => void): () => void {
  let current: Element | null = null;
  let candidates: Element[] = [];
  let visible: Element[] = [];
  let dirty = true;
  let frame: number | null = null;
  const invalidate = () => {
    dirty = true;
    if (frame === null) frame = requestAnimationFrame(sync);
  };
  const stylesChanged = (records: MutationRecord[]) => records.some(styleMutationAffectsLayer);
  const styles = new MutationObserver((records) => {
    if (stylesChanged(records)) invalidate();
  });
  const changed = (records: MutationRecord[]) =>
    records.some((record) => layerMutation(record, candidates));
  const observer = new MutationObserver((records) => {
    if (changed(records)) invalidate();
  });
  const read = () => {
    if (changed(observer.takeRecords()) || stylesChanged(styles.takeRecords())) invalidate();
    if (!dirty) return visible;
    dirty = false;
    styles.disconnect();
    candidates = [...document.querySelectorAll(DESKTOP_EXCLUSIVE_LAYER_SELECTOR)];
    for (const layer of candidates) {
      for (let node: Element | null = layer; node; node = node.parentElement) {
        styles.observe(node, { attributeFilter: ["class", "style"], attributeOldValue: true });
      }
    }
    visible = candidates.filter(layerVisible);
    return visible;
  };
  const sync = () => {
    frame = null;
    const next = read().at(-1) ?? null;
    if (next !== current) {
      current = next;
      setTop(next);
    }
  };
  const untrack = trackExclusiveLayers(read);
  window.addEventListener("resize", invalidate);
  observer.observe(document.body, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: [
      "hidden",
      "inert",
      "data-ui-confirm-layer",
      "data-desktop-exclusive",
      "data-desktop-shortcut-scope",
      "aria-hidden",
      "data-ui-exclusive-layer",
      "data-ui-modal-top",
      "role",
    ],
  });
  sync();
  return () => {
    untrack();
    window.removeEventListener("resize", invalidate);
    styles.disconnect();
    observer.disconnect();
    if (frame !== null) cancelAnimationFrame(frame);
  };
}

export function desktopKeycapLayerLive(top: Element | null, owner: Element | null): boolean {
  return top === null || (!!owner && top.contains(owner));
}

const meta = import.meta;
if (import.meta.env?.NODE_ENV === "test" && "require" in meta && typeof meta.require === "function") {
  const { test } = meta.require("bun:test");
  const { assertEquals } = meta.require("../../../../tools/test-assert.ts");
  test("[ci-count] Backspace, Enter and Arrow keydown reuse hidden layer visibility", async () => {
    const { exclusiveLayers } = await import("./desktopKeyOwnership");
    const restore = new Map<string, PropertyDescriptor | undefined>();
    const install = (key: string, value: unknown) => {
      restore.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
      Object.defineProperty(globalThis, key, { configurable: true, value });
    };
    let styles = 0, rects = 0;
    const layer = {
      closest: () => null, matches: () => false,
      getClientRects: () => { rects++; return []; },
    };
    const target = new EventTarget();
    let stop: (() => void) | undefined;
    try {
      install("window", target);
      install("document", { querySelectorAll: () => [layer] });
      install("MutationObserver", class { observe() {} disconnect() {} takeRecords() { return []; } });
      install("getComputedStyle", () => { styles++; return { display: "block" }; });
      stop = observeLayers(() => {});
      assertEquals([styles, rects], [1, 1]);
      styles = rects = 0;
      target.addEventListener("keydown", () => { exclusiveLayers(); }, true);
      for (const key of ["Backspace", "Enter", "ArrowLeft", "ArrowDown"]) {
        target.dispatchEvent(Object.assign(new Event("keydown"), { key }));
      }
      assertEquals([styles, rects], [0, 0]);
    } finally {
      stop?.();
      for (const [key, descriptor] of restore) {
        if (descriptor) Object.defineProperty(globalThis, key, descriptor);
        else Reflect.deleteProperty(globalThis, key);
      }
    }
  });

  test("[ci-count] CM6/transcript childList edits and CSS-variable style updates do not scan layers", () => {
    const FakeElement = class {
      constructor(
        private readonly selectorMatch: boolean,
        private readonly styleAttr: string | null = null,
      ) {}
      closest(selector: string) {
        return this.selectorMatch && selector.includes(".cm-content") ? this : null;
      }
      matches() {
        selectorScans++;
        return false;
      }
      querySelector() {
        selectorScans++;
        return null;
      }
      getAttribute(name: string) {
        return name === "style" ? this.styleAttr : null;
      }
    };
    const prevElement = Object.getOwnPropertyDescriptor(globalThis, "Element");
    let selectorScans = 0;
    try {
      Object.defineProperty(globalThis, "Element", { configurable: true, value: FakeElement });
      const editorTarget = new FakeElement(true);
      const childSpan = new FakeElement(false);
      assertEquals(
        layerMutation(
          {
            type: "childList",
            target: editorTarget,
            addedNodes: [childSpan],
            removedNodes: [],
          } as unknown as MutationRecord,
          [],
        ),
        false,
      );
      assertEquals(selectorScans, 0);

      const readerEl = new FakeElement(
        false,
        "--matrix-dock-clearance: 56px; --matrix-pane-dock-overlay-bottom: 54px;",
      );
      assertEquals(
        styleMutationAffectsLayer({
          attributeName: "style",
          target: readerEl,
          oldValue: "--matrix-dock-clearance: 48px;",
        } as unknown as MutationRecord),
        false,
      );
      const hiddenEl = new FakeElement(false, "display: none; --matrix-dock-clearance: 56px;");
      assertEquals(
        styleMutationAffectsLayer({
          attributeName: "style",
          target: hiddenEl,
          oldValue: "--matrix-dock-clearance: 56px;",
        } as unknown as MutationRecord),
        true,
      );
    } finally {
      if (prevElement) Object.defineProperty(globalThis, "Element", prevElement);
      else Reflect.deleteProperty(globalThis, "Element");
    }
  });
}
