import { useCallback, useSyncExternalStore } from "react";
import { joinedSession } from "../joinedSession";
import { heldReason } from "../service/serviceFunctions";
import { getBtw, patchBtw, receiveBtw } from "./btwStore";

interface Answer {
  state: "ready" | "pending" | "answered" | "refused" | "unclear";
  question?: string;
  answer?: string;
  worker?: string;
  operation?: string;
}
interface Side {
  ask(input: unknown): Promise<boolean>;
  read(id: string, operation?: string): Promise<Answer>;
}
const live = new Map<string, Answer>();
const listeners = new Map<string, Set<() => void>>();
const cleared = new Map<string, string>();
const unsupported = {
  supported: false,
  streaming: false,
  cancel: false,
  multi_turn: false,
  promote_native: false,
};
const supported = { ...unsupported, supported: true };
const unknown = "The outcome is unknown. The question will not be sent again.";
const refused = "Question unavailable. Check the live worker and side question limit.";
function api(id: string) {
  if (!joinedSession(id) || heldReason("composer.sideQuestion", id)) return;
  return (globalThis as { matrixSide?: Side }).matrixSide;
}
globalThis.addEventListener?.("cowboy:product-sign-out", () => {
  for (const stop of polls.values()) stop();
  polls.clear();
  live.clear();
  cleared.clear();
});
export function sideCaps(id: string) {
  return api(id) && live.get(id)?.worker ? supported : unsupported;
}
function publish(id: string, value: Answer) {
  live.set(id, value);
  for (const notify of listeners.get(id) ?? []) notify();
}
const polls = new Map<string, () => void>();
function poll(id: string, service: Side) {
  let closed = false;
  let timer: ReturnType<typeof setTimeout>;
  async function update() {
    try {
      const result = await service.read(id);
      if (!closed) publish(id, result);
    } catch {
      if (!closed) publish(id, { state: "unclear" });
    }
    if (!closed) timer = setTimeout(() => void update(), 10000);
  }
  void update();
  return () => {
    closed = true;
    clearTimeout(timer);
  };
}
export function useLiveSide(id: string) {
  const service = api(id);
  const subscribe = useCallback(
    (notify: () => void) => {
      if (!service) return () => {};
      const set = listeners.get(id) ?? new Set();
      set.add(notify);
      listeners.set(id, set);
      if (!polls.has(id)) polls.set(id, poll(id, service));
      return () => {
        set.delete(notify);
        if (!set.size) {
          listeners.delete(id);
          polls.get(id)?.();
          polls.delete(id);
          live.delete(id);
        }
      };
    },
    [id, service],
  );
  return useSyncExternalStore(
    subscribe,
    () => sideCaps(id),
    () => unsupported,
  );
}
export function clearSide(id: string) {
  const operation = live.get(id)?.operation;
  if (operation) cleared.set(id, operation);
}
export function restoreSide(id: string) {
  const last = live.get(id);
  const state = getBtw(id);
  if (
    !state ||
    state.activeRequest ||
    state.exchanges.length ||
    state.failed ||
    !last?.question ||
    !last.operation ||
    cleared.get(id) === last.operation
  )
    return;
  const { question, operation } = last;
  patchBtw(id, {
    activeRequest: { requestId: operation, question, status: "Checking…", streamingText: "" },
  });
  void read(id, state.conversationId, operation);
}
async function read(id: string, conversation: string, operation: string) {
  const service = api(id);
  if (!service) return;
  const finish = (message: string) =>
    receiveBtw({
      type: "btw_event",
      session_id: id,
      request_id: operation,
      conversation_id: conversation,
      event: { kind: "error", message },
    });
  try {
    while (getBtw(id)?.activeRequest?.requestId === operation) {
      const result = await service.read(id, operation);
      if (result.operation !== operation) return finish(unknown);
      if (getBtw(id)?.activeRequest?.requestId !== operation) return;
      publish(id, result);
      if (result.state === "answered" && result.answer !== undefined) {
        receiveBtw({
          type: "btw_event",
          session_id: id,
          request_id: operation,
          conversation_id: conversation,
          event: { kind: "completed", answer: result.answer, synthetic: false },
        });
        return;
      }
      if (result.state !== "pending") return finish(result.state === "refused" ? refused : unknown);
      await new Promise((resolve) => setTimeout(resolve, 1000));
    }
  } catch {
    finish(unknown);
  }
}
export function sendSide(id: string, conversation: string, operation: string, question: string) {
  const service = api(id);
  const worker = live.get(id)?.worker;
  if (!worker || !service || question.length > 2048) {
    patchBtw(id, {
      failed: {
        question,
        message: "A live worker and a question up to 2048 characters are required.",
      },
    });
    return;
  }
  patchBtw(id, {
    failed: null,
    error: null,
    activeRequest: { requestId: operation, question, status: "Thinking…", streamingText: "" },
  });
  void service.ask({ session: id, operation, worker, question }).then(
    (ok) => {
      if (!ok)
        receiveBtw({
          type: "btw_event",
          session_id: id,
          request_id: operation,
          conversation_id: conversation,
          event: { kind: "error", message: refused },
        });
      else void read(id, conversation, operation);
    },
    () => void read(id, conversation, operation),
  );
}
