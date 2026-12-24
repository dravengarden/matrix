import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  desktopOverlayLayerActive,
  DesktopFocusLayerStore,
  type DesktopFocusLayerEntry,
  getDesktopFocusLayerStack,
  layerTopReserve,
  pushDesktopFocusLayer,
  projectedStyleWriter,
  relevantLayerMutation,
  visibleLayer,
  removeDesktopFocusLayer,
  updateDesktopFocusLayer,
} from "./desktopLayerFocusStore";
import { Keycap } from "../ui/primitives/Keycap";
import { KeyLayerGate, KeyScope, keyLayerAccess, useKeyLayerLive } from "../ui/primitives/KeyScope";
import { LeaderSpotlightProvider } from "../ui/primitives/LeaderSpotlight";

const SETTINGS: DesktopFocusLayerEntry = { id: "settings", kind: "modal", label: "Settings" };
const MENU: DesktopFocusLayerEntry = { id: "menu", kind: "popup", label: "Create" };
const CONFIRM: DesktopFocusLayerEntry = { id: "confirm", kind: "modal", label: "Confirm" };
const LEADER: DesktopFocusLayerEntry = { id: "leader", kind: "leader", label: "␣" };

function fixture() {
  const dataset: DOMStringMap = {};
  const store = new DesktopFocusLayerStore(() => dataset);
  return { store, dataset };
}

test("open and close layers in LIFO order, projecting the top kind on the root", () => {
  const { store, dataset } = fixture();
  const snapshots: (readonly DesktopFocusLayerEntry[])[] = [];
  const unsubscribe = store.subscribe(() => snapshots.push(store.snapshot()));
  const empty = store.snapshot();
  store.push(SETTINGS);
  assert.equal(store.top(), SETTINGS);
  assert.equal(dataset.desktopOverlayActive, "modal");
  store.push(MENU);
  assert.equal(store.top(), MENU);
  assert.equal(dataset.desktopOverlayActive, "popup");
  store.push(CONFIRM);
  assert.deepEqual(store.snapshot(), [SETTINGS, MENU, CONFIRM]);
  assert.equal(dataset.desktopOverlayActive, "modal");
  store.remove(CONFIRM.id);
  assert.equal(store.top(), MENU);
  assert.equal(dataset.desktopOverlayActive, "popup");
  store.remove(MENU.id);
  assert.equal(store.top(), SETTINGS);
  assert.equal(dataset.desktopOverlayActive, "modal");
  store.remove(SETTINGS.id);
  assert.deepEqual(store.snapshot(), []);
  assert.equal(dataset.desktopOverlayActive, "");
  assert.deepEqual(empty, []);
  assert.deepEqual(
    snapshots.map((stack) => stack.length),
    [1, 2, 3, 2, 1, 0],
  );
  unsubscribe();
  store.push(LEADER);
  assert.equal(dataset.desktopOverlayActive, "leader");
  assert.equal(snapshots.length, 6);
});

test("metadata replacement and covered removal never promote or duplicate a layer", () => {
  const { store, dataset } = fixture();
  store.push(SETTINGS);
  store.push(MENU);
  store.update(SETTINGS.id, { subLabel: "Appearance", mode: "INSERT" });
  assert.equal(store.top(), MENU);
  assert.equal(store.snapshot()[0]?.subLabel, "Appearance");
  const replaced = { ...MENU, label: "New work tab" };
  store.push(replaced);
  assert.deepEqual(
    store.snapshot().map(({ id }) => id),
    [SETTINGS.id, MENU.id],
  );
  assert.equal(store.top(), replaced);
  store.remove(SETTINGS.id);
  assert.equal(store.top(), replaced);
  const snapshot = store.snapshot();
  store.remove(SETTINGS.id);
  store.push({ ...replaced });
  store.update(MENU.id, { hints: undefined });
  assert.equal(store.snapshot(), snapshot);
  assert.equal(dataset.desktopOverlayActive, "popup");
});

test("mount order survives React's child-first layout effects and reopening a layer", () => {
  const { store } = fixture();
  const parent = store.reserveOrder();
  const child = store.reserveOrder();
  store.push(CONFIRM, child);
  store.push(SETTINGS, parent);
  assert.deepEqual(store.snapshot(), [SETTINGS, CONFIRM]);
  store.remove(SETTINGS.id);
  store.push(SETTINGS);
  assert.deepEqual(store.snapshot(), [CONFIRM, SETTINGS]);
});

