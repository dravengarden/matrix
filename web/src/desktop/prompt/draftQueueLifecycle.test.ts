import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import type { Attachment } from "../../attachments";
import type { DeliveryPickerState } from "../../wrapUpDelivery";
import type { QueuedMessage } from "../../store/types";
import { desktopDeliveryPlacement } from "../../DeliveryPicker";
import {
  desktopIdleDeliveryMenu,
  desktopLifecycleRows,
  deliveryPickerKey,
  deliveryPickerLayer,
  type DeliveryRowId,
} from "../../deliveryPickerCommands";
import { keyLayerAccess } from "../../ui/primitives/KeyScope";
import { DesktopFocusLayerStore } from "../desktopLayerFocusStore";
import { isMac } from "../../platform";
import { clearNativeCompositionHold } from "../commands/keyIntent";
import { shortcutKey } from "../commands/imeShortcut";
import { matchesShortcut, parseShortcut } from "../commands/shortcut";
import { handlePendingListKey } from "../commands/listNavigation";
import type { DesktopCommand } from "../commands/DesktopCommandProvider";
import { clearImeStatus, setImeComposing } from "../vim/imeStatusStore";
import {
  demotePendingRow,
  pendingPauseCommand,
  pendingRowCommands,
  queueDrainState,
  queueRowBadges,
  reorderedPending,
  stepPausedQueueHead,
  toggleQueueDrain,
} from "./usePendingListController";
import { buildPromptToolbarCommands, type ToolbarCommands } from "./usePromptToolbarCommands";
import { createStageStore } from "../stage/deviceLocalStore";
import { promptDraft, promptEditorBinding, writePromptDraft } from "../stage/promptTargetStore";
import { captureDesktopPrompt, finishDesktopPrompt, singlePromptTarget } from "./promptSendCapture";
import { saveCapturedDraft } from "./usePromptSendController";
import { deliverCurrentTurn } from "../../currentTurnDelivery";
import { deliverDraftRow } from "../../pending/stagedRowDelivery";
import { v4ToolbarPresentation } from "./usePromptBufferActions";
import {
  buildToolbarPresentation,
  type DesktopBufferActionsArgs,
} from "../useDesktopBufferActions";

const noop = () => {};
const mod = { metaKey: isMac, ctrlKey: !isMac };
const nativeTarget = { worker_epoch: "worker-1", turn_id: "turn-1" };
const source = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
const row = (id: string, patch: Partial<QueuedMessage> = {}): QueuedMessage => ({
  id,
  text: id,
  attachments: [],
  ...patch,
});
const key = (value: string, code: string, patch: Partial<KeyboardEvent> = {}): KeyboardEvent =>
  ({
    key: value,
    code,
    keyCode: 0,
    target: null,
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    repeat: false,
    isComposing: false,
    preventDefault: noop,
    stopPropagation: noop,
    ...patch,
  }) as KeyboardEvent;

const idlePolicy: DeliveryPickerState = {
  target: undefined,
  preferred: "steer",
  steer: false,
  checkpoint: false,
  showWrapUp: false,
  wrapUp: false,
  unavailable: "No active turn",
  wrapUpUnavailable: "No active turn",
};
const idle = { desktop: true, busy: false, paused: false, queueCount: 0 };
const newPromptRows = {
  ...idle,
  compactIdle: true,
  queued: false,
  queuedEditor: false,
  saveDraft: true,
  visibleRoutes: new Set<DeliveryRowId>(),
  policy: idlePolicy,
};

