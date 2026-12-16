import { test } from "bun:test";
import { strict as assert } from "node:assert";
import {
  activePaneSurface,
  closePaneTab,
  closeStagePane,
  createTilingState,
  createTilingStore,
  decodeTilingState,
  fitSidePanes,
  focusStagePane,
  openPaneTab,
  PANE_SLOTS,
  resizeStage,
  setStageChrome,
  setTilingPreset,
  swapStagePanes,
  TILING_PRESETS,
  togglePaneZoom,
  toggleStageZen,
  visiblePaneSlots,
} from "./tilingStore";

const sessionTab = (sessionId: string) => ({
  id: sessionId,
  surface: { kind: "session" as const, sessionId },
});
const allPanes = () =>
  PANE_SLOTS.reduce(
    (state, id) => openPaneTab(state, id, sessionTab(`session-${id}`)),
    setTilingPreset(createTilingState(), "2x2"),
  );

const shellKey = "matrix.desktop.shellGeometry.v1";
const layoutKey = (id: string) => `matrix.desktop.tiling.v1:${encodeURIComponent(id)}`;

function memoryStorage(values = new Map<string, string>()) {
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
  };
}

test("all five presets expose the expected stable slots; shrinking does not drop other surfaces", () => {
  const all = allPanes();
  TILING_PRESETS.forEach((preset, index) => {
    const selected = setTilingPreset(all, preset);
    assert.equal(visiblePaneSlots(selected).length, [1, 2, 2, 3, 4][index]);
    assert.deepEqual(selected.slots, all.slots);
    assert.deepEqual(setTilingPreset(selected, "2x2").slots, all.slots);
  });
});

test("zoom focuses exactly one slot; Zen restores previous chrome independent of zoom", () => {
  const state = setStageChrome(focusStagePane(allPanes(), 3), "sidebar", false);
  const zoomed = togglePaneZoom(state);
  assert.deepEqual(
    visiblePaneSlots(zoomed).map((slot) => slot.id),
    [3],
  );
  assert.equal(focusStagePane(zoomed, 2), zoomed);
  const zen = toggleStageZen(zoomed);
  assert.deepEqual(zen.chrome, {
    sidebar: false,
    prompt: false,
    topTabs: false,
    statusLine: false,
  });
  const restored = toggleStageZen(zen);
  assert.deepEqual(restored, zoomed);
  assert.deepEqual(togglePaneZoom(restored), state);
  assert.equal(setTilingPreset(zoomed, "1").focusedPaneId, 1);
});

test("pane tabs and swap/close mutate local surfaces, not worker identities", () => {
  let state = allPanes();
  state = openPaneTab(state, 2, {
    id: "plan",
    surface: { kind: "plan", itemId: "plan1", sessionId: "session-2" },
  });
  assert.equal(activePaneSurface(state.slots[1]!)?.kind, "plan");
  state = closePaneTab(state, 2, "plan");
  assert.deepEqual(activePaneSurface(state.slots[1]!), sessionTab("session-2").surface);
  state = swapStagePanes(state, 1, 2);
  assert.deepEqual(
    state.slots.map((slot) => slot.tabs[0]?.id),
    ["session-2", "session-1", "session-3", "session-4"],
  );
  state = closeStagePane(state, 2);
  assert.equal(state.preset, "1+2");
  assert.deepEqual(
    state.slots.map((slot) => slot.tabs[0]?.id ?? null),
    ["session-2", "session-3", "session-4", null],
  );
});

