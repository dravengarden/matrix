import { test } from "bun:test";
import { strict as assert } from "node:assert";
import type { SessionMeta } from "../../protocol";
import {
  createTilingState,
  createTilingStore,
  resizeStage,
  setStageChrome,
  setTilingPreset,
  activePaneSurface,
  togglePaneZoom,
  toggleStageZen,
  type PaneSlotId,
  type WorkPaneTab,
} from "../stage/tilingStore";
import {
  createPromptTargetState,
  setWritableTargets,
  swapPromptTarget,
  togglePromptPin,
  boundPromptTarget,
} from "../stage/promptTargetStore";
import {
  agentPinned,
  agentTab,
  activeTab,
  availableBesideSlot,
  childKeyOf,
  initializeStage,
  locationAvailable,
  locationItem,
  mainTab,
  projectPromptTargets,
  restoreStageLocation,
  sessionTab,
  showMainTab,
  showWorkTab,
  stageLocation,
  stageSessionTab,
  toggleAgentTabPin,
  visibleSessionPanes,
} from "./stageModel";
import { cockpitGeometry, stageResizePatch } from "./stageGeometry";

const session = (id: string, extra: Partial<SessionMeta> = {}): SessionMeta => ({
  id,
  title: id,
  cwd: "/workspace",
  provider: "codex",
  status: "running",
  ...extra,
});
const sessions = new Map([
  ["main", session("main")],
  ["worker", session("worker", { parent_session_id: "main" })],
  ["system", session("system", { system: true })],
  [
    "call",
    session("call", {
      execution_binding: { schema: 1, phase: "managed_child", parent_session_id: "main" },
    }),
  ],
]);

test("a second visible slot observes a different session; only actual readers own attention", () => {
  let state = initializeStage(createTilingState(), "main");
  state = setTilingPreset(state, "2x2");
  state = showWorkTab(state, 2, sessionTab("worker", "main"));
  state = showWorkTab(state, 3, {
    id: "plan",
    surface: { kind: "plan", itemId: "plan", sessionId: "main" },
  });
  state = showWorkTab(state, 4, sessionTab("system", "main"));
  assert.deepEqual(visibleSessionPanes(state, sessions), [
    { paneId: 1, sessionId: "main" },
    { paneId: 2, sessionId: "worker" },
    { paneId: 4, sessionId: "system" },
  ]);
  assert.deepEqual(projectPromptTargets(state, sessions), [
    { paneId: 1, sessionId: "main" },
    { paneId: 2, sessionId: "worker" },
  ]);
  state = togglePaneZoom(state);
  assert.deepEqual(visibleSessionPanes(state, sessions), [{ paneId: 4, sessionId: "system" }]);
});

test("the bound Prompt stays pinned across a read-only surface and fails closed on removed authority", () => {
  let state = setTilingPreset(initializeStage(createTilingState(), "main"), "1x2");
  state = showWorkTab(state, 2, sessionTab("worker", "main"));
  const targets = projectPromptTargets(state, sessions);
  let prompt = setWritableTargets(createPromptTargetState(), targets);
  prompt = swapPromptTarget(prompt, targets.find((target) => target.sessionId === "worker")!).state;
  prompt = togglePromptPin(prompt);
  state = showWorkTab(state, 2, {
    id: "review",
    surface: { kind: "review", itemId: "code", sessionId: "main" },
  });
  prompt = setWritableTargets(prompt, projectPromptTargets(state, sessions));
  assert.equal(boundPromptTarget(prompt)?.sessionId, "worker");
  const removed = new Map(sessions);
  removed.delete("worker");
  prompt = setWritableTargets(prompt, projectPromptTargets(state, removed));
  assert.equal(prompt.target?.sessionId, "worker");
  assert.equal(boundPromptTarget(prompt), null);
  assert.equal(swapPromptTarget(prompt, prompt.writableTargets[0]!).status, "pinned");
});

test("Agents pin is presentation only; the same child is not duplicated as a second active reader", () => {
  let state = setTilingPreset(initializeStage(createTilingState(), "main"), "1x2");
  const surface = { kind: "session", sessionId: "worker" } as const;
  state = showWorkTab(state, 2, agentTab(state, "session:worker", surface));
  assert.equal(childKeyOf(activeTab(state)), "session:worker");
  state = toggleAgentTabPin(state, "session:worker");
  assert.equal(agentPinned(state, "session:worker"), true);
  state = showWorkTab(state, 1, agentTab(state, "session:worker", surface));
  assert.equal(state.focusedPaneId, 2);
  assert.deepEqual(activePaneSurface(state.slots[0]!), mainTab("main").surface);
  state = toggleAgentTabPin(state, "session:worker");
  assert.equal(agentPinned(state, "session:worker"), false);
  assert.deepEqual(activeTab(state)?.surface, surface);
});

