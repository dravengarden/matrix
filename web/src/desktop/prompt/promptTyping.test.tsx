import { test, spyOn } from "bun:test";
import assert from "node:assert/strict";
import * as jsx from "react/jsx-runtime";
import { act, createElement, Fragment, memo } from "react";
import { createRoot } from "react-dom/client";
import { useDesktopPromptStatus } from "../promptBuffer";
import { DesktopComposer } from "../DesktopComposer";
import * as workspace from "../DesktopWorkspaceController";
import * as commands from "../commands/commandRegistryStore";
import * as sessionActions from "./usePromptSessionActions";
import * as selection from "./useDesktopPromptController";
import { DesktopPromptDeliveryContext } from "../../DeliveryPicker";
import { PlatformComposerEditor } from "../../composer/PlatformComposerEditor";
import { DesktopPromptCompanionLayout } from "../DesktopPromptCompanionRail";
import { PromptChip } from "./PromptChip";
import { rt } from "../../store/state";

const noop = () => {};
// Use the real React reconciler, controller, workbench, and toolbar. Strip DOM
// and unrelated UI leaves at the JSX boundary so Bun needs no browser layout.
// Wrap each counted component once, preserving the canvas memo boundary.
test("[ci-count] first character and clear update Send without rendering the editor, pending list or format row", () => {
  const presented = rt.presentedState;
  const counts = {
    PersistentCanvas: 0,
    NewPromptCanvas: 0,
    PendingCompanionContents: 0,
    DesktopEditorFormatRow: 0,
  };
  let change, send, layout, status, draft, save;
  const registered = new Map();
  function StatusProbe() {
    status = useDesktopPromptStatus();
    return null;
  }
  const wrappers = new Map();
  function counted(type, name) {
    if (!wrappers.has(type)) {
      const counter = new Proxy(type.type ?? type, {
        apply(component, receiver, args) {
          counts[name]++;
          return Reflect.apply(component, receiver, args);
        },
      });
      wrappers.set(type, type.type ? memo(counter, type.compare) : counter);
    }
    return wrappers.get(type);
  }
  const keep = new Set([
    "DesktopPromptSelection",
    "SessionController",
    "PromptPublisher",
    "BoundDesktopComposer",
    "DesktopPromptWorkbench",
    "PromptLayout",
    "DesktopWorkbenchCanvas",
    "WorkbenchToolbar",
    "DesktopComposerToolbar",
    "DesktopComposerToolbarView",
    "PromptDeliveryRow",
  ]);
  function render(type, props, key) {
    const name = type?.type?.name ?? type?.name;
    if (name === "PersistentCanvas") draft = props.ctrl.draft;
    if (name in counts) type = counted(type, name);
    else if (type === PlatformComposerEditor) {
      change = props.onChange;
      return null;
    } else if (type === DesktopPromptCompanionLayout) {
      layout = props;
      return createElement(Fragment, null, props.pendingSlot, props.children);
    } else if (type === PromptChip) {
      if (props.spec.id === "send") send = props.spec;
      if (props.spec.id === "save-draft") save = props.spec;
      return null;
    } else if (!keep.has(name) && type !== DesktopPromptDeliveryContext.Provider) {
      return Array.isArray(props.children)
        ? createElement(Fragment, null, ...props.children)
        : (props.children ?? null);
    }
    return createElement(type, { ...props, key });
  }
  const doc = Object.assign(new EventTarget(), {
    querySelector: () => null,
    querySelectorAll: () => [],
  });
  const host = Object.assign(new EventTarget(), {
    nodeType: 1,
    tagName: "DIV",
    ownerDocument: doc,
  });
  const globals = ["document", "window", "IS_REACT_ACT_ENVIRONMENT"].map(
    (key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)] as const,
  );
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  globalThis.document = doc;
  globalThis.window = Object.assign(new EventTarget(), {
    document: doc,
    HTMLIFrameElement: class {},
  });
  const ws = { focusRegion: noop, focusedRegion: "prompt.composer" };
  const spies = [
    spyOn(sessionActions, "usePromptSessionActions").mockReturnValue({
      actions: { stop: { busy: false } },
      confirmation: { open: false },
    }),
    spyOn(workspace, "useDesktopWorkspace").mockReturnValue(ws),
    spyOn(workspace, "useDesktopWorkspaceActions").mockReturnValue(ws),
    spyOn(commands, "useDesktopCommandActions").mockReturnValue({
      register: (cmd) => {
        registered.set(cmd.id, cmd);
        return () => registered.delete(cmd.id);
      },
    }),
    spyOn(selection, "useDesktopPromptSelection").mockReturnValue({
      sessionState: {},
      draftList: [],
      timelineState: { availableCommands: [] },
      serverConnected: true,
    }),
    spyOn(jsx, "jsx").mockImplementation(render),
    spyOn(jsx, "jsxs").mockImplementation(render),
  ];
  const root = createRoot(host);
  try {
    // The composer sends only for a session that a list has.
    rt.presentedState = { ...presented, sessionsById: new Map([["test-typing", {}]]) };
    act(() =>
      root.render(
        createElement(
          Fragment,
          null,
          createElement(StatusProbe),
          createElement(DesktopComposer, { sessionId: "test-typing", status: "idle" }),
        ),
      ),
    );

    assert.equal(send.disabled, true);
    for (const key of Object.keys(counts)) assert(counts[key] > 0, key);
    for (const browsing of [false, true]) {
      if (browsing) act(() => layout.toggle("draft"));
      for (const text of ["a", "", " ", "b", ""]) {
        for (const key of Object.keys(counts)) counts[key] = 0;
        act(() => change(text));
        const ready = !!text.trim();
        assert.equal(send.disabled, !ready);
        assert.equal(save.disabled, !ready);
        assert.equal(status.canForce, ready);
        assert.equal(registered.get("composer.forcePush").when(), ready);
        assert.equal(registered.get("composer.submit").when(), ready);
        assert.equal(layout.hasUnsentPrompt, browsing && ready);
        for (const key of Object.keys(counts)) assert.equal(counts[key], 0, key);
      }
    }
    const file = { id: "file", name: "file.txt", isImage: false };
    act(() => draft.setAttachments([{ ...file, pending: true }]));
    assert.equal(send.disabled, true);
    assert.equal(layout.hasUnsentPrompt, true);
    act(() => draft.setAttachments([file]));
    assert.equal(send.disabled, false);
    act(() => draft.setAttachments([]));
    assert.equal(send.disabled, true);
    assert.equal(layout.hasUnsentPrompt, false);
  } finally {
    rt.presentedState = presented;
    act(() => root.unmount());
    for (const spy of spies) spy.mockRestore();
    for (const [key, descriptor] of globals) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
  }
});