test("narrow windows reserve 360 design px, auto-fold and allow explicit reopen", () => {
  const preferred = { sidebarW: 300, promptW: 440 };
  assert.deepEqual(fitSidePanes({ viewportW: 1300, ...preferred }), {
    sidebarW: 300,
    promptW: 440,
    stageW: 560,
    sidebarAutoFolded: false,
  });
  const squeezed = fitSidePanes({ viewportW: 1000, ...preferred });
  assert.ok(squeezed.sidebarW >= 240 && squeezed.promptW >= 340);
  assert.ok(squeezed.stageW >= 360);
  const folded = fitSidePanes({ viewportW: 900, ...preferred });
  assert.equal(folded.sidebarW, 0);
  assert.equal(folded.sidebarAutoFolded, true);
  const forced = fitSidePanes({ viewportW: 640, ...preferred, forceSidebarOpen: true });
  assert.ok(forced.sidebarW > 0 && forced.sidebarW < 240);
  assert.ok(forced.promptW > 0 && forced.promptW < 340);
  assert.ok(forced.stageW >= 360);
  // Every integer/fractional budget, even smaller than the stage itself.
  for (let viewportW = 0; viewportW < 1250; viewportW += 13.7) {
    for (const forceSidebarOpen of [true, false]) {
      const result = fitSidePanes({ viewportW, ...preferred, forceSidebarOpen });
      assert.ok(result.sidebarW >= 0 && result.promptW >= 0);
      assert.ok(result.stageW >= Math.min(360, viewportW) - 1e-8);
      assert.ok(Math.abs(result.sidebarW + result.promptW + result.stageW - viewportW) < 1e-8);
    }
  }
});

test("layout persistence is device/workspace local, versioned and validated", () => {
  const values = new Map<string, string>();
  const storage = memoryStorage(values);
  const store = createTilingStore("workspace-a", storage);
  let events = 0;
  const off = store.subscribe(() => {
    events += 1;
  });
  store.update(() =>
    toggleStageZen(resizeStage(allPanes(), { sidebarWidth: 350, columnRatio: 0.9 })),
  );
  assert.equal(events, 1);
  assert.equal(store.get().columnRatio, 0.75);
  off();
  assert.deepEqual(createTilingStore("workspace-a", memoryStorage(values)).get(), store.get());
  assert.equal(createTilingStore("workspace-b", storage).get().preset, "1");
  const bad = decodeTilingState({
    preset: "impossible",
    focusedPaneId: 4,
    zoomedPaneId: 4,
    slots: [{ id: 1, tabs: [{ id: "bad", surface: { kind: "session" } }] }],
  });
  assert.equal(bad.preset, "1");
  assert.equal(bad.focusedPaneId, 1);
  assert.equal(bad.zoomedPaneId, null);
  assert.deepEqual(bad.slots[0]?.tabs, []);
  const unavailableStorage = {
    getItem: () => {
      throw new Error("blocked");
    },
    setItem: () => {
      throw new Error("full");
    },
  };
  const unavailable = createTilingStore("workspace-a", unavailableStorage);
  unavailable.update((state) => setTilingPreset(state, "2x1"));
  unavailable.update((state) => resizeStage(state, { sidebarWidth: 386, promptWidth: 510 }));
  assert.equal(unavailable.get().preset, "2x1");
  const another = createTilingStore("workspace-b", unavailableStorage);
  assert.equal(another.get().preset, "1");
  assert.equal(another.get().sidebarWidth, 386);
  assert.equal(another.get().promptWidth, 510);
});

