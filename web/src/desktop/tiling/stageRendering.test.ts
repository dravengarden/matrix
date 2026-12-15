import { spyOn, test } from "bun:test";
import assert from "node:assert/strict";
import { act, createElement, Fragment, useLayoutEffect, useState } from "react";
import * as jsx from "react/jsx-runtime";
import { createRoot } from "react-dom/client";
// Register the composer’s embedded tests before usePromptBinding imports it in a test.
import "../DesktopComposer";
import * as store from "../../store";
import * as workspace from "../DesktopWorkspaceController";
import * as commands from "../commands/commandRegistryStore";
import * as sessionActions from "../prompt/usePromptSessionActions";
import * as reader from "../reader/useStageReaderProps";
import { clearImeStatus, setImeComposing } from "../vim/imeStatusStore";
import { setTilingPreset } from "../stage/tilingStore";
import { DesktopStageContext } from "./stageContext";
import { DesktopTilingWorkStage } from "./DesktopTilingWorkStage";
import { sessionTab, showWorkTab } from "./stageModel";
import { useDesktopStageController } from "./useDesktopStageController";

const noop = () => {};

// Run the real stage, reader controller and React memo/context propagation.
// Replace the browser layout leaves and count the transcript boundary.
test("[ci-count] four-pane focus, menus, tab replacement and composing navigation", () => {
  const sessions = Array.from({ length: 5 }, (_, i) => ({
    id: `quad-${i + 1}`,
    title: "Quad",
    cwd: "/",
    provider: "codex",
    status: "running",
  }));
  const picks = [];
  const options = {
    root: sessions[0],
    rootKey: sessions[0].id,
    sessions,
    drafts: [],
    pick: (id) => picks.push(id),
    selectWorkspaceItem: noop,
    draftBeforeLeave: { current: async () => {} },
    onReload: noop,
  };
  const actions = { focusRegion: noop };
  const reads = [];
  const transcripts = [];
  const mounted = new Set();
  const timeline = [];
  let stage, focus;
  let controllerRenders = 0;
  function Controller() {
    controllerRenders++;
    stage = useDesktopStageController(options);
    return createElement(
      DesktopStageContext.Provider,
      { value: stage },
      createElement(DesktopTilingWorkStage),
    );
  }
  function Workspace({ children }) {
    const [focusedRegion, setRegion] = useState("sessions.list");
    focus = setRegion;
    const value = {
      ...actions,
      focusedRegion,
      focusedPane: focusedRegion.split(".")[0],
      mode: "normal",
      selectedSplitter: null,
    };
    return createElement(workspace.DesktopWorkspaceContext.Provider, { value }, children);
  }
  function Body({ sessionId }) {
    transcripts.push(sessionId);
    useLayoutEffect(() => {
      mounted.add(sessionId);
      return () => mounted.delete(sessionId);
    }, [sessionId]);
    return null;
  }
  const keep = new Set([
    "PaneBody",
    "TileContent",
    "SessionTile",
    "StageReader",
    "StageReaderLifecycle",
    "DesktopConversationReader",
  ]);
  function render(type, props, key) {
    const name = type?.type?.name ?? type?.name;
    if (name === "Transcript") return createElement(Body, { sessionId: props.sessionId });
    if (type?.$$typeof === Symbol.for("react.context") || keep.has(name))
      return createElement(
        type,
        { ...props, key },
        ...(Array.isArray(props.children) ? props.children : [props.children]),
      );
    return createElement(
      Fragment,
      { key },
      ...(Array.isArray(props.children) ? props.children : [props.children]),
    );
  }
  const doc = Object.assign(new EventTarget(), {
    documentElement: {
      style: { setProperty: noop, removeProperty: noop, getPropertyValue: () => "" },
    },
    querySelector: () => null,
    querySelectorAll: () => [],
  });
  const host = Object.assign(new EventTarget(), {
    nodeType: 1,
    tagName: "DIV",
    ownerDocument: doc,
  });
  const globals = {
    IS_REACT_ACT_ENVIRONMENT: true,
    document: doc,
    window: Object.assign(new EventTarget(), { document: doc, HTMLIFrameElement: class {} }),
    getComputedStyle: () => ({ getPropertyValue: () => "" }),
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: noop,
  };
  const descriptors = Object.keys(globals).map((key) => [
    key,
    Object.getOwnPropertyDescriptor(globalThis, key),
  ]);
  Object.assign(globalThis, globals);
  const spies = [
    spyOn(workspace, "useDesktopWorkspaceActions").mockReturnValue(actions),
    spyOn(commands, "useDesktopCommand").mockImplementation(noop),
    spyOn(store, "peekSession").mockReturnValue(noop),
    spyOn(reader, "useStageReaderProps").mockImplementation((session) => {
      reads.push(session.id);
      return { sessionId: session.id, timeline, status: session.status };
    }),
    spyOn(sessionActions, "usePromptSessionActions").mockReturnValue({
      actions: { stop: { busy: false } },
      confirmation: { open: false, close: noop },
    }),
    spyOn(jsx, "jsx").mockImplementation(render),
    spyOn(jsx, "jsxs").mockImplementation(render),
  ];
  const root = createRoot(host);
  try {
    act(() => root.render(createElement(Workspace, null, createElement(Controller))));
    act(() => {
      stage.tiling.update((state) => {
        let next = setTilingPreset(state, "2x2");
        for (const pane of [1, 2, 3, 4])
          next = showWorkTab(next, pane, sessionTab(`quad-${pane}`, options.rootKey));
        return next;
      });
    });
    assert.deepEqual([...mounted].sort(), ["quad-1", "quad-2", "quad-3", "quad-4"]);
    reads.length = transcripts.length = 0;
    const initial = controllerRenders;
    for (let i = 0; i < 3; i++) {
      act(() => focus("conversation.transcript"));
      act(() => focus("prompt.composer"));
      act(() => focus("sessions.list"));
    }
    assert.equal(controllerRenders, initial);
    assert.deepEqual(reads, []);
    assert.deepEqual(transcripts, Array(6).fill("quad-4"));
    transcripts.length = 0;
    act(() => stage.setMenu("layout"));
    assert.equal(stage.menu, "layout");
    act(() => stage.setMenu(null));
    assert.deepEqual(reads, []);
    assert.deepEqual(transcripts, []);
    const tabActions = stage.tabActions;
    act(() => stage.focusPane(2));
    assert.deepEqual(transcripts.sort(), ["quad-2", "quad-4"]);
    assert.equal(stage.tabActions, tabActions);
    act(() => stage.focusPane(4));
    assert.deepEqual(reads, []);
    transcripts.length = 0;
    act(() => stage.showTab(4, sessionTab("quad-5", options.rootKey)));
    assert.deepEqual(reads, ["quad-5"]);
    assert.deepEqual(transcripts, ["quad-5"]);
    assert.deepEqual([...mounted].sort(), ["quad-1", "quad-2", "quad-3", "quad-5"]);
    setImeComposing(false);
    act(() => stage.nav.pick("quad-2"));
    assert.deepEqual(picks, []);
    clearImeStatus();
    act(() => stage.nav.pick("quad-2"));
    assert.deepEqual(picks, ["quad-2"]);
  } finally {
    clearImeStatus();
    act(() => root.unmount());
    for (const spy of spies) spy.mockRestore();
    for (const [key, descriptor] of descriptors) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
  }
});