test("idle New Prompt has exactly the explicit Send, paused enqueue and draft choices", () => {
  assert.equal(desktopIdleDeliveryMenu(idle), true);
  const choices = desktopLifecycleRows(newPromptRows);
  assert.deepEqual(
    choices.map(({ id, title }) => [id, title]),
    [
      ["next", "Send now"],
      ["pause", "Queue & pause drain"],
      ["save_draft", "Save to Draft"],
    ],
  );
  assert.equal(choices[0]?.shortcut, "Enter");
  assert.equal(choices[2]?.shortcut, "Mod+S");
  assert(choices.every((choice) => !choice.disabled));
  assert.equal(
    desktopLifecycleRows({ ...newPromptRows, contextReady: false }).find(
      (choice) => choice.id === "pause",
    )?.disabled,
    true,
    "Queue & pause must not dispatch through an unresolved context switch",
  );
  assert.equal(desktopIdleDeliveryMenu({ ...idle, paused: true }), false);
  assert.equal(desktopIdleDeliveryMenu({ ...idle, busy: true }), false);
  assert.equal(desktopIdleDeliveryMenu({ ...idle, desktop: false }), false);
  assert.equal(desktopIdleDeliveryMenu({ ...idle, idleReady: false }), false);
  assert.deepEqual(
    desktopLifecycleRows({ ...newPromptRows, saveDraft: false }).map((choice) => choice.id),
    ["next", "pause"],
  );
});

test("busy choices project native steer/checkpoint or wrap-up and keep queue priority explicit", () => {
  const busy = {
    ...newPromptRows,
    compactIdle: false,
    busy: true,
    policy: { ...idlePolicy, steer: true, checkpoint: true, target: nativeTarget },
    visibleRoutes: new Set<DeliveryRowId>(["steer", "checkpoint"]),
  };
  const choices = desktopLifecycleRows(busy);
  assert.deepEqual(
    choices.map((choice) => choice.title),
    [
      "Steer now",
      "Next checkpoint",
      "Queue next (#1)",
      "Queue at end",
      "Queue & pause drain",
      "Save to Draft",
      "Stop turn",
    ],
  );
  assert(
    choices.every((choice) => !choice.disabled),
    "queue-first is valid even for an empty busy queue",
  );
  const withQueue = desktopLifecycleRows({ ...busy, queueCount: 2 });
  assert.deepEqual(
    withQueue.filter(({ id }) => id === "front"),
    [
      {
        id: "front",
        title: "Run next · queue first",
        detail: undefined,
        disabled: false,
        shortcut: "Shift+J",
      },
    ],
  );
  assert.equal(withQueue.find(({ id }) => id === "next")?.title, "Queue at end");
  const wrap = desktopLifecycleRows({
    ...busy,
    policy: { ...idlePolicy, showWrapUp: true, wrapUp: true, target: nativeTarget },
    visibleRoutes: new Set(["wrap_up"]),
  });
  assert.equal(wrap[0]?.title, "Wrap up");
  assert.equal(wrap[0]?.disabled, false);
  const expired = desktopLifecycleRows({ ...busy, policy: idlePolicy });
  assert.equal(expired.find((choice) => choice.id === "steer")?.disabled, true);
  assert.equal(expired.find((choice) => choice.id === "checkpoint")?.disabled, true);
  const queued = desktopLifecycleRows({ ...busy, queued: true, queueCount: 1, saveDraft: false });
  assert.deepEqual(
    queued.map((choice) => choice.title),
    ["Steer now", "Next checkpoint", "Move to #1", "Stop turn"],
  );
});