test("DOM fallback joins the same stack without replacing explicit registration", () => {
  const { store, dataset } = fixture();
  // Only the DOM containment port is needed by the store, not a fake browser.
  const popup = { contains: (node: Element) => node === popup } as unknown as Element;
  const modal = {
    contains: (node: Element) => node === modal || node === popup,
  } as unknown as Element;
  store.push(SETTINGS);
  store.syncDom([
    { entry: { ...SETTINGS, label: "Dialog" }, root: modal },
    { entry: MENU, root: popup },
  ]);
  assert.deepEqual(store.snapshot(), [SETTINGS, MENU]);
  assert.equal(store.contains(MENU.id, popup), true);
  assert.equal(store.contains(MENU.id, modal), false);
  assert.equal(dataset.desktopOverlayActive, "popup");
  // A controlled nested confirmation can open above the observed popup.
  store.push(CONFIRM);
  store.syncDom([
    { entry: SETTINGS, root: modal },
    { entry: MENU, root: popup },
  ]);
  assert.equal(store.top(), CONFIRM);
  store.remove(CONFIRM.id);
  store.syncDom([{ entry: SETTINGS, root: modal }]);
  assert.equal(store.top(), SETTINGS);
  store.syncDom([]);
  assert.equal(
    store.top(),
    SETTINGS,
    "temporary portal relocation must not pop a controlled layer",
  );
  assert.equal(store.contains(SETTINGS.id, modal), false);
});

test("a legacy parent discovered after its explicit child remains underneath", () => {
  const { store } = fixture();
  const child = { contains: (node: Element) => node === child } as unknown as Element;
  const parent = {
    contains: (node: Element) => node === parent || node === child,
  } as unknown as Element;
  store.push(CONFIRM);
  store.syncDom([
    { entry: SETTINGS, root: parent },
    { entry: CONFIRM, root: child },
  ]);
  assert.deepEqual(store.snapshot(), [SETTINGS, CONFIRM]);
  store.remove(CONFIRM.id);
  store.syncDom([{ entry: SETTINGS, root: parent }]);
  assert.equal(store.top(), SETTINGS);
});

test("an observed popup resets its covered launcher's gate, but only inside the popup", () => {
  const stack = [SETTINGS, MENU];
  const base = { layerId: null, live: true };
  const modal = { layerId: SETTINGS.id, live: true };
  const popup = { layerId: MENU.id, live: true };
  assert.equal(
    keyLayerAccess(stack, base, () => false),
    "covered",
  );
  assert.equal(
    keyLayerAccess(stack, modal, () => false),
    "covered",
  );
  assert.equal(
    keyLayerAccess(stack, popup, () => false),
    "layer",
  );
  assert.equal(
    keyLayerAccess(stack, { ...modal, live: false }, (id) => id === MENU.id),
    "implicit",
  );
  assert.equal(
    keyLayerAccess(stack, { ...popup, live: false }, () => true),
    "covered",
  );
});

test("spotlight can reach only the underlying layer, never a covered workspace or a layer above it", () => {
  const workspace = { layerId: null, live: true };
  const modal = { layerId: SETTINGS.id, live: true };
  const ownsNothing = () => false;
  assert.equal(keyLayerAccess([SETTINGS, LEADER], workspace, ownsNothing, true), "covered");
  assert.equal(keyLayerAccess([SETTINGS, LEADER], modal, ownsNothing, true), "leader-slot");
  assert.equal(keyLayerAccess([SETTINGS, LEADER], modal, ownsNothing), "covered");
  assert.equal(keyLayerAccess([SETTINGS, LEADER, MENU], modal, ownsNothing, true), "covered");
  assert.equal(
    keyLayerAccess(
      [SETTINGS, LEADER, MENU],
      { layerId: MENU.id, live: true, reference: true },
      ownsNothing,
    ),
    "reference",
  );
});

function LayerLive() {
  return createElement("span", { "data-live": useKeyLayerLive() ? "yes" : "no" });
}

test("gated React regions and workspace follow the one stack, including nested gates", () => {
  pushDesktopFocusLayer(SETTINGS);
  pushDesktopFocusLayer(MENU);
  try {
    assert.equal(desktopOverlayLayerActive(), true);
    assert.deepEqual(getDesktopFocusLayerStack(), [SETTINGS, MENU]);
    assert.match(renderToStaticMarkup(createElement(LayerLive)), /data-live="no"/);
    const layers = createElement(KeyLayerGate, {
      layerId: SETTINGS.id,
      live: false,
      children: createElement(KeyLayerGate, {
        layerId: MENU.id,
        live: true,
        children: createElement(LayerLive),
      }),
    });
    assert.match(renderToStaticMarkup(layers), /data-live="yes"/);
    updateDesktopFocusLayer(SETTINGS.id, { label: "Preferences" });
    assert.equal(getDesktopFocusLayerStack().at(-1), MENU);
    pushDesktopFocusLayer(CONFIRM);
    try {
      assert.match(renderToStaticMarkup(layers), /data-live="no"/);
    } finally {
      removeDesktopFocusLayer(CONFIRM.id);
    }
    assert.match(renderToStaticMarkup(layers), /data-live="yes"/);
  } finally {
    removeDesktopFocusLayer(MENU.id);
    removeDesktopFocusLayer(SETTINGS.id);
  }
  assert.equal(desktopOverlayLayerActive(), false);
  assert.match(renderToStaticMarkup(createElement(LayerLive)), /data-live="yes"/);
});

