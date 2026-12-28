import { afterEach, describe, expect, test } from "bun:test";
import { isDraftsHash } from "../documents/navigation";
import { bundledMark } from "./serviceProviderMarks";
import {
  commandCanBeHeld,
  commandHeld,
  heldDelivery,
  heldReason,
  heldRow,
  heldSection,
  heldSettings,
  heldToolbar,
  heldView,
  SERVICE_LATER,
  SERVICE_RULES,
  type ServiceFunction,
  serviceMark,
  tabFunction,
} from "./serviceFunctions";

const all = Object.keys(SERVICE_RULES) as ServiceFunction[];
const alone = (value: boolean) => Object.assign(globalThis, { matrixOnlyNew: value });
const offer = (offers?: Readonly<Record<string, boolean>>) =>
  Object.assign(globalThis, { matrixOffers: offers });
afterEach(() => {
  alone(false);
  offer();
});

describe("against the present server", () => {
  test("nothing is held and no attribute is added", () => {
    for (const fn of all) {
      expect(heldReason(fn, "s-old")).toBeUndefined();
      expect(heldReason(fn)).toBeUndefined();
      expect(serviceMark(fn, "s-old")).toEqual({});
    }
    for (const id of ["composer.attach", "topbar.reload", "undo.history", "stage.wn"])
      expect(commandHeld(id, "s-old")).toBeUndefined();
    expect(heldSettings("machines")).toBeUndefined();
    expect(heldSection(5)).toBeUndefined();
    expect(heldView("trash")).toBeUndefined();
    expect(heldRow("trash", "s-old")).toBeUndefined();
  });

  test("a new session beside it holds only what belongs to a session", () => {
    expect(heldReason("message.fork", "n-1")).toBe(SERVICE_LATER);
    expect(heldReason("page.trash", "n-1")).toBeUndefined();
    expect(heldRow("rename", "n-1")).toBe(SERVICE_LATER);
    // A row command acts on the row, not on the open session.
    expect(commandHeld("item.rename", "n-1")).toBeUndefined();
  });
});