test("DeliveryPicker keys are physical, scoped, non-repeating for actions and IME-safe", () => {
  const options = { desktop: true, saveDraft: true, queueFirst: true };
  const cases: Array<[KeyboardEvent, ReturnType<typeof deliveryPickerKey>]> = [
    [key("j", "KeyJ"), "next"],
    [key("J", "KeyJ", { shiftKey: true }), "front"],
    [key("Process", "KeyJ", { shiftKey: true, keyCode: 229 }), "front"],
    [key("J", "KeyJ", { shiftKey: true, repeat: true }), "consume"],
    [key("Process", "KeyK", { keyCode: 229 }), "previous"],
    [key("j", "KeyJ", { ctrlKey: true }), "next"],
    [key("Process", "KeyK", { ctrlKey: true, keyCode: 229 }), "previous"],
    [key("ArrowDown", "ArrowDown"), "next"],
    [key("ArrowUp", "ArrowUp"), "previous"],
    [key("Home", "Home"), "first"],
    [key("End", "End"), "last"],
    [key("G", "KeyG", { shiftKey: true }), "last"],
    [key("g", "KeyG"), "go"],
    [key("h", "KeyH"), "close"],
    [key("l", "KeyL"), "activate"],
    [key("h", "KeyH", { repeat: true }), "consume"],
    [key("l", "KeyL", { repeat: true }), "consume"],
    [key("d", "KeyD", { ctrlKey: true }), "halfDown"],
    [key("u", "KeyU", { ctrlKey: true }), "halfUp"],
    [key("Enter", "Enter"), "activate"],
    [key("Enter", "Enter", mod), "activate"],
    [key("Escape", "Escape"), "close"],
    [key(".", "Period", mod), "stop"],
    [key("d", "KeyD"), "save_draft"],
    [key("Process", "KeyD", { keyCode: 229 }), "save_draft"],
    [key("s", "KeyS", mod), "save_draft"],
    [key("Enter", "Enter", { repeat: true }), "consume"],
    [key("d", "KeyD", { repeat: true }), "consume"],
    [key("s", "KeyS", { ...mod, repeat: true }), "consume"],
  ];
  for (const [event, action] of cases) {
    assert.equal(deliveryPickerKey(event, options), action);
    assert.equal(deliveryPickerKey({ ...event, isComposing: true }, options), null);
  }
  assert.equal(deliveryPickerKey(key("J", "KeyJ", { shiftKey: true }), { desktop: true }), null);
  assert.equal(deliveryPickerKey(key("J", "KeyJ", { shiftKey: true }), { queueFirst: true }), null);
  assert.equal(deliveryPickerKey(key("d", "KeyD"), { desktop: true }), null);
  assert.equal(deliveryPickerKey(key("s", "KeyS", mod), { desktop: true }), null);
  assert.equal(deliveryPickerKey(key("j", "KeyJ", { ctrlKey: true })), null, "Mobile unchanged");
  try {
    setImeComposing(true);
    for (const [event] of cases) assert.equal(deliveryPickerKey(event, options), null);
  } finally {
    clearImeStatus();
    clearNativeCompositionHold();
  }
});

test("the Desktop delivery popup is a bounded top focus layer, not another modal", () => {
  const dataset: DOMStringMap = {};
  const stack = new DesktopFocusLayerStore(() => dataset);
  const popup = deliveryPickerLayer("delivery-picker", true, true);
  stack.push({ id: "underlying", kind: "modal", label: "Example" });
  stack.push(popup);
  assert.equal(stack.top()?.kind, "popup");
  assert.equal(dataset.desktopOverlayActive, "popup");
  assert(popup.hints?.some((hint) => hint.label === "Save to Draft"));
  assert.equal(
    keyLayerAccess(stack.snapshot(), { layerId: "underlying", live: true }, () => false),
    "covered",
  );
  assert.equal(
    keyLayerAccess(stack.snapshot(), { layerId: popup.id, live: true }, () => false),
    "layer",
  );
  stack.remove(popup.id);
  assert.equal(stack.top()?.id, "underlying");

  const bottom = desktopDeliveryPlacement({ top: 710, bottom: 735 }, 768);
  assert.equal(bottom.side, "above");
  assert(bottom.maxHeight <= 710 - 44);
  const top = desktopDeliveryPlacement({ top: 60, bottom: 84 }, 768);
  assert.equal(top.side, "below");
  assert(top.maxHeight <= 768 - 84 - 44);
  const picker = source("../../DeliveryPicker.tsx");
  assert.match(picker, /useDesktopFocusLayer\([\s\S]*?desktop && open/);
  assert.match(picker, /DESKTOP_FOCUS_LAYER_ATTRIBUTE\]: layerId/);
  assert.match(picker, /KeyLayerGate layerId=\{layerId\}/);
  assert.match(picker, /maxHeight: `min\(\$\{placement\.maxHeight\}px, 62dvh\)`/);
  assert.match(picker, /overflowY: "auto"/);
  assert.match(picker, /uiFocusSurfaceSx\(live\)/);
  assert.match(picker, /uiFocusItemSx\(\)/);
});