test("jumplist restores a non-session work tab into its exact slot (and never falls back to another session)", () => {
  const tab: WorkPaneTab = {
    id: "review",
    surface: { kind: "review", sessionId: "main", itemId: "code" },
  };
  let state = setTilingPreset(initializeStage(createTilingState(), "main"), "1+2");
  state = showWorkTab(state, 3, tab);
  const origin = { ...stageLocation("main", state)!, scrollTop: -173 };
  assert.deepEqual(locationItem(origin), { rootKey: "main", tab });
  assert.equal(locationAvailable(origin, sessions, []), true);
  assert.equal(locationAvailable(origin, new Map(), []), false);
  state = setTilingPreset(state, "1");
  state = restoreStageLocation(state, origin, "main");
  assert.equal(state.focusedPaneId, 3);
  assert.deepEqual(activeTab(state, 3), tab);
  assert.equal(state.preset, "1+2");
  assert.equal(origin.scrollTop, -173);
});

test("attention can open beside without evicting any existing visible or hidden slot", () => {
  let state = initializeStage(createTilingState(), "main");
  assert.equal(availableBesideSlot(state), 2);
  state = setTilingPreset(state, "2x2");
  for (const id of [2, 3, 4] as PaneSlotId[])
    state = showWorkTab(state, id, sessionTab(`s${id}`, "main"));
  state = setTilingPreset(state, "1");
  assert.equal(availableBesideSlot(state), null);
});

test("side fitting reserves the minimum stage including the collapsed rail and splitters at every scale", () => {
  const state = initializeStage(createTilingState(), "main");
  for (const scale of [0.77, 1, 1.54]) {
    for (const designWidth of [360, 420, 680, 880, 1020, 1440]) {
      for (const force of [true, false]) {
        const width = designWidth * scale;
        const fit = cockpitGeometry(state, width, scale, true, force);
        const separators = Number(fit.sidebarW > 0) + Number(fit.promptW > 0);
        assert.ok(
          width - fit.sidebarW - fit.promptW - fit.railW - separators >= 360 * scale - 1e-6,
        );
      }
    }
  }
  const narrow = cockpitGeometry(state, 700, 1, true, false);
  assert.equal(narrow.sidebarAutoFolded, true);
  assert.equal(narrow.sidebarW, 0);
  const reopened = cockpitGeometry(state, 700, 1, true, true);
  assert.ok(reopened.sidebarW > 0 && reopened.sidebarW < 240);
  assert.equal(reopened.sidebarAutoFolded, false);
  const zen = cockpitGeometry(toggleStageZen(state), 1300, 1, true, false);
  assert.equal(zen.sidebarW + zen.promptW + zen.railW, 0);
  assert.deepEqual(toggleStageZen(toggleStageZen(state)).chrome, state.chrome);
});

test("cockpit fitting uses shared preferred widths and folds on the first snapshot of every workspace", () => {
  const values = new Map([
    [
      "cowboy.desktop.tiling.v1:worker",
      JSON.stringify(
        resizeStage(initializeStage(createTilingState(), "worker"), {
          sidebarWidth: 252,
          promptWidth: 340,
        }),
      ),
    ],
  ]);
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
  };
  const main = createTilingStore("main", storage);
  main.update((state) => initializeStage(state, "main"));
  const worker = createTilingStore("worker", storage);
  main.update((state) => resizeStage(state, stageResizePatch(state, "sidebar", 96, 1, 1)));
  main.update((state) => resizeStage(state, stageResizePatch(state, "prompt", 150, 1, 1)));
  const newSession = createTilingStore("new", storage);
  const draft = createTilingStore("draft:doc", storage);
  const geometry = (store: typeof main, hasPrompt = true) =>
    cockpitGeometry(store.get(), 1600, 1, hasPrompt, false);

  for (const store of [main, worker, newSession]) {
    const fit = geometry(store);
    assert.equal(fit.sidebarW, 368);
    assert.equal(fit.promptW, 550);
  }
  assert.equal(geometry(draft, false).sidebarW, 368);
  assert.equal(geometry(draft, false).promptW, 0);
  assert.equal(draft.get().promptWidth, 550, "an absent Prompt must not erase its preferred width");

  worker.update((state) => setStageChrome(state, "sidebar", false));
  assert.equal(geometry(main).sidebarW, 0);
  assert.equal(geometry(newSession).sidebarCollapsed, true);
  main.update((state) => setStageChrome(state, "prompt", false));
  assert.equal(geometry(worker).promptW, 0);
  draft.update(toggleStageZen);
  assert.equal(geometry(worker).fullStage, true);
  newSession.update(toggleStageZen);
  assert.equal(geometry(worker).fullStage, false);
  assert.equal(geometry(main).sidebarCollapsed, true);
  assert.equal(geometry(worker).promptW, 0);

  // Reopening chrome or resetting either side splitter from another session
  // changes only shared preferences, never the active pane layout.
  const mainLayout = main.layout.get();
  worker.update((state) => setStageChrome(setStageChrome(state, "sidebar", true), "prompt", true));
  worker.update((state) => resizeStage(state, { sidebarWidth: 272 }));
  assert.equal(geometry(main).sidebarW, 272);
  assert.equal(geometry(main).promptW, 550);
  newSession.update((state) => resizeStage(state, { promptWidth: 400 }));
  assert.equal(geometry(worker).promptW, 400);
  assert.equal(main.layout.get(), mainLayout);
  assert.equal(activeTab(main.get())?.surface.sessionId, "main");
  assert.equal(activeTab(worker.get())?.surface.sessionId, "worker");
});