test("shell resizing immediately reaches cached, existing, new and reloaded workspaces", () => {
  const values = new Map([
    [
      layoutKey("b"),
      JSON.stringify(resizeStage(createTilingState(), { sidebarWidth: 252, promptWidth: 385 })),
    ],
  ]);
  const storage = memoryStorage(values);
  const a = createTilingStore("a", storage);
  const b = createTilingStore("b", storage);
  assert.equal(a.shell, b.shell);
  const bLayout = b.layout.get();
  const bSnapshot = b.get();
  const widthsSeen: number[][] = [];
  const combinedWidths: number[][] = [];
  let layoutEvents = 0;
  const off = b.shell.subscribe(() => {
    const { sidebarWidth, promptWidth } = b.get();
    widthsSeen.push([sidebarWidth, promptWidth]);
  });
  const offCombined = b.subscribe(() => {
    const { sidebarWidth, promptWidth } = b.get();
    combinedWidths.push([sidebarWidth, promptWidth]);
  });
  const offLayout = b.layout.subscribe(() => {
    layoutEvents += 1;
  });
  a.update((state) => resizeStage(state, { sidebarWidth: 357, promptWidth: 583 }));
  assert.deepEqual(widthsSeen, [[357, 583]]);
  assert.deepEqual(combinedWidths, widthsSeen);
  assert.equal(layoutEvents, 0);
  assert.equal(b.layout.get(), bLayout);
  assert.notEqual(b.get(), bSnapshot);
  assert.equal(b.get(), b.get(), "stable combined snapshot for external-store subscribers");
  off();
  offCombined();
  offLayout();

  for (const store of [
    a,
    b,
    createTilingStore("b", storage),
    createTilingStore("c", storage),
    createTilingStore("draft:document", storage),
    createTilingStore("__empty__", storage),
    createTilingStore("b", memoryStorage(values)),
  ]) {
    assert.equal(store.get().sidebarWidth, 357);
    assert.equal(store.get().promptWidth, 583);
  }
  assert.deepEqual(JSON.parse(values.get(shellKey)!), {
    chrome: createTilingState().chrome,
    zenRestore: null,
    sidebarWidth: 357,
    promptWidth: 583,
  });
});

test("chrome folds and the exact Zen restore state follow the shell across workspace changes", () => {
  const values = new Map<string, string>();
  const storage = memoryStorage(values);
  const a = createTilingStore("a", storage);
  const b = createTilingStore("b", storage);
  a.update((state) => setStageChrome(state, "sidebar", false));
  assert.equal(b.get().chrome.sidebar, false);
  b.update((state) => setStageChrome(state, "sidebar", true));
  assert.equal(a.get().chrome.sidebar, true);
  b.update((state) => setStageChrome(state, "prompt", false));
  assert.equal(a.get().chrome.prompt, false);
  a.update((state) => setStageChrome(state, "prompt", true));
  assert.equal(b.get().chrome.prompt, true);

  a.update((state) => setStageChrome(state, "sidebar", false));
  b.update((state) => setStageChrome(state, "statusLine", false));
  const beforeZen = a.get().chrome;
  b.update(toggleStageZen);
  const c = createTilingStore("c", storage);
  for (const store of [a, b, c, createTilingStore("c", memoryStorage(values))]) {
    assert.deepEqual(store.get().zenRestore, beforeZen);
    assert.deepEqual(store.get().chrome, {
      sidebar: false,
      prompt: false,
      topTabs: false,
      statusLine: false,
    });
  }
  c.update(toggleStageZen);
  for (const store of [a, b, c]) {
    assert.deepEqual(store.get().chrome, beforeZen);
    assert.equal(store.get().zenRestore, null);
  }
});