function dispatchRegistered(commands: readonly DesktopCommand[], event: KeyboardEvent): boolean {
  if (shortcutKey(event) === null || event.repeat) return false;
  const command = commands.find(
    (candidate) =>
      candidate.shortcut &&
      matchesShortcut(parseShortcut(candidate.shortcut), event, isMac, true) &&
      candidate.when?.() !== false,
  );
  command?.run();
  return !!command;
}

test("row verbs directly reorder, deliver, edit and demote without entering reorder mode", async () => {
  let items = [row("one"), row("two"), row("three")];
  const changes: string[][] = [];
  const moves: string[][] = [];
  const called: string[] = [];
  const move = (delta: -1 | 1) => {
    const order = reorderedPending(items, "two", delta);
    assert(order);
    changes.push(order);
    items = order.map((id) => items.find((item) => item.id === id)!);
  };
  let demotion: Promise<void> | undefined;
  const actions: Record<string, () => void> = {
    up: () => move(-1),
    down: () => move(1),
    edit: () => called.push("edit"),
    default: () => called.push("deliver"),
    return: () => {
      demotion = demotePendingRow("session", row("two"), async (...args) => {
        moves.push(args);
      });
    },
  };
  const commands = pendingRowCommands("queued", (id) =>
    actions[id] ? { click: actions[id] } : null,
  );
  assert(dispatchRegistered(commands, key("Process", "KeyJ", { shiftKey: true, keyCode: 229 })));
  assert(dispatchRegistered(commands, key("K", "KeyK", { shiftKey: true })));
  assert.deepEqual(changes, [
    ["one", "three", "two"],
    ["one", "two", "three"],
  ]);
  assert(dispatchRegistered(commands, key("e", "KeyE")));
  assert(dispatchRegistered(commands, key("s", "KeyS")));
  assert(dispatchRegistered(commands, key("Enter", "Enter", { ...mod, shiftKey: true })));
  assert.deepEqual(called, ["edit", "deliver", "deliver"]);
  assert(dispatchRegistered(commands, key("d", "KeyD")));
  await demotion;
  assert.deepEqual(moves, [["session", "two"]]);
  assert.equal(dispatchRegistered(commands, key("d", "KeyD", { isComposing: true })), false);
  assert.equal(
    dispatchRegistered(commands, key("J", "KeyJ", { shiftKey: true, repeat: true })),
    false,
  );
  assert.deepEqual(moves, [["session", "two"]]);

  // The existing central Shift+J/K route dispatches the same row movement
  // handler. Pointer up/down actions and reorder mode use it too.
  const controller = source("./usePendingListController.ts");
  assert.match(controller, /latest\.current\.move\(row, delta\)/);
  assert.match(controller, /const order = reorderedPending\(items, row\.id, delta\)/);
  assert.match(
    controller,
    /queued \? reorderQueue\(sessionId, order\) : reorderDrafts\(sessionId, order\)/,
  );
});

test("focused draft Mod+Enter uses the row's deliver action; edit and copy remain separate", () => {
  const calls: string[] = [];
  const item = {
    querySelector: (selector: string) =>
      selector.includes("'default'") ? { click: () => calls.push("deliver") } : null,
  } as unknown as HTMLElement;
  const event = key("Enter", "Enter", mod);
  assert.equal(
    handlePendingListKey({
      event,
      key: "Enter",
      region: {} as HTMLElement,
      items: [item],
      active: 0,
      reordering: false,
      focusComposer: noop,
    }),
    true,
  );
  assert.deepEqual(calls, ["deliver"]);
  assert.equal(
    handlePendingListKey({
      event: { ...event, isComposing: true },
      key: "Enter",
      region: {} as HTMLElement,
      items: [item],
      active: 0,
      reordering: false,
      focusComposer: noop,
    }),
    false,
  );
  assert.deepEqual(calls, ["deliver"]);
  const actions = pendingRowCommands("draft", (id) => ({ click: () => calls.push(id) }));
  assert(dispatchRegistered(actions, key("e", "KeyE")));
  assert(dispatchRegistered(actions, key("c", "KeyC")));
  assert.deepEqual(calls, ["deliver", "edit", "copy"]);
});