test("covered workspace caps dim even when global, while armed leader slots retain spotlight", () => {
  const cap = (keys: string, state: "available" | "inactive" = "available") =>
    createElement(Keycap, { keys, state });
  pushDesktopFocusLayer(MENU);
  try {
    for (const keys of ["␣TL", "␣WZ", "␣ZP", "␣S", "␣N", "␣G", "␣1", "⌘."]) {
      assert.match(renderToStaticMarkup(cap(keys)), /data-shortcut-state="inactive"/);
    }
  } finally {
    removeDesktopFocusLayer(MENU.id);
  }
  pushDesktopFocusLayer(LEADER);
  try {
    const render = (keys: string, state?: "inactive") =>
      renderToStaticMarkup(
        createElement(LeaderSpotlightProvider, {
          state: { armed: true, typed: "T", hit: null },
          children: createElement(KeyScope, { focused: true, children: cap(keys, state) }),
        }),
      );
    assert.match(render("␣TL"), /data-shortcut-state="active"[^>]*data-slot-reach="reachable"/);
    assert.match(render("␣WZ"), /data-shortcut-state="inactive"/);
    assert.match(render("␣TL", "inactive"), /data-shortcut-state="inactive"/);
    assert.match(render("j"), /data-shortcut-state="inactive"/);
    assert.match(renderToStaticMarkup(createElement(LayerLive)), /data-live="no"/);
  } finally {
    removeDesktopFocusLayer(LEADER.id);
  }
});

// Exercise the observer's decision ports without installing a fake browser.
test("[PERF-CI-09] paint projection consumes only its own style records, not queued layer changes", () => {
  const host = {} as HTMLElement;
  const root = {} as HTMLElement;
  const record = (target: Element, attributeName: string) =>
    ({ target, attributeName, type: "attributes" }) as MutationRecord;
  const external = record(host, "hidden");
  const subsequent = record(host, "style");
  const queued = [external];
  const pending: MutationRecord[] = [];
  const write = projectedStyleWriter({ takeRecords: () => queued.splice(0) }, pending);
  write(host, () => queued.push(record(host, "style"), subsequent));
  write(root, () => queued.push(record(root, "style")));
  assert.deepEqual(queued, []);
  assert.deepEqual(pending, [external, subsequent]);
  assert.equal(pending[1], subsequent);
});

test("[PERF-CI-09] root scroll-lock and theme mutations do not invalidate an open layer", () => {
  const layer = { matches: () => true } as unknown as Element;
  const ancestor = {
    matches: () => false,
    contains: (node: Element) => node === layer,
  } as unknown as Element;
  const doc = { documentElement: ancestor, body: { ...ancestor } } as unknown as Document;
  const relevant = (target: Element, attributeName: string) =>
    relevantLayerMutation(doc, [layer], {
      target,
      attributeName,
      type: "attributes",
    } as MutationRecord);
  for (const target of [doc.documentElement, doc.body]) {
    assert.equal(relevant(target, "style"), false);
    assert.equal(relevant(target, "class"), false);
    assert.equal(relevant(target, "hidden"), true);
  }
  assert.equal(relevant(doc.documentElement, "data-desktop-leader"), true);
  assert.equal(relevant(doc.body, "data-desktop-leader"), false);
  for (const attr of ["hidden", "class", "style"]) {
    assert.equal(relevant(layer, attr), true);
    assert.equal(relevant({ ...ancestor } as Element, attr), true);
  }
  assert.equal(relevant(layer, "role"), true);
});

test("disconnected and explicitly hidden layers never reach browser layout reads", () => {
  for (const state of [
    { isConnected: false },
    { closest: () => ({}) },
    { style: { display: "none" } },
    { style: { visibility: "hidden" } },
  ]) {
    assert.equal(
      visibleLayer({
        isConnected: true,
        closest: () => null,
        ...state,
      } as unknown as Element),
      false,
    );
  }
});

test("[ci-count] observeDomLayers prepares paint hosts before focusLayerStore mutates root dataset", async () => {
  const { readFileSync } = await import("node:fs");
  const src = readFileSync(new URL("./desktopLayerFocusStore.ts", import.meta.url), "utf8");
  const syncBlock = src.slice(src.indexOf("const sync = (): void =>"), src.indexOf("sync();\n  observer.observe"));
  const preparePos = syncBlock.indexOf("paint.prepare(layers)");
  const syncDomPos = syncBlock.indexOf("focusLayerStore.syncDom(layers)");
  const paintSyncPos = syncBlock.indexOf("paint.sync(prepared)");
  assert.ok(preparePos >= 0 && syncDomPos > preparePos && paintSyncPos > syncDomPos);
});

test("[PERF-CI-17] opening ordinary layers leaves the root z-index property alone", () => {
  // Resting, one layer, and a deep stack publish one value...
  assert.deepEqual([1400, 1401, 1410, 1432].map(layerTopReserve), [1432, 1432, 1432, 1432]);
  // ...and the value never falls below the top layer.
  for (const top of [1433, 1501, 1540, 2001]) assert.ok(layerTopReserve(top) >= top);
});