test("pane presets, tabs, ratios, focus and zoom remain independent of shell edits and other workspaces", () => {
  const values = new Map<string, string>();
  const storage = memoryStorage(values);
  const a = createTilingStore("a", storage);
  const b = createTilingStore("b", storage);
  const originalShell = a.shell.get();
  a.update((state) => {
    const resized = resizeStage(setTilingPreset(state, "2x2"), {
      columnRatio: 0.68,
      rowRatio: 0.35,
    });
    return togglePaneZoom(focusStagePane(openPaneTab(resized, 3, sessionTab("a-reader")), 3));
  });
  b.update((state) =>
    openPaneTab(
      resizeStage(setTilingPreset(state, "1x2"), { columnRatio: 0.33, rowRatio: 0.6 }),
      2,
      sessionTab("b-reader"),
    ),
  );
  assert.equal(a.shell.get(), originalShell);
  const aLayout = a.layout.get();
  const bLayout = b.layout.get();
  assert.equal(aLayout.preset, "2x2");
  assert.equal(aLayout.focusedPaneId, 3);
  assert.equal(aLayout.zoomedPaneId, 3);
  assert.equal(aLayout.columnRatio, 0.68);
  assert.equal(aLayout.rowRatio, 0.35);
  assert.deepEqual(aLayout.slots[2]?.tabs, [sessionTab("a-reader")]);
  assert.equal(bLayout.preset, "1x2");
  assert.equal(bLayout.focusedPaneId, 1);
  assert.equal(bLayout.zoomedPaneId, null);
  assert.equal(bLayout.columnRatio, 0.33);
  assert.equal(bLayout.rowRatio, 0.6);
  assert.deepEqual(bLayout.slots[1]?.tabs, [sessionTab("b-reader")]);
  assert.deepEqual(bLayout.slots[2]?.tabs, []);

  const storedA = values.get(layoutKey("a"))!;
  const storedB = values.get(layoutKey("b"))!;
  assert.deepEqual(JSON.parse(storedA), aLayout);
  assert.deepEqual(JSON.parse(storedB), bLayout);
  const layoutFields = [
    "columnRatio",
    "focusedPaneId",
    "preset",
    "rowRatio",
    "slots",
    "zoomedPaneId",
  ];
  assert.deepEqual(Object.keys(JSON.parse(storedA)).sort(), layoutFields);
  assert.deepEqual(Object.keys(JSON.parse(storedB)).sort(), layoutFields);
  a.update((state) => resizeStage(toggleStageZen(state), { sidebarWidth: 420 }));
  assert.equal(a.layout.get(), aLayout);
  assert.equal(b.layout.get(), bLayout);
  assert.equal(values.get(layoutKey("a")), storedA);
  assert.equal(values.get(layoutKey("b")), storedB);
  assert.equal(createTilingStore("c", storage).get().preset, "1");
  assert.equal(createTilingStore("c", storage).get().zoomedPaneId, null);
  assert.deepEqual(createTilingStore("a", memoryStorage(values)).layout.get(), aLayout);
  assert.deepEqual(createTilingStore("b", memoryStorage(values)).layout.get(), bLayout);
});

test("upgrade seeds global geometry from the first selected legacy workspace, not boot or stale layouts", async () => {
  const legacy = toggleStageZen(
    setStageChrome(
      resizeStage(allPanes(), { sidebarWidth: 381.5, promptWidth: 615, columnRatio: 0.63 }),
      "prompt",
      false,
    ),
  );
  const values = new Map([
    [layoutKey("a"), JSON.stringify(legacy)],
    [layoutKey("b"), JSON.stringify(createTilingState())],
    [layoutKey("__empty__"), JSON.stringify(createTilingState())],
  ]);
  const storage = memoryStorage(values);
  const empty = createTilingStore("__empty__", storage);
  const widthsSeen: number[] = [];
  const off = empty.subscribe(() => widthsSeen.push(empty.get().sidebarWidth));
  assert.equal(storage.getItem(shellKey), null);
  const a = createTilingStore("a", storage);
  assert.deepEqual(a.get(), legacy);
  const savedShell = {
    sidebarWidth: legacy.sidebarWidth,
    promptWidth: legacy.promptWidth,
    chrome: legacy.chrome,
    zenRestore: legacy.zenRestore,
  };
  const persisted = storage.getItem(shellKey)!;
  assert.deepEqual(JSON.parse(persisted), savedShell);
  assert.deepEqual(empty.shell.get(), savedShell);
  assert.deepEqual(createTilingStore("b", storage).shell.get(), savedShell);
  assert.deepEqual(createTilingStore("b", memoryStorage(values)).shell.get(), savedShell);
  assert.equal(storage.getItem(shellKey), persisted, "later legacy loads must not reseed");
  assert.deepEqual(decodeTilingState(JSON.parse(values.get(layoutKey("a"))!)), legacy);
  // The first selected workspace reads its migrated geometry immediately.
  // Boot subscribers are notified outside that acquisition/render.
  await Promise.resolve();
  assert.deepEqual(widthsSeen, [legacy.sidebarWidth]);
  off();
  a.update((state) => setTilingPreset(state, "1x2"));
  assert.deepEqual(JSON.parse(values.get(layoutKey("a"))!), a.layout.get());
  assert.equal(storage.getItem(shellKey), persisted);
});