test("P toggles the drain and Step 1 sends only the actual paused, editable head", async () => {
  const toggles: Array<[string, boolean]> = [];
  const sends: string[][] = [];
  let paused = false;
  const pause = pendingPauseCommand(
    () => true,
    () => {
      toggleQueueDrain("session", paused, (id, next) => {
        toggles.push([id, next]);
        paused = next;
      });
    },
  );
  const base = {
    items: [row("receipt", { currentTurn: true }), row("head"), row("tail")],
    status: "running" as const,
    paused: false,
    activeEditId: null,
  };
  assert.equal(queueDrainState(base).label, "Auto-drain");
  assert(dispatchRegistered([pause], key("p", "KeyP")));
  assert.equal(queueDrainState({ ...base, paused }).label, "Drain paused");
  const send = async (...args: [string, string]) => {
    sends.push(args);
  };
  await stepPausedQueueHead("session", { ...base, paused }, null, send);
  assert.deepEqual(sends, [["session", "head"]]);
  assert.deepEqual(toggles, [["session", true]], "Step never resumes automatic drain");
  assert(dispatchRegistered([pause], key("P", "KeyP", { shiftKey: true })));
  assert.deepEqual(toggles, [
    ["session", true],
    ["session", false],
  ]);
  assert.equal(dispatchRegistered([pause], key("p", "KeyP", { isComposing: true })), false);
  for (const state of [
    base,
    { ...base, paused: true, status: "busy" as const },
    { ...base, paused: true, status: "starting" as const },
    { ...base, paused: true, activeEditId: "head" },
    { ...base, paused: true, items: [row("opt-head", { status: "pending" }), row("tail")] },
    { ...base, paused: true, items: [row("failed", { status: "failed" }), row("tail")] },
    { ...base, paused: true, items: [row("receipt", { currentTurn: true })] },
  ])
    assert.equal(stepPausedQueueHead("session", state, null, send), undefined);
  assert.equal(stepPausedQueueHead("session", { ...base, paused: true }, "head", send), undefined);
  assert.deepEqual(sends, [["session", "head"]]);
});

test("a held widget draft can keep its original ID after an unknown steer", async () => {
  const draft = row("recovery-held-widget-i1", { cmid: "recovery-widget-click", text: "Continue" });
  const sources: unknown[] = [];
  await assert.rejects(
    deliverDraftRow("s", () => draft, "steer", nativeTarget, false, {
      steer: async (session, text, _attachments, target, _checkpoint, consumeSource) => {
        const receipt = await deliverCurrentTurn(
          session,
          "explicit-steer",
          { text, target, content: [], consumeSource },
          async (_url, options) => {
            sources.push(JSON.parse(String(options?.body)).consume_source);
            return Response.json({ status: "unknown" });
          },
        );
        if (receipt.outcome === "unknown") throw new Error("Steer outcome unknown");
      },
    }),
    /Steer outcome unknown/,
  );
  assert.deepEqual(sources, [{ kind: "draft", id: draft.id }]);
  // The Controller keeps the source reserved. Its original ID cannot prove non-delivery.
  assert.deepEqual(queueRowBadges(draft, undefined, false, false), [
    { label: "Not sent automatically", tone: "warning" },
  ]);
  assert.deepEqual(queueRowBadges({ ...draft, cmid: "by-hand" }, undefined, false, false), [
    { label: "This may already be running.", tone: "warning" },
  ]);
});