describe("in the page of the new service", () => {
  test("the Drafts address is held", () => {
    for (const hash of ["#drafts", "#drafts/d-1"]) {
      expect(isDraftsHash(hash)).toBe(true);
      alone(true);
      expect(isDraftsHash(hash)).toBe(false);
      alone(false);
    }
  });

  test("provider marks come from the page, only where no catalog exists", () => {
    expect(bundledMark("codex")).toBeUndefined();
    alone(true);
    expect(bundledMark("grok")?.accessible_label).toBe("Grok Build");
    expect(bundledMark("codex-deepseek")?.accessible_label).toBe("Codex · DeepSeek");
    expect(bundledMark("deepseek-harness")?.accessible_label).toBe("DeepSeek Harness");
    for (const [provider, name] of [["codex", "Codex"], ["antigravity", "Antigravity"]] as const)
      expect(bundledMark(provider)?.accessible_label).toBe(name);
    expect(bundledMark("other")).toBeUndefined();
  });

  test("every listed function is held and says why", () => {
    alone(true);
    for (const fn of all) {
      const reason = heldReason(fn, "n-1", {});
      expect(reason).toBeTruthy();
      expect(serviceMark(fn, "n-1", {})).toEqual({
        "data-service-later": reason!,
        "aria-disabled": true,
        "aria-description": reason!,
      });
    }
  });

  test("an offer of the service switches its function on", () => {
    alone(true);
    expect(heldReason("composer.attach", "n-1", { next_uploads: true })).toBeUndefined();
    expect(heldReason("composer.model", "n-1", { next_options: true })).toBeUndefined();
    expect(heldReason("composer.steer", "n-1", { next_steer_prompt: "p" })).toBeUndefined();
    const queue = { next_queue: { prompts: [], fixed: [] } };
    expect(heldReason("queue.edit", "n-1", queue)).toBeUndefined();
    expect(heldReason("queue.sendNow", "n-1", queue)).toBe(SERVICE_LATER);
    expect(heldToolbar("attach", "n-1", { next_uploads: true })).toBeUndefined();
    expect(commandHeld("composer.attach", "n-1", { next_uploads: true })).toBeUndefined();
    expect(commandHeld("composer.attach", "n-1", {})).toBe(SERVICE_LATER);
  });

  test("compact and clear follow the row, or its reason", () => {
    alone(true);
    expect(heldReason("session.compact", "n-1", {})).toBe(SERVICE_LATER);
    for (const [id, field] of [
      ["prompt.compact", "next_compact"],
      ["prompt.clear", "next_clear"],
    ] as const) {
      expect(commandHeld(id, "n-1", { [field]: true })).toBeUndefined();
      expect(commandHeld(id, "n-1", { [field]: "Why" })).toBe("Why");
    }
    expect(heldReason("session.context", "n-1")).toBe(SERVICE_LATER);
    offer({ context: true });
    expect(heldReason("session.context", "n-1")).toBeUndefined();
  });

  test("tabs beside the conversation follow what each shows", () => {
    alone(true);
    const tree = { next_tree: true };
    expect(heldReason("session.workTabs", "n-1", {})).toBe(SERVICE_LATER);
    expect(heldReason("session.workTabs", "n-1", tree)).toBeUndefined();
    const held = (kind: string, itemId?: string) =>
      heldReason(tabFunction(itemId === undefined ? { kind } : { kind, itemId }), "n-1", tree);
    expect(held("artifact")).toBeUndefined();
    expect(held("doc", "README.md")).toBeUndefined();
    expect(held("review", "file:src/main.rs")).toBeUndefined();
    for (const [kind, item] of [["doc", "message:1"], ["review"], ["plan"], ["tasks"], ["call"], ["session"], ["draft"], ["pinned_doc"]] as const)
      expect(held(kind, item)).toBe(SERVICE_LATER);
    const changes = { next_changes: true };
    expect(heldReason("session.workTabs", "n-1", changes)).toBeUndefined();
    expect(heldReason("session.changes", "n-1", changes)).toBeUndefined();
    expect(heldReason("session.files", "n-1", changes)).toBe(SERVICE_LATER);
    expect(commandHeld("review.refresh", "n-1", changes)).toBeUndefined();
    expect(commandHeld("review.refresh", "n-1", tree)).toBe(SERVICE_LATER);
    const calls = { next_calls: true };
    expect(heldReason("session.workTabs", "n-1", calls)).toBeUndefined();
    expect(heldReason("session.code", "n-1", calls)).toBe(SERVICE_LATER);
    expect(heldReason("session.code", "n-1", { next_tree: true })).toBeUndefined();
    expect(heldReason("session.code", "n-1", { next_changes: true })).toBeUndefined();
    for (const kind of ["tasks", "call", "session"])
      expect(heldReason(tabFunction({ kind }), "n-1", calls)).toBeUndefined();
    expect(commandHeld("prompt.focusCalls", "n-1", calls)).toBeUndefined();
    for (const id of ["tasks.stop", "conversation.stopSubagent"])
      expect(commandHeld(id, "n-1", calls)).toBe(SERVICE_LATER);
    for (const id of ["review.delegate", "review.history", "review.pulls"])
      expect(commandHeld(id, "n-1", changes)).toBe(SERVICE_LATER);
  });

  test("an offer for every session needs no row", () => {
    alone(true);
    offer({ rename: false });
    expect(heldRow("rename", "n-1")).toBe(SERVICE_LATER);
    offer({ rename: true });
    expect(heldRow("rename", "n-1")).toBeUndefined();
    expect(commandHeld("item.rename", null)).toBeUndefined();
    expect(heldRow("rename", undefined)).toBe(SERVICE_LATER);
    offer({ info: true });
    expect(heldReason("session.info", "n-1")).toBeUndefined();
    offer({ hibernate: true });
    expect(heldReason("session.hibernate", "n-1")).toBeUndefined();
    offer({ mute: true });
    expect(heldReason("session.mute", "n-1")).toBeUndefined();
    offer({ queue_control: true });
    for (const id of ["prompt.pauseQueue", "pending.queued.clear-all"])
      expect(commandHeld(id, "n-1")).toBeUndefined();
    expect(heldReason("queue.sendNow", "n-1")).toBeUndefined();
    expect(heldDelivery("pause", "n-1")).toBeUndefined();
    expect(heldDelivery("front", "n-1")).toBe(SERVICE_LATER);
    offer({ send_first: true });
    expect(heldDelivery("front", "n-1")).toBeUndefined();
    expect(heldReason("queue.toDraft", "n-1")).toBe(SERVICE_LATER);
    offer({ drafts: true });
    expect(heldReason("queue.toDraft", "n-1")).toBeUndefined();
    expect(heldDelivery("save_draft", "n-1")).toBeUndefined();
    for (const id of ["composer.savePending", "prompt.focusDrafts"])
      expect(commandHeld(id, "n-1")).toBeUndefined();
    expect(heldReason("page.drafts")).toBe(SERVICE_LATER);
    offer({ folders: true });
    for (const command of ["move", "newFolder"]) expect(heldRow(command, "n-1")).toBeUndefined();
    for (const command of ["move", "rename", "trash"])
      expect(heldRow(command, undefined)).toBeUndefined();
    expect(heldRow("move", undefined, true)).toBe(SERVICE_LATER);
    expect(heldRow("preferences", undefined)).toBe(SERVICE_LATER);
    expect(heldReason("session.detach", "n-1")).toBe(SERVICE_LATER);
    offer({ fork: true });
    for (const fn of ["session.fork", "message.fork"] as const) {
      expect(heldReason(fn, "n-1", {})).toBeUndefined();
      expect(heldReason(fn, "n-1", { next_fork: "Only this" })).toBe("Only this");
    }
    expect(commandHeld("topbar.replaceOrFork", "n-1")).toBeUndefined();
    expect(heldRow("replaceOrFork", "n-1")).toBeUndefined();
    expect(heldReason("session.replace", "n-1")).toBe(SERVICE_LATER);
    expect(heldReason("session.context", "n-1")).toBe(SERVICE_LATER);
    offer({ trash: true });
    expect(heldRow("trash", "n-1")).toBeUndefined();
    expect(heldView("trash")).toBeUndefined();
    expect(commandHeld("sessions.view.trash")).toBeUndefined();
    for (const fn of ["page.emptyTrash", "session.deletePermanently"] as const)
      expect(heldReason(fn, "n-1")).toBe(SERVICE_LATER);
    offer({ trash: true, delete_permanently: true });
    expect(heldReason("session.deletePermanently", "n-1")).toBeUndefined();
    expect(heldReason("page.emptyTrash")).toBe(SERVICE_LATER);
    offer({ trash: true, empty_trash: true });
    expect(heldReason("page.emptyTrash")).toBeUndefined();
  });

  test("settings, views, delivery and rows follow the same list", () => {
    alone(true);
    for (const tab of ["machines", "providers", "logs", "evals", "info"])
      expect(heldSettings(tab)).toBe(SERVICE_LATER);
    for (const tab of ["account", "appearance", "reading", "code", null])
      expect(heldSettings(tab)).toBeUndefined();
    expect([0, 1, 9].map(heldSection)).toEqual([undefined, undefined, undefined]);
    expect(heldView("workspace")).toBeUndefined();
    expect(heldDelivery("back", "n-1")).toBeUndefined();
    expect(heldDelivery("front", "n-1")).toBe(SERVICE_LATER);
    expect(heldRow("move", undefined)).toBe(SERVICE_LATER);
    expect(commandCanBeHeld("session.new")).toBe(false);
    expect(commandHeld("pending.queued.edit", "n-1")).toBe(SERVICE_LATER);
  });
});