test("an explicit shell edit before workspace selection becomes the global preference", () => {
  const storage = memoryStorage(
    new Map([
      [layoutKey("a"), JSON.stringify(resizeStage(createTilingState(), { sidebarWidth: 555 }))],
    ]),
  );
  const empty = createTilingStore("__empty__", storage);
  empty.update((state) => resizeStage(state, { sidebarWidth: 319 }));
  assert.equal(createTilingStore("a", storage).get().sidebarWidth, 319);
  assert.equal(JSON.parse(storage.getItem(shellKey)!).sidebarWidth, 319);
});

test("a booting shell respects geometry already migrated by another window", () => {
  const storage = memoryStorage(
    new Map([
      [layoutKey("a"), JSON.stringify(resizeStage(createTilingState(), { sidebarWidth: 555 }))],
    ]),
  );
  const empty = createTilingStore("__empty__", storage);
  const saved = { ...empty.shell.get(), sidebarWidth: 364, promptWidth: 517 };
  storage.setItem(shellKey, JSON.stringify(saved));
  assert.deepEqual(createTilingStore("a", storage).shell.get(), saved);
  assert.deepEqual(empty.shell.get(), saved);
});

test("failed global migration does not erase the legacy geometry on a successful layout write", () => {
  const legacy = resizeStage(createTilingState(), { sidebarWidth: 352, promptWidth: 574 });
  const values = new Map([[layoutKey("a"), JSON.stringify(legacy)]]);
  const memory = memoryStorage(values);
  let rejectShell = true;
  const storage = {
    ...memory,
    setItem: (key: string, value: string) => {
      if (rejectShell && key === shellKey) throw new Error("quota");
      memory.setItem(key, value);
    },
  };
  const a = createTilingStore("a", storage);
  assert.equal(storage.getItem(shellKey), null);
  a.update((state) => setTilingPreset(state, "2x1"));
  assert.deepEqual(decodeTilingState(JSON.parse(values.get(layoutKey("a"))!)), a.get());
  rejectShell = false;
  a.update((state) => resizeStage(state, { sidebarWidth: 365 }));
  assert.equal(JSON.parse(values.get(shellKey)!).sidebarWidth, 365);
  a.update((state) => setTilingPreset(state, "1x2"));
  assert.deepEqual(JSON.parse(values.get(layoutKey("a"))!), a.layout.get());
});

test("shell decoding retains valid fields and rejects corrupt widths or chrome", () => {
  const storage = memoryStorage(
    new Map([
      [
        layoutKey("a"),
        JSON.stringify({
          sidebarWidth: -20,
          promptWidth: 523,
          chrome: { sidebar: false },
          zenRestore: "invalid",
        }),
      ],
    ]),
  );
  const a = createTilingStore("a", storage);
  assert.deepEqual(a.shell.get(), {
    sidebarWidth: 272,
    promptWidth: 523,
    chrome: createTilingState().chrome,
    zenRestore: null,
  });
  assert.deepEqual(
    decodeTilingState({ sidebarWidth: Infinity, promptWidth: NaN }),
    createTilingState(),
  );

  const corrupt = memoryStorage(
    new Map([
      [layoutKey("a"), JSON.stringify(resizeStage(createTilingState(), { sidebarWidth: 555 }))],
      [shellKey, "not-json"],
    ]),
  );
  assert.equal(createTilingStore("a", corrupt).get().sidebarWidth, 272);
});