test("queue badges describe delivery mode, true queue priority, edit holds and pause", () => {
  assert.deepEqual(queueRowBadges(row("receipt", { currentTurn: true }), undefined, true, false), [
    { label: "Steer", tone: "accent" },
  ]);
  assert.deepEqual(queueRowBadges(row("head"), 0, true, true), [
    { label: "Next #1", tone: "accent" },
    { label: "Held (editing)", tone: "warning" },
    { label: "Paused", tone: "neutral" },
  ]);
  assert.deepEqual(queueRowBadges(row("tail"), 1, false, false), [
    { label: "Queued #2", tone: "neutral" },
  ]);
  assert.deepEqual(queueRowBadges(row("wrap", { wrapUp: true }), 0, false, false), [
    { label: "Wrap up", tone: "accent" },
    { label: "Next #1", tone: "accent" },
  ]);
  assert.deepEqual(queueRowBadges(row("recovery-q1"), undefined, false, false), [
    { label: "This may already be running.", tone: "warning" },
  ]);
  assert.deepEqual(queueRowBadges(row("recovery-notice-cmd-1"), undefined, false, false), [
    { label: "The agent may already have this notice.", tone: "warning" },
  ]);
  assert.deepEqual(queueRowBadges(row("q1"), undefined, false, false), []);
  assert(
    !queueRowBadges(row("failed", { status: "failed" }), 2, true, false).some(
      (badge) => badge.label === "Paused",
    ),
  );
});

test("Back to Draft is identity-preserving and failed rows retain their recovery route", async () => {
  const calls: string[][] = [];
  const move = async (sessionId: string, id: string) => {
    calls.push(["move", sessionId, id]);
  };
  const recover = async (sessionId: string, cmid: string) => {
    calls.push(["recover", sessionId, cmid]);
  };
  await demotePendingRow("s", row("q1"), move, recover);
  await demotePendingRow("s", row("opt-failed", { status: "failed", cmid: "op" }), move, recover);
  for (const pending of [
    row("opt-sending", { status: "sending" }),
    row("steer", { currentTurn: true, status: "failed", cmid: "op2" }),
    row("opt-pending", { status: "pending" }),
  ])
    assert.equal(demotePendingRow("s", pending, move, recover), undefined);
  assert.deepEqual(calls, [
    ["move", "s", "q1"],
    ["recover", "s", "op"],
  ]);
});

test("draft promotion consumes the original row, including a checkpoint or a confirmed paused enqueue", async () => {
  const calls: unknown[][] = [];
  let current: QueuedMessage | null = row("draft", { cmid: "create-1" });
  const read = () => current;
  const ops = {
    activate: async (...args: unknown[]) => {
      calls.push(["activate", ...args]);
    },
    steer: async (...args: unknown[]) => {
      calls.push(["steer", ...args]);
    },
    pause: async (id: string) => {
      calls.push(["pause", id]);
    },
  };
  assert(await deliverDraftRow("s", read, "back", undefined, false, ops));
  assert(await deliverDraftRow("s", read, "front", undefined, false, ops));
  assert(await deliverDraftRow("s", read, "steer", nativeTarget, true, ops));
  assert(await deliverDraftRow("s", read, "wrap_up", nativeTarget, false, ops));
  assert.deepEqual(calls, [
    ["activate", "s", "draft", undefined],
    ["activate", "s", "draft", { front: true }],
    ["steer", "s", "draft", [], nativeTarget, true, { kind: "draft", id: "draft" }],
    ["activate", "s", "draft", { front: true, wrapUp: true, wrapUpTarget: nativeTarget }],
  ]);
  calls.length = 0;
  const barrier = Promise.withResolvers<void>();
  current = row("opt-create-1", { cmid: "create-1", text: "draft" });
  const promoted = deliverDraftRow("s", read, "pause", undefined, false, {
    ...ops,
    pause: async (id) => {
      calls.push(["pause", id]);
      await barrier.promise;
    },
  });
  assert.deepEqual(calls, [["pause", "s"]]);
  current = row("confirmed-draft", { cmid: "create-1", text: "draft" });
  barrier.resolve();
  assert(await promoted);
  assert.deepEqual(calls, [
    ["pause", "s"],
    ["activate", "s", "confirmed-draft", undefined],
  ]);
  calls.length = 0;
  assert.equal(
    await deliverDraftRow("s", read, "pause", undefined, false, {
      ...ops,
      pause: async () => {
        current = null;
      },
    }),
    false,
  );
  assert.deepEqual(calls, [], "Vanished source never promotes a replacement");
});