test("attention to an attached child uses its Agents tab including its existing pin", () => {
  const child = sessions.get("worker")!;
  const state = setTilingPreset(initializeStage(createTilingState(), "main"), "1x2");
  const tab = stageSessionTab(state, child, "main");
  assert.equal(childKeyOf(tab), "session:worker");
  const pinned = toggleAgentTabPin(showWorkTab(state, 2, tab), "session:worker");
  assert.equal(stageSessionTab(pinned, child, "main").id, "agent-pin:session:worker");
  assert.equal(
    childKeyOf(stageSessionTab(pinned, { ...child, sidebar_detached: true }, "main")),
    null,
  );
});

test("restoring the same reader in another exact slot does not discard its previous tabs", () => {
  let state = setTilingPreset(initializeStage(createTilingState(), "main"), "1x2");
  state = showWorkTab(state, 2, sessionTab("worker", "main"));
  const destination = { ...stageLocation("main", state)!, paneId: 1 as const };
  state = restoreStageLocation(state, destination, "main");
  assert.equal(state.focusedPaneId, 1);
  assert.equal(activeTab(state, 1)?.surface.sessionId, "worker");
  assert.equal(activeTab(state, 2), null);
  assert.deepEqual(state.slots[1]?.tabs, [sessionTab("worker", "main")]);
});

test("a nested or explicitly filed child uses the sidebar grouping authority", () => {
  const child = session("grandchild", { parent_session_id: "worker" });
  const state = initializeStage(createTilingState(), "main");
  const parents = new Map([["worker", "main"], ["grandchild", "worker"]]);
  const tab = stageSessionTab(state, child, "main", parents);
  assert.equal(childKeyOf(tab), "session:grandchild");
  const selected = showWorkTab(state, 1, tab);
  assert.equal(activeTab(selected)?.id, tab.id);
  assert.deepEqual(selected.slots[0]?.tabs[0], mainTab("main"));
  assert.equal(childKeyOf(stageSessionTab(state, session("worker", { parent_session_id: "main" }), "main", new Map())), null);
});

test("attention jumps use the resolved Replace parent, not the old fork or creator", () => {
  const state = initializeStage(createTilingState(), "new");
  const child = session("child", { forked_from: "old", sidebar_parent_id: "new" });
  assert.equal(childKeyOf(stageSessionTab(state, child, "new")), "session:child");
  assert.equal(childKeyOf(stageSessionTab(state, child, "old")), null);
});

test("picking the current session returns to Main without closing or duplicating tabs", () => {
  const child = sessionTab("child", "root");
  const doc: WorkPaneTab = { id: "doc", surface: { kind: "doc", itemId: "doc", sessionId: "root" } };
  const main = initializeStage(createTilingState(), "root");
  assert.equal(showMainTab(main, "root"), main);

  const onChild = showWorkTab(main, 1, child);
  const back = showMainTab(onChild, "root");
  assert.equal(activeTab(back)?.id, "main");
  assert.deepEqual(back.slots[0]!.tabs.map((tab) => tab.id), ["main", child.id]);

  // Main sits behind a child in pane 1 while pane 2 shows a document.
  const split = showWorkTab(setTilingPreset(onChild, "1x2"), 2, doc);
  const returned = showMainTab(split, "root");
  assert.equal(returned.focusedPaneId, 1);
  assert.equal(activeTab(returned, 1)?.id, "main");
  assert.equal(activeTab(returned, 2)?.id, "doc");
  assert.deepEqual(returned.slots[1]!.tabs.map((tab) => tab.id), ["doc"]);
});
