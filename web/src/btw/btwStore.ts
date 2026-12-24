import { useSyncExternalStore } from "react";
import type { BtwExchange, Outbound } from "../protocol";

export interface BtwState {
  conversationId: string;
  exchanges: BtwExchange[];
  activeRequest: {
    requestId: string;
    question: string;
    status: string;
    streamingText: string;
  } | null;
  open: boolean;
  focusInput: boolean;
  minimized: boolean;
  draft: string;
  /** A question that got no answer. It stays visible, with its reason, until
   * the person retries it, asks something else or clears the side question. */
  failed: { question: string; message: string } | null;
  /** A notice that belongs to no question. */
  error: string | null;
  promoting: boolean;
}

// Never enter the transcript, replica or device draft stores. Subscribe only
// the side surface for this session to token-by-token changes.
const sessions = new Map<string, BtwState>();
const listeners = new Map<string, Set<() => void>>();

globalThis.addEventListener?.("cowboy:product-sign-out", () => reconcileBtw([]));

export function getBtw(id: string) {
  return sessions.get(id);
}

export function useBtw(id: string) {
  return useSyncExternalStore(
    (listener) => {
      const set = listeners.get(id) ?? new Set<() => void>();
      listeners.set(id, set);
      set.add(listener);
      return () => {
        set.delete(listener);
        if (!set.size) listeners.delete(id);
      };
    },
    () => getBtw(id),
    () => undefined,
  );
}

function publish(id: string, state?: BtwState) {
  if (state) sessions.set(id, state);
  else sessions.delete(id);
  listeners.get(id)?.forEach((listener) => listener());
}

export function patchBtw(id: string, patch: Partial<BtwState>) {
  const current = getBtw(id);
  if (current) publish(id, { ...current, ...patch });
}

export function showBtw(id: string, focusInput = false) {
  const state = getBtw(id) ?? {
    conversationId: crypto.randomUUID(),
    exchanges: [],
    activeRequest: null,
    draft: "",
    failed: null,
    error: null,
    promoting: false,
  };
  publish(id, { ...state, open: true, minimized: false, focusInput });
}

export function minimizeBtw(id: string) {
  patchBtw(id, { open: false, minimized: true });
}

export function forgetBtw(id: string) {
  if (sessions.has(id)) publish(id);
}

export function reconcileBtw(rows: readonly { id: string }[]) {
  if (!sessions.size) return;
  const ids = new Set(rows.map((row) => row.id));
  for (const id of sessions.keys()) if (!ids.has(id)) forgetBtw(id);
}

function statusText(status: string) {
  if (status === "started") return "Thinking…";
  return status === "retrying" ? "Trying again…" : status;
}

export function receiveBtw(msg: Extract<Outbound, { type: "btw_event" }>) {
  const { session_id: id, event } = msg;
  const state = getBtw(id);
  const active = state?.activeRequest;
  if (
    !active ||
    state?.conversationId !== msg.conversation_id ||
    active.requestId !== msg.request_id
  )
    return;
  switch (event.kind) {
    case "started":
    case "status":
      patchBtw(id, {
        activeRequest: {
          ...active,
          status: statusText(event.kind === "started" ? "started" : event.status),
        },
      });
      break;
    case "delta":
      patchBtw(id, {
        activeRequest: { ...active, streamingText: active.streamingText + event.text },
      });
      break;
    case "completed":
      patchBtw(id, {
        activeRequest: null,
        exchanges: [...state.exchanges, { question: active.question, answer: event.answer }],
      });
      break;
    case "cancelled":
      patchBtw(id, { activeRequest: null, draft: state.draft || active.question });
      break;
    case "error":
      patchBtw(id, {
        activeRequest: null,
        failed: { question: active.question, message: event.message },
      });
      break;
  }
}