const toolbar = (overrides: Partial<ToolbarCommands> = {}): ToolbarCommands => ({
  ready: true,
  opensDelivery: true,
  saveReady: true,
  hasSave: true,
  saveTitle: "Save to Draft",
  canInsert: true,
  canJumpFront: false,
  canForce: true,
  canSteer: false,
  submit: noop,
  steer: noop,
  save: noop,
  slash: noop,
  reference: noop,
  file: noop,
  attach: noop,
  front: noop,
  delivery: noop,
  formatMenu: noop,
  format: noop,
  ...overrides,
});

test("New Prompt Mod+S is its save command, not a send; draft Mod+Enter uses Deliver", () => {
  const calls: string[] = [];
  const props = toolbar({ save: () => calls.push("save"), submit: () => calls.push("picker") });
  const commands = buildPromptToolbarCommands(props);
  const save = commands.find((command) => command.id === "composer.savePending");
  assert.equal(save?.title, "Save to Draft");
  assert.deepEqual(save?.regions, ["prompt.composer"]);
  assert(dispatchRegistered(commands, key("Process", "KeyS", { ...mod, keyCode: 229 })));
  assert(dispatchRegistered(commands, key("Enter", "Enter", mod)));
  assert.deepEqual(calls, ["save", "picker"]);
  props.saveReady = false;
  assert(!dispatchRegistered(commands, key("s", "KeyS", mod)));
  props.saveReady = true;
  assert(!dispatchRegistered(commands, key("s", "KeyS", { ...mod, isComposing: true })));
  assert.deepEqual(calls, ["save", "picker"]);

  const newPrompt = {
    sendable: true,
    canInsert: true,
    canJumpFront: false,
    canForce: true,
    canCurrentTurn: false,
    pending: false,
    progress: false,
    sendLabel: "Send" as const,
    sendDescription: "Send",
    unavailableReason: "",
    onAttach: noop,
    onJumpFront: noop,
    onForce: noop,
    onCurrentTurn: noop,
    onSubmit: noop,
    getText: () => "text",
    onDeliver: () => true,
  };
  const args: DesktopBufferActionsArgs = {
    sessionId: "s",
    status: "running",
    paused: false,
    serverConnected: true,
    queue: [],
    activeBuffer: { kind: "new" },
    resolvedRow: null,
    pendingRef: { current: null },
    sendButtonRef: { current: null },
    bufferMeta: { sendable: true, dirty: true, saving: false, scheduled: false },
    newPrompt,
    onCloseBuffer: noop,
    onOpenStop: noop,
    closingRef: { current: false },
  };
  const presentation = () =>
    v4ToolbarPresentation(buildToolbarPresentation(args, false), args, false);
  assert.equal(presentation().canSave, true);
  assert.equal(presentation().canForce, true);
  args.activeBuffer = { kind: "draft", id: "d1", origin: "list", entryMode: "normal" };
  args.resolvedRow = row("d1");
  assert.equal(presentation().primaryAction, "submit");
  assert.equal(presentation().sendLabel, "Deliver…");
  assert.equal(presentation().canSave, true);
  assert.equal(presentation().canForce, true);
  args.bufferMeta.scheduled = true;
  assert.equal(presentation().canForce, false);
  assert.match(
    source("./usePromptBufferActions.ts"),
    /activeBuffer\.kind === "new"\) run\("save_draft"\)/,
  );
});

test("Prompt command registry has no junk drawer or fork binding, but keeps priority and delivery shortcuts", () => {
  const calls: string[] = [];
  const props = toolbar({
    canJumpFront: true,
    front: () => calls.push("front"),
    delivery: () => calls.push("picker"),
  });
  const commands = buildPromptToolbarCommands(props);
  assert(!commands.some(({ id }) => id === "composer.overflow" || id === "composer.fork"));
  const front = commands.find(({ id }) => id === "composer.jumpFront")!;
  assert.equal(front.sequence?.at(-1), "J");
  assert.equal(front.when?.(), true);
  front.run();
  props.canJumpFront = false;
  assert.equal(front.when?.(), false);
  assert(dispatchRegistered(commands, key("Enter", "Enter", { altKey: true })));
  assert.deepEqual(calls, ["front", "picker"]);
});

test("Save to Draft waits for durable storage, parks raw text and bytes, then clears and notifies", async () => {
  const sessionId = "save-captured";
  const store = createStageStore(singlePromptTarget(sessionId));
  const binding = promptEditorBinding(store.get())!;
  const attachment: Attachment = {
    id: "file",
    name: "notes.txt",
    mimeType: "text/plain",
    isImage: false,
    block: { type: "resource", resource: { uri: "file:///notes.txt", text: "payload" } },
  };
  const reading = {
    text: "/draft\nnotes",
    attachments: [attachment],
    caret: { anchor: 12, head: 12 },
    composing: false,
  };
  const capture = captureDesktopPrompt(store, binding, reading, "send", "operation-id")!;
  const barrier = Promise.withResolvers<void>();
  const calls: unknown[][] = [];
  let cleared = false;
  const saved = saveCapturedDraft(capture, {
    persist: async (...args) => {
      calls.push(["persist", ...args]);
      await barrier.promise;
    },
    record: (id, entry) => {
      calls.push(["record", id, entry?.kind, entry?.cmid]);
    },
    announce: (...args) => {
      calls.push(["notify", ...args]);
    },
  }).then(() =>
    finishDesktopPrompt(
      store,
      capture,
      () => true,
      () => {
        cleared = true;
      },
    ),
  );
  assert.deepEqual(calls, [
    ["persist", sessionId, reading.text, reading.attachments, capture.cmid],
  ]);
  assert.equal(cleared, false);
  assert.equal(promptDraft(store.get(), sessionId).text, reading.text);
  barrier.resolve();
  assert(await saved);
  assert.equal(cleared, true);
  assert.deepEqual(promptDraft(store.get(), sessionId).attachments, []);
  assert.equal(promptDraft(store.get(), sessionId).text, "");
  assert.deepEqual(calls.slice(1), [
    ["record", sessionId, "draft", "operation-id"],
    ["notify", "Saved to Drafts", "info"],
  ]);
  assert.match(
    source("./usePromptSendController.ts"),
    /case "save_draft":\s*await saveCapturedDraft\(capture\)/,
  );
  assert.match(
    source("./usePromptSendController.ts"),
    /request\.mode === "save_draft"\s*\? capture\.text\s*: prepareUserPrompt/,
  );
});

test("failed draft persistence or a later buffer revision cannot erase unsent work", async () => {
  const session = "save-failure";
  const store = createStageStore(singlePromptTarget(session));
  const binding = promptEditorBinding(store.get())!;
  const reading = {
    text: "original",
    attachments: [],
    composing: false,
    caret: { anchor: 8, head: 8 },
  };
  const capture = captureDesktopPrompt(store, binding, reading, "send", "draft-save")!;
  await assert.rejects(
    saveCapturedDraft(capture, {
      persist: async () => {
        throw new Error("disk unavailable");
      },
      record: () => assert.fail("not durable"),
      announce: () => assert.fail("not durable"),
    }),
    /disk unavailable/,
  );
  assert.equal(promptDraft(store.get(), session).text, "original");
  store.update((state) =>
    writePromptDraft(state, binding, capture.draftRevision, {
      ...reading,
      text: "later edit",
    }),
  );
  assert.equal(
    finishDesktopPrompt(
      store,
      capture,
      () => true,
      () => assert.fail("would erase later edit"),
    ),
    false,
  );
  assert.equal(promptDraft(store.get(), session).text, "later edit");
});
